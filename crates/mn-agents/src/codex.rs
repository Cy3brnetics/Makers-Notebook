//! OpenAI Codex CLI (`codex exec --json`): one JSON event per line,
//! `thread.started`, `turn.started`, `item.started|updated|completed`
//! (items: `agent_message`, `reasoning`, `command_execution`, `file_change`,
//! `mcp_tool_call`, `web_search`, `todo_list`, `error`), then
//! `turn.completed {usage}` or `turn.failed {error}`. Transient `error`
//! events ("Reconnecting... 2/5") are notices; `turn.failed` is the failure.
//!
//! The prompt goes in on stdin (`-` as the prompt argument). Safety is the
//! Codex sandbox: `read-only` or `workspace-write` (no network); exec mode
//! cannot ask, so anything the sandbox forbids is refused. The app's MCP
//! bridge is added per run with `-c mcp_servers.makers-notebook.*`.

use crate::backend::*;
use crate::detect::{base, Detection, Probe, QuotaState};
use crate::event::{clip, one_line, AgentEvent, ErrorKind, RunState, StreamParser, MAX_TEXT};
use mn_workflow::delegate::AgentClass;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Codex;

pub const INSTALL_HINT: &str = "Install it with `npm install -g @openai/codex`, then run `codex login`.";

impl AgentBackend for Codex {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn info(&self) -> BackendInfo {
        BackendInfo {
            kind: AgentKind::Codex,
            label: "Codex".into(),
            program: "codex".into(),
            vendor: Vendor::OpenAi,
            class: AgentClass::Cloud,
            caps: Capabilities {
                can_edit_files: true,
                can_run_shell: true,
                mcp: McpSupport::PerRun,
                cost: CostModel::Subscription,
                sandboxes: vec!["read-only".into(), "workspace-write (no network)".into()],
                approval_modes: vec!["sandbox only (exec cannot ask)".into()],
                context_tokens: Some(272_000),
                routes_approvals: false,
                vision: true,
                resumable: true,
            },
            models: ["gpt-5-codex", "gpt-5"].map(String::from).to_vec(),
            notes: vec!["Uses `codex login` (ChatGPT plan) or an OpenAI API key.".into()],
        }
    }

    fn detect(&self, probe: &dyn Probe) -> Detection {
        let (mut d, exe) = base(probe, "codex", INSTALL_HINT);
        let Some(exe) = exe else { return d };
        if d.version.is_none() {
            return d;
        }
        match probe.run(&exe, &["login", "status"]) {
            Ok(o) => {
                let (logged, method) = parse_login_status(&format!("{}\n{}", o.stdout, o.stderr));
                d.logged_in = logged;
                d.auth_method = method;
                if logged == Some(false) {
                    d.problem = Some("Codex is not logged in: run `codex login` in a terminal.".into());
                }
            }
            Err(e) => d.problem = Some(e),
        }
        d.models = self.info().models;
        d.quota = QuotaState::Unknown;
        d
    }

    fn launch(&self, req: &RunRequest) -> Result<Launch, String> {
        let unrestricted = req.unrestricted()?;
        if req.prompt.trim().is_empty() {
            return Err("nothing to send".into());
        }
        let mut a: Vec<String> = ["exec", "--json", "--color", "never"].map(String::from).to_vec();
        if unrestricted {
            a.push("--dangerously-bypass-approvals-and-sandbox".into());
        } else {
            a.extend(["--sandbox".into(), if req.mode == RunMode::ReadOnly { "read-only" } else { "workspace-write" }.into()]);
        }
        if let Some(m) = &req.model {
            if !valid_model(m) {
                return Err(format!("not a model name: {m:?}"));
            }
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(b) = &req.bridge {
            a.extend(mcp_config_args(b));
        }
        if let Some(id) = &req.resume {
            if !mn_claude::args::valid_session_id(id) {
                return Err(format!("not a session id: {id:?}"));
            }
            a.extend(["resume".into(), id.clone()]);
        }
        // The prompt comes from stdin.
        a.push("-".into());
        let mut warnings = vec!["Codex cannot ask the app before acting in exec mode; its sandbox refuses what is not allowed.".to_string()];
        if unrestricted {
            warnings.push("Unrestricted: Codex runs commands without a sandbox and without asking.".into());
        }
        if req.max_usd.is_some() || req.max_turns.is_some() {
            warnings.push("codex exec has no turn or cost limit flag; the app stops the run when its time limit passes.".into());
        }
        Ok(Launch::Process(Invocation { program: "codex".into(), args: a, stdin: Some(req.prompt.clone()), cwd: req.cwd.clone(), env: Vec::new(), warnings, unrestricted }))
    }

    fn parser(&self, root: &Path) -> Box<dyn StreamParser> {
        Box::new(CodexParser::new(root.to_path_buf()))
    }
}

/// `-c` overrides that add the app's bridge for this run only. Values are
/// TOML; a JSON string or array of strings is valid TOML.
pub fn mcp_config_args(b: &McpBridge) -> Vec<String> {
    let key = format!("mcp_servers.{}", mn_claude::args::MCP_SERVER);
    vec!["-c".into(), format!("{key}.command={}", json!(b.command)), "-c".into(), format!("{key}.args={}", json!(b.args))]
}

/// `codex login status`: "Not logged in", "Logged in using ChatGPT",
/// "Logged in using an API key - sk-…" (the key is never kept).
pub fn parse_login_status(out: &str) -> (Option<bool>, Option<String>) {
    let l = out.to_ascii_lowercase();
    if l.contains("not logged in") {
        return (Some(false), None);
    }
    if l.contains("logged in") {
        let method = if l.contains("chatgpt") {
            "ChatGPT"
        } else if l.contains("api key") {
            "API key"
        } else {
            "logged in"
        };
        return (Some(true), Some(method.into()));
    }
    (None, None)
}

pub struct CodexParser {
    root: PathBuf,
    started: HashSet<String>,
    st: RunState,
    turns: u32,
}

impl CodexParser {
    pub fn new(root: PathBuf) -> Self {
        Self { root, started: HashSet::new(), st: RunState::default(), turns: 0 }
    }

    fn rel(&self, p: &str) -> String {
        if self.root.as_os_str().is_empty() {
            return p.to_string();
        }
        mn_claude::history::rel_path(&self.root, p).unwrap_or_default()
    }

    fn item(&mut self, phase: &str, it: &Value) -> Vec<AgentEvent> {
        let id = s(it, "id").to_string();
        let done = phase == "item.completed";
        let mut out = Vec::new();
        let announce = |this: &mut Self, name: &str, summary: String, out: &mut Vec<AgentEvent>| {
            if this.started.insert(id.clone()) {
                out.push(AgentEvent::ToolUse { id: id.clone(), name: name.to_string(), summary });
            }
        };
        match s(it, "type") {
            "agent_message" if done => {
                let t = s(it, "text");
                if !t.is_empty() {
                    let delta = if self.st.text.is_empty() { t.to_string() } else { format!("\n\n{t}") };
                    self.st.add_text(&delta);
                    out.push(AgentEvent::Text { delta });
                }
            }
            "reasoning" if done => {
                let t = s(it, "text");
                if !t.is_empty() {
                    out.push(AgentEvent::Thinking { delta: clip(t, MAX_TEXT) });
                }
            }
            "command_execution" => {
                announce(self, "shell", one_line(s(it, "command"), 300), &mut out);
                if done {
                    let ok = it.get("exit_code").and_then(Value::as_i64) == Some(0) && s(it, "status") != "failed";
                    out.push(AgentEvent::ToolResult { id: id.clone(), ok, summary: one_line(s(it, "aggregated_output"), 300) });
                }
            }
            "file_change" => {
                let paths: Vec<String> = it.get("changes").and_then(Value::as_array).map(|a| a.iter().map(|c| s(c, "path").to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default();
                announce(self, "edit", one_line(&paths.join(", "), 300), &mut out);
                if done {
                    let ok = s(it, "status") != "failed";
                    out.push(AgentEvent::ToolResult { id: id.clone(), ok, summary: format!("{} file(s)", paths.len()) });
                    if ok {
                        for p in paths {
                            let rel = self.rel(&p);
                            if !rel.is_empty() {
                                out.push(AgentEvent::FileEdit { path: rel });
                            }
                        }
                    }
                }
            }
            "mcp_tool_call" => {
                let name = format!("mcp__{}__{}", s(it, "server"), s(it, "tool"));
                announce(self, &name, String::new(), &mut out);
                if done {
                    out.push(AgentEvent::ToolResult { id: id.clone(), ok: s(it, "status") != "failed", summary: String::new() });
                }
            }
            "web_search" => {
                announce(self, "web_search", one_line(s(it, "query"), 300), &mut out);
                if done {
                    out.push(AgentEvent::ToolResult { id: id.clone(), ok: true, summary: String::new() });
                }
            }
            "error" if done => out.push(AgentEvent::Notice { text: one_line(s(it, "message"), 600) }),
            _ => {}
        }
        out
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

impl StreamParser for CodexParser {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return match crate::quota::classify(line) {
                Some(f) => vec![f.event(line)],
                None => vec![AgentEvent::Notice { text: clip(line, 2_000) }],
            };
        };
        match s(&v, "type") {
            "thread.started" => {
                self.st.session = Some(s(&v, "thread_id").to_string()).filter(|t| !t.is_empty());
                vec![AgentEvent::Started { model: String::new(), session_id: self.st.session.clone(), tools: 0 }]
            }
            "turn.started" => {
                self.turns += 1;
                Vec::new()
            }
            p @ ("item.started" | "item.updated" | "item.completed") => match v.get("item") {
                Some(it) if it.is_object() => self.item(p, it),
                _ => Vec::new(),
            },
            "turn.completed" => {
                let u = v.get("usage").cloned().unwrap_or(Value::Null);
                let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                self.st.done = true;
                vec![
                    AgentEvent::Usage { input_tokens: n("input_tokens"), output_tokens: n("output_tokens"), cost_usd: None },
                    AgentEvent::Done { ok: true, summary: clip(self.st.text.trim(), MAX_TEXT), session_id: self.st.session.clone(), turns: self.turns, duration_ms: 0 },
                ]
            }
            "turn.failed" => {
                let msg = v.get("error").map(|e| s(e, "message").to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| "Codex reported an error".into());
                let f = crate::quota::classify(&msg);
                let kind = f.map_or(ErrorKind::Crash, |f| f.kind);
                let message = one_line(&msg, 600);
                self.st.error = Some((kind, message.clone()));
                self.st.done = true;
                vec![
                    AgentEvent::Error { error: kind, message: message.clone(), retry_after_ms: f.and_then(|f| f.retry_after_ms) },
                    AgentEvent::Done { ok: false, summary: message, session_id: self.st.session.clone(), turns: self.turns, duration_ms: 0 },
                ]
            }
            // Retries are reported as `error` too; only `turn.failed` ends the run.
            "error" => vec![AgentEvent::Notice { text: one_line(s(&v, "message"), 600) }],
            _ => Vec::new(),
        }
    }

    fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent> {
        self.st.finish(exit_ok, stderr_tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::fake::FakeProbe;

    fn run(sample: &str, root: &str, exit_ok: bool) -> Vec<AgentEvent> {
        let mut p = CodexParser::new(PathBuf::from(root));
        let mut ev: Vec<AgentEvent> = sample.lines().flat_map(|l| p.line(l)).collect();
        ev.extend(p.finish(exit_ok, ""));
        ev
    }

    #[test]
    fn captured_logged_out_run_is_one_auth_error() {
        let ev = run(include_str!("../testdata/codex_auth.jsonl"), "/tmp/codexrun", false);
        assert!(matches!(&ev[0], AgentEvent::Started { session_id: Some(_), .. }));
        let errors: Vec<_> = ev.iter().filter(|e| matches!(e, AgentEvent::Error { .. })).collect();
        assert_eq!(errors.len(), 1, "retries are notices: {ev:#?}");
        assert!(matches!(errors[0], AgentEvent::Error { error: ErrorKind::Auth, .. }));
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: false, .. }));
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Done { .. })).count(), 1);
    }

    #[test]
    fn ok_run_tools_files_usage() {
        let ev = run(include_str!("../testdata/codex_ok.jsonl"), "/tmp/codexrun", true);
        let uses: Vec<_> = ev.iter().filter_map(|e| if let AgentEvent::ToolUse { name, .. } = e { Some(name.as_str()) } else { None }).collect();
        assert_eq!(uses, ["shell", "mcp__makers-notebook__notes_search", "edit"]);
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::ToolResult { ok: true, .. })).count(), 3);
        assert!(ev.contains(&AgentEvent::FileEdit { path: "src/main.rs".into() }));
        assert!(ev.contains(&AgentEvent::FileEdit { path: "src/new.rs".into() }));
        assert!(ev.contains(&AgentEvent::Usage { input_tokens: 24763, output_tokens: 122, cost_usd: None }));
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: true, summary, turns: 1, .. } if summary.starts_with("Renamed")));
    }

    #[test]
    fn hostile_lines() {
        let mut p = CodexParser::new(PathBuf::from("/w"));
        for l in ["{", "[]", "1", r#"{"type":"item.completed"}"#, r#"{"type":"item.completed","item":"x"}"#, r#"{"type":"turn.failed"}"#] {
            let _ = p.line(l);
        }
        let ev = p.line(r#"{"type":"item.completed","item":{"id":"i","type":"file_change","changes":[{"path":"/etc/shadow","kind":"update"}],"status":"completed"}}"#);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::FileEdit { .. })));
        let mut p = CodexParser::new(PathBuf::new());
        let ev = p.line(r#"{"type":"turn.failed","error":{"message":"You've hit your usage limit. Try again in 2h"}}"#);
        assert!(matches!(&ev[0], AgentEvent::Error { error: ErrorKind::Quota, retry_after_ms: Some(7_200_000), .. }));
    }

    #[test]
    fn argv_is_safe() {
        let req = RunRequest::new("--dangerously-bypass-approvals-and-sandbox", "/p", RunMode::ReadOnly);
        let Launch::Process(inv) = Codex.launch(&req).unwrap() else { panic!() };
        assert_eq!(inv.args, ["exec", "--json", "--color", "never", "--sandbox", "read-only", "-"]);
        assert_eq!(inv.stdin.as_deref(), Some("--dangerously-bypass-approvals-and-sandbox"));
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.bridge = Some(McpBridge { command: "/opt/mn \"x\"".into(), args: vec!["--endpoint".into(), "/d/e f.json".into()] });
        req.model = Some("gpt-5-codex".into());
        req.resume = Some("0199a213-81c0-7800-8aa1-bbab2a035a53".into());
        let Launch::Process(inv) = Codex.launch(&req).unwrap() else { panic!() };
        assert!(inv.args.windows(2).any(|w| w == ["--sandbox", "workspace-write"]));
        assert!(inv.args.contains(&r#"mcp_servers.makers-notebook.command="/opt/mn \"x\"""#.to_string()));
        assert!(inv.args.contains(&r#"mcp_servers.makers-notebook.args=["--endpoint","/d/e f.json"]"#.to_string()));
        assert_eq!(&inv.args[inv.args.len() - 3..], ["resume", "0199a213-81c0-7800-8aa1-bbab2a035a53", "-"]);
        assert!(!inv.args.iter().any(|a| a.contains("dangerously")));
        req.resume = Some("--last".into());
        assert!(Codex.launch(&req).is_err());
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.approval = Approval::Unrestricted { confirmed: true };
        let Launch::Process(inv) = Codex.launch(&req).unwrap() else { panic!() };
        assert!(inv.unrestricted && inv.args.contains(&"--dangerously-bypass-approvals-and-sandbox".into()) && !inv.args.contains(&"--sandbox".into()));
    }

    #[test]
    fn detect_states() {
        let p = FakeProbe::default().with("codex").answer("codex --version", true, "codex-cli 0.170.0\n", "").answer("codex login status", false, "Not logged in\n", "");
        let d = Codex.detect(&p);
        assert_eq!((d.version.as_deref(), d.logged_in), (Some("0.170.0"), Some(false)));
        assert!(!d.usable());
        let p = FakeProbe::default().with("codex").answer("codex --version", true, "codex-cli 0.170.0\n", "").answer("codex login status", true, "", "Logged in using an API key - sk-proj-***abc\n");
        let d = Codex.detect(&p);
        assert_eq!(d.auth_method.as_deref(), Some("API key"));
        assert!(d.usable());
        assert!(!format!("{d:?}").contains("sk-"), "the key never reaches the roster");
        assert!(!Codex.detect(&FakeProbe::default()).installed);
    }
}
