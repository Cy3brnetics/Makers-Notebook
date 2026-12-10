//! Speech-to-text and push-to-talk capture.
//!
//! The microphone is never opened unless the user presses and holds the
//! talk button: [`Capture::start`] takes a [`PushToTalk`] token by value,
//! and the only way to make one is [`PushToTalk::pressed`], which the shell
//! calls from the button's press event. Recording stops on release
//! ([`Capture::stop`]), on drop, or at the max duration, whichever is first.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::proc::{self, which};
use crate::tts::BackendInfo;
use crate::{Result, VoiceError};

pub const CAPTURE_RATE: u32 = 16_000;
pub const MAX_CAPTURE: Duration = Duration::from_secs(60);
pub const DEFAULT_MAX_CAPTURE: Duration = Duration::from_secs(30);

pub trait Stt: Send + Sync {
    fn info(&self) -> BackendInfo;
    /// Transcribe a 16 kHz mono WAV.
    fn transcribe(&self, wav: &Path) -> Result<String>;
}

// ───────────────────────── whisper.cpp ─────────────────────────

pub struct WhisperCpp {
    pub program: Option<PathBuf>,
    pub model: Option<PathBuf>,
}

impl WhisperCpp {
    /// `<app_data>/voice/whisper/whisper-cli` first, then `whisper-cli` on
    /// PATH; model = the selected one (`voice/whisper/selected`), else the
    /// smallest `ggml-*.bin` in the whisper dir.
    pub fn detect(app_data: &Path) -> WhisperCpp {
        let dir = crate::download::whisper_dir(app_data);
        let local = dir.join("whisper-cli");
        let program = if proc::is_executable(&local) { Some(local) } else { which("whisper-cli") };
        let mut models: Vec<(u64, PathBuf)> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with("ggml-") && n.ends_with(".bin")
            })
            .filter_map(|e| Some((e.metadata().ok()?.len(), e.path())))
            .collect();
        models.sort();
        // The model picked in the voice panel wins; else the smallest.
        let model = crate::whisper::selected(app_data).map(|f| dir.join(f)).or_else(|| models.into_iter().next().map(|m| m.1));
        WhisperCpp { program, model }
    }

    pub fn argv(model: &Path, wav: &Path, threads: usize) -> Vec<String> {
        vec![
            "-m".into(),
            model.display().to_string(),
            "-f".into(),
            wav.display().to_string(),
            "-l".into(),
            "en".into(),
            "-t".into(),
            threads.clamp(1, 8).to_string(),
            "-nt".into(),
            "-np".into(),
        ]
    }
}

impl Stt for WhisperCpp {
    fn info(&self) -> BackendInfo {
        let detail = match (&self.program, &self.model) {
            (Some(_), Some(m)) => format!("model {}", m.file_name().unwrap_or_default().to_string_lossy()),
            (Some(_), None) => "whisper-cli found, no model downloaded".into(),
            (None, _) => "not installed: needs whisper-cli and a ggml model".into(),
        };
        BackendInfo { kind: crate::tts::BackendKind::WhisperCpp, available: self.program.is_some() && self.model.is_some(), program: self.program.clone(), detail }
    }

    fn transcribe(&self, wav: &Path) -> Result<String> {
        let (Some(p), Some(m)) = (&self.program, &self.model) else {
            return Err(VoiceError::NotInstalled("whisper-cli".into()));
        };
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let out = proc::run(p, &Self::argv(m, wav, threads), None, Duration::from_secs(120))?;
        Ok(clean_transcript(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// Join whisper's lines and drop its non-speech markers ("[BLANK_AUDIO]",
/// "(wind blowing)").
pub fn clean_transcript(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        let l = line.trim();
        if l.is_empty() || (l.starts_with('[') && l.ends_with(']')) || (l.starts_with('(') && l.ends_with(')')) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(l);
    }
    out
}

// ───────────────────────── push-to-talk ─────────────────────────

/// Proof that the user is pressing the talk button. Not `Clone`, not
/// `Default`, no public fields: one press, one capture.
#[derive(Debug)]
pub struct PushToTalk {
    press_id: u64,
    at: Instant,
}

impl PushToTalk {
    /// Call only from the push-to-talk button's press handler.
    pub fn pressed(press_id: u64) -> PushToTalk {
        PushToTalk { press_id, at: Instant::now() }
    }
    pub fn press_id(&self) -> u64 {
        self.press_id
    }
    /// A token older than this is stale (the press event got lost).
    #[cfg(test)]
    pub(crate) fn backdate(&mut self, d: Duration) {
        self.at = self.at.checked_sub(d).unwrap_or(self.at);
    }
    pub fn is_fresh(&self) -> bool {
        self.at.elapsed() < Duration::from_secs(2)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Recorder {
    PwRecord,
    Arecord,
}

impl Recorder {
    pub fn detect() -> Option<(Recorder, PathBuf)> {
        which("pw-record").map(|p| (Recorder::PwRecord, p)).or_else(|| which("arecord").map(|p| (Recorder::Arecord, p)))
    }

    pub fn argv(self, out: &Path, max: Duration) -> Vec<String> {
        let out = out.display().to_string();
        match self {
            Recorder::PwRecord => vec!["--format".into(), "s16".into(), "--rate".into(), CAPTURE_RATE.to_string(), "--channels".into(), "1".into(), "--media-role".into(), "Communication".into(), out],
            Recorder::Arecord => vec!["-q".into(), "-f".into(), "S16_LE".into(), "-r".into(), CAPTURE_RATE.to_string(), "-c".into(), "1".into(), "-t".into(), "wav".into(), "-d".into(), max.as_secs().max(1).to_string(), out],
        }
    }
}

pub struct Capture {
    child: Arc<Mutex<Option<Child>>>,
    path: PathBuf,
    started: Instant,
    max: Duration,
    press_id: u64,
}

impl Capture {
    /// Start recording to `out` (a temp file the caller owns). Requires the
    /// press token; refuses a stale one.
    pub fn start(token: PushToTalk, out: &Path, max: Duration) -> Result<Capture> {
        if !token.is_fresh() {
            return Err(VoiceError::PushToTalkRequired);
        }
        let (rec, program) = Recorder::detect().ok_or_else(|| VoiceError::NotInstalled("pw-record or arecord".into()))?;
        Self::start_with(token, rec, &program, out, max)
    }

    pub fn start_with(token: PushToTalk, rec: Recorder, program: &Path, out: &Path, max: Duration) -> Result<Capture> {
        if !token.is_fresh() {
            return Err(VoiceError::PushToTalkRequired);
        }
        let max = max.min(MAX_CAPTURE);
        let child = Command::new(program)
            .args(rec.argv(out, max))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| VoiceError::Spawn { program: program.display().to_string(), message: e.to_string() })?;
        let child = Arc::new(Mutex::new(Some(child)));
        // Watchdog: hard stop at max duration even if release never arrives.
        let watch = Arc::downgrade(&child);
        std::thread::spawn(move || {
            std::thread::sleep(max);
            if let Some(c) = watch.upgrade() {
                stop_child(&c);
            }
        });
        Ok(Capture { child, path: out.to_path_buf(), started: Instant::now(), max, press_id: token.press_id })
    }

    pub fn press_id(&self) -> u64 {
        self.press_id
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed().min(self.max)
    }

    pub fn is_recording(&self) -> bool {
        let mut g = self.child.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Mic level (RMS 0..1) of the last 20 ms written, for the listening
    /// animation. Reads the file tail; never touches the device.
    pub fn level(&self) -> f32 {
        let frame = (CAPTURE_RATE as u64 / 50) * 2;
        let Ok(mut f) = fs::File::open(&self.path) else { return 0.0 };
        let Ok(len) = f.metadata().map(|m| m.len()) else { return 0.0 };
        if len <= 44 + frame {
            return 0.0;
        }
        let start = (len - frame) & !1;
        let mut buf = vec![0u8; frame as usize];
        if f.seek(SeekFrom::Start(start)).is_err() || f.read_exact(&mut buf).is_err() {
            return 0.0;
        }
        crate::wav::level_pcm16(&buf)
    }

    /// Stop on button release; returns the WAV with fixed-up header.
    pub fn stop(self) -> Result<Vec<u8>> {
        stop_child(&self.child);
        let bytes = fs::read(&self.path)?;
        Ok(crate::Wav::parse(&bytes)?.to_bytes())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        stop_child(&self.child);
    }
}

pub(crate) fn stop_child(child: &Mutex<Option<Child>>) {
    let mut g = child.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut c) = g.take() {
        // SIGINT lets pw-record/arecord finish the file cleanly.
        #[cfg(unix)]
        unsafe {
            libc::kill(c.id() as libc::pid_t, libc::SIGINT);
        }
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = c.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// What the shell needs to know about speech input.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SttStatus {
    pub recorder: Option<Recorder>,
    pub whisper: BackendInfo,
    /// True when push-to-talk can work end to end.
    pub ready: bool,
}

pub fn stt_status(app_data: &Path) -> SttStatus {
    let recorder = Recorder::detect().map(|r| r.0);
    let whisper = WhisperCpp::detect(app_data).info();
    SttStatus { ready: recorder.is_some() && whisper.available, recorder, whisper }
}
