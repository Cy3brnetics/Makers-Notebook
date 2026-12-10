//! Assistant voice (`mn-voice`): text to speech with a phrase cache,
//! optional verified downloads (Piper TTS, whisper models) and push-to-talk
//! capture. See docs/assistant-voice-avatar.md for the command table.
//!
//! Synthesis, capture and downloads block, so every call runs in
//! `spawn_blocking`. Downloads only start from the user's click (the size is
//! shown first by `voice_download_plan`) and stream to a `.part` file that is
//! verified before it is installed.

use crate::CmdResult;
use mn_voice::download::{self, DownloadPlan};
use mn_voice::stt::{self, Capture, PushToTalk};
use mn_assistant::speech::SpeakPurpose;
use mn_voice::{BackendKind, PhraseCache, SpeakOptions};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

pub struct VoiceState {
    app_data: PathBuf,
    cache: Option<Arc<PhraseCache>>,
    ptt: Mutex<Option<(Capture, PathBuf)>>,
    downloading: AtomicBool,
}

impl VoiceState {
    pub fn new(app_data: &Path) -> Self {
        let cache = PhraseCache::new(download::cache_dir(app_data), mn_voice::cache::DEFAULT_MAX_BYTES).map(Arc::new).map_err(|e| eprintln!("voice: phrase cache: {e}")).ok();
        Self { app_data: app_data.to_path_buf(), cache, ptt: Mutex::new(None), downloading: AtomicBool::new(false) }
    }

    fn tmp_wav(&self) -> PathBuf {
        download::voice_root(&self.app_data).join(".ptt").join(format!("ptt-{}.wav", std::process::id()))
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct VoiceStatus {
    backends: Vec<mn_voice::BackendInfo>,
    stt: stt::SttStatus,
    cache_bytes: u64,
}

#[tauri::command]
pub async fn voice_status(v: State<'_, VoiceState>) -> CmdResult<VoiceStatus> {
    let app_data = v.app_data.clone();
    let cache = v.cache.clone();
    blocking(move || Ok(VoiceStatus { backends: mn_voice::detect_backends(&app_data), stt: stt::stt_status(&app_data), cache_bytes: cache.map(|c| c.total_bytes()).unwrap_or(0) })).await
}

#[tauri::command]
pub async fn voice_voices(backend: Option<BackendKind>, v: State<'_, VoiceState>) -> CmdResult<Vec<mn_voice::VoiceInfo>> {
    let app_data = v.app_data.clone();
    blocking(move || Ok(mn_voice::tts::make_backend(&app_data, backend).voices())).await
}

/// The utterance as JSON plus `wav_b64` for playback in the webview.
///
/// `purpose` (`replies`, `alerts`, `briefings`, `conversation`, `test`) is
/// checked against the assistant's speech policy first (spoken replies on?
/// quiet hours?); a refused line is an error the voice bus skips. The
/// cloud backend goes through its gate and the constitution's cloud-send
/// review; when either says no, the line is spoken with the local voice and
/// `cloud_refused` says why.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn voice_speak(text: String, backend: Option<BackendKind>, voice: Option<String>, rate: f32, pitch: f32, purpose: Option<String>, app: AppHandle, v: State<'_, VoiceState>) -> CmdResult<Value> {
    let purpose = purpose.as_deref().map(SpeakPurpose::from_kind);
    if let Some(p) = purpose {
        crate::assistant::may_speak(&app, p)?;
    }
    let app_data = v.app_data.clone();
    let cache = v.cache.clone();
    let mut cloud_refused = None;
    let cloud = if backend == Some(BackendKind::Cloud) {
        match crate::voice_bus::cloud_tts(&app, &text, purpose.unwrap_or(SpeakPurpose::Reply)) {
            Ok(t) => Some(t),
            Err(e) => {
                cloud_refused = Some(e);
                None
            }
        }
    } else {
        None
    };
    blocking(move || {
        let (t, voice) = match cloud {
            Some(c) => (Box::new(c) as Box<dyn mn_voice::Tts>, voice),
            // A refused cloud line falls back to the best local voice.
            None if backend == Some(BackendKind::Cloud) => (mn_voice::tts::make_backend(&app_data, None), None),
            None => (mn_voice::tts::make_backend(&app_data, backend), voice),
        };
        let opts = SpeakOptions { voice: voice.filter(|s| !s.is_empty()), rate, pitch, ..Default::default() };
        let u = mn_voice::speak(&text, &*t, &opts, cache.as_deref()).map_err(|e| e.to_string())?;
        let mut out = serde_json::to_value(&u).map_err(|e| e.to_string())?;
        if let Some(o) = out.as_object_mut() {
            o.remove("wav");
            o.insert("wav_b64".into(), json!(u.wav_base64()));
            o.insert("cloud_refused".into(), json!(cloud_refused));
        }
        Ok(out)
    })
    .await
}

pub fn plan_for(app_data: &Path, kind: &str) -> CmdResult<DownloadPlan> {
    match kind {
        "piper" => download::piper_plan(app_data, std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| "Piper TTS has no pinned build for this platform".to_string()),
        // Whisper models: tiny.en, base.en and their compressed q5 versions.
        k if k.starts_with("whisper_") => mn_voice::whisper::model_of_kind(k).map(|m| download::whisper_plan(app_data, m)).ok_or_else(|| format!("unknown download '{k}'")),
        other => Err(format!("unknown download '{other}'")),
    }
}

/// What a download would fetch, with its size. Nothing is downloaded.
#[tauri::command]
pub fn voice_download_plan(kind: String, v: State<'_, VoiceState>) -> CmdResult<DownloadPlan> {
    plan_for(&v.app_data, &kind)
}

/// Copy `r` to `part`, refusing to grow past `max` bytes; `progress(done)` as it goes.
pub fn stream_to_part(mut r: impl Read, part: &Path, max: u64, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> CmdResult<u64> {
    if let Some(d) = part.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::File::create(part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut last = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            drop(f);
            let _ = std::fs::remove_file(part);
            return Err("download cancelled".into());
        }
        let n = r.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > max {
            drop(f);
            let _ = std::fs::remove_file(part);
            return Err(format!("the download is larger than the expected {max} bytes; stopped"));
        }
        f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        if done - last >= 512 * 1024 {
            last = done;
            progress(done);
        }
    }
    f.flush().map_err(|e| e.to_string())?;
    progress(done);
    Ok(done)
}

/// Run a download plan: every item to `<app data>/voice/.dl/<name>.part`,
/// size-capped, verified, then installed. Progress: `voice://download`.
#[tauri::command]
pub async fn voice_download(kind: String, app: AppHandle, v: State<'_, VoiceState>) -> CmdResult<()> {
    let plan = plan_for(&v.app_data, &kind)?;
    if v.downloading.swap(true, Ordering::SeqCst) {
        return Err("a download is already running".into());
    }
    let app_data = v.app_data.clone();
    let res = blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(std::time::Duration::from_secs(20))).user_agent("makers-notebook").build().into();
        let cancel = AtomicBool::new(false);
        for item in &plan.items {
            let part = download::voice_root(&app_data).join(".dl").join(format!("{}.part", item.name));
            let mut resp = agent.get(&item.url).call().map_err(|e| format!("{}: {e}", item.url))?;
            let reader = resp.body_mut().with_config().limit(item.size + 1).reader();
            let (pid, name, total) = (plan.id.clone(), item.name.clone(), item.size);
            let app2 = app.clone();
            stream_to_part(reader, &part, item.size, &cancel, &mut |done| {
                let _ = app2.emit("voice://download", json!({ "plan": pid, "name": name, "done": done, "total": total }));
            })?;
            download::install(item, &part).map_err(|e| e.to_string())?;
        }
        let _ = app.emit("voice://download", json!({ "plan": plan.id, "name": "", "done": plan.total_bytes, "total": plan.total_bytes, "finished": true }));
        Ok(())
    })
    .await;
    v.downloading.store(false, Ordering::SeqCst);
    res
}

#[tauri::command]
pub async fn voice_cache_clear(v: State<'_, VoiceState>) -> CmdResult<()> {
    let cache = v.cache.clone();
    blocking(move || cache.map(|c| c.clear().map_err(|e| e.to_string())).unwrap_or(Ok(()))).await
}

/// From the talk button's press handler only: the token is made here, from
/// the press, and the microphone closes on release, cancel or the watchdog.
#[tauri::command]
pub fn voice_ptt_start(press_id: u64, app: AppHandle, v: State<'_, VoiceState>) -> CmdResult<()> {
    // The assistant's microphone policy (push-to-talk can be switched off).
    crate::assistant::may_listen(&app)?;
    let mut g = v.ptt.lock().unwrap();
    if let Some((old, path)) = g.take() {
        drop(old);
        let _ = std::fs::remove_file(path);
    }
    let path = v.tmp_wav();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let cap = Capture::start(PushToTalk::pressed(press_id), &path, stt::DEFAULT_MAX_CAPTURE).map_err(|e| e.to_string())?;
    *g = Some((cap, path));
    Ok(())
}

#[tauri::command]
pub fn voice_ptt_level(v: State<'_, VoiceState>) -> f32 {
    v.ptt.lock().unwrap().as_ref().map_or(0.0, |(c, _)| c.level())
}

#[derive(Serialize)]
pub struct PttResult {
    transcript: String,
    duration_ms: u64,
}

#[tauri::command]
pub async fn voice_ptt_stop(v: State<'_, VoiceState>) -> CmdResult<PttResult> {
    let taken = v.ptt.lock().unwrap().take();
    let (cap, path) = taken.ok_or("push-to-talk is not recording")?;
    let app_data = v.app_data.clone();
    blocking(move || {
        let duration_ms = cap.elapsed().as_millis() as u64;
        let wav = cap.stop().map_err(|e| e.to_string());
        let res = wav.and_then(|w| {
            std::fs::write(&path, &w).map_err(|e| e.to_string())?;
            let whisper = stt::WhisperCpp::detect(&app_data);
            stt::Stt::transcribe(&whisper, &path).map_err(|e| e.to_string())
        });
        let _ = std::fs::remove_file(&path);
        Ok(PttResult { transcript: res?, duration_ms })
    })
    .await
}

#[tauri::command]
pub fn voice_ptt_cancel(v: State<'_, VoiceState>) {
    if let Some((cap, path)) = v.ptt.lock().unwrap().take() {
        drop(cap);
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_show_sizes_and_unknown_kinds_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let w = plan_for(d.path(), "whisper_tiny_en_q5").unwrap();
        assert!(w.total_bytes > 1_000_000 && !w.total_human.is_empty());
        assert!(plan_for(d.path(), "../../x").is_err());
        assert!(plan_for(d.path(), "whisper_nope").is_err());
        assert_eq!(plan_for(d.path(), "whisper_base_en").unwrap().total_human, "148.0 MB");
        assert_eq!(plan_for(d.path(), "whisper_tiny_en").unwrap().items[0].name, "ggml-tiny.en.bin");
    }

    #[test]
    fn part_files_are_capped_and_cancellable() {
        let d = tempfile::tempdir().unwrap();
        let part = d.path().join(".dl/x.part");
        let never = AtomicBool::new(false);
        let mut seen = 0;
        assert_eq!(stream_to_part(&b"hello"[..], &part, 5, &never, &mut |n| seen = n).unwrap(), 5);
        assert_eq!(seen, 5);
        assert!(stream_to_part(&b"hello!"[..], &part, 5, &never, &mut |_| {}).is_err());
        assert!(!part.exists(), "an oversized download is removed");
        let stop = AtomicBool::new(true);
        assert!(stream_to_part(&b"hello"[..], &part, 5, &stop, &mut |_| {}).is_err());
    }
}
