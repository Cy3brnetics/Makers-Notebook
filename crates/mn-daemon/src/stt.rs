//! Speech-to-text for phone voice notes, through `mn-voice`'s whisper.cpp
//! backend (`mn_voice::stt::Stt`). Telegram voice notes are Ogg/Opus, so
//! they are converted to 16 kHz mono WAV with ffmpeg first (fixed argv, no
//! shell, temp files in a private dir). When whisper-cli, a model or ffmpeg
//! is missing, [`detect`] returns `None` and the phone is told voice notes
//! are not set up.

use mn_channels::Transcriber;
use mn_voice::stt::{Stt, WhisperCpp};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

pub struct Whisper {
    stt: WhisperCpp,
    ffmpeg: PathBuf,
    tmp: PathBuf,
}

fn which(p: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(p)).find(|f| f.is_file()))
}

pub fn detect(data: &Path) -> Option<Arc<dyn Transcriber>> {
    let stt = WhisperCpp::detect(data);
    if stt.program.is_none() || stt.model.is_none() {
        return None;
    }
    let ffmpeg = which("ffmpeg")?;
    Some(Arc::new(Whisper { stt, ffmpeg, tmp: data.join("daemon").join("voice-tmp") }))
}

impl Transcriber for Whisper {
    fn transcribe(&self, audio: &[u8], _mime: &str) -> Result<String, String> {
        std::fs::create_dir_all(&self.tmp).map_err(|e| e.to_string())?;
        let id = format!("{}-{}", std::process::id(), crate::now_ms());
        let input = self.tmp.join(format!("{id}.oga"));
        let wav = self.tmp.join(format!("{id}.wav"));
        mn_channels::write_private(&input, audio).map_err(|e| e.to_string())?;
        let out = Command::new(&self.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(&input)
            .args(["-ac", "1", "-ar", "16000", "-t", "120"])
            .arg(&wav)
            .output()
            .map_err(|e| format!("ffmpeg: {e}"));
        let _ = std::fs::remove_file(&input);
        let out = out?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&wav);
            return Err("could not convert the voice note".into());
        }
        let r = self.stt.transcribe(&wav).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&wav);
        r.map(|t| mn_voice::stt::clean_transcript(&t))
    }
}
