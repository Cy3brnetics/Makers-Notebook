//! Telegram Bot API over long polling.
//!
//! - The token comes from the host (stored in the key vault). It is never
//!   written to a file or a log: [`Telegram`]'s `Debug` hides it and every
//!   error string is scrubbed of it (HTTP errors would otherwise carry the
//!   URL, which contains the token).
//! - The base URL is configurable so tests use a local mock server.
//! - Only `message` and `callback_query` updates are requested.

use crate::{Button, Channel, ChannelError, FileRef, Incoming, Kind, Outgoing};
use serde_json::{json, Value};
use std::time::Duration;

pub const API: &str = "https://api.telegram.org";
const MAX_TEXT: usize = 4000;

pub struct Telegram {
    base: String,
    token: String,
    offset: i64,
    poll_secs: u64,
}

impl std::fmt::Debug for Telegram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Telegram").field("base", &self.base).field("token", &"<hidden>").field("offset", &self.offset).finish()
    }
}

/// A bot token looks like `123456789:AA…` (digits, colon, 30+ url-safe chars).
pub fn valid_token(t: &str) -> bool {
    let Some((id, rest)) = t.trim().split_once(':') else { return false };
    !id.is_empty() && id.len() <= 15 && id.bytes().all(|b| b.is_ascii_digit()) && rest.len() >= 20 && rest.len() <= 100 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Telegram {
    pub fn new(token: &str, base: Option<&str>, offset: i64) -> Result<Self, String> {
        let token = token.trim();
        if !valid_token(token) {
            return Err("that does not look like a Telegram bot token".into());
        }
        Ok(Telegram { base: base.unwrap_or(API).trim_end_matches('/').to_string(), token: token.to_string(), offset, poll_secs: 25 })
    }

    /// Long-poll wait in seconds (0 = return at once; tests).
    pub fn with_poll_secs(mut self, s: u64) -> Self {
        self.poll_secs = s.min(50);
        self
    }

    fn scrub(&self, s: &str) -> String {
        s.replace(&self.token, "<token>")
    }

    fn agent(&self, extra: u64) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(self.poll_secs + 10 + extra)))
            .http_status_as_error(false)
            .user_agent("blade-channels")
            .build()
            .into()
    }

    fn call(&self, method: &str, body: &Value) -> Result<Value, ChannelError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let mut resp = self
            .agent(0)
            .post(&url)
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(body).unwrap_or_default().as_slice())
            .map_err(|e| ChannelError::Transport(self.scrub(&format!("{method}: {e}"))))?;
        let status = resp.status().as_u16();
        let bytes = resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_vec().map_err(|e| ChannelError::Transport(self.scrub(&e.to_string())))?;
        match status {
            401 | 404 => return Err(ChannelError::Unauthorized),
            409 => return Err(ChannelError::Conflict),
            _ => {}
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| ChannelError::Transport(format!("{method}: HTTP {status}, not JSON")))?;
        if v["ok"].as_bool() != Some(true) {
            let d = v["description"].as_str().unwrap_or("unknown error");
            return Err(if status >= 500 { ChannelError::Transport(self.scrub(&format!("{method}: HTTP {status} {d}"))) } else { ChannelError::Api(self.scrub(&format!("{method}: {d}"))) });
        }
        Ok(v["result"].clone())
    }

    /// Check the token (getMe); returns the bot's user name.
    pub fn me(&self) -> Result<String, ChannelError> {
        let r = self.call("getMe", &json!({}))?;
        Ok(r["username"].as_str().unwrap_or("").to_string())
    }
}

fn name_of(from: &Value) -> String {
    let first = from["first_name"].as_str().unwrap_or("");
    match from["username"].as_str() {
        Some(u) if !u.is_empty() => format!("{first} (@{u})").trim().to_string(),
        _ => first.to_string(),
    }
}

/// Reduce one update to an [`Incoming`].
pub fn parse_update(u: &Value) -> Option<Incoming> {
    if let Some(cb) = u.get("callback_query") {
        let from = &cb["from"];
        let msg = &cb["message"];
        return Some(Incoming {
            channel: "telegram".into(),
            sender: from["id"].as_i64()?.to_string(),
            sender_name: name_of(from),
            chat: msg["chat"]["id"].as_i64().or_else(|| from["id"].as_i64())?.to_string(),
            private: msg["chat"]["type"].as_str().map(|t| t == "private").unwrap_or(true),
            kind: Kind::Button { callback_id: cb["id"].as_str()?.to_string(), data: cb["data"].as_str().unwrap_or("").to_string(), message_id: msg["message_id"].as_i64() },
        });
    }
    let m = u.get("message")?;
    let from = &m["from"];
    let kind = if let Some(t) = m["text"].as_str() {
        Kind::Text { text: t.to_string() }
    } else if let Some(v) = m.get("voice") {
        Kind::Voice {
            file: FileRef {
                id: v["file_id"].as_str()?.to_string(),
                mime: v["mime_type"].as_str().unwrap_or("audio/ogg").to_string(),
                size: v["file_size"].as_u64(),
                duration_secs: v["duration"].as_u64().map(|d| d.min(u32::MAX as u64) as u32),
            },
        }
    } else {
        Kind::Other
    };
    Some(Incoming {
        channel: "telegram".into(),
        sender: from["id"].as_i64()?.to_string(),
        sender_name: name_of(from),
        chat: m["chat"]["id"].as_i64()?.to_string(),
        private: m["chat"]["type"].as_str() == Some("private"),
        kind,
    })
}

fn keyboard(buttons: &[Button]) -> Value {
    json!({ "inline_keyboard": [buttons.iter().map(|b| json!({ "text": b.label, "callback_data": b.data })).collect::<Vec<_>>()] })
}

impl Channel for Telegram {
    fn id(&self) -> &str {
        "telegram"
    }

    fn poll(&mut self) -> Result<Vec<Incoming>, ChannelError> {
        let r = self.call("getUpdates", &json!({ "offset": self.offset, "timeout": self.poll_secs, "allowed_updates": ["message", "callback_query"] }))?;
        let mut out = vec![];
        for u in r.as_array().cloned().unwrap_or_default() {
            if let Some(id) = u["update_id"].as_i64() {
                self.offset = self.offset.max(id + 1);
            }
            if let Some(i) = parse_update(&u) {
                out.push(i);
            }
        }
        Ok(out)
    }

    fn send(&self, msg: &Outgoing) -> Result<Option<i64>, ChannelError> {
        let text: String = msg.text.chars().take(MAX_TEXT).collect();
        let mut body = json!({ "chat_id": msg.chat, "text": text, "disable_web_page_preview": true });
        if !msg.buttons.is_empty() {
            body["reply_markup"] = keyboard(&msg.buttons);
        }
        let r = self.call("sendMessage", &body)?;
        Ok(r["message_id"].as_i64())
    }

    fn ack_button(&self, callback_id: &str, text: &str) -> Result<(), ChannelError> {
        self.call("answerCallbackQuery", &json!({ "callback_query_id": callback_id, "text": text })).map(|_| ())
    }

    fn clear_buttons(&self, chat: &str, message_id: i64) -> Result<(), ChannelError> {
        self.call("editMessageReplyMarkup", &json!({ "chat_id": chat, "message_id": message_id, "reply_markup": { "inline_keyboard": [] } })).map(|_| ())
    }

    fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, ChannelError> {
        if file.size.unwrap_or(0) > max_bytes {
            return Err(ChannelError::Refused("the file is too large".into()));
        }
        let r = self.call("getFile", &json!({ "file_id": file.id }))?;
        let path = r["file_path"].as_str().ok_or_else(|| ChannelError::Api("getFile: no file_path".into()))?;
        if path.contains("..") || path.starts_with('/') {
            return Err(ChannelError::Refused("odd file path".into()));
        }
        let url = format!("{}/file/bot{}/{path}", self.base, self.token);
        let mut resp = self.agent(30).get(&url).call().map_err(|e| ChannelError::Transport(self.scrub(&e.to_string())))?;
        if resp.status().as_u16() != 200 {
            return Err(ChannelError::Api(format!("download: HTTP {}", resp.status().as_u16())));
        }
        resp.body_mut().with_config().limit(max_bytes).read_to_vec().map_err(|e| ChannelError::Refused(self.scrub(&e.to_string())))
    }

    fn cursor(&self) -> Option<i64> {
        Some(self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape_and_debug_hides_it() {
        let tok = "123456789:AAbbCCddEEffGGhhIIjjKKllMMnnOOpp";
        assert!(valid_token(tok));
        assert!(!valid_token("hello") && !valid_token("abc:AAAAAAAAAAAAAAAAAAAAAAAAAAAA") && !valid_token("1:short"));
        let t = Telegram::new(tok, Some("http://127.0.0.1:1"), 0).unwrap();
        assert!(!format!("{t:?}").contains("AAbb"));
    }

    #[test]
    fn parses_text_voice_and_buttons() {
        let u = json!({ "update_id": 5, "message": { "message_id": 1, "from": { "id": 42, "first_name": "Gabe" }, "chat": { "id": 42, "type": "private" }, "text": "status" } });
        let i = parse_update(&u).unwrap();
        assert_eq!((i.sender.as_str(), i.private), ("42", true));
        assert_eq!(i.kind, Kind::Text { text: "status".into() });
        let v = json!({ "update_id": 6, "message": { "message_id": 2, "from": { "id": 42 }, "chat": { "id": -100, "type": "group" }, "voice": { "file_id": "F1", "duration": 3, "mime_type": "audio/ogg" } } });
        let i = parse_update(&v).unwrap();
        assert!(!i.private && matches!(i.kind, Kind::Voice { .. }));
        let b = json!({ "update_id": 7, "callback_query": { "id": "cb1", "from": { "id": 42 }, "data": "ok:abc", "message": { "message_id": 9, "chat": { "id": 42, "type": "private" } } } });
        assert!(matches!(parse_update(&b).unwrap().kind, Kind::Button { message_id: Some(9), .. }));
    }
}
