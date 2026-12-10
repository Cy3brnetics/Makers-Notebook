//! What the phone channels see of BLADE: the daemon as an
//! [`mn_channels::Host`].

use crate::{briefing, now_ms, plans, Inner};
use mn_channels::{ChatReply, ChatRequest, Host, Intent};
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

pub const CHAT_NEEDS_APP: &str = "Blade's chat needs the app open. Commands still work: send help.";

pub struct DaemonHost(pub Arc<Inner>);

fn ago(ms: u64) -> String {
    let m = now_ms().saturating_sub(ms) / 60_000;
    match m {
        0 => "just now".into(),
        1..=89 => format!("{m} min ago"),
        _ => format!("{} h ago", m / 60),
    }
}

impl Host for DaemonHost {
    fn constitution(&self) -> mn_assistant::constitution::Settings {
        self.0.settings()
    }

    fn status(&self) -> String {
        let i = &self.0;
        let mut s = format!("Blade service is running (started {}).", ago(i.started_ms));
        let _ = write!(s, "\nApp: {}.", if i.is_attached() { "open" } else { "closed" });
        let _ = write!(s, "\nAutonomy: {}.", i.settings().autonomy.label());
        let waiting = i.pending.lock().unwrap().waiting();
        let _ = write!(s, "\nWaiting for you: {}.", waiting.len());
        let hb = i.heartbeat.lock().unwrap();
        if hb.last.is_empty() {
            let _ = write!(s, "\nHeartbeat: all clear.");
        } else {
            for f in hb.last.iter().take(5) {
                let _ = write!(s, "\n- {}", f.text);
            }
        }
        s
    }

    fn standup(&self) -> String {
        briefing::text(&self.0, mn_assistant::briefing::Kind::Morning)
    }

    fn blocked(&self) -> String {
        let steps = plans::open_steps(&self.0.projects());
        let mut lines = vec![];
        for s in steps.iter().filter(|s| s.reason.is_some()) {
            lines.push(format!("- {} step {}: {} ({})", s.plan, s.n, s.title, s.reason.clone().unwrap_or_default()));
        }
        for f in self.0.heartbeat.lock().unwrap().last.iter().filter(|f| f.key.starts_with("stuck:")) {
            lines.push(format!("- {}", f.text));
        }
        for it in self.0.pending.lock().unwrap().waiting() {
            lines.push(format!("- item {} waits for you: {}", it.n, it.summary));
        }
        if lines.is_empty() {
            "Nothing is blocked.".into()
        } else {
            format!("Blocked or waiting:\n{}", lines.join("\n"))
        }
    }

    fn describe(&self, intent: &Intent) -> Result<String, String> {
        match intent {
            Intent::Approve(n) => self.0.describe_item(*n, true),
            Intent::Deny(n) => self.0.describe_item(*n, false),
            Intent::StartStep(n) => plans::describe_start(&self.0.projects(), *n),
            Intent::Tool { name, .. } => Ok(format!("Queue {name} for approval in the app.")),
        }
    }

    fn execute(&self, intent: &Intent) -> Result<String, String> {
        match intent {
            Intent::Approve(n) => self.0.approve(*n),
            Intent::Deny(n) => self.0.deny(*n),
            Intent::StartStep(n) => plans::start_step(&self.0.projects(), *n, "blade-daemon"),
            Intent::Tool { name, args, .. } => {
                // The daemon never runs a chat-requested tool itself: it becomes a
                // waiting item the app runs after the user approves it there too.
                let project = self.0.projects().first().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let n = self.0.pending.lock().unwrap().add(&project, crate::pending::What::Tool { name: name.clone(), args: args.clone() }, &format!("run {name}"), "phone chat", now_ms());
                Ok(format!("Queued as item {n}. The app runs it when it is open."))
            }
        }
    }

    fn chat(&self, req: &ChatRequest) -> Result<ChatReply, String> {
        if !self.0.is_attached() {
            return Err(CHAT_NEEDS_APP.into());
        }
        match self.0.chat.ask(req.clone(), Duration::from_secs(90)) {
            Some(text) => Ok(ChatReply { text, wanted_tools: vec![] }),
            None => Err("Blade did not answer in time. Try again.".into()),
        }
    }

    fn audit(&self, what: &str) {
        let line = serde_json::json!({ "at_ms": now_ms(), "what": what }).to_string() + "\n";
        let p = self.0.dir().join("audit.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            use std::io::Write as _;
            let _ = f.write_all(line.as_bytes());
        }
    }
}
