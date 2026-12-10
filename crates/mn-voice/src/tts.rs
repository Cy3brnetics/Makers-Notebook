//! Text-to-speech backends.
//!
//! * espeak-ng: `espeak-ng --stdout --stdin -v <voice> -s <wpm> -p <pitch>`
//! * Piper TTS: `piper -q -m <model.onnx> -f - --length_scale <x>`; text on
//!   stdin. Detected by its `--help` text: an unrelated GTK `piper` (the
//!   gaming-mouse configurator) is common on Linux desktops.
//! * no-op: a short silent WAV so the pipeline still works with voice off.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::proc::{self, probe_text, which};
use crate::{Result, VoiceError};

/// Text longer than this is refused by every backend (the sanitiser already
/// caps spoken text well below it).
pub const MAX_SYNTH_CHARS: usize = 4_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    EspeakNg,
    Piper,
    Noop,
    /// Speech input (whisper.cpp); never a TTS backend.
    WhisperCpp,
    /// Kitten TTS through sherpa-onnx (optional download, see `sherpa`).
    Kitten,
    /// A cloud voice (`cloud::CloudTts`); built by the shell with the key.
    Cloud,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceInfo {
    pub id: String,
    pub name: String,
    pub language: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackendInfo {
    pub kind: BackendKind,
    pub available: bool,
    pub program: Option<PathBuf>,
    /// Human note: version, or why it is unavailable.
    pub detail: String,
}

pub trait Tts: Send + Sync {
    fn kind(&self) -> BackendKind;
    fn voices(&self) -> Vec<VoiceInfo>;
    /// Returns a complete WAV file. `rate` 1.0 = normal, `pitch` 1.0 = normal.
    fn synth(&self, text: &str, voice: Option<&str>, rate: f32, pitch: f32) -> Result<Vec<u8>>;
}

fn timeout_for(text: &str) -> Duration {
    // Generous: ~20 chars/s worst case on a slow CPU, plus start-up.
    Duration::from_millis(5_000 + text.chars().count() as u64 * 50)
}

fn check_len(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(VoiceError::Empty);
    }
    if text.chars().count() > MAX_SYNTH_CHARS {
        return Err(VoiceError::BadWav(format!("text over {MAX_SYNTH_CHARS} characters")));
    }
    Ok(())
}

// ───────────────────────── espeak-ng ─────────────────────────

pub struct EspeakNg {
    pub program: PathBuf,
}

pub const ESPEAK_DEFAULT_VOICE: &str = "en-us";

impl EspeakNg {
    pub fn detect() -> Option<EspeakNg> {
        let program = which("espeak-ng")?;
        is_espeak_version(&probe_text(&program, &["--version"])?).then_some(EspeakNg { program })
    }

    /// Fixed argv; the text goes on stdin so it can never be read as an option.
    pub fn argv(voice: Option<&str>, rate: f32, pitch: f32) -> Vec<String> {
        let wpm = (175.0 * rate).round().clamp(80.0, 450.0) as u32;
        let p = (50.0 * pitch).round().clamp(0.0, 99.0) as u32;
        let voice = voice.filter(|v| valid_voice_id(v)).unwrap_or(ESPEAK_DEFAULT_VOICE);
        vec!["--stdout".into(), "--stdin".into(), "-v".into(), voice.into(), "-s".into(), wpm.to_string(), "-p".into(), p.to_string()]
    }
}

pub fn is_espeak_version(text: &str) -> bool {
    text.contains("eSpeak NG") || text.contains("espeak-ng")
}

/// Voice ids are passed as argv values; keep them boring.
pub fn valid_voice_id(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && !v.starts_with('-') && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.'))
}

/// Parse `espeak-ng --voices=<lang>` output.
pub fn parse_espeak_voices(text: &str) -> Vec<VoiceInfo> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            if cols.len() < 4 {
                return None;
            }
            Some(VoiceInfo { id: cols[1].to_string(), name: cols[3].replace('_', " "), language: cols[1].to_string() })
        })
        .collect()
}

impl Tts for EspeakNg {
    fn kind(&self) -> BackendKind {
        BackendKind::EspeakNg
    }
    fn voices(&self) -> Vec<VoiceInfo> {
        probe_text(&self.program, &["--voices=en"]).map(|t| parse_espeak_voices(&t)).unwrap_or_default()
    }
    fn synth(&self, text: &str, voice: Option<&str>, rate: f32, pitch: f32) -> Result<Vec<u8>> {
        check_len(text)?;
        let out = proc::run(&self.program, &Self::argv(voice, rate, pitch), Some(text.as_bytes()), timeout_for(text))?;
        Ok(out.stdout)
    }
}

// ───────────────────────── Piper TTS ─────────────────────────

pub struct Piper {
    pub program: PathBuf,
    /// Directory holding `<id>.onnx` + `<id>.onnx.json` voices.
    pub voices_dir: PathBuf,
}

/// True only for the Piper neural TTS help text, not for the GTK
/// gaming-mouse tool that is also called `piper`.
pub fn is_piper_tts_help(help: &str) -> bool {
    let has_model = help.contains("--model");
    let has_tts_flag = ["--output_file", "--output-file", "--length_scale", "--length-scale", "--output_raw", "onnx"]
        .iter()
        .any(|f| help.contains(f));
    let gtk = help.contains("--help-gtk") || help.contains("GApplication");
    has_model && has_tts_flag && !gtk
}

impl Piper {
    /// Look in app data first (`<app_data>/voice/piper/piper`), then PATH,
    /// validating each candidate by its help text.
    pub fn detect(app_data: &Path) -> Option<Piper> {
        let voices_dir = crate::download::voices_dir(app_data);
        let mut candidates = vec![crate::download::piper_bin(app_data)];
        if let Some(p) = which("piper") {
            candidates.push(p);
        }
        if let Some(p) = which("piper-tts") {
            candidates.push(p);
        }
        candidates.into_iter().find(|p| proc::is_executable(p) && probe_text(p, &["--help"]).is_some_and(|h| is_piper_tts_help(&h))).map(|program| Piper { program, voices_dir })
    }

    pub fn model_path(&self, voice: &str) -> Option<PathBuf> {
        if !valid_voice_id(voice) {
            return None;
        }
        let m = self.voices_dir.join(format!("{voice}.onnx"));
        (m.is_file() && self.voices_dir.join(format!("{voice}.onnx.json")).is_file()).then_some(m)
    }

    pub fn argv(model: &Path, rate: f32) -> Vec<String> {
        let length_scale = (1.0 / rate.clamp(0.5, 2.0)).clamp(0.5, 2.0);
        vec!["-q".into(), "-m".into(), model.display().to_string(), "-f".into(), "-".into(), "--length_scale".into(), format!("{length_scale:.2}")]
    }
}

pub fn list_piper_voices(dir: &Path) -> Vec<VoiceInfo> {
    let mut v: Vec<VoiceInfo> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".onnx")?.to_string();
            dir.join(format!("{id}.onnx.json")).is_file().then(|| {
                let language = id.split('-').next().unwrap_or("").to_string();
                VoiceInfo { name: id.replace(['-', '_'], " "), id, language }
            })
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

impl Tts for Piper {
    fn kind(&self) -> BackendKind {
        BackendKind::Piper
    }
    fn voices(&self) -> Vec<VoiceInfo> {
        list_piper_voices(&self.voices_dir)
    }
    fn synth(&self, text: &str, voice: Option<&str>, rate: f32, _pitch: f32) -> Result<Vec<u8>> {
        check_len(text)?;
        let id = match voice {
            Some(v) => v.to_string(),
            None => self.voices().first().map(|v| v.id.clone()).ok_or_else(|| VoiceError::NotInstalled("a Piper voice".into()))?,
        };
        let model = self.model_path(&id).ok_or(VoiceError::UnknownVoice(id))?;
        // Piper reads one utterance per line.
        let line = text.replace('\n', " ") + "\n";
        let out = proc::run(&self.program, &Self::argv(&model, rate), Some(line.as_bytes()), timeout_for(text) * 2)?;
        Ok(out.stdout)
    }
}

// ───────────────────────── no-op ─────────────────────────

pub struct Noop;

impl Tts for Noop {
    fn kind(&self) -> BackendKind {
        BackendKind::Noop
    }
    fn voices(&self) -> Vec<VoiceInfo> {
        vec![VoiceInfo { id: "silent".into(), name: "Silent".into(), language: "".into() }]
    }
    fn synth(&self, text: &str, _voice: Option<&str>, _rate: f32, _pitch: f32) -> Result<Vec<u8>> {
        check_len(text)?;
        Ok(crate::Wav::from_pcm16_mono(16_000, &[0; 1_600]).to_bytes())
    }
}

// ───────────────────────── detection ─────────────────────────

/// Probe the machine. Order is preference order: Piper, espeak-ng, no-op.
pub fn detect_backends(app_data: &Path) -> Vec<BackendInfo> {
    let piper = Piper::detect(app_data);
    let piper_info = match &piper {
        Some(p) if !p.voices().is_empty() => BackendInfo { kind: BackendKind::Piper, available: true, program: Some(p.program.clone()), detail: format!("{} voice(s)", p.voices().len()) },
        Some(p) => BackendInfo { kind: BackendKind::Piper, available: false, program: Some(p.program.clone()), detail: "installed, no voice downloaded".into() },
        None => BackendInfo {
            kind: BackendKind::Piper,
            available: false,
            program: None,
            detail: if which("piper").is_some() { "a `piper` on PATH is not Piper TTS (likely the GTK mouse tool)".into() } else { "not installed (optional download)".into() },
        },
    };
    let espeak = EspeakNg::detect();
    let espeak_info = BackendInfo {
        kind: BackendKind::EspeakNg,
        available: espeak.is_some(),
        program: espeak.as_ref().map(|e| e.program.clone()),
        detail: espeak.as_ref().and_then(|e| probe_text(&e.program, &["--version"])).map(|t| t.trim().to_string()).unwrap_or_else(|| "not installed".into()),
    };
    vec![piper_info, espeak_info, BackendInfo { kind: BackendKind::Noop, available: true, program: None, detail: "silent".into() }]
}

/// Build the best available backend, or the one asked for.
pub fn make_backend(app_data: &Path, want: Option<BackendKind>) -> Box<dyn Tts> {
    let piper = || Piper::detect(app_data).filter(|p| !p.voices().is_empty()).map(|p| Box::new(p) as Box<dyn Tts>);
    let espeak = || EspeakNg::detect().map(|e| Box::new(e) as Box<dyn Tts>);
    match want {
        // A cloud voice needs its key: the shell builds `cloud::CloudTts` itself.
        Some(BackendKind::Noop) | Some(BackendKind::WhisperCpp) | Some(BackendKind::Cloud) => Box::new(Noop),
        Some(BackendKind::Kitten) => crate::sherpa::Kitten::detect(app_data).map(|k| Box::new(k) as Box<dyn Tts>).or_else(espeak).unwrap_or(Box::new(Noop)),
        Some(BackendKind::Piper) => piper().or_else(espeak).unwrap_or(Box::new(Noop)),
        Some(BackendKind::EspeakNg) => espeak().or_else(piper).unwrap_or(Box::new(Noop)),
        None => piper().or_else(espeak).unwrap_or(Box::new(Noop)),
    }
}
