//! Folding a run's events into what the chat shows and keeps: an attributed
//! message (agent, model, tokens/cost, files changed, link to the review).

use crate::backend::{AgentKind, AgentRef};
use crate::event::{AgentEvent, ErrorKind};
use crate::roles::Role;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ToolStep {
    pub id: String,
    pub name: String,
    pub summary: String,
    /// `None` while running.
    pub ok: Option<bool>,
    pub result: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RunSummary {
    pub model: String,
    pub session_id: Option<String>,
    pub text: String,
    pub tools: Vec<ToolStep>,
    /// Files the agent reported editing (live). The baseline diff is the authority after the run.
    pub files: Vec<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub notices: Vec<String>,
    pub error: Option<(ErrorKind, String)>,
    pub retry_after_ms: Option<u64>,
    /// `None` while running.
    pub ok: Option<bool>,
    pub turns: u32,
    pub duration_ms: u64,
}

impl RunSummary {
    pub fn apply(&mut self, ev: &AgentEvent) {
        match ev {
            AgentEvent::Started { model, session_id, .. } => {
                if !model.is_empty() {
                    self.model = model.clone();
                }
                self.session_id = session_id.clone().or(self.session_id.take());
            }
            AgentEvent::Text { delta } => {
                if self.text.len() < 200_000 {
                    self.text.push_str(delta);
                }
            }
            AgentEvent::Thinking { .. } => {}
            AgentEvent::ToolUse { id, name, summary } => {
                if self.tools.len() < 500 {
                    self.tools.push(ToolStep { id: id.clone(), name: name.clone(), summary: summary.clone(), ok: None, result: String::new() });
                }
            }
            AgentEvent::ToolResult { id, ok, summary } => {
                if let Some(t) = self.tools.iter_mut().rev().find(|t| t.id == *id && t.ok.is_none()) {
                    t.ok = Some(*ok);
                    t.result = summary.clone();
                }
            }
            AgentEvent::FileEdit { path } => {
                if !self.files.contains(path) && self.files.len() < 1000 {
                    self.files.push(path.clone());
                }
            }
            AgentEvent::Usage { input_tokens, output_tokens, cost_usd } => {
                self.input_tokens = *input_tokens;
                self.output_tokens = *output_tokens;
                if cost_usd.is_some() {
                    self.cost_usd = *cost_usd;
                }
            }
            AgentEvent::Notice { text } => {
                if self.notices.len() < 50 {
                    self.notices.push(text.clone());
                }
            }
            AgentEvent::Error { error, message, retry_after_ms } => {
                self.error = Some((*error, message.clone()));
                self.retry_after_ms = *retry_after_ms;
            }
            AgentEvent::Done { ok, summary, session_id, turns, duration_ms } => {
                self.ok = Some(*ok);
                if self.text.trim().is_empty() && *ok {
                    self.text = summary.clone();
                }
                self.session_id = session_id.clone().or(self.session_id.take());
                self.turns = *turns;
                if *duration_ms > 0 {
                    self.duration_ms = *duration_ms;
                }
                // Tools still open when the run ended did not finish.
                for t in self.tools.iter_mut().filter(|t| t.ok.is_none()) {
                    t.ok = Some(false);
                }
            }
        }
    }

    /// The answer, or the error when there is none.
    pub fn markdown_body(&self) -> String {
        match (&self.error, self.text.trim().is_empty()) {
            (Some((_, m)), true) => format!("**Failed:** {m}"),
            (Some((_, m)), false) if self.ok == Some(false) => format!("{}\n\n**Failed:** {m}", self.text.trim()),
            _ => self.text.trim().to_string(),
        }
    }
}

/// An agent's result as a chat message, clearly attributed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttributedMessage {
    pub run_id: String,
    pub agent: AgentRef,
    /// "Claude Code", "Antigravity", "qwen3.5-9b".
    pub agent_label: String,
    pub model: String,
    pub role: Option<Role>,
    pub ok: bool,
    pub body: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub files_changed: Vec<String>,
    /// Baseline id for "Review changes" (the run id when a baseline was taken).
    pub review_run: Option<String>,
    pub error: Option<ErrorKind>,
    pub duration_ms: u64,
    /// A reviewer's reply parsed as findings (`body` is then their Markdown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<crate::roles::Findings>,
}

impl AttributedMessage {
    /// `changed` is the baseline diff's file list when there was one.
    pub fn new(run_id: &str, agent: &AgentRef, role: Option<Role>, s: &RunSummary, changed: Option<Vec<String>>) -> Self {
        let review_run = changed.as_ref().filter(|c| !c.is_empty()).map(|_| run_id.to_string());
        let findings = if s.ok == Some(true) { crate::roles::reviewer_findings(role, &s.text) } else { None };
        let body = match (&findings, role) {
            (Some(f), _) => f.to_markdown(),
            (None, Some(Role::Reviewer)) if s.ok == Some(true) => format!("{}\n\n*The reviewer did not reply in the findings format; this is its reply as written.*", s.markdown_body()),
            _ => s.markdown_body(),
        };
        AttributedMessage {
            run_id: run_id.to_string(),
            agent: agent.clone(),
            agent_label: if agent.kind == AgentKind::Builtin || agent.instance.is_some() { crate::route::label(agent) } else { agent.kind.label().to_string() },
            model: if s.model.is_empty() { agent.model.clone().unwrap_or_default() } else { s.model.clone() },
            role,
            ok: s.ok == Some(true),
            body,
            input_tokens: s.input_tokens,
            output_tokens: s.output_tokens,
            cost_usd: s.cost_usd,
            files_changed: changed.unwrap_or_else(|| s.files.clone()),
            review_run,
            error: s.error.as_ref().map(|e| e.0),
            duration_ms: s.duration_ms,
            findings,
        }
    }

    /// One line for the thread transcript and for later briefs:
    /// `Claude Code (claude-sonnet-5-5) · coder · 12.3k tokens · $0.04 · 3 files`.
    pub fn byline(&self) -> String {
        let mut parts = vec![if self.model.is_empty() || self.agent_label.contains(&self.model) { self.agent_label.clone() } else { format!("{} ({})", self.agent_label, self.model) }];
        if let Some(r) = self.role {
            parts.push(r.key().to_string());
        }
        let tokens = self.input_tokens + self.output_tokens;
        if tokens > 0 {
            parts.push(if tokens >= 1000 { format!("{:.1}k tokens", tokens as f64 / 1000.0) } else { format!("{tokens} tokens") });
        }
        if let Some(c) = self.cost_usd {
            parts.push(format!("${c:.2}"));
        }
        if !self.files_changed.is_empty() {
            parts.push(format!("{} file{}", self.files_changed.len(), if self.files_changed.len() == 1 { "" } else { "s" }));
        }
        if !self.ok {
            parts.push("failed".into());
        }
        parts.join(" · ")
    }

    /// Stored as the assistant message text (so the thread reads well
    /// without the card, and later briefs see who said what).
    pub fn to_markdown(&self) -> String {
        let mut t = format!("*{}*\n\n{}", self.byline(), self.body);
        if !self.files_changed.is_empty() {
            t.push_str("\n\nFiles changed: ");
            t.push_str(&self.files_changed.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", "));
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_a_run() {
        let mut s = RunSummary::default();
        let evs = [
            AgentEvent::Started { model: "claude-sonnet-5-5".into(), session_id: Some("s".into()), tools: 3 },
            AgentEvent::Text { delta: "Renamed.".into() },
            AgentEvent::ToolUse { id: "1".into(), name: "Edit".into(), summary: "src/a.rs".into() },
            AgentEvent::FileEdit { path: "src/a.rs".into() },
            AgentEvent::FileEdit { path: "src/a.rs".into() },
            AgentEvent::ToolResult { id: "1".into(), ok: true, summary: "ok".into() },
            AgentEvent::ToolUse { id: "2".into(), name: "Bash".into(), summary: "cargo test".into() },
            AgentEvent::Usage { input_tokens: 12_000, output_tokens: 300, cost_usd: Some(0.042) },
            AgentEvent::Done { ok: true, summary: "Renamed.".into(), session_id: None, turns: 2, duration_ms: 9000 },
        ];
        for e in &evs {
            s.apply(e);
        }
        assert_eq!(s.files, ["src/a.rs"]);
        assert_eq!(s.tools[0].ok, Some(true));
        assert_eq!(s.tools[1].ok, Some(false), "unfinished tool at the end");
        assert_eq!(s.session_id.as_deref(), Some("s"));
        let m = AttributedMessage::new("run-1", &"claude-code".parse().unwrap(), Some(Role::Coder), &s, Some(vec!["src/a.rs".into(), "src/b.rs".into()]));
        assert_eq!(m.byline(), "Claude Code (claude-sonnet-5-5) · coder · 12.3k tokens · $0.04 · 2 files");
        assert_eq!(m.review_run.as_deref(), Some("run-1"));
        assert!(m.to_markdown().contains("Files changed: `src/a.rs`, `src/b.rs`"));
    }

    #[test]
    fn reviewer_reply_becomes_findings() {
        let mut s = RunSummary::default();
        s.apply(&AgentEvent::Text { delta: r#"{"verdict":"changes_requested","summary":"One bug.","findings":[{"severity":"major","file":"src/a.rs","line":12,"title":"Off by one","detail":"Loop skips the last item.","suggestion":"Use ..="}]}"#.into() });
        s.apply(&AgentEvent::Done { ok: true, summary: String::new(), session_id: None, turns: 1, duration_ms: 1 });
        let m = AttributedMessage::new("r", &"codex".parse().unwrap(), Some(Role::Reviewer), &s, None);
        let f = m.findings.as_ref().expect("parsed");
        assert_eq!(f.verdict, crate::roles::Verdict::ChangesRequested);
        assert!(m.body.contains("**Changes requested**") && m.body.contains("`src/a.rs:12`") && m.body.contains("Off by one"), "{}", m.body);
        assert!(!m.body.contains("\"verdict\""), "no raw JSON in the chat");
        // Not JSON: the raw reply, with a note.
        let mut s = RunSummary::default();
        s.apply(&AgentEvent::Text { delta: "Looks fine to me.".into() });
        s.apply(&AgentEvent::Done { ok: true, summary: String::new(), session_id: None, turns: 1, duration_ms: 1 });
        let m = AttributedMessage::new("r", &"codex".parse().unwrap(), Some(Role::Reviewer), &s, None);
        assert!(m.findings.is_none());
        assert!(m.body.starts_with("Looks fine to me."));
        // Other roles are left alone.
        let m = AttributedMessage::new("r", &"codex".parse().unwrap(), Some(Role::Coder), &s, None);
        assert_eq!(m.body, "Looks fine to me.");
    }

    #[test]
    fn failed_run_message() {
        let mut s = RunSummary::default();
        s.apply(&AgentEvent::Error { error: ErrorKind::Quota, message: "Individual quota reached".into(), retry_after_ms: Some(1) });
        s.apply(&AgentEvent::Done { ok: false, summary: "Individual quota reached".into(), session_id: None, turns: 0, duration_ms: 0 });
        let m = AttributedMessage::new("r", &"model:engine/qwen3.5-9b".parse().unwrap(), None, &s, None);
        assert_eq!(m.agent_label, "qwen3.5-9b");
        assert_eq!(m.body, "**Failed:** Individual quota reached");
        assert!(m.byline().ends_with("failed"));
        assert_eq!(m.error, Some(ErrorKind::Quota));
        assert!(m.review_run.is_none());
    }
}
