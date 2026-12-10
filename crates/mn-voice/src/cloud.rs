//! Cloud voices: any OpenAI-compatible `POST /v1/audio/speech` endpoint
//! (OpenAI, or a local/LAN server speaking the same API). Off by default.
//! Every line goes through [`gate`] first:
//!
//! * off unless the user turned it on;
//! * never for code (fenced blocks, source-like lines, file paths);
//! * every line passes the privacy firewall (the shell passes a check that
//!   runs `mn_privacy::scan_text`; any finding refuses the line);
//! * the cost is shown before use ([`Quote`]).
//!
//! The API key is never part of [`CloudVoiceConfig`]: the shell keeps it in
//! the key vault and hands it to [`CloudTts::new`] per call.

use serde::{Deserialize, Serialize};

use crate::tts::{BackendKind, Tts, VoiceInfo};
use crate::{Result, VoiceError};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CloudVoiceConfig {
    pub enabled: bool,
    /// Provider label shown to the user.
    pub provider: String,
    /// Server root, e.g. `https://api.openai.com` (a trailing `/v1` is fine).
    pub base_url: String,
    /// Speech model, e.g. `gpt-4o-mini-tts` or `tts-1`.
    pub model: String,
    /// Voice name, e.g. `alloy`.
    pub voice: String,
    /// Price per million characters, in US dollars.
    pub usd_per_million_chars: f64,
    /// Refuse lines longer than this.
    pub max_chars: usize,
}

impl Default for CloudVoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "OpenAI-compatible".into(),
            base_url: "https://api.openai.com".into(),
            model: "gpt-4o-mini-tts".into(),
            voice: "alloy".into(),
            usd_per_million_chars: 15.0,
            max_chars: 600,
        }
    }
}

/// Voices the OpenAI speech API knows; other servers may have more (the
/// configured voice is always offered).
pub const OPENAI_VOICES: &[&str] = &["alloy", "ash", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer"];

impl CloudVoiceConfig {
    /// Check the fields a user typed. The URL must be http(s); plain http is
    /// only accepted for loopback and private LAN hosts (no key in clear
    /// text over the internet).
    pub fn validate(&self) -> std::result::Result<(), String> {
        let u = self.base_url.trim();
        let rest = if let Some(r) = u.strip_prefix("https://") {
            r
        } else if let Some(r) = u.strip_prefix("http://") {
            let host = r.split(['/', ':']).next().unwrap_or("");
            let private = host == "localhost" || host.starts_with("127.") || host.starts_with("10.") || host.starts_with("192.168.") || host.ends_with(".local") || (host.starts_with("172.") && host.split('.').nth(1).and_then(|o| o.parse::<u8>().ok()).is_some_and(|o| (16..=31).contains(&o)));
            if !private {
                return Err("use https:// for a server on the internet (plain http only on your own network)".into());
            }
            r
        } else {
            return Err("the server URL must start with https://".into());
        };
        if rest.trim_matches('/').is_empty() || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("the server URL is not valid".into());
        }
        let ok_name = |s: &str| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c));
        if !ok_name(self.model.trim()) {
            return Err("the model name is not valid".into());
        }
        if !ok_name(self.voice.trim()) {
            return Err("the voice name is not valid".into());
        }
        if !(self.usd_per_million_chars.is_finite() && self.usd_per_million_chars >= 0.0) {
            return Err("the price must be a number of dollars".into());
        }
        Ok(())
    }

    /// The speech endpoint URL.
    pub fn speech_url(&self) -> String {
        let b = self.base_url.trim().trim_end_matches('/');
        if b.ends_with("/v1") {
            format!("{b}/audio/speech")
        } else {
            format!("{b}/v1/audio/speech")
        }
    }

    /// The JSON body for one line (WAV out, so the envelope and cache work).
    pub fn speech_body(&self, text: &str, voice: Option<&str>, rate: f32) -> serde_json::Value {
        let speed = if rate.is_finite() { rate.clamp(0.25, 4.0) } else { 1.0 };
        serde_json::json!({
            "model": self.model.trim(),
            "input": text,
            "voice": voice.filter(|v| !v.trim().is_empty()).unwrap_or(self.voice.trim()),
            "response_format": "wav",
            "speed": speed,
        })
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self).unwrap_or_default())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Quote {
    pub provider: String,
    pub chars: usize,
    pub usd: f64,
    /// e.g. "$0.0012 for 80 characters"
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "reason", content = "detail", rename_all = "snake_case")]
pub enum Refusal {
    /// Cloud voices are off.
    Off,
    /// The line looks like code; code is never sent to a cloud voice.
    Code,
    /// The privacy firewall refused it.
    Firewall(String),
    TooLong,
    Empty,
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Refusal::Off => "Cloud voices are off.".into(),
            Refusal::Code => "Code is never read by a cloud voice.".into(),
            Refusal::Firewall(why) => format!("The privacy firewall stopped it: {why}."),
            Refusal::TooLong => "The line is too long for a cloud voice.".into(),
            Refusal::Empty => "Nothing to say.".into(),
        }
    }
}

pub fn estimate_usd(chars: usize, usd_per_million: f64) -> f64 {
    chars as f64 * usd_per_million.max(0.0) / 1_000_000.0
}

/// Heuristic: fenced code, source-like punctuation, or file paths.
pub fn looks_like_code(text: &str) -> bool {
    if text.contains("```") || text.contains("    fn ") || text.contains("#include") {
        return true;
    }
    let code_lines = text.lines().filter(|l| {
        let t = l.trim();
        t.ends_with(';') || t.ends_with('{') || t == "}" || t.starts_with("fn ") || t.starts_with("def ") || t.starts_with("import ") || t.starts_with("#define") || t.contains("=>") || t.contains("::") || t.contains("();")
    });
    if code_lines.count() > 0 {
        return true;
    }
    let path = regex::Regex::new(r"(^|\s)[\w./-]+/[\w.-]+\.(rs|ts|js|py|c|h|cpp|ino|svelte|toml|json|go|java)\b").expect("static regex");
    path.is_match(text)
}

/// Decide whether a line may go to the cloud voice, and what it costs.
/// `firewall` returns `Err(reason)` to refuse.
pub fn gate(cfg: &CloudVoiceConfig, text: &str, firewall: &dyn Fn(&str) -> std::result::Result<(), String>) -> std::result::Result<Quote, Refusal> {
    if !cfg.enabled {
        return Err(Refusal::Off);
    }
    let t = text.trim();
    if t.is_empty() {
        return Err(Refusal::Empty);
    }
    if t.chars().count() > cfg.max_chars {
        return Err(Refusal::TooLong);
    }
    if looks_like_code(t) {
        return Err(Refusal::Code);
    }
    firewall(t).map_err(Refusal::Firewall)?;
    let chars = t.chars().count();
    let usd = estimate_usd(chars, cfg.usd_per_million_chars);
    Ok(Quote { provider: cfg.provider.clone(), chars, usd, text: format!("${usd:.4} for {chars} characters") })
}

/// POSTs `body` to `url` with the bearer key; returns the response body.
pub type Transport = Box<dyn Fn(&str, &str, &[u8]) -> std::result::Result<Vec<u8>, String> + Send + Sync>;

/// The largest audio we accept for one line (a 600-character line is a
/// few hundred kB of WAV).
pub const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;

/// The real transport: HTTPS with `ureq` (rustls), 60 s limit. The key is
/// scrubbed from every error.
pub fn http_transport() -> Transport {
    Box::new(|url: &str, key: &str, body: &[u8]| {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(std::time::Duration::from_secs(15)))
            .timeout_global(Some(std::time::Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent("makers-notebook")
            .build()
            .into();
        let scrub = |s: String| if key.is_empty() { s } else { s.replace(key, "<key>") };
        let mut req = agent.post(url).header("Content-Type", "application/json");
        if !key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {key}"));
        }
        let mut resp = req.send(body).map_err(|e| scrub(e.to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.body_mut().with_config().limit(MAX_AUDIO_BYTES).read_to_vec().map_err(|e| scrub(e.to_string()))?;
        if status == 401 || status == 403 {
            return Err("the cloud voice refused the API key".into());
        }
        if status != 200 {
            let msg = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v["error"]["message"].as_str().map(str::to_string)).unwrap_or_default();
            return Err(scrub(format!("HTTP {status} {}", msg.chars().take(200).collect::<String>()).trim().to_string()));
        }
        Ok(bytes)
    })
}

/// A cloud TTS backend. The caller runs [`gate`] on each line first.
pub struct CloudTts {
    pub cfg: CloudVoiceConfig,
    key: String,
    transport: Transport,
}

impl CloudTts {
    pub fn new(cfg: CloudVoiceConfig, key: &str, transport: Transport) -> Self {
        Self { cfg, key: key.trim().to_string(), transport }
    }
}

impl std::fmt::Debug for CloudTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudTts").field("cfg", &self.cfg).field("key", &"<hidden>").finish()
    }
}

impl Tts for CloudTts {
    fn kind(&self) -> BackendKind {
        BackendKind::Cloud
    }
    fn voices(&self) -> Vec<VoiceInfo> {
        let mut names: Vec<String> = vec![self.cfg.voice.trim().to_string()];
        names.extend(OPENAI_VOICES.iter().map(|v| v.to_string()).filter(|v| v != self.cfg.voice.trim()));
        names.into_iter().filter(|v| !v.is_empty()).map(|v| VoiceInfo { id: v.clone(), name: v, language: "multi".into() }).collect()
    }
    fn synth(&self, text: &str, voice: Option<&str>, rate: f32, _pitch: f32) -> Result<Vec<u8>> {
        if !self.cfg.enabled {
            return Err(VoiceError::NotInstalled("a cloud voice (turned off)".into()));
        }
        let body = serde_json::to_vec(&self.cfg.speech_body(text, voice, rate)).unwrap_or_default();
        let bytes = (self.transport)(&self.cfg.speech_url(), &self.key, &body).map_err(|e| VoiceError::Failed { program: self.cfg.provider.clone(), status: "error".into(), stderr: e })?;
        // Must be a WAV we can play and measure.
        crate::wav::Wav::parse(&bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn on() -> CloudVoiceConfig {
        CloudVoiceConfig { enabled: true, ..CloudVoiceConfig::default() }
    }

    #[test]
    fn urls_bodies_and_validation() {
        let mut c = on();
        assert_eq!(c.speech_url(), "https://api.openai.com/v1/audio/speech");
        c.base_url = "http://192.168.1.9:8880/v1/".into();
        assert_eq!(c.speech_url(), "http://192.168.1.9:8880/v1/audio/speech");
        assert!(c.validate().is_ok());
        c.base_url = "http://example.com".into();
        assert!(c.validate().is_err(), "plain http to the internet is refused");
        c.base_url = "ftp://x".into();
        assert!(c.validate().is_err());
        c.base_url = "https://api.openai.com".into();
        c.voice = "alloy; rm".into();
        assert!(c.validate().is_err());
        let b = on().speech_body("Hello", None, 9.0);
        assert_eq!((b["voice"].as_str(), b["response_format"].as_str(), b["speed"].as_f64()), (Some("alloy"), Some("wav"), Some(4.0)));
        assert_eq!(on().speech_body("Hi", Some("nova"), 1.0)["voice"], "nova");
        // Old config files (no URL fields) still load.
        let old: CloudVoiceConfig = serde_json::from_str(r#"{"enabled":false,"provider":"none","usd_per_million_chars":15.0,"max_chars":600}"#).unwrap();
        assert_eq!(old.model, "gpt-4o-mini-tts");
    }

    #[test]
    fn synthesises_through_the_transport_with_the_key() {
        let seen: Arc<Mutex<Vec<(String, String, String)>>> = Arc::default();
        let s2 = seen.clone();
        let wav = crate::wav::Wav::from_pcm16_mono(16_000, &[0, 1000, -1000, 0]).to_bytes();
        let w2 = wav.clone();
        let t = CloudTts::new(on(), " sk-test ", Box::new(move |url, key, body| {
            s2.lock().unwrap().push((url.into(), key.into(), String::from_utf8_lossy(body).into()));
            Ok(w2.clone())
        }));
        assert_eq!(t.kind(), BackendKind::Cloud);
        assert_eq!(t.synth("Build passed.", None, 1.0, 1.0).unwrap(), wav);
        let (url, key, body) = seen.lock().unwrap()[0].clone();
        assert_eq!((url.as_str(), key.as_str()), ("https://api.openai.com/v1/audio/speech", "sk-test"));
        assert!(body.contains("Build passed.") && !body.contains("sk-test"));
        assert!(!format!("{t:?}").contains("sk-test"));
        // Not audio: refused.
        let bad = CloudTts::new(on(), "k", Box::new(|_, _, _| Ok(b"{\"error\":1}".to_vec())));
        assert!(bad.synth("Hi", None, 1.0, 1.0).is_err());
        // Off: never calls out.
        let off = CloudTts::new(CloudVoiceConfig::default(), "k", Box::new(|_, _, _| panic!("no call when off")));
        assert!(off.synth("Hi", None, 1.0, 1.0).is_err());
        assert!(t.voices().iter().any(|v| v.id == "alloy"));
    }

    #[test]
    fn the_gate_quotes_and_refuses() {
        let ok = |_: &str| Ok(());
        assert_eq!(gate(&CloudVoiceConfig::default(), "Hi", &ok), Err(Refusal::Off));
        let q = gate(&on(), "Build passed.", &ok).unwrap();
        assert_eq!(q.chars, 13);
        assert_eq!(gate(&on(), "let x = foo();", &ok), Err(Refusal::Code));
        assert!(matches!(gate(&on(), "key", &|_| Err("secret".into())), Err(Refusal::Firewall(_))));
    }
}
