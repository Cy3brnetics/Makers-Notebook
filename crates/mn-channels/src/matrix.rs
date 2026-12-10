//! Matrix over the client-server HTTP API (`/sync` long poll, `PUT
//! /rooms/{room}/send`). One room: the user makes a direct room with the
//! bot account (an account of their own on any homeserver) and gives its
//! room id and an access token.
//!
//! - The access token comes from the host (key vault), is never written to
//!   a file and is scrubbed from every error.
//! - Only unencrypted rooms can be read: end-to-end encrypted messages show
//!   up as "encrypted" and are not answered (no crypto store in this
//!   version). The app says so where the room is set up.
//! - A room with more than two members is not private, so the router does
//!   not answer there (others would read it).
//! - Buttons are text replies ([`crate::later::TextButtons`]).
//! - The `/sync` position is kept in memory; after a restart the first sync
//!   only finds the current position, so old messages are not replayed.

use crate::later::{url_encode, TextButtons};
use crate::{Channel, ChannelError, FileRef, Incoming, Kind, Outgoing};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const MAX_TEXT: usize = 8000;

pub struct Matrix {
    base: String,
    token: String,
    room: String,
    /// The bot's own user id (`whoami`); its messages are skipped.
    me: String,
    since: Option<String>,
    poll_secs: u64,
    members: usize,
    txn: AtomicU64,
    buttons: TextButtons,
}

impl std::fmt::Debug for Matrix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matrix").field("base", &self.base).field("room", &self.room).field("token", &"<hidden>").finish()
    }
}

/// `!opaque:server`.
pub fn valid_room_id(r: &str) -> bool {
    let r = r.trim();
    r.starts_with('!') && r.len() <= 255 && r[1..].split_once(':').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()) && !r.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `https://matrix.example.org` (http only for loopback; tests).
pub fn valid_homeserver(u: &str) -> bool {
    let u = u.trim();
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://127.0.0.1").or_else(|| u.strip_prefix("http://localhost")));
    rest.is_some() && !u.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl Matrix {
    pub fn new(homeserver: &str, token: &str, room: &str) -> Result<Self, String> {
        if !valid_homeserver(homeserver) {
            return Err("the homeserver must be an https:// URL".into());
        }
        if !valid_room_id(room) {
            return Err("the room id looks like !abc123:example.org (Room settings > Advanced)".into());
        }
        let token = token.trim();
        if token.len() < 8 || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("that does not look like a Matrix access token".into());
        }
        Ok(Matrix {
            base: homeserver.trim().trim_end_matches('/').to_string(),
            token: token.to_string(),
            room: room.trim().to_string(),
            me: String::new(),
            since: None,
            poll_secs: 25,
            members: 0,
            txn: AtomicU64::new(crate::driver::now_ms()),
            buttons: TextButtons::default(),
        })
    }

    pub fn with_poll_secs(mut self, s: u64) -> Self {
        self.poll_secs = s.min(50);
        self
    }

    fn scrub(&self, s: &str) -> String {
        s.replace(&self.token, "<token>")
    }

    fn agent(&self) -> ureq::Agent {
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(self.poll_secs + 15))).http_status_as_error(false).user_agent("blade-channels").build().into()
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ChannelError> {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.token);
        let a = self.agent();
        let res = match (method, body) {
            ("PUT", Some(b)) => a.put(&url).header("Authorization", &auth).header("Content-Type", "application/json").send(serde_json::to_vec(b).unwrap_or_default().as_slice()),
            ("POST", Some(b)) => a.post(&url).header("Authorization", &auth).header("Content-Type", "application/json").send(serde_json::to_vec(b).unwrap_or_default().as_slice()),
            _ => a.get(&url).header("Authorization", &auth).call(),
        };
        let mut resp = res.map_err(|e| ChannelError::Transport(self.scrub(&e.to_string())))?;
        let status = resp.status().as_u16();
        let bytes = resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_vec().map_err(|e| ChannelError::Transport(self.scrub(&e.to_string())))?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        match status {
            200 => Ok(v),
            401 => Err(ChannelError::Unauthorized),
            429 | 500..=599 => Err(ChannelError::Transport(format!("HTTP {status}"))),
            _ => Err(ChannelError::Api(self.scrub(&format!("HTTP {status} {}", v["error"].as_str().unwrap_or(""))).trim().to_string())),
        }
    }

    /// Check the token and the room: returns the bot's user id and the
    /// number of joined members.
    pub fn check(&mut self) -> Result<(String, usize), ChannelError> {
        let who = self.call("GET", "/_matrix/client/v3/account/whoami", None)?;
        self.me = who["user_id"].as_str().unwrap_or("").to_string();
        let m = self.call("GET", &format!("/_matrix/client/v3/rooms/{}/joined_members", url_encode(&self.room)), None)?;
        self.members = m["joined"].as_object().map(|o| o.len()).unwrap_or(0);
        if self.members == 0 {
            return Err(ChannelError::Api("the bot account has not joined that room".into()));
        }
        Ok((self.me.clone(), self.members))
    }

    fn private(&self) -> bool {
        self.members > 0 && self.members <= 2
    }
}

/// Reduce one timeline event of `room` to an [`Incoming`] (`None` for our
/// own messages and non-message events).
pub fn parse_event(ev: &Value, room: &str, me: &str, private: bool) -> Option<Incoming> {
    let sender = ev["sender"].as_str()?;
    if sender == me {
        return None;
    }
    let kind = match ev["type"].as_str()? {
        "m.room.encrypted" => Kind::Other,
        "m.room.message" => {
            let c = &ev["content"];
            match c["msgtype"].as_str().unwrap_or("") {
                "m.text" | "m.notice" => Kind::Text { text: c["body"].as_str().unwrap_or("").to_string() },
                "m.audio" => Kind::Voice {
                    file: FileRef { id: c["url"].as_str()?.to_string(), mime: c["info"]["mimetype"].as_str().unwrap_or("audio/ogg").to_string(), size: c["info"]["size"].as_u64(), duration_secs: c["info"]["duration"].as_u64().map(|ms| (ms / 1000).min(u32::MAX as u64) as u32) },
                },
                _ => Kind::Other,
            }
        }
        _ => return None,
    };
    Some(Incoming { channel: "matrix".into(), sender: sender.to_string(), sender_name: sender.to_string(), chat: room.to_string(), private, kind })
}

impl Channel for Matrix {
    fn id(&self) -> &str {
        "matrix"
    }

    fn poll(&mut self) -> Result<Vec<Incoming>, ChannelError> {
        if self.me.is_empty() {
            self.check()?;
        }
        let filter = json!({ "room": { "rooms": [self.room], "timeline": { "limit": 20 }, "state": { "lazy_load_members": true } }, "presence": { "types": [] }, "account_data": { "types": [] } }).to_string();
        let first = self.since.is_none();
        let mut path = format!("/_matrix/client/v3/sync?timeout={}&filter={}", if first { 0 } else { self.poll_secs * 1000 }, url_encode(&filter));
        if let Some(s) = &self.since {
            path.push_str(&format!("&since={}", url_encode(s)));
        }
        let v = self.call("GET", &path, None)?;
        if let Some(n) = v["next_batch"].as_str() {
            self.since = Some(n.to_string());
        }
        let room = &v["rooms"]["join"][&self.room];
        if let Some(n) = room["summary"]["m.joined_member_count"].as_u64() {
            self.members = n as usize;
        }
        if first {
            return Ok(vec![]); // only find the current position
        }
        let private = self.private();
        Ok(room["timeline"]["events"].as_array().map(|a| a.iter().filter_map(|e| parse_event(e, &self.room, &self.me, private)).map(|i| self.buttons.resolve(i)).collect()).unwrap_or_default())
    }

    fn send(&self, msg: &Outgoing) -> Result<Option<i64>, ChannelError> {
        // One room: a paired user id (`@me:server`) means "the room".
        let room = if msg.chat.starts_with('!') { msg.chat.as_str() } else { self.room.as_str() };
        if room != self.room {
            return Err(ChannelError::Refused("Blade only writes in its configured room".into()));
        }
        // Replies come back from the room, so offers are kept per room.
        let (text, id) = self.buttons.render(&Outgoing { chat: room.to_string(), ..msg.clone() });
        let text: String = text.chars().take(MAX_TEXT).collect();
        let txn = self.txn.fetch_add(1, Ordering::SeqCst);
        self.call("PUT", &format!("/_matrix/client/v3/rooms/{}/send/m.room.message/blade{txn}", url_encode(room)), Some(&json!({ "msgtype": "m.text", "body": text })))?;
        Ok(id)
    }

    fn ack_button(&self, _callback_id: &str, _text: &str) -> Result<(), ChannelError> {
        // A text reply has no spinner to stop; the router answers in the room.
        Ok(())
    }

    fn clear_buttons(&self, _chat: &str, message_id: i64) -> Result<(), ChannelError> {
        self.buttons.clear(message_id);
        Ok(())
    }

    fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, ChannelError> {
        if file.size.unwrap_or(0) > max_bytes {
            return Err(ChannelError::Refused("the file is too large".into()));
        }
        let rest = file.id.strip_prefix("mxc://").ok_or_else(|| ChannelError::Refused("not a Matrix media URL".into()))?;
        let (server, media) = rest.split_once('/').ok_or_else(|| ChannelError::Refused("odd media URL".into()))?;
        let url = format!("{}/_matrix/client/v1/media/download/{}/{}", self.base, url_encode(server), url_encode(media));
        let mut resp = self.agent().get(&url).header("Authorization", &format!("Bearer {}", self.token)).call().map_err(|e| ChannelError::Transport(self.scrub(&e.to_string())))?;
        if resp.status().as_u16() != 200 {
            return Err(ChannelError::Api(format!("download: HTTP {}", resp.status().as_u16())));
        }
        resp.body_mut().with_config().limit(max_bytes).read_to_vec().map_err(|e| ChannelError::Refused(self.scrub(&e.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localhttp::{spawn_loopback, Request, Response};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[test]
    fn ids_and_events() {
        assert!(valid_room_id("!abc:matrix.org") && !valid_room_id("#room:matrix.org") && !valid_room_id("!abc"));
        assert!(valid_homeserver("https://matrix.org") && !valid_homeserver("http://matrix.org"));
        assert!(Matrix::new("https://m.org", "short", "!a:m.org").is_err());
        let m = Matrix::new("https://m.org", "syt_secret_token_1234", "!a:m.org").unwrap();
        assert!(!format!("{m:?}").contains("secret"));
        let ev = json!({ "type": "m.room.message", "sender": "@gabe:m.org", "content": { "msgtype": "m.text", "body": "status" } });
        let i = parse_event(&ev, "!a:m.org", "@blade:m.org", true).unwrap();
        assert_eq!((i.sender.as_str(), i.chat.as_str()), ("@gabe:m.org", "!a:m.org"));
        assert_eq!(i.kind, Kind::Text { text: "status".into() });
        assert!(parse_event(&json!({ "type": "m.room.message", "sender": "@blade:m.org", "content": { "msgtype": "m.text", "body": "x" } }), "!a:m.org", "@blade:m.org", true).is_none(), "own messages skipped");
        assert_eq!(parse_event(&json!({ "type": "m.room.encrypted", "sender": "@gabe:m.org", "content": {} }), "!a:m.org", "@b:m.org", true).unwrap().kind, Kind::Other);
    }

    #[test]
    fn syncs_sends_and_takes_text_button_replies_against_a_mock_homeserver() {
        let sent: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let syncs = Arc::new(AtomicU64::new(0));
        let (s2, n2) = (sent.clone(), syncs.clone());
        let handler = Arc::new(move |r: Request| -> Response {
            if r.header("authorization") != Some("Bearer syt_secret_token_1234") {
                return Response::json(401, &json!({ "errcode": "M_UNKNOWN_TOKEN" }));
            }
            if r.path.ends_with("/account/whoami") {
                return Response::json(200, &json!({ "user_id": "@blade:m.org" }));
            }
            if r.path.ends_with("/joined_members") {
                return Response::json(200, &json!({ "joined": { "@blade:m.org": {}, "@gabe:m.org": {} } }));
            }
            if r.path.ends_with("/sync") {
                let n = n2.fetch_add(1, Ordering::SeqCst);
                let events = match n {
                    0 => json!([{ "type": "m.room.message", "sender": "@gabe:m.org", "content": { "msgtype": "m.text", "body": "old, before start" } }]),
                    1 => json!([{ "type": "m.room.message", "sender": "@gabe:m.org", "content": { "msgtype": "m.text", "body": "status" } }]),
                    _ => json!([{ "type": "m.room.message", "sender": "@gabe:m.org", "content": { "msgtype": "m.text", "body": "ok 3f2a" } }]),
                };
                return Response::json(200, &json!({ "next_batch": format!("b{n}"), "rooms": { "join": { "!a:m.org": { "timeline": { "events": events } } } } }));
            }
            if r.method == "PUT" && r.path.contains("/send/m.room.message/") {
                s2.lock().unwrap().push((r.path.clone(), r.json()));
                return Response::json(200, &json!({ "event_id": "$e" }));
            }
            Response::json(404, &json!({ "errcode": "M_NOT_FOUND" }))
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (port, _t) = spawn_loopback(handler, stop.clone()).unwrap();
        let mut m = Matrix::new(&format!("http://127.0.0.1:{port}"), "syt_secret_token_1234", "!a:m.org").unwrap().with_poll_secs(0);
        assert_eq!(m.check().unwrap(), ("@blade:m.org".to_string(), 2));
        assert!(m.poll().unwrap().is_empty(), "the first sync only finds the position");
        let got = m.poll().unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].private);
        let id = m.send(&Outgoing { chat: "@gabe:m.org".into(), text: "Approve item 3?".into(), buttons: vec![crate::Button { label: "Confirm".into(), data: "ok:3f2a".into() }] }).unwrap();
        assert!(id.is_some());
        let (path, body) = sent.lock().unwrap()[0].clone();
        assert!(path.contains("%21a%3Am.org") || path.contains("!a:m.org"));
        assert!(body["body"].as_str().unwrap().contains("Reply \"ok 3f2a\" to confirm"));
        let got = m.poll().unwrap();
        assert!(matches!(&got[0].kind, Kind::Button { data, .. } if data == "ok:3f2a"));
        assert!(m.send(&Outgoing::text("!other:m.org", "hi")).is_err(), "only the configured room");
        let mut bad = Matrix::new(&format!("http://127.0.0.1:{port}"), "wrong_token_123", "!a:m.org").unwrap().with_poll_secs(0);
        assert_eq!(bad.check(), Err(ChannelError::Unauthorized));
        stop.store(true, Ordering::SeqCst);
    }
}
