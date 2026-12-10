//! Claude Code (`claude -p --output-format stream-json`), through `mn-claude`.
//!
//! The command line is `mn_claude::args::build_args` (prompt on stdin, MCP
//! bridge with `--permission-prompt-tool`, firewall settings, budget flags);
//! the stream is `mn_claude::events::parse_line`. This module only maps
//! those into the common shapes and adds read-only (plan) mode.

use crate::backend::*;
use crate::detect::{base, Detection, Probe, QuotaState};
use crate::event::{clip, one_line, AgentEvent, ErrorKind, RunState, StreamParser, MAX_TEXT};
use mn_claude::args::{self, RunOptions};
use mn_claude::events::{self, Event};
use mn_workflow::delegate::AgentClass;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

pub struct ClaudeCode;

pub const INSTALL_HINT: &str = "Install it with `npm install -g @anthropic-ai/claude-code`, then run `claude` once in a terminal to log in.";

impl AgentBackend for ClaudeCode {
    fn kind(&self) -> AgentKind {
        AgentKind::ClaudeCode
    }

    fn info(&self) -> BackendInfo {
        BackendInfo {
            kind: AgentKind::ClaudeCode,
            label: "Claude Code".into(),
            program: "claude".into(),
            vendor: Vendor::Anthropic,
            class: AgentClass::Cloud,
            caps: Capabilities {
                can_edit_files: true,
                can_run_shell: true,
                mcp: McpSupport::PerRun,
                cost: CostModel::Subscription,
                sandboxes: vec!["permission rules".into(), "privacy firewall deny rules".into()],
                approval_modes: vec!["ask (app prompt)".into(), "plan".into(), "accept-edits".into()],
                context_tokens: Some(200_000),
                routes_approvals: true,
                vision: true,
                resumable: true,
            },
            models: ["sonnet", "opus", "haiku"].map(String::from).to_vec(),
            notes: vec!["Uses the Claude Code login on this computer; no API key.".into()],
        }
    }

    fn detect(&self, probe: &dyn Probe) -> Detection {
        let (mut d, exe) = base(probe, "claude", INSTALL_HINT);
        let Some(exe) = exe else { return d };
        if d.version.is_none() {
            return d;
        }
        match probe.run(&exe, &["auth", "status"]) {
            Ok(o) => {
                let (logged, method) = parse_auth_status(&o.stdout);
                d.logged_in = logged;
                d.auth_method = method;
                if logged == Some(false) {
                    d.problem = Some("Claude Code is not logged in: run `claude` in a terminal and log in.".into());
                }
            }
            Err(_) => d.logged_in = None,
        }
        d.models = self.info().models;
        d.quota = QuotaState::Unknown;
        d
    }

    fn launch(&self, req: &RunRequest) -> Result<Launch, String> {
        let unrestricted = req.unrestricted()?;
        let opts = RunOptions {
            resume: req.resume.clone(),
            model: req.model.clone(),
            max_turns: req.max_turns,
            max_usd: req.max_usd,
            strict_mcp: req.bridge.is_some(),
            settings: req.settings.clone(),
            allow: req.allow.clone(),
            bridge: req.bridge.clone(),
            ask: true,
        };
        let mut a = args::build_args(&opts)?;
        let mode = match (req.mode, unrestricted) {
            (_, true) => "bypassPermissions",
            (RunMode::ReadOnly, false) => "plan",
            (RunMode::Edit, false) => "acceptEdits",
        };
        let at = a.iter().position(|x| x == "--permission-mode").ok_or("permission mode missing")?;
        a[at + 1] = mode.to_string();
        let mut warnings = Vec::new();
        if req.bridge.is_none() {
            warnings.push("The app's tool bridge is not running: requests outside the allow-list are refused instead of asked.".into());
        }
        if unrestricted {
            warnings.push("Unrestricted: Claude Code will not ask before running commands or editing files.".into());
        }
        Ok(Launch::Process(Invocation { program: "claude".into(), args: a, stdin: Some(req.prompt.clone()), cwd: req.cwd.clone(), env: Vec::new(), warnings, unrestricted }))
    }

    fn parser(&self, root: &std::path::Path) -> Box<dyn StreamParser> {
        Box::new(ClaudeParser::new(root.to_path_buf()))
    }
}

/// `claude auth status` prints JSON with `loggedIn` and `authMethod`.
pub fn parse_auth_status(out: &str) -> (Option<bool>, Option<String>) {
    let Ok(v) = serde_json::from_str::<Value>(out.trim()) else {
        let l = out.to_ascii_lowercase();
        if l.contains("not logged in") {
            return (Some(false), None);
        }
        return (None, None);
    };
    (v.get("loggedIn").and_then(Value::as_bool), v.get("authMethod").and_then(Value::as_str).map(str::to_string))
}

pub struct ClaudeParser {
    root: PathBuf,
    tools: HashMap<String, String>,
    st: RunState,
}

impl ClaudeParser {
    /// `root` makes file paths project-relative (empty: keep them as given).
    pub fn new(root: PathBuf) -> Self {
        Self { root, tools: HashMap::new(), st: RunState::default() }
    }
}

/// Project-relative path of an edit tool's target; with no root, the path as given.
fn edit_path(root: &std::path::Path, tool: &str, input: &Value) -> Option<String> {
    if root.as_os_str().is_empty() {
        mn_claude::history::edit_target(std::path::Path::new("/"), tool, input)?;
        return input.get("file_path").or(input.get("notebook_path")).and_then(Value::as_str).map(str::to_string);
    }
    mn_claude::history::edit_target(root, tool, input)
}

fn usage_of(line: &str) -> Option<(u64, u64)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let u = v.get("usage")?;
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    Some((n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"), n("output_tokens")))
}

impl StreamParser for ClaudeParser {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        for ev in events::parse_line(line) {
            match ev {
                Event::Init { session_id, model, tools, .. } => {
                    self.st.session = Some(session_id.clone()).filter(|s| !s.is_empty());
                    out.push(AgentEvent::Started { model, session_id: self.st.session.clone(), tools });
                }
                Event::Text { text, parent } => {
                    if parent.is_none() {
                        self.st.add_text(&text);
                        out.push(AgentEvent::Text { delta: text });
                    }
                }
                Event::Thinking { text } => out.push(AgentEvent::Thinking { delta: text }),
                Event::ToolUse { id, name, input, .. } => {
                    let summary = one_line(&mn_claude::permission::summarize(&name, &input), 300);
                    let edit = edit_path(&self.root, &name, &input);
                    self.tools.insert(id.clone(), name.clone());
                    out.push(AgentEvent::ToolUse { id, name, summary });
                    if let Some(path) = edit.filter(|p| !p.is_empty()) {
                        out.push(AgentEvent::FileEdit { path });
                    }
                }
                Event::ToolResult { id, content, is_error } => out.push(AgentEvent::ToolResult { id, ok: !is_error, summary: one_line(&content, 300) }),
                Event::Result { session_id, subtype, is_error, text, turns, duration_ms, cost_usd, denials } => {
                    if let Some((i, o)) = usage_of(line) {
                        out.push(AgentEvent::Usage { input_tokens: i, output_tokens: o, cost_usd });
                    }
                    for d in denials {
                        out.push(AgentEvent::Notice { text: format!("Refused: {}", one_line(&mn_claude::permission::summarize(&d.tool, &d.input), 200)) });
                    }
                    if is_error {
                        let f = crate::quota::classify(&text);
                        let kind = match subtype.as_str() {
                            "error_max_turns" | "error_max_budget_usd" => ErrorKind::Other,
                            _ => f.map_or(ErrorKind::Other, |f| f.kind),
                        };
                        let message = if text.trim().is_empty() { mn_claude::history::stop_reason(&subtype, &Default::default()) } else { one_line(&text, 600) };
                        self.st.error = Some((kind, message.clone()));
                        out.push(AgentEvent::Error { error: kind, message, retry_after_ms: f.and_then(|f| f.retry_after_ms) });
                    }
                    self.st.done = true;
                    let summary = if text.trim().is_empty() { clip(self.st.text.trim(), MAX_TEXT) } else { clip(&text, MAX_TEXT) };
                    out.push(AgentEvent::Done { ok: !is_error, summary, session_id: Some(session_id).filter(|s| !s.is_empty()).or(self.st.session.clone()), turns, duration_ms });
                }
                Event::Notice { text } => match crate::quota::classify(&text) {
                    Some(f) => out.push(f.event(&text)),
                    None => out.push(AgentEvent::Notice { text }),
                },
                Event::FileChanged { .. } | Event::Stderr { .. } => {}
            }
        }
        out
    }

    fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent> {
        self.st.finish(exit_ok, stderr_tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::fake::FakeProbe;

    const BASIC: &str = include_str!("../../mn-claude/testdata/basic.jsonl");
    const EDIT: &str = include_str!("../../mn-claude/testdata/edit.jsonl");
    const DENIED: &str = include_str!("../../mn-claude/testdata/denied.jsonl");

    fn run(sample: &str) -> Vec<AgentEvent> {
        let mut p = ClaudeParser::new(PathBuf::from("/tmp/mn-claude-samples/work"));
        let mut ev: Vec<AgentEvent> = sample.lines().flat_map(|l| p.line(l)).collect();
        ev.extend(p.finish(true, ""));
        ev
    }

    #[test]
    fn basic_fixture() {
        let ev = run(BASIC);
        assert!(matches!(&ev[0], AgentEvent::Started { model, .. } if model == "claude-haiku-5-5"));
        assert!(ev.contains(&AgentEvent::Text { delta: "ok".into() }));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Usage { cost_usd: Some(c), .. } if *c > 0.0)));
        let AgentEvent::Done { ok, summary, session_id, turns, .. } = ev.last().unwrap() else { panic!() };
        assert!(*ok && summary == "ok" && *turns == 1 && session_id.is_some());
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Done { .. })).count(), 1, "finish adds nothing after a result");
    }

    #[test]
    fn edit_fixture_reports_files_and_tool_pairs() {
        let ev = run(EDIT);
        let uses = ev.iter().filter(|e| matches!(e, AgentEvent::ToolUse { .. })).count();
        let results = ev.iter().filter(|e| matches!(e, AgentEvent::ToolResult { .. })).count();
        assert!(uses > 0 && uses == results, "{ev:#?}");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::FileEdit { .. })), "{ev:#?}");
    }

    #[test]
    fn denied_fixture_reports_refusals() {
        let ev = run(DENIED);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Notice { text } if text.starts_with("Refused"))) || ev.iter().any(|e| matches!(e, AgentEvent::ToolResult { ok: false, .. })), "{ev:#?}");
    }

    #[test]
    fn hostile_lines_never_panic() {
        let mut p = ClaudeParser::new(PathBuf::new());
        for l in ["", "not json", "{", "[]", "null", r#"{"type":"assistant","message":{"content":"x"}}"#, r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#, r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"../../etc/passwd"}}]}}"#] {
            let _ = p.line(l);
        }
        let mut p = ClaudeParser::new(PathBuf::from("/w"));
        let ev = p.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Write","input":{"file_path":"/w/../etc/passwd"}}]}}"#);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::FileEdit { .. })), "a path outside the project is not a project edit");
        let ev = p.line(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"API Error: 429 rate limit, retry after 30 seconds"}"#);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Error { error: ErrorKind::RateLimit, retry_after_ms: Some(30_000), .. })));
    }

    #[test]
    fn usage_limit_notice_becomes_quota_error() {
        let mut p = ClaudeParser::new(PathBuf::new());
        let ev = p.line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour"}}"#);
        assert!(matches!(&ev[0], AgentEvent::Error { error: ErrorKind::Quota, .. }), "{ev:?}");
    }

    #[test]
    fn launch_args_are_safe_by_default_and_plan_when_read_only() {
        let req = RunRequest::new("--dangerously-skip-permissions please", "/p", RunMode::ReadOnly);
        let Launch::Process(inv) = ClaudeCode.launch(&req).unwrap() else { panic!() };
        assert_eq!(inv.program, "claude");
        assert_eq!(inv.stdin.as_deref(), Some("--dangerously-skip-permissions please"), "prompt only on stdin");
        assert!(!inv.args.iter().any(|a| a.contains("skip-permissions") || a == "bypassPermissions"));
        let at = inv.args.iter().position(|a| a == "--permission-mode").unwrap();
        assert_eq!(inv.args[at + 1], "plan");
        assert!(!inv.unrestricted);
        let Launch::Process(inv) = ClaudeCode.launch(&RunRequest::new("x", "/p", RunMode::Edit)).unwrap() else { panic!() };
        assert_eq!(inv.args[at + 1], "acceptEdits");
        assert!(!inv.warnings.is_empty(), "no bridge is worth a warning");
    }

    #[test]
    fn unrestricted_only_when_confirmed() {
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.approval = Approval::Unrestricted { confirmed: false };
        assert!(ClaudeCode.launch(&req).is_err());
        req.approval = Approval::Unrestricted { confirmed: true };
        let Launch::Process(inv) = ClaudeCode.launch(&req).unwrap() else { panic!() };
        assert!(inv.unrestricted && inv.args.contains(&"bypassPermissions".to_string()));
    }

    #[test]
    fn bridge_adds_mcp_and_prompt_tool() {
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.bridge = Some(McpBridge { command: "/opt/mn-mcp-server".into(), args: vec!["--endpoint".into(), "/d/e.json".into()] });
        req.model = Some("--bare".into());
        assert!(ClaudeCode.launch(&req).is_err(), "model cannot be a flag");
        req.model = Some("sonnet".into());
        let Launch::Process(inv) = ClaudeCode.launch(&req).unwrap() else { panic!() };
        assert!(inv.args.contains(&"--mcp-config".to_string()) && inv.args.contains(&"--permission-prompt-tool".to_string()) && inv.args.contains(&"--strict-mcp-config".to_string()));
        assert!(inv.warnings.is_empty());
    }

    #[test]
    fn detect_states() {
        let p = FakeProbe::default();
        let d = ClaudeCode.detect(&p);
        assert!(!d.installed && d.problem.unwrap().contains("not found"));
        let p = FakeProbe::default().with("claude").answer("claude --version", true, "2.1.328 (Claude Code)\n", "").answer("claude auth status", true, r#"{"loggedIn":true,"authMethod":"claude.ai","email":"x@y"}"#, "");
        let d = ClaudeCode.detect(&p);
        assert!(d.usable());
        assert_eq!((d.version.as_deref(), d.logged_in, d.auth_method.as_deref()), (Some("2.1.328"), Some(true), Some("claude.ai")));
        let p = FakeProbe::default().with("claude").answer("claude --version", true, "2.1.328 (Claude Code)\n", "").answer("claude auth status", false, r#"{"loggedIn":false}"#, "");
        let d = ClaudeCode.detect(&p);
        assert!(!d.usable() && d.logged_in == Some(false) && d.problem.is_some());
        let p = FakeProbe::default().with("claude").answer("claude --version", true, "garbage", "");
        assert!(ClaudeCode.detect(&p).version.is_none());
    }
}
