//! Test doubles: a mock Telegram Bot API on loopback, a scripted host and a
//! fake transcriber. No real token and no network leave the machine.

use crate::localhttp::{self, Request, Response};
use crate::router::{ChatReply, ChatRequest, Host, Intent, Transcriber};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const TOKEN: &str = "123456789:TEST-token-for-the-mock-server_xyz";

#[derive(Default)]
struct MockState {
    updates: Vec<Value>,
    next_update: i64,
    next_message: i64,
    calls: Vec<(String, Instant, Value)>,
    fail: Vec<u16>,
    files: BTreeMap<String, Vec<u8>>,
}

/// A local stand-in for `api.telegram.org`.
pub struct MockTelegram {
    pub port: u16,
    state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
}

impl Drop for MockTelegram {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn handle(st: &Mutex<MockState>, req: Request) -> Response {
    let mut s = st.lock().unwrap();
    if let Some(rest) = req.path.strip_prefix(&format!("/file/bot{TOKEN}/")) {
        return match s.files.get(rest) {
            Some(b) => Response::bytes(200, b.clone()),
            None => Response::json(404, &json!({ "ok": false })),
        };
    }
    let Some(method) = req.path.strip_prefix(&format!("/bot{TOKEN}/")) else {
        return Response::json(401, &json!({ "ok": false, "error_code": 401, "description": "Unauthorized" }));
    };
    let body = req.json();
    s.calls.push((method.to_string(), Instant::now(), body.clone()));
    if !s.fail.is_empty() {
        let code = s.fail.remove(0);
        return Response::json(code, &json!({ "ok": false, "error_code": code, "description": "mock failure" }));
    }
    let ok = |r: Value| Response::json(200, &json!({ "ok": true, "result": r }));
    match method {
        "getMe" => ok(json!({ "id": 123456789, "is_bot": true, "username": "blade_test_bot" })),
        "getUpdates" => {
            let off = body["offset"].as_i64().unwrap_or(0);
            let r: Vec<Value> = s.updates.iter().filter(|u| u["update_id"].as_i64().unwrap_or(0) >= off).cloned().collect();
            ok(Value::Array(r))
        }
        "sendMessage" => {
            s.next_message += 1;
            ok(json!({ "message_id": s.next_message, "chat": { "id": body["chat_id"] }, "text": body["text"] }))
        }
        "answerCallbackQuery" | "editMessageReplyMarkup" => ok(json!(true)),
        "getFile" => {
            let id = body["file_id"].as_str().unwrap_or("");
            ok(json!({ "file_id": id, "file_path": format!("voice/{id}.oga") }))
        }
        _ => Response::json(404, &json!({ "ok": false, "description": "Not Found" })),
    }
}

impl MockTelegram {
    pub fn start() -> Self {
        let state: Arc<Mutex<MockState>> = Arc::new(Mutex::new(MockState { next_update: 100, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let st = state.clone();
        let (port, _) = localhttp::spawn_loopback(Arc::new(move |r| handle(&st, r)), stop.clone()).expect("bind mock");
        MockTelegram { port, state, stop }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn push(&self, mut u: Value) {
        let mut s = self.state.lock().unwrap();
        s.next_update += 1;
        u["update_id"] = json!(s.next_update);
        s.updates.push(u);
    }

    pub fn push_text(&self, user: i64, text: &str) {
        self.push(json!({ "message": { "message_id": 1, "from": { "id": user, "first_name": format!("u{user}") }, "chat": { "id": user, "type": "private" }, "text": text } }));
    }

    pub fn push_group_text(&self, user: i64, group: i64, text: &str) {
        self.push(json!({ "message": { "message_id": 1, "from": { "id": user }, "chat": { "id": group, "type": "group" }, "text": text } }));
    }

    pub fn push_voice(&self, user: i64, file_id: &str, audio: &[u8], secs: u32) {
        self.state.lock().unwrap().files.insert(format!("voice/{file_id}.oga"), audio.to_vec());
        self.push(json!({ "message": { "message_id": 1, "from": { "id": user }, "chat": { "id": user, "type": "private" }, "voice": { "file_id": file_id, "duration": secs, "mime_type": "audio/ogg", "file_size": audio.len() } } }));
    }

    pub fn push_button(&self, user: i64, data: &str, message_id: i64) {
        let n = self.state.lock().unwrap().next_update;
        self.push(json!({ "callback_query": { "id": format!("cb{n}"), "from": { "id": user }, "data": data, "message": { "message_id": message_id, "chat": { "id": user, "type": "private" } } } }));
    }

    /// Fail the next calls with these HTTP statuses, in order.
    pub fn fail_next(&self, statuses: &[u16]) {
        self.state.lock().unwrap().fail.extend_from_slice(statuses);
    }

    /// Every `sendMessage` body, in order.
    pub fn sent(&self) -> Vec<Value> {
        self.calls("sendMessage")
    }

    pub fn sent_texts(&self) -> Vec<String> {
        self.sent().iter().map(|b| b["text"].as_str().unwrap_or("").to_string()).collect()
    }

    pub fn sent_to(&self, chat: i64) -> Vec<Value> {
        self.sent().into_iter().filter(|b| b["chat_id"].as_str() == Some(&chat.to_string()) || b["chat_id"].as_i64() == Some(chat)).collect()
    }

    pub fn calls(&self, method: &str) -> Vec<Value> {
        self.state.lock().unwrap().calls.iter().filter(|c| c.0 == method).map(|c| c.2.clone()).collect()
    }

    pub fn call_times(&self, method: &str) -> Vec<Instant> {
        self.state.lock().unwrap().calls.iter().filter(|c| c.0 == method).map(|c| c.1).collect()
    }

    /// The confirm button data of the last message that had buttons.
    pub fn last_buttons(&self) -> Option<(i64, Vec<String>)> {
        let sent = self.sent();
        let mut id = 0;
        let mut found = None;
        for b in sent {
            id += 1;
            if let Some(rows) = b["reply_markup"]["inline_keyboard"].as_array() {
                let data = rows.iter().flat_map(|r| r.as_array().cloned().unwrap_or_default()).filter_map(|x| x["callback_data"].as_str().map(str::to_string)).collect::<Vec<_>>();
                if !data.is_empty() {
                    found = Some((id, data));
                }
            }
        }
        found
    }
}

/// A host whose answers are fixed and whose effects are recorded.
#[derive(Default)]
pub struct FakeHost {
    pub settings: Mutex<mn_assistant::constitution::Settings>,
    pub executed: Mutex<Vec<Intent>>,
    pub chats: Mutex<Vec<ChatRequest>>,
    /// What the fake chat model returns.
    pub reply: Mutex<ChatReply>,
    pub audits: Mutex<Vec<String>>,
}

impl Host for FakeHost {
    fn constitution(&self) -> mn_assistant::constitution::Settings {
        self.settings.lock().unwrap().clone()
    }
    fn status(&self) -> String {
        "Blade is running. 1 item waits for you.".into()
    }
    fn standup(&self) -> String {
        "Done: step 1. Blocked: none. Waiting on you: item 1.".into()
    }
    fn blocked(&self) -> String {
        "Nothing is blocked.".into()
    }
    fn describe(&self, intent: &Intent) -> Result<String, String> {
        match intent {
            Intent::Approve(n) | Intent::Deny(n) if *n > 9 => Err(format!("There is no waiting item {n}.")),
            Intent::Approve(n) => Ok(format!("Approve item {n}: edit src/main.cpp.")),
            Intent::Deny(n) => Ok(format!("Deny item {n}.")),
            Intent::StartStep(n) => Ok(format!("Start step {n} of plan bench.")),
            Intent::Tool { name, args, .. } => Ok(format!("Run {name} {args}.")),
        }
    }
    fn execute(&self, intent: &Intent) -> Result<String, String> {
        self.executed.lock().unwrap().push(intent.clone());
        Ok("Done.".into())
    }
    fn chat(&self, req: &ChatRequest) -> Result<ChatReply, String> {
        self.chats.lock().unwrap().push(req.clone());
        Ok(self.reply.lock().unwrap().clone())
    }
    fn audit(&self, what: &str) {
        self.audits.lock().unwrap().push(what.to_string());
    }
}

/// Returns a fixed transcript and records the audio it got.
pub struct FakeTranscriber {
    pub text: String,
    pub got: Mutex<Vec<(Vec<u8>, String)>>,
}

impl Transcriber for FakeTranscriber {
    fn transcribe(&self, audio: &[u8], mime: &str) -> Result<String, String> {
        self.got.lock().unwrap().push((audio.to_vec(), mime.to_string()));
        Ok(self.text.clone())
    }
}
