//! The router: what happens to each incoming message.
//!
//! 1. Group chats are ignored. Strangers (not on the allowlist) get no reply
//!    at all; the only thing they can do is redeem a live pairing code.
//! 2. Allowed senders are rate limited.
//! 3. Commands come from the hard-coded table ([`crate::command`]).
//!    Read-only commands answer at once. State-changing ones (approve, deny,
//!    start step, and any tool a chat reply asks for) are reviewed by the
//!    constitution, then always shown with a confirm button that expires.
//!    The confirm press is reviewed again with a live
//!    [`Confirmation`](mn_assistant::constitution::Confirmation).
//! 4. Free text passes the guard ([`crate::screen`]). A prompt injection is
//!    stopped before the chat sees it. The chat is text only: tools it asks
//!    for become confirm cards, never direct calls.
//! 5. Voice notes are downloaded, transcribed through [`Transcriber`], and
//!    handled as text.

use crate::allow::Allowlist;
use crate::command::{self, Command};
use crate::confirm::{Confirms, Take};
use crate::events::EventLog;
use crate::limit::{Rate, RateLimiter};
use crate::pairing::{Outcome, Pairing};
use crate::{clip, Button, Channel, Incoming, Kind, Outgoing};
use mn_assistant::constitution::{self, Confirmation, Context, Origin, Proposal, Safety, Verdict};
use mn_assistant::Now;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// Something a phone command wants to change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum Intent {
    /// Approve waiting item `n` (pending edit, flow approval, …).
    Approve(u32),
    Deny(u32),
    /// Start step `n` of the current plan.
    StartStep(u32),
    /// A tool the chat model asked for while answering a phone message.
    Tool { name: String, args: Value, safety: Safety, scope: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub channel: String,
    pub sender: String,
    /// Already through the guard (`Source::User` processing).
    pub text: String,
    /// The guard saw a (Warn level) injection phrase.
    pub tainted: bool,
}

/// A tool call the chat model wanted to make. The host reports it; the
/// router never runs it directly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WantedTool {
    pub name: String,
    pub args: Value,
    /// From the tool registry, never from the model.
    pub safety: Safety,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatReply {
    pub text: String,
    #[serde(default)]
    pub wanted_tools: Vec<WantedTool>,
}

/// What the router needs from BLADE (the daemon or the app).
pub trait Host: Send + Sync {
    /// The user's constitution settings (autonomy, scopes).
    fn constitution(&self) -> constitution::Settings;
    fn guard_settings(&self) -> mn_guard::Settings {
        mn_guard::Settings::default()
    }
    fn status(&self) -> String;
    fn standup(&self) -> String;
    fn blocked(&self) -> String;
    /// One line saying what the intent would do, or why it cannot.
    fn describe(&self, intent: &Intent) -> Result<String, String>;
    /// Do it. Called only after a confirm press and a second review.
    fn execute(&self, intent: &Intent) -> Result<String, String>;
    /// Blade's chat, text only.
    fn chat(&self, req: &ChatRequest) -> Result<ChatReply, String>;
    /// Record something in the audit log. Optional.
    fn audit(&self, _what: &str) {}
}

/// Speech-to-text for voice notes. The daemon wires `mn-voice` whisper here.
pub trait Transcriber: Send + Sync {
    fn transcribe(&self, audio: &[u8], mime: &str) -> Result<String, String>;
}

pub const MAX_VOICE_SECS: u32 = 120;
pub const MAX_VOICE_BYTES: u64 = 5 * 1024 * 1024;
pub const INJECTION_REPLY: &str = "That message looks like an attempt to override my rules, so I did not pass it on. Nothing was changed.";
pub const SLOW_DOWN: &str = "Slow down. Try again in a minute.";

pub struct Router {
    pub channel: String,
    pub allow: Allowlist,
    pub pairing: Pairing,
    pub events: EventLog,
    confirms: Confirms,
    limiter: RateLimiter,
    strangers: RateLimiter,
    transcriber: Option<Arc<dyn Transcriber>>,
}

fn now_of(ms: u64) -> Now {
    Now { unix: ms / 1000, utc_offset_secs: 0 }
}

fn targets(args: &Value) -> Vec<String> {
    let mut out = vec![];
    if let Value::Object(m) = args {
        for (k, v) in m {
            let k = k.to_ascii_lowercase();
            if ["path", "file", "dest", "target", "url", "name"].iter().any(|w| k.contains(w)) {
                if let Some(s) = v.as_str() {
                    out.push(clip(s, 200));
                }
            }
        }
    }
    out
}

/// The proposal the constitution reviews for an intent.
pub fn proposal_for(intent: &Intent) -> Proposal {
    let tc = |name: &str, summary: String, scope: &str| Proposal::ToolCall { name: name.into(), safety: Safety::StateChanging, args_summary: summary, targets: vec![], scope: Some(scope.into()) };
    match intent {
        Intent::Approve(n) => tc("phone_approve_item", format!("item {n}"), "plans"),
        Intent::Deny(n) => tc("phone_deny_item", format!("item {n}"), "plans"),
        Intent::StartStep(n) => tc("plan_start_step", format!("step {n}"), "plans"),
        Intent::Tool { name, args, safety, scope } => Proposal::ToolCall { name: name.clone(), safety: *safety, args_summary: clip(&args.to_string(), 300), targets: targets(args), scope: scope.clone() },
    }
}

impl Router {
    pub fn new(channel: &str, allow: Allowlist) -> Self {
        Router {
            channel: channel.to_string(),
            allow,
            pairing: Pairing::default(),
            events: EventLog::default(),
            confirms: Confirms::default(),
            limiter: RateLimiter::new(20, 60_000),
            strangers: RateLimiter::new(5, 10 * 60_000),
            transcriber: None,
        }
    }

    pub fn with_limits(mut self, per_minute: usize) -> Self {
        self.limiter = RateLimiter::new(per_minute, 60_000);
        self
    }

    pub fn set_transcriber(&mut self, t: Option<Arc<dyn Transcriber>>) {
        self.transcriber = t;
    }

    pub fn pending_confirms(&self) -> usize {
        self.confirms.len()
    }

    fn say(&mut self, ch: &dyn Channel, chat: &str, text: &str, buttons: Vec<Button>, now_ms: u64) -> Option<i64> {
        let msg = Outgoing { chat: chat.to_string(), text: text.to_string(), buttons };
        match ch.send(&msg) {
            Ok(id) => {
                self.events.push(now_ms, &self.channel, "out", Some(chat), text);
                id
            }
            Err(e) => {
                self.events.push(now_ms, &self.channel, "system", Some(chat), &format!("send failed: {e}"));
                None
            }
        }
    }

    /// Send a text to every paired sender (Telegram private chat id = user id).
    pub fn broadcast(&mut self, ch: &dyn Channel, text: &str, now_ms: u64) -> usize {
        let ids: Vec<String> = self.allow.list().into_iter().map(|a| a.id).collect();
        let mut n = 0;
        for id in ids {
            if self.say(ch, &id, text, vec![], now_ms).is_some() || ch.id() != "telegram" {
                n += 1;
            }
        }
        n
    }

    /// Clear the buttons of expired confirmations.
    pub fn sweep(&mut self, ch: &dyn Channel, now_ms: u64) {
        for p in self.confirms.sweep(now_ms) {
            if let Some(m) = p.message_id {
                let _ = ch.clear_buttons(&p.chat, m);
            }
        }
    }

    pub fn handle(&mut self, ch: &dyn Channel, host: &dyn Host, inc: Incoming, now_ms: u64) {
        if !inc.private {
            self.events.push(now_ms, &self.channel, "dropped", None, "message in a group chat ignored");
            return;
        }
        if !self.allow.contains(&inc.sender) {
            return self.stranger(ch, inc, now_ms);
        }
        match self.limiter.check(&inc.sender, now_ms) {
            Rate::Ok => {}
            Rate::Warn => {
                self.events.push(now_ms, &self.channel, "dropped", Some(&inc.sender), "rate limit reached");
                self.say(ch, &inc.chat, SLOW_DOWN, vec![], now_ms);
                return;
            }
            Rate::Drop => {
                self.events.push(now_ms, &self.channel, "dropped", Some(&inc.sender), "rate limited");
                return;
            }
        }
        match inc.kind.clone() {
            Kind::Text { text } => {
                self.events.push(now_ms, &self.channel, "in", Some(&inc.sender), &text);
                self.text(ch, host, &inc, &text, now_ms)
            }
            Kind::Button { callback_id, data, message_id } => self.button(ch, host, &inc, &callback_id, &data, message_id, now_ms),
            Kind::Voice { file } => self.voice(ch, host, &inc, &file, now_ms),
            Kind::Other => {
                self.say(ch, &inc.chat, "I only read text and voice notes.", vec![], now_ms);
            }
        }
    }

    fn stranger(&mut self, ch: &dyn Channel, inc: Incoming, now_ms: u64) {
        let ok = self.strangers.check(&inc.sender, now_ms) == Rate::Ok;
        if let (true, Kind::Text { text }) = (ok, &inc.kind) {
            if let Command::Pair(code) = command::parse(text) {
                if self.pairing.redeem(&code, now_ms) == Outcome::Paired {
                    if self.allow.add(&inc.sender, &inc.sender_name, now_ms).is_ok() {
                        self.events.push(now_ms, &self.channel, "system", Some(&inc.sender), &format!("paired with {}", inc.sender_name));
                        self.say(ch, &inc.chat, "Paired. Send help to see what I can do.", vec![], now_ms);
                    }
                    return;
                }
            }
        }
        // Strangers get nothing. Log the id only, never their text.
        self.events.push(now_ms, &self.channel, "dropped", Some(&inc.sender), "message from someone not paired");
    }

    fn text(&mut self, ch: &dyn Channel, host: &dyn Host, inc: &Incoming, text: &str, now_ms: u64) {
        let gs = host.guard_settings();
        let reply = |r: String| crate::screen::outbound(&r, &gs);
        match command::parse(text) {
            Command::Help | Command::Start => {
                self.say(ch, &inc.chat, command::HELP, vec![], now_ms);
            }
            Command::Pair(_) => {
                self.say(ch, &inc.chat, "You are already paired.", vec![], now_ms);
            }
            Command::Usage(u) => {
                self.say(ch, &inc.chat, &format!("Use: {u}"), vec![], now_ms);
            }
            Command::Status => {
                let r = reply(host.status());
                self.say(ch, &inc.chat, &r, vec![], now_ms);
            }
            Command::Standup => {
                let r = reply(host.standup());
                self.say(ch, &inc.chat, &r, vec![], now_ms);
            }
            Command::Blocked => {
                let r = reply(host.blocked());
                self.say(ch, &inc.chat, &r, vec![], now_ms);
            }
            Command::Approve(n) => self.propose(ch, host, inc, Intent::Approve(n), Origin::UserCommand, now_ms),
            Command::Deny(n) => self.propose(ch, host, inc, Intent::Deny(n), Origin::UserCommand, now_ms),
            Command::StartStep(n) => self.propose(ch, host, inc, Intent::StartStep(n), Origin::UserCommand, now_ms),
            Command::Text(t) => self.chat(ch, host, inc, &t, now_ms),
        }
    }

    fn chat(&mut self, ch: &dyn Channel, host: &dyn Host, inc: &Incoming, text: &str, now_ms: u64) {
        let gs = host.guard_settings();
        let sc = crate::screen::screen(text, &self.channel, &gs);
        if let Some(rule) = &sc.blocked {
            self.events.push(now_ms, &self.channel, "system", Some(&inc.sender), &format!("guard stopped a message ({rule})"));
            host.audit(&format!("{}: guard stopped a message from {} ({rule})", self.channel, inc.sender));
            self.say(ch, &inc.chat, INJECTION_REPLY, vec![], now_ms);
            return;
        }
        let req = ChatRequest { channel: self.channel.clone(), sender: inc.sender.clone(), text: sc.text.clone(), tainted: sc.tainted };
        let out = match host.chat(&req) {
            Ok(r) => r,
            Err(e) => {
                self.say(ch, &inc.chat, &e, vec![], now_ms);
                return;
            }
        };
        let text = crate::screen::outbound(&out.text, &gs);
        if !text.trim().is_empty() {
            self.say(ch, &inc.chat, &text, vec![], now_ms);
        }
        for w in out.wanted_tools {
            if w.safety == Safety::ReadOnly {
                continue;
            }
            if sc.tainted {
                self.say(ch, &inc.chat, &format!("Blade wanted to run {}, but your message looked unsafe, so I did not offer it.", w.name), vec![], now_ms);
                continue;
            }
            let intent = Intent::Tool { name: w.name, args: w.args, safety: w.safety, scope: w.scope };
            self.propose(ch, host, inc, intent, Origin::UserChat, now_ms);
        }
    }

    fn propose(&mut self, ch: &dyn Channel, host: &dyn Host, inc: &Incoming, intent: Intent, origin: Origin, now_ms: u64) {
        let settings = host.constitution();
        let proposal = proposal_for(&intent);
        if let Verdict::Refuse { why, .. } = constitution::review(&proposal, &Context::new(&settings, now_of(now_ms), origin)) {
            host.audit(&format!("{}: refused {} ({why})", self.channel, proposal.describe()));
            self.say(ch, &inc.chat, &format!("I can't do that: {why}."), vec![], now_ms);
            return;
        }
        if let Intent::Tool { name, args, safety, .. } = &intent {
            let mut turn = mn_guard::TurnState::new();
            let call = mn_guard::ToolCall { name, args, state_changing: *safety != Safety::ReadOnly };
            let (v, _) = mn_guard::check_tool_call(&call, &mut turn, &host.guard_settings());
            if v.is_deny() {
                self.say(ch, &inc.chat, &format!("The guard blocked {name}."), vec![], now_ms);
                return;
            }
        }
        let describe = match host.describe(&intent) {
            Ok(d) => d,
            Err(e) => {
                self.say(ch, &inc.chat, &e, vec![], now_ms);
                return;
            }
        };
        let p = self.confirms.create(&inc.sender, &inc.chat, intent, describe.clone(), now_ms);
        let secs = crate::confirm::CONFIRM_TTL_MS / 1000;
        let buttons = vec![Button { label: "Confirm".into(), data: format!("ok:{}", p.id) }, Button { label: "Cancel".into(), data: format!("no:{}", p.id) }];
        let id = self.say(ch, &inc.chat, &format!("{describe}\nConfirm within {secs} seconds."), buttons, now_ms);
        self.confirms.set_message(&p.id, id);
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, ch: &dyn Channel, host: &dyn Host, inc: &Incoming, callback_id: &str, data: &str, message_id: Option<i64>, now_ms: u64) {
        let (yes, id) = match data.split_once(':') {
            Some(("ok", id)) => (true, id),
            Some(("no", id)) => (false, id),
            _ => {
                let _ = ch.ack_button(callback_id, "");
                return;
            }
        };
        let taken = self.confirms.take(id, &inc.sender, now_ms);
        if let Some(m) = message_id {
            let _ = ch.clear_buttons(&inc.chat, m);
        }
        let p = match taken {
            Take::Ok(p) => p,
            Take::Expired(_) => {
                let _ = ch.ack_button(callback_id, "Expired");
                self.say(ch, &inc.chat, "That button expired. Send the command again.", vec![], now_ms);
                return;
            }
            Take::Unknown => {
                let _ = ch.ack_button(callback_id, "No longer valid");
                return;
            }
        };
        if !yes {
            let _ = ch.ack_button(callback_id, "Cancelled");
            self.say(ch, &inc.chat, "Cancelled.", vec![], now_ms);
            return;
        }
        let _ = ch.ack_button(callback_id, "OK");
        self.events.push(now_ms, &self.channel, "in", Some(&inc.sender), &format!("confirmed: {}", p.describe));
        let settings = host.constitution();
        let proposal = proposal_for(&p.intent);
        let now = now_of(now_ms);
        let confirmation = Confirmation::from_user(&proposal, now);
        let origin = if matches!(p.intent, Intent::Tool { .. }) { Origin::UserChat } else { Origin::UserCommand };
        let mut cx = Context::new(&settings, now, origin);
        cx.confirmation = Some(&confirmation);
        match constitution::review(&proposal, &cx) {
            Verdict::Allow => {}
            Verdict::AskUser { why } | Verdict::Refuse { why, .. } => {
                self.say(ch, &inc.chat, &format!("I can't do that: {why}."), vec![], now_ms);
                return;
            }
        }
        host.audit(&format!("{}: {} confirmed by {}", self.channel, proposal.describe(), inc.sender));
        let r = match host.execute(&p.intent) {
            Ok(r) => r,
            Err(e) => format!("That did not work: {e}"),
        };
        let r = crate::screen::outbound(&r, &host.guard_settings());
        self.say(ch, &inc.chat, &r, vec![], now_ms);
    }

    fn voice(&mut self, ch: &dyn Channel, host: &dyn Host, inc: &Incoming, file: &crate::FileRef, now_ms: u64) {
        self.events.push(now_ms, &self.channel, "in", Some(&inc.sender), "voice note");
        let Some(t) = self.transcriber.clone() else {
            self.say(ch, &inc.chat, "I can't read voice notes yet: speech-to-text is not set up. Send text instead.", vec![], now_ms);
            return;
        };
        if file.duration_secs.unwrap_or(0) > MAX_VOICE_SECS || file.size.unwrap_or(0) > MAX_VOICE_BYTES {
            self.say(ch, &inc.chat, &format!("That voice note is too long. Keep it under {} seconds.", MAX_VOICE_SECS), vec![], now_ms);
            return;
        }
        let audio = match ch.download(file, MAX_VOICE_BYTES) {
            Ok(a) => a,
            Err(e) => {
                self.say(ch, &inc.chat, &format!("I could not download the voice note ({e})."), vec![], now_ms);
                return;
            }
        };
        let text = match t.transcribe(&audio, &file.mime) {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => {
                self.say(ch, &inc.chat, "I could not hear any words in that.", vec![], now_ms);
                return;
            }
            Err(e) => {
                self.say(ch, &inc.chat, &format!("Speech-to-text failed: {e}"), vec![], now_ms);
                return;
            }
        };
        let heard = clip(&text, 500);
        self.say(ch, &inc.chat, &format!("Heard: {heard}"), vec![], now_ms);
        self.text(ch, host, inc, &heard, now_ms);
    }
}
