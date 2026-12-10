//! Voice conversation (M1): hands-free turns, barge-in, no-model voice
//! intents, routing by name, and the voice-edit safety step.
//!
//! * `voice_conv_start(pressId)` opens the mic from the conversation key or
//!   button (a [`ConversationToken`] made here, from that press) and runs an
//!   `mn_voice::conversation::Session`: VAD turns are transcribed by
//!   whisper and arrive as `voice://conv` events. It stops on
//!   `voice_conv_stop`, after two idle minutes, or at 30 minutes.
//! * `voice_conv_speaking(on)` mirrors the voice bus so talking over Blade
//!   is detected (`barge_in` event; the UI calls the bus's `stopAll()`).
//! * Voice turns go to the normal chat (`ai_chat_send`), so the guard and
//!   the constitution see them exactly like typed ones. Around each one the
//!   UI calls `voice_turn_begin` / `voice_turn_end`: while a voice turn is
//!   in flight, every state-changing tool call needs the user's approval
//!   (forced, so a remembered grant or an "allow" mode does not skip it).
//!   Blade reads the approval's one-line summary; a spoken "yes" or a
//!   click answers it.

use crate::ai::service::{ReviewVerdict, ToolReviewer};
use crate::CmdResult;
use mn_voice::conversation::{ConversationConfig, ConversationToken, Session, SessionEvent};
use mn_voice::intents::{self, ParsedTurn};
use mn_voice::sanitize::{self, SpokenReply};
use mn_voice::whisper::{self, Bench, BuildInfo, ModelInfo};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

/// A voice turn older than this no longer forces approvals, so a lost
/// `voice_turn_end` cannot keep typed turns asking forever. The flag only
/// ever adds a prompt.
const VOICE_TURN_MAX: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub struct VoiceTurnFlag(Mutex<Option<Instant>>);

impl VoiceTurnFlag {
    pub fn begin(&self) {
        *self.0.lock().unwrap() = Some(Instant::now());
    }
    pub fn end(&self) {
        *self.0.lock().unwrap() = None;
    }
    pub fn active(&self) -> bool {
        self.0.lock().unwrap().is_some_and(|t| t.elapsed() < VOICE_TURN_MAX)
    }
}

pub struct VoiceConvState {
    app_data: PathBuf,
    session: Mutex<Option<Session>>,
    pub turn: Arc<VoiceTurnFlag>,
    building: AtomicBool,
}

impl VoiceConvState {
    pub fn new(app_data: &Path) -> Self {
        Self { app_data: app_data.to_path_buf(), session: Mutex::new(None), turn: Arc::new(VoiceTurnFlag::default()), building: AtomicBool::new(false) }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

pub const VOICE_ASK: &str = "You asked by voice. Say yes or click Approve to apply it.";

/// The voice rule on top of the constitution's verdict (pure). A refusal
/// stays a refusal; otherwise a state-changing call during a voice turn
/// always asks.
pub fn voice_review(voice_turn: bool, state_changing: bool, inner: ReviewVerdict) -> ReviewVerdict {
    if !(voice_turn && state_changing) {
        return inner;
    }
    match inner {
        ReviewVerdict::Refuse(r) => ReviewVerdict::Refuse(r),
        ReviewVerdict::Ask(r) => ReviewVerdict::Ask(format!("{r}. {VOICE_ASK}")),
        ReviewVerdict::Allow => ReviewVerdict::Ask(VOICE_ASK.into()),
    }
}

/// Wraps the constitution reviewer; installed before each voice turn.
pub struct VoiceReviewer {
    inner: Option<Arc<dyn ToolReviewer>>,
    app: AppHandle,
    flag: Arc<VoiceTurnFlag>,
}

impl ToolReviewer for VoiceReviewer {
    fn review(&self, name: &str, args: &Value) -> ReviewVerdict {
        let inner = self.inner.as_ref().map(|r| r.review(name, args)).unwrap_or(ReviewVerdict::Allow);
        if !self.flag.active() {
            return inner;
        }
        // Unknown tools count as state-changing.
        let changing = self
            .app
            .try_state::<crate::mcp::McpState>()
            .and_then(|m| m.gateway.tools().into_iter().find(|t| t.name == name).map(|t| t.safety != mn_mcp::Safety::ReadOnly))
            .unwrap_or(true);
        voice_review(true, changing, inner)
    }
}

/// Mark a voice turn and make sure the chat service reviews through the
/// voice rule (the service is rebuilt per project, so this runs every turn).
#[tauri::command]
pub fn voice_turn_begin(app: AppHandle, v: State<'_, VoiceConvState>, state: State<'_, crate::AppState>, ai: State<'_, crate::ai::AiManager>) -> CmdResult<()> {
    let svc = ai.service(&state)?;
    svc.set_tool_reviewer(Some(Arc::new(VoiceReviewer { inner: crate::assistant::reviewer(&app), app: app.clone(), flag: v.turn.clone() })));
    v.turn.begin();
    Ok(())
}

#[tauri::command]
pub fn voice_turn_end(v: State<'_, VoiceConvState>) {
    v.turn.end();
}

/// Write a voice turn that was handled without a model ("go to line 40")
/// into the chat thread, so every voice turn is searchable and audited like
/// a typed one. The reply passes the guard's outbound check.
#[tauri::command]
pub fn voice_transcript_append(thread_id: String, model_ref: Option<String>, said: String, reply: String, state: State<'_, crate::AppState>, ai: State<'_, crate::ai::AiManager>) -> CmdResult<()> {
    let (thread_id, said) = (thread_id.trim(), said.trim());
    if thread_id.is_empty() || thread_id.len() > 128 || said.is_empty() {
        return Err("a thread and the words said are needed".into());
    }
    let said: String = said.chars().take(2000).collect();
    let reply: String = reply.chars().take(2000).collect();
    ai.service(&state)?.append_exchange(thread_id, model_ref.as_deref().unwrap_or("voice"), &format!("{VOICE_PREFIX}{said}"), &reply, None, None);
    Ok(())
}

/// How a voice turn handled without a model is marked in the chat thread.
pub const VOICE_PREFIX: &str = "(voice) ";

/// Route + classify a transcript: target by @mention name, then a
/// no-model intent, an edit (needs a yes), a question or chat.
#[tauri::command]
pub fn voice_turn_parse(text: String, assistant: Option<String>, names: Option<Vec<String>>) -> ParsedTurn {
    intents::parse_turn(&text, assistant.as_deref().unwrap_or("Blade"), &names.unwrap_or_default())
}

/// The short spoken form of a chat reply.
#[tauri::command]
pub fn voice_spoken_reply(text: String, max_chars: Option<usize>) -> SpokenReply {
    sanitize::spoken_reply(&text, max_chars.unwrap_or(sanitize::SPOKEN_REPLY_MAX).clamp(60, 600))
}

/// From the conversation key or button only. Needs whisper and a recorder.
#[tauri::command]
pub fn voice_conv_start(press_id: u64, app: AppHandle, v: State<'_, VoiceConvState>) -> CmdResult<()> {
    let mut g = v.session.lock().unwrap();
    if g.as_ref().is_some_and(Session::is_running) {
        return Ok(());
    }
    // The assistant's microphone policy (push-to-talk can be switched off).
    crate::assistant::may_listen(&app)?;
    let stt = mn_voice::stt::WhisperCpp::detect(&v.app_data);
    if stt.program.is_none() || stt.model.is_none() {
        return Err("Speech input is not installed yet. Install it in the voice panel.".into());
    }
    let dir = mn_voice::download::voice_root(&v.app_data).join(".conv");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let wav = dir.join(format!("conv-{}.wav", std::process::id()));
    let app2 = app.clone();
    let sink = Arc::new(move |e: SessionEvent| {
        let _ = app2.emit("voice://conv", &e);
    });
    let s = Session::start_mic(ConversationToken::started(press_id), &wav, Arc::new(stt), &dir, ConversationConfig::default(), sink).map_err(|e| e.to_string())?;
    *g = Some(s);
    Ok(())
}

#[tauri::command]
pub fn voice_conv_stop(v: State<'_, VoiceConvState>) {
    if let Some(mut s) = v.session.lock().unwrap().take() {
        s.stop();
    }
}

#[tauri::command]
pub fn voice_conv_speaking(on: bool, v: State<'_, VoiceConvState>) {
    if let Some(s) = v.session.lock().unwrap().as_ref() {
        s.set_speaking(on);
    }
}

#[tauri::command]
pub fn voice_conv_active(v: State<'_, VoiceConvState>) -> bool {
    v.session.lock().unwrap().as_ref().is_some_and(Session::is_running)
}

// ───────────────────────── whisper models and build ─────────────────────────

#[tauri::command]
pub async fn voice_whisper_models(v: State<'_, VoiceConvState>) -> CmdResult<Vec<ModelInfo>> {
    let app_data = v.app_data.clone();
    blocking(move || Ok(whisper::models(&app_data))).await
}

#[tauri::command]
pub fn voice_whisper_select(file: String, v: State<'_, VoiceConvState>) -> CmdResult<()> {
    whisper::select(&v.app_data, &file).map_err(|e| e.to_string())
}

/// Time one model on a fixed spoken sample (espeak-ng) and keep the result.
#[tauri::command]
pub async fn voice_whisper_bench(file: String, v: State<'_, VoiceConvState>) -> CmdResult<Bench> {
    let app_data = v.app_data.clone();
    blocking(move || {
        let w = mn_voice::stt::WhisperCpp::detect(&app_data);
        let bin = w.program.ok_or("whisper-cli is not installed")?;
        let model = mn_voice::download::whisper_dir(&app_data).join(&file);
        if !file.starts_with("ggml-") || file.contains('/') || !model.is_file() {
            return Err(format!("{file} is not installed"));
        }
        let wav = bench_sample(&app_data)?;
        let _ = whisper::bench(&bin, &model, &wav); // warm-up
        let r = whisper::bench(&bin, &model, &wav).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&wav);
        let (b, _) = r?;
        whisper::save_bench(&app_data, &file, &b).map_err(|e| e.to_string())?;
        Ok(b)
    })
    .await
}

pub const BENCH_SENTENCE: &str = "Open the main file, go to line forty, and run the build. Then read me the first error and explain why it fails.";

fn bench_sample(app_data: &Path) -> CmdResult<PathBuf> {
    use mn_voice::tts::Tts;
    let e = mn_voice::tts::EspeakNg::detect().ok_or("espeak-ng is needed to time speech recognition")?;
    let w = mn_voice::Wav::parse(&e.synth(BENCH_SENTENCE, Some("en-gb"), 1.0, 1.0).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let s = mn_voice::vad::resample(&w.mono(), w.sample_rate, mn_voice::stt::CAPTURE_RATE);
    let path = mn_voice::download::voice_root(app_data).join(".dl/bench.wav");
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, mn_voice::Wav::from_pcm16_mono(mn_voice::stt::CAPTURE_RATE, &mn_voice::vad::to_pcm16(&s)).to_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// What building whisper-cli needs (shown before the build starts).
#[tauri::command]
pub fn voice_whisper_build_info(v: State<'_, VoiceConvState>) -> BuildInfo {
    whisper::build_info(&v.app_data)
}

/// Build whisper-cli from the pinned tag into `<app data>/voice/whisper/`.
/// Only from the panel's button, after `voice_whisper_build_info`. Progress:
/// `voice://build {line}`.
#[tauri::command]
pub async fn voice_whisper_build(app: AppHandle, v: State<'_, VoiceConvState>) -> CmdResult<String> {
    if v.building.swap(true, Ordering::SeqCst) {
        return Err("a build is already running".into());
    }
    let app_data = v.app_data.clone();
    let work = app.path().app_cache_dir().map(|d| d.join("whisper-build")).unwrap_or_else(|_| std::env::temp_dir().join("mn-whisper-build"));
    let res = blocking(move || {
        let bin = whisper::run_build(&app_data, &work, &mut |l| {
            let _ = app.emit("voice://build", serde_json::json!({ "line": l }));
        })
        .map_err(|e| e.to_string())?;
        Ok(bin.display().to_string())
    })
    .await;
    v.building.store(false, Ordering::SeqCst);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_turns_always_ask_before_a_change() {
        // "delete main.cpp" by voice: the model's delete_file call (state
        // changing) must ask, even when the user's mode would allow it.
        assert_eq!(voice_review(true, true, ReviewVerdict::Allow), ReviewVerdict::Ask(VOICE_ASK.into()));
        assert!(matches!(voice_review(true, true, ReviewVerdict::Ask("the assistant asks first".into())), ReviewVerdict::Ask(r) if r.contains(VOICE_ASK)));
        // Refusals stay refusals; reading stays free; typed turns unchanged.
        assert!(matches!(voice_review(true, true, ReviewVerdict::Refuse("no".into())), ReviewVerdict::Refuse(_)));
        assert_eq!(voice_review(true, false, ReviewVerdict::Allow), ReviewVerdict::Allow);
        assert_eq!(voice_review(false, true, ReviewVerdict::Allow), ReviewVerdict::Allow);
    }

    #[test]
    fn voice_turn_flag_starts_and_ends() {
        let f = VoiceTurnFlag::default();
        assert!(!f.active());
        f.begin();
        assert!(f.active());
        f.end();
        assert!(!f.active());
    }

    #[test]
    fn delete_main_cpp_by_voice_is_an_edit_not_a_command() {
        let p = voice_turn_parse("Delete main.cpp.".into(), Some("Blade".into()), Some(vec!["claude".into()]));
        assert!(matches!(p.kind, intents::TurnKind::Edit { .. }), "{p:?}");
        let p = voice_turn_parse("hey claude, delete main.cpp".into(), None, Some(vec!["claude".into()]));
        assert_eq!(p.target.as_deref(), Some("claude"));
        assert!(matches!(p.kind, intents::TurnKind::Edit { .. }));
    }

    #[test]
    fn spoken_reply_command_clamps() {
        let r = voice_spoken_reply("Short answer.".into(), Some(5));
        assert_eq!(r.spoken, "Short answer.");
    }
}
