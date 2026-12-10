//! The common event stream every backend's output is turned into, and the
//! line splitter that feeds the parsers from raw byte chunks.

use serde::{Deserialize, Serialize};

/// Longest text forwarded in one event (tool output, summaries).
pub const MAX_TEXT: usize = 8_000;

/// Why a run (or a step of it) failed. Drives fallback and backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The account's quota is used up (resets later, often hours).
    Quota,
    /// Too many requests right now (seconds to minutes).
    RateLimit,
    /// Not logged in, expired login, missing key.
    Auth,
    /// Could not reach the service.
    Network,
    /// The model or flag is not available to this account/CLI version.
    Unsupported,
    /// The run hit its time limit.
    Timeout,
    /// The process died or wrote something that makes no sense.
    Crash,
    /// A permission request was refused.
    Denied,
    Other,
}

impl ErrorKind {
    /// Worth trying the next agent in the role's list.
    pub fn falls_back(self) -> bool {
        matches!(self, ErrorKind::Quota | ErrorKind::RateLimit | ErrorKind::Auth | ErrorKind::Network | ErrorKind::Unsupported | ErrorKind::Crash)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    /// First event of a run.
    Started { model: String, session_id: Option<String>, tools: usize },
    /// Assistant prose (Markdown), appended to what came before.
    Text { delta: String },
    Thinking { delta: String },
    /// A tool call started. `summary` is one line for the UI.
    ToolUse { id: String, name: String, summary: String },
    ToolResult { id: String, ok: bool, summary: String },
    /// The agent says it wrote this file (project-relative when possible).
    /// The baseline diff after the run is the authority, this is a live hint.
    FileEdit { path: String },
    /// Token counts so far for this run (replace, do not add).
    Usage { input_tokens: u64, output_tokens: u64, cost_usd: Option<f64> },
    /// Something to show that is not part of the conversation.
    Notice { text: String },
    Error { error: ErrorKind, message: String, retry_after_ms: Option<u64> },
    /// Last event of a run.
    Done { ok: bool, summary: String, session_id: Option<String>, turns: u32, duration_ms: u64 },
}

/// Cut on a character boundary and say how much is missing.
pub fn clip(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    format!("{}… ({} more characters)", text.chars().take(max).collect::<String>(), n - max)
}

/// First line, clipped: for tool summaries.
pub fn one_line(text: &str, max: usize) -> String {
    clip(text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim(), max)
}

/// Splits a byte stream into lines. Chunks may end anywhere (inside a line or
/// inside a UTF-8 sequence); a line longer than `max_line` is cut so a hostile
/// child cannot grow memory without bound.
#[derive(Debug)]
pub struct LineSplitter {
    buf: Vec<u8>,
    max_line: usize,
    dropping: bool,
}

impl Default for LineSplitter {
    fn default() -> Self {
        Self::new(1 << 20)
    }
}

impl LineSplitter {
    pub fn new(max_line: usize) -> Self {
        Self { buf: Vec::new(), max_line: max_line.max(16), dropping: false }
    }

    /// Complete lines in `chunk` (without the newline).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        for &b in chunk {
            if b == b'\n' {
                if !self.dropping {
                    out.push(self.take());
                } else {
                    self.buf.clear();
                }
                self.dropping = false;
                continue;
            }
            if self.dropping {
                continue;
            }
            self.buf.push(b);
            if self.buf.len() >= self.max_line {
                let mut line = self.take();
                line.push_str(" …(line cut)");
                out.push(line);
                self.dropping = true;
            }
        }
        out
    }

    /// What is left when the stream ends.
    pub fn finish(&mut self) -> Option<String> {
        let dropping = std::mem::take(&mut self.dropping);
        (!self.buf.is_empty() && !dropping).then(|| self.take()).or_else(|| {
            self.buf.clear();
            None
        })
    }

    fn take(&mut self) -> String {
        let s = String::from_utf8_lossy(&self.buf).trim_end_matches('\r').to_string();
        self.buf.clear();
        s
    }
}

/// A parser for one run's output. Stateful: tool names are remembered so a
/// result can be labelled, text deltas are accumulated for the summary.
pub trait StreamParser: Send {
    /// One stdout line.
    fn line(&mut self, line: &str) -> Vec<AgentEvent>;
    /// One stderr line. Default: errors are classified, the rest is dropped
    /// (CLIs log a lot there).
    fn stderr(&mut self, line: &str) -> Vec<AgentEvent> {
        match crate::quota::classify(line) {
            Some(f) => vec![f.event(line)],
            None => Vec::new(),
        }
    }
    /// The process ended. Emits `Done` if the stream did not.
    fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent>;
}

/// Shared bookkeeping for parsers: has `Done` been seen, what text so far.
#[derive(Debug, Default, Clone)]
pub struct RunState {
    pub done: bool,
    pub text: String,
    pub error: Option<(ErrorKind, String)>,
    pub session: Option<String>,
}

impl RunState {
    pub fn add_text(&mut self, t: &str) {
        if self.text.len() < 64_000 {
            self.text.push_str(t);
        }
    }

    /// `Done` when the stream ended without one.
    pub fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent> {
        if self.done {
            return Vec::new();
        }
        self.done = true;
        let mut out = Vec::new();
        let ok = exit_ok && self.error.is_none();
        if !ok && self.error.is_none() {
            let tail = stderr_tail.trim();
            let f = crate::quota::classify(tail);
            let kind = f.map(|f| f.kind).unwrap_or(ErrorKind::Crash);
            let message = if tail.is_empty() { "the agent stopped without a result".to_string() } else { one_line(&last_lines(tail, 3), 600) };
            out.push(AgentEvent::Error { error: kind, message: message.clone(), retry_after_ms: f.and_then(|f| f.retry_after_ms) });
            self.error = Some((kind, message));
        }
        let summary = if ok { clip(self.text.trim(), MAX_TEXT) } else { self.error.as_ref().map(|e| e.1.clone()).unwrap_or_default() };
        out.push(AgentEvent::Done { ok, summary, session_id: self.session.clone(), turns: 0, duration_ms: 0 });
        out
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitter_handles_partial_chunks_and_utf8_splits() {
        let mut s = LineSplitter::default();
        let text = "{\"a\":\"héllo\"}\n{\"b\":1}\r\npartial";
        let bytes = text.as_bytes();
        let mut lines = Vec::new();
        for chunk in bytes.chunks(3) {
            lines.extend(s.push(chunk));
        }
        assert_eq!(lines, vec!["{\"a\":\"héllo\"}", "{\"b\":1}"]);
        assert_eq!(s.finish().as_deref(), Some("partial"));
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn splitter_cuts_huge_lines() {
        let mut s = LineSplitter::new(32);
        let mut big = vec![b'x'; 100];
        big.push(b'\n');
        big.extend_from_slice(b"next\n");
        let lines = s.push(&big);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("(line cut)") && lines[0].len() < 60);
        assert_eq!(lines[1], "next");
    }

    #[test]
    fn clip_and_one_line() {
        assert_eq!(clip("abc", 5), "abc");
        assert!(clip("abcdef", 3).starts_with("abc…"));
        assert_eq!(one_line("\n  first \nsecond", 10), "first");
    }

    #[test]
    fn run_state_finish_without_result_is_crash_or_classified() {
        let mut r = RunState::default();
        let ev = r.finish(false, "boom\nsegfault");
        assert!(matches!(&ev[0], AgentEvent::Error { error: ErrorKind::Crash, .. }));
        assert!(matches!(&ev[1], AgentEvent::Done { ok: false, .. }));
        assert!(r.finish(false, "").is_empty());
        let mut r = RunState::default();
        let ev = r.finish(false, "Error: 401 Unauthorized");
        assert!(matches!(&ev[0], AgentEvent::Error { error: ErrorKind::Auth, .. }));
        let mut r = RunState::default();
        r.add_text("all good");
        assert_eq!(r.finish(true, ""), vec![AgentEvent::Done { ok: true, summary: "all good".into(), session_id: None, turns: 0, duration_ms: 0 }]);
    }
}
