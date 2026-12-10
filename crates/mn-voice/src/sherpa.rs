//! Kitten TTS (KittenML, Apache-2.0) through the sherpa-onnx offline TTS
//! command-line program (k2-fsa/sherpa-onnx, Apache-2.0). An optional
//! download, like Piper.
//!
//! ```text
//! sherpa-onnx-offline-tts --kitten-model=<m> --kitten-voices=<v> --kitten-tokens=<t>
//!   --kitten-lexicon=<lexicon-us-en.txt> --num-threads=<n> --sid=<0..7>
//!   --kitten-length-scale=<1/rate> --output-filename=<tmp.wav> " <text>"
//! ```
//!
//! The program takes the text as its last argument (it has no stdin mode).
//! The text argument always starts with a space, so the option parser can
//! never read it as a flag (`" --help"` is spoken, not obeyed). No shell.
//!
//! Measured on this machine's 24-thread CPU (2026-11-20, see
//! docs/assistant-voice-avatar.md): Kitten nano int8 has a real-time factor
//! of about 0.22 with 4 threads. Kokoro-82M int8 through the same program
//! was 0.87 at best (1.2 with one thread), so it is not adopted.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::download::{voice_root, Artifact, Digest, DownloadPlan, Install};
use crate::proc::{self, probe_text};
use crate::tts::{BackendInfo, BackendKind, Tts, VoiceInfo, MAX_SYNTH_CHARS};
use crate::{Result, VoiceError};

pub const SHERPA_RELEASE: &str = "v2.0.1";
pub const SHERPA_DIR_NAME: &str = "sherpa-onnx-v2.0.1-linux-x64-shared";
pub const SHERPA_LINUX_X86_64_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.1/sherpa-onnx-v2.0.1-linux-x64-shared.tar.bz2";
pub const SHERPA_LINUX_X86_64_SIZE: u64 = 28_003_506;
/// From the GitHub release asset digest; matched by a verified download.
pub const SHERPA_LINUX_X86_64_SHA256: &str = "2e823376987c3b6960d50726b6560155e2ad92da0b8b3886325773225ec6bdec";

pub const KITTEN_DIR_NAME: &str = "kitten-nano-en-v0_8-int8";
pub const KITTEN_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kitten-nano-en-v0_8-int8.tar.bz2";
pub const KITTEN_SIZE: u64 = 31_220_690;
pub const KITTEN_SHA256: &str = "6fa5be852612ce761094ba74ee6123b4fc4acfefa79bf64dc63acae4a83af2fd";

/// sherpa-onnx 2.x needs a lexicon (it no longer bundles espeak-ng). The US
/// English one from the Kokoro v1.0 package fits Kitten too.
pub const LEXICON_NAME: &str = "lexicon-us-en.txt";
pub const LEXICON_URL: &str = "https://huggingface.co/csukuangfj/kokoro-int8-multi-lang-v1_0/resolve/main/lexicon-us-en.txt";
pub const LEXICON_SIZE: u64 = 5_956_885;
/// Hugging Face LFS oid.
pub const LEXICON_SHA256: &str = "7daaab53a181be9885b853a8582bf1838186317e5dadacbcef9c426d6fa0da14";

/// The model has 8 speakers (sid 0..=7).
pub const KITTEN_SPEAKERS: u32 = 8;
pub const KITTEN_THREADS: u32 = 4;

pub fn sherpa_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("sherpa")
}
pub fn sherpa_bin(app_data: &Path) -> PathBuf {
    sherpa_dir(app_data).join(SHERPA_DIR_NAME).join("bin").join("sherpa-onnx-offline-tts")
}
pub fn kitten_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("kitten")
}

/// sherpa-onnx (shared build, includes onnxruntime) + Kitten nano + lexicon.
/// `None` on platforms without a pinned build.
pub fn kitten_plan(app_data: &Path, os: &str, arch: &str) -> Option<DownloadPlan> {
    if os != "linux" || arch != "x86_64" {
        return None;
    }
    let items = vec![
        Artifact {
            name: format!("{SHERPA_DIR_NAME}.tar.bz2"),
            url: SHERPA_LINUX_X86_64_URL.into(),
            size: SHERPA_LINUX_X86_64_SIZE,
            digest: Digest::Sha256(SHERPA_LINUX_X86_64_SHA256.into()),
            install: Install::ExtractTarBz2 { into: sherpa_dir(app_data) },
        },
        Artifact {
            name: format!("{KITTEN_DIR_NAME}.tar.bz2"),
            url: KITTEN_URL.into(),
            size: KITTEN_SIZE,
            digest: Digest::Sha256(KITTEN_SHA256.into()),
            install: Install::ExtractTarBz2 { into: kitten_dir(app_data) },
        },
        Artifact {
            name: LEXICON_NAME.into(),
            url: LEXICON_URL.into(),
            size: LEXICON_SIZE,
            digest: Digest::Sha256(LEXICON_SHA256.into()),
            install: Install::File { to: kitten_dir(app_data).join(LEXICON_NAME) },
        },
    ];
    Some(DownloadPlan::new(
        "kitten",
        "Kitten TTS (small natural voice, 8 speakers)",
        items,
        &format!("sherpa-onnx {SHERPA_RELEASE} from github.com/k2-fsa/sherpa-onnx; Kitten nano from the same project's tts-models release; lexicon from huggingface.co/csukuangfj. All Apache-2.0. Every file is checked by SHA-256 before it is used."),
    ))
}

pub struct Kitten {
    pub program: PathBuf,
    pub model_dir: PathBuf,
    pub lexicon: PathBuf,
    pub threads: u32,
}

/// True for the sherpa-onnx offline TTS help text with Kitten support.
pub fn is_sherpa_tts_help(help: &str) -> bool {
    help.contains("--kitten-model") && help.contains("--output-filename")
}

/// `kitten-0` .. `kitten-7` → speaker id.
pub fn kitten_sid(voice: &str) -> Option<u32> {
    let n: u32 = voice.strip_prefix("kitten-")?.parse().ok()?;
    (n < KITTEN_SPEAKERS && voice.len() <= 9).then_some(n)
}

pub fn kitten_voices() -> Vec<VoiceInfo> {
    (0..KITTEN_SPEAKERS).map(|n| VoiceInfo { id: format!("kitten-{n}"), name: format!("Kitten voice {}", n + 1), language: "en_US".into() }).collect()
}

/// The text argument: one line, never starting with `-`.
pub fn text_arg(text: &str) -> String {
    let one_line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!(" {}", one_line.trim())
}

static SEQ: AtomicU64 = AtomicU64::new(0);

impl Kitten {
    /// Installed in app data and answering `--help` like sherpa-onnx TTS.
    pub fn detect(app_data: &Path) -> Option<Kitten> {
        let k = Kitten::at(app_data);
        let files_ok = ["model.int8.onnx", "voices.bin", "tokens.txt"].iter().all(|f| k.model_dir.join(f).is_file()) && k.lexicon.is_file();
        (files_ok && proc::is_executable(&k.program) && probe_text(&k.program, &["--help"]).is_some_and(|h| is_sherpa_tts_help(&h))).then_some(k)
    }

    /// Where the plan installs it (nothing is checked).
    pub fn at(app_data: &Path) -> Kitten {
        Kitten { program: sherpa_bin(app_data), model_dir: kitten_dir(app_data).join(KITTEN_DIR_NAME), lexicon: kitten_dir(app_data).join(LEXICON_NAME), threads: KITTEN_THREADS }
    }

    pub fn argv(&self, sid: u32, rate: f32, out: &Path, text: &str) -> Vec<String> {
        let length_scale = (1.0 / rate.clamp(0.5, 2.0)).clamp(0.5, 2.0);
        let m = |f: &str| self.model_dir.join(f).display().to_string();
        vec![
            format!("--kitten-model={}", m("model.int8.onnx")),
            format!("--kitten-voices={}", m("voices.bin")),
            format!("--kitten-tokens={}", m("tokens.txt")),
            format!("--kitten-lexicon={}", self.lexicon.display()),
            format!("--num-threads={}", self.threads.clamp(1, 16)),
            format!("--sid={}", sid.min(KITTEN_SPEAKERS - 1)),
            format!("--kitten-length-scale={length_scale:.2}"),
            format!("--output-filename={}", out.display()),
            text_arg(text),
        ]
    }

    pub fn info(app_data: &Path) -> BackendInfo {
        match Kitten::detect(app_data) {
            Some(k) => BackendInfo { kind: BackendKind::Kitten, available: true, program: Some(k.program), detail: format!("{KITTEN_SPEAKERS} voices") },
            None => BackendInfo { kind: BackendKind::Kitten, available: false, program: None, detail: "not installed (optional download)".into() },
        }
    }
}

impl Tts for Kitten {
    fn kind(&self) -> BackendKind {
        BackendKind::Kitten
    }
    fn voices(&self) -> Vec<VoiceInfo> {
        kitten_voices()
    }
    fn synth(&self, text: &str, voice: Option<&str>, rate: f32, _pitch: f32) -> Result<Vec<u8>> {
        if text.trim().is_empty() {
            return Err(VoiceError::Empty);
        }
        if text.chars().count() > MAX_SYNTH_CHARS {
            return Err(VoiceError::BadWav(format!("text over {MAX_SYNTH_CHARS} characters")));
        }
        let sid = match voice {
            None | Some("") => 0,
            Some(v) => kitten_sid(v).ok_or_else(|| VoiceError::UnknownVoice(v.to_string()))?,
        };
        let out = std::env::temp_dir().join(format!("mn-voice-kitten-{}-{}.wav", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let timeout = Duration::from_millis(10_000 + text.chars().count() as u64 * 60);
        let res = proc::run(&self.program, &self.argv(sid, rate, &out, text), None, timeout);
        let wav = res.and_then(|_| std::fs::read(&out).map_err(VoiceError::from));
        let _ = std::fs::remove_file(&out);
        let wav = wav?;
        if wav.len() > proc::MAX_STDOUT {
            return Err(VoiceError::BadWav("output too large".into()));
        }
        Ok(wav)
    }
}
