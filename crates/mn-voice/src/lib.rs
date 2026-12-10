//! Assistant voice for Maker's Notebook.
//!
//! Pure Rust, no Tauri dependency. The desktop shell wraps these functions in
//! commands (see `docs/assistant-voice-avatar.md`).
//!
//! * [`sanitize`] turns assistant replies (markdown, code, paths, units) into
//!   something worth hearing.
//! * [`tts`] holds the [`Tts`] trait and its backends: espeak-ng, real Piper
//!   TTS (detected by its help text, never by name), and a silent no-op.
//! * [`wav`] parses/fixes WAV output and computes the RMS envelope (20 ms
//!   frames) the avatar pulses to.
//! * [`cache`] is the phrase cache (hash -> wav, LRU by size).
//! * [`download`] builds and verifies the optional Piper / whisper download
//!   plans; the lead's code performs the HTTP transfer.
//! * [`stt`] is speech-to-text: the whisper.cpp backend description and
//!   push-to-talk capture gated on an explicit [`stt::PushToTalk`] token.

pub mod cache;
pub mod download;
mod proc;
pub mod sanitize;
pub mod stt;
pub mod tts;
pub mod wav;
pub mod vad;
pub mod conversation;
pub mod intents;
pub mod whisper;
pub mod catalog;
pub mod cloud;
pub mod sherpa;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub use cache::PhraseCache;
pub use sanitize::{sanitize, SanitizeOptions};
pub use tts::{detect_backends, BackendInfo, BackendKind, Tts, VoiceInfo};
pub use wav::{envelope, Wav};

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("{0} is not installed")]
    NotInstalled(String),
    #[error("could not start {program}: {message}")]
    Spawn { program: String, message: String },
    #[error("{program} timed out after {ms} ms")]
    Timeout { program: String, ms: u64 },
    #[error("{program} failed ({status}): {stderr}")]
    Failed { program: String, status: String, stderr: String },
    #[error("bad WAV data: {0}")]
    BadWav(String),
    #[error("nothing to say")]
    Empty,
    #[error("unknown voice {0}")]
    UnknownVoice(String),
    #[error("{name}: expected {expected}, got {actual}")]
    Verify { name: String, expected: String, actual: String },
    #[error("bad metadata: {0}")]
    Metadata(String),
    #[error("the microphone opens only on push-to-talk")]
    PushToTalkRequired,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, VoiceError>;

/// Frame length of the amplitude envelope.
pub const ENVELOPE_FRAME_MS: u32 = 20;

/// What the caller wants said and how.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakOptions {
    /// Voice id from [`Tts::voices`]; `None` picks the backend default.
    pub voice: Option<String>,
    /// 1.0 = normal speed, clamped to 0.5..=2.0.
    pub rate: f32,
    /// 1.0 = normal pitch, clamped to 0.5..=1.5 (ignored by Piper).
    pub pitch: f32,
    /// Maximum characters actually spoken after sanitising.
    pub max_chars: usize,
}

impl Default for SpeakOptions {
    fn default() -> Self {
        Self { voice: None, rate: 1.0, pitch: 1.0, max_chars: sanitize::DEFAULT_MAX_SPOKEN }
    }
}

/// The result of planning an utterance: exactly what will be sent to the
/// synthesiser, plus the cache key. Cheap, pure, testable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakPlan {
    pub backend: BackendKind,
    pub voice: Option<String>,
    pub rate: f32,
    pub pitch: f32,
    /// Sanitised text.
    pub spoken: String,
    /// True when the input was cut down to `max_chars`.
    pub truncated: bool,
    /// sha256 over backend, voice, rate, pitch and text.
    pub cache_key: String,
}

/// A synthesised utterance, ready for the frontend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Utterance {
    pub spoken: String,
    /// RMS per [`ENVELOPE_FRAME_MS`] frame, 0..=1, three decimals.
    pub envelope: Vec<f32>,
    pub frame_ms: u32,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub cached: bool,
    /// Complete WAV file with corrected header sizes.
    #[serde(skip)]
    pub wav: Vec<u8>,
}

impl Utterance {
    /// The WAV as base64 for a JSON command result (`wav_b64`).
    pub fn wav_base64(&self) -> String {
        base64(&self.wav)
    }
}

/// Plan an utterance: sanitise, clamp, compute the cache key.
pub fn speak_plan(text: &str, backend: BackendKind, opts: &SpeakOptions) -> Result<SpeakPlan> {
    let s = sanitize::sanitize(text, &SanitizeOptions { max_chars: opts.max_chars.max(16) });
    if s.text.trim().is_empty() {
        return Err(VoiceError::Empty);
    }
    let rate = clamp_or(opts.rate, 0.5, 2.0);
    let pitch = clamp_or(opts.pitch, 0.5, 1.5);
    let mut h = Sha256::new();
    h.update(format!("{backend:?}\0{}\0{rate:.2}\0{pitch:.2}\0", opts.voice.as_deref().unwrap_or("")));
    h.update(s.text.as_bytes());
    Ok(SpeakPlan {
        backend,
        voice: opts.voice.clone(),
        rate,
        pitch,
        spoken: s.text,
        truncated: s.truncated,
        cache_key: hex(&h.finalize()),
    })
}

/// Synthesise a plan, going through the phrase cache when one is given.
pub fn synth(plan: &SpeakPlan, tts: &dyn Tts, cache: Option<&PhraseCache>) -> Result<Utterance> {
    if let Some(c) = cache {
        if let Some(bytes) = c.get(&plan.cache_key) {
            if let Ok(u) = utterance_from_wav(&plan.spoken, bytes, true) {
                return Ok(u);
            }
        }
    }
    let raw = tts.synth(&plan.spoken, plan.voice.as_deref(), plan.rate, plan.pitch)?;
    let u = utterance_from_wav(&plan.spoken, raw, false)?;
    if let Some(c) = cache {
        if plan.spoken.chars().count() <= cache::MAX_CACHED_CHARS {
            let _ = c.put(&plan.cache_key, &u.wav);
        }
    }
    Ok(u)
}

/// Plan + synth in one call.
pub fn speak(text: &str, tts: &dyn Tts, opts: &SpeakOptions, cache: Option<&PhraseCache>) -> Result<Utterance> {
    let plan = speak_plan(text, tts.kind(), opts)?;
    synth(&plan, tts, cache)
}

fn utterance_from_wav(spoken: &str, bytes: Vec<u8>, cached: bool) -> Result<Utterance> {
    let w = Wav::parse(&bytes)?;
    let env = envelope(&w, ENVELOPE_FRAME_MS);
    Ok(Utterance {
        spoken: spoken.to_string(),
        envelope: env,
        frame_ms: ENVELOPE_FRAME_MS,
        duration_ms: w.duration_ms(),
        sample_rate: w.sample_rate,
        cached,
        wav: w.to_bytes(),
    })
}

fn clamp_or(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        1.0
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Standard base64 (RFC 4648) with padding.
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod voices_tests;
