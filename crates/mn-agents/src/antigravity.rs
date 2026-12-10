//! Antigravity (`agy`, Google's agent CLI) in print mode with stream-json.
//!
//! Observed with agy 1.5.11 (`testdata/agy_ok.jsonl`): one JSON object per
//! line, `{"event":"init"|"step_update"|"result", …}`. Steps have a
//! `step_type` (`user_input`, `agent_response`, `tool`), a `state` (`ACTIVE`,
//! `DONE`, `ERROR`) and, for responses, a `text_delta`; usage rides on the
//! last response step and on the result. Tool steps were not observed, so
//! their field names are read conservatively from several candidates.
//!
//! The prompt is passed as one `--print=<prompt>` argument (Go flag syntax:
//! the value can never be read as a flag). agy has no stdin prompt in plain
//! print mode. Slash-command expansion is turned off so a brief that starts
//! with `/` stays text.

use crate::backend::*;
use crate::detect::{base, Detection, Probe, QuotaState};
use crate::event::{clip, one_line, AgentEvent, ErrorKind, RunState, StreamParser, MAX_TEXT};
use mn_workflow::delegate::AgentClass;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Antigravity;

pub const INSTALL_HINT: &str = "Install the Antigravity CLI, then run `agy` once in a terminal to log in with your Google account.";
/// Linux limits one argument to 128 KiB; stay well under it.
pub const MAX_PROMPT_BYTES: usize = 120_000;
pub const DEFAULT_MODEL: &str = "gemini-4-argon-high";

/// Tools that write the file named in their arguments.
const EDIT_TOOLS: [&str; 6] = ["write_to_file", "replace_file_content", "multi_replace_file_content", "sed_file", "notebook_edit", "edit_file"];
const PATH_KEYS: [&str; 6] = ["TargetFile", "AbsolutePath", "file_path", "FilePath", "path", "target_file"];

impl AgentBackend for Antigravity {
    fn kind(&self) -> AgentKind {
        AgentKind::Antigravity
    }

    fn info(&self) -> BackendInfo {
        BackendInfo {
            kind: AgentKind::Antigravity,
            label: "Antigravity".into(),
            program: "agy".into(),
            vendor: Vendor::Google,
            class: AgentClass::Cloud,
            caps: Capabilities {
                can_edit_files: true,
                can_run_shell: true,
                mcp: McpSupport::GlobalConfig,
                cost: CostModel::FreeTier,
                sandboxes: vec!["terminal sandbox (--sandbox)".into()],
                approval_modes: vec!["plan".into(), "accept-edits".into()],
                context_tokens: Some(1_000_000),
                routes_approvals: false,
                vision: true,
                resumable: true,
            },
            models: [DEFAULT_MODEL, "gemini-4-neon-high", "gemini-3.8-flash-medium", "claude-sonnet-5-5-medium", "gpt-oss-120b-medium"].map(String::from).to_vec(),
            notes: vec![
                "Free personal quota; when it runs out agy reports RESOURCE_EXHAUSTED with the reset time.".into(),
                "Permission requests cannot reach the app's prompt in print mode: runs use plan or accept-edits with the terminal sandbox.".into(),
                "The app's tools reach agy only if you add the bridge once (`agy mcp add`, offered on the roster card).".into(),
            ],
        }
    }

    fn detect(&self, probe: &dyn Probe) -> Detection {
        let (mut d, exe) = base(probe, "agy", INSTALL_HINT);
        let Some(exe) = exe else { return d };
        if d.version.is_none() {
            return d;
        }
        match probe.run(&exe, &["models"]) {
            Ok(o) => {
                let (logged, models, problem) = parse_models(&format!("{}\n{}", o.stdout, o.stderr), o.ok);
                d.logged_in = logged;
                d.models = models;
                if problem.is_some() {
                    d.problem = problem;
                }
            }
            Err(e) => d.problem = Some(e),
        }
        d.auth_method = d.logged_in.filter(|l| *l).map(|_| "Google account".into());
        d.quota = QuotaState::Unknown;
        d
    }

    fn launch(&self, req: &RunRequest) -> Result<Launch, String> {
        let unrestricted = req.unrestricted()?;
        if req.prompt.trim().is_empty() {
            return Err("nothing to send".into());
        }
        if req.prompt.len() > MAX_PROMPT_BYTES || req.prompt.contains('\0') {
            return Err(format!("the brief is too long for Antigravity ({} KB, at most {} KB)", req.prompt.len() / 1000, MAX_PROMPT_BYTES / 1000));
        }
        let mut a = vec![format!("--print={}", req.prompt), "--output-format".into(), "stream-json".into(), "--disable-slash-commands".into()];
        a.extend(["--mode".into(), if req.mode == RunMode::ReadOnly { "plan" } else { "accept-edits" }.into()]);
        if let Some(m) = &req.model {
            if !valid_model(m) {
                return Err(format!("not a model name: {m:?}"));
            }
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(c) = &req.resume {
            if !mn_claude::args::valid_session_id(c) {
                return Err(format!("not a conversation id: {c:?}"));
            }
            a.extend(["--conversation".into(), c.clone()]);
        }
        if let Some(t) = req.timeout_secs {
            a.extend(["--print-timeout".into(), format!("{}s", t.clamp(10, 24 * 3600))]);
        }
        let mut warnings = vec!["Antigravity cannot ask the app before acting; it runs in its own plan/accept-edits mode.".to_string()];
        if unrestricted {
            a.push("--dangerously-skip-permissions".into());
            warnings.push("Unrestricted: Antigravity will approve every tool request itself.".into());
        } else {
            a.push("--sandbox".into());
        }
        if req.bridge.is_some() {
            warnings.push("The app's tool bridge is only available to agy after `agy mcp add makers-notebook …` (see the roster card).".into());
        }
        if req.max_usd.is_some() || req.max_turns.is_some() {
            warnings.push("agy has no turn or cost limit flag; the app stops the run when its time limit passes.".into());
        }
        Ok(Launch::Process(Invocation { program: "agy".into(), args: a, stdin: None, cwd: req.cwd.clone(), env: Vec::new(), warnings, unrestricted }))
    }

    fn parser(&self, root: &Path) -> Box<dyn StreamParser> {
        Box::new(AgyParser::new(root.to_path_buf()))
    }
}

/// Arguments for the one-time, user-confirmed `agy mcp add` that gives agy
/// the app's tools (through the same gateway as every other agent).
pub fn mcp_add_args(bridge: &McpBridge) -> Vec<String> {
    let mut a = vec!["mcp".to_string(), "add".into(), mn_claude::args::MCP_SERVER.into(), "--".into(), bridge.command.clone()];
    a.extend(bridge.args.iter().cloned());
    a
}

/// `agy models` → (logged in?, model ids, problem). Lines are `id<TAB>label`.
pub fn parse_models(out: &str, ok: bool) -> (Option<bool>, Vec<String>, Option<String>) {
    let lower = out.to_ascii_lowercase();
    if lower.contains("not logged in") || lower.contains("please log in") || lower.contains("login required") || lower.contains("sign in") {
        return (Some(false), Vec::new(), Some("Antigravity is not logged in: run `agy` in a terminal and sign in.".into()));
    }
    let models: Vec<String> = out
        .lines()
        .filter_map(|l| l.split('\t').next())
        .map(str::trim)
        .filter(|id| !id.is_empty() && valid_model(id) && id.contains('-') && !id.ends_with("..."))
        .map(str::to_string)
        .collect();
    if models.is_empty() {
        let problem = if ok { None } else { Some(format!("`agy models` failed: {}", one_line(out, 200))) };
        return (None, models, problem);
    }
    (Some(true), models, None)
}

pub struct AgyParser {
    root: PathBuf,
    /// step index → tool name, for steps already announced.
    tools: HashMap<u64, String>,
    usage: Option<(u64, u64)>,
    st: RunState,
}

impl AgyParser {
    pub fn new(root: PathBuf) -> Self {
        Self { root, tools: HashMap::new(), usage: None, st: RunState::default() }
    }

    fn rel(&self, p: &str) -> String {
        if self.root.as_os_str().is_empty() {
            return p.to_string();
        }
        mn_claude::history::rel_path(&self.root, p).unwrap_or_default()
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn usage(v: &Value) -> Option<(u64, u64)> {
    let u = v.get("usage")?;
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    Some((n("input_tokens") + n("cache_read_tokens"), n("output_tokens") + n("thinking_tokens")))
}

fn tool_name(step: &Value) -> String {
    let t = step.get("tool");
    [step.get("tool_name"), t.and_then(|t| t.get("name")), step.get("name"), t.filter(|t| t.is_string())].into_iter().flatten().find_map(Value::as_str).unwrap_or("tool").to_string()
}

fn tool_args(step: &Value) -> Value {
    let t = step.get("tool");
    [step.get("tool_args"), t.and_then(|t| t.get("args")), t.and_then(|t| t.get("arguments")), step.get("args"), step.get("arguments"), step.get("input")].into_iter().flatten().find(|v| v.is_object()).cloned().unwrap_or(Value::Null)
}

fn arg_summary(args: &Value) -> String {
    for k in ["CommandLine", "command", "TargetFile", "AbsolutePath", "file_path", "path", "Url", "url", "Query", "query"] {
        if let Some(v) = args.get(k).and_then(Value::as_str) {
            return one_line(v, 300);
        }
    }
    if args.is_null() {
        String::new()
    } else {
        one_line(&args.to_string(), 300)
    }
}

impl AgyParser {
    fn step(&mut self, step: &Value) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let state = s(step, "state");
        if let Some(u) = usage(step) {
            self.usage = Some(u);
        }
        match s(step, "step_type") {
            "agent_response" => {
                let d = s(step, "text_delta");
                if !d.is_empty() {
                    self.st.add_text(d);
                    out.push(AgentEvent::Text { delta: d.to_string() });
                }
                let th = s(step, "thinking_delta");
                if !th.is_empty() {
                    out.push(AgentEvent::Thinking { delta: th.to_string() });
                }
            }
            "tool" => {
                let idx = step.get("step_index").and_then(Value::as_u64).unwrap_or(u64::MAX);
                let id = format!("step-{idx}");
                let name = self.tools.get(&idx).cloned().unwrap_or_else(|| tool_name(step));
                let args = tool_args(step);
                if let std::collections::hash_map::Entry::Vacant(e) = self.tools.entry(idx) {
                    e.insert(name.clone());
                    out.push(AgentEvent::ToolUse { id: id.clone(), name: name.clone(), summary: arg_summary(&args) });
                }
                if state == "DONE" || state == "ERROR" || state == "CANCELLED" {
                    let ok = state == "DONE";
                    let summary = if ok { one_line(s(step, "output"), 300) } else { one_line(&format!("{}{}", s(step, "error"), s(step, "message")), 300) };
                    out.push(AgentEvent::ToolResult { id, ok, summary });
                    if ok && EDIT_TOOLS.contains(&name.as_str()) {
                        if let Some(p) = PATH_KEYS.iter().find_map(|k| args.get(*k).and_then(Value::as_str)) {
                            let rel = self.rel(p);
                            if !rel.is_empty() {
                                out.push(AgentEvent::FileEdit { path: rel });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        if state == "ERROR" && s(step, "step_type") != "tool" {
            let msg = format!("{}{}", s(step, "error"), s(step, "message"));
            if let Some(f) = crate::quota::classify(&msg) {
                out.push(f.event(&msg));
            }
        }
        out
    }

    fn result(&mut self, r: &Value) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if let Some(u) = usage(r).or(self.usage) {
            out.push(AgentEvent::Usage { input_tokens: u.0, output_tokens: u.1, cost_usd: None });
        }
        let status = s(r, "status");
        let ok = status.eq_ignore_ascii_case("success");
        let response = s(r, "response");
        if !ok {
            let msg = [s(r, "error"), s(r, "message"), response].into_iter().find(|t| !t.trim().is_empty()).unwrap_or("Antigravity reported an error").to_string();
            let f = crate::quota::classify(&msg);
            let kind = f.map_or(if status.eq_ignore_ascii_case("cancelled") { ErrorKind::Other } else { ErrorKind::Crash }, |f| f.kind);
            self.st.error = Some((kind, one_line(&msg, 600)));
            out.push(AgentEvent::Error { error: kind, message: one_line(&msg, 600), retry_after_ms: f.and_then(|f| f.retry_after_ms) });
        }
        self.st.done = true;
        let summary = if ok {
            clip(if response.trim().is_empty() { self.st.text.trim() } else { response.trim() }, MAX_TEXT)
        } else {
            self.st.error.as_ref().map(|e| e.1.clone()).unwrap_or_default()
        };
        let turns = r.get("num_turns").and_then(Value::as_u64).unwrap_or(0) as u32;
        let duration_ms = (r.get("duration_seconds").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0) as u64;
        out.push(AgentEvent::Done { ok, summary, session_id: self.st.session.clone(), turns, duration_ms });
        out
    }
}

impl StreamParser for AgyParser {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            // Print mode writes plain text errors ("…run ended with error…").
            return match crate::quota::classify(line) {
                Some(f) => {
                    self.st.error.get_or_insert((f.kind, one_line(line, 600)));
                    vec![f.event(line)]
                }
                None => vec![AgentEvent::Notice { text: clip(line, 2_000) }],
            };
        };
        if !v.is_object() {
            return Vec::new();
        }
        if let Some(c) = v.get("conversation_id").and_then(Value::as_str) {
            self.st.session.get_or_insert_with(|| c.to_string());
        }
        match s(&v, "event") {
            "init" => {
                let init = v.get("init").cloned().unwrap_or(Value::Null);
                let tools = init.get("tools").and_then(Value::as_array).map_or(0, Vec::len);
                vec![AgentEvent::Started { model: s(&init, "model").to_string(), session_id: self.st.session.clone(), tools }]
            }
            "step_update" => match v.get("step_update") {
                Some(step) if step.is_object() => self.step(step),
                _ => Vec::new(),
            },
            "result" => match v.get("result") {
                Some(r) if r.is_object() => self.result(r),
                _ => Vec::new(),
            },
            "error" => {
                let msg = [s(&v, "message"), s(&v, "error")].concat();
                let f = crate::quota::classify(&msg);
                let kind = f.map_or(ErrorKind::Other, |f| f.kind);
                self.st.error = Some((kind, one_line(&msg, 600)));
                vec![AgentEvent::Error { error: kind, message: one_line(&msg, 600), retry_after_ms: f.and_then(|f| f.retry_after_ms) }]
            }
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

    fn run(sample: &str, root: &str) -> Vec<AgentEvent> {
        let mut p = AgyParser::new(PathBuf::from(root));
        let mut ev: Vec<AgentEvent> = sample.lines().flat_map(|l| p.line(l)).collect();
        ev.extend(p.finish(true, ""));
        ev
    }

    #[test]
    fn captured_ok_run() {
        let ev = run(include_str!("../testdata/agy_ok.jsonl"), "/tmp/agyrun");
        assert_eq!(ev[0], AgentEvent::Started { model: "gemini-3.8-flash-low".into(), session_id: Some("906abf24-6d06-4c42-97fc-fce25a526acf".into()), tools: 60 });
        let text: String = ev.iter().filter_map(|e| if let AgentEvent::Text { delta } = e { Some(delta.as_str()) } else { None }).collect();
        assert_eq!(text, "OK\n");
        assert!(ev.contains(&AgentEvent::Usage { input_tokens: 9974, output_tokens: 1, cost_usd: None }));
        let AgentEvent::Done { ok, summary, session_id, turns, duration_ms } = ev.last().unwrap() else { panic!() };
        assert!(*ok);
        assert_eq!((summary.as_str(), *turns, *duration_ms), ("OK", 1, 1946));
        assert!(session_id.is_some());
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Done { .. })).count(), 1);
    }

    #[test]
    fn tool_steps_pair_and_report_edits() {
        let ev = run(include_str!("../testdata/agy_tool.jsonl"), "/tmp/agyrun");
        let uses: Vec<_> = ev.iter().filter_map(|e| if let AgentEvent::ToolUse { name, summary, .. } = e { Some((name.as_str(), summary.as_str())) } else { None }).collect();
        assert_eq!(uses, [("write_to_file", "/tmp/agyrun/notes/a.md"), ("run_command", "ls notes")]);
        assert!(ev.contains(&AgentEvent::FileEdit { path: "notes/a.md".into() }));
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolResult { ok: false, summary, .. } if summary.contains("denied"))));
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: true, .. }));
    }

    #[test]
    fn quota_text_on_stdout_or_stderr() {
        let mut p = AgyParser::new(PathBuf::new());
        let quota = include_str!("../testdata/agy_quota.txt");
        let ev = p.line(quota.lines().nth(1).unwrap());
        assert!(matches!(&ev[0], AgentEvent::Error { error: ErrorKind::Quota, retry_after_ms: Some(_), .. }));
        let end = p.finish(false, "");
        assert!(matches!(&end[0], AgentEvent::Done { ok: false, summary, .. } if summary.contains("quota")), "{end:?}");
        let mut p = AgyParser::new(PathBuf::new());
        assert!(matches!(&p.stderr(quota.lines().next().unwrap())[0], AgentEvent::Error { error: ErrorKind::Quota, .. }));
        let mut p = AgyParser::new(PathBuf::new());
        let ev = p.line(r#"{"event":"result","result":{"status":"ERROR","error":"RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 2h"}}"#);
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::Error { error: ErrorKind::Quota, retry_after_ms: Some(7_200_000), .. })));
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: false, .. }));
    }

    #[test]
    fn hostile_and_partial_lines() {
        let mut p = AgyParser::new(PathBuf::from("/w"));
        for l in ["{", "[1,2]", "null", "\"x\"", r#"{"event":"step_update"}"#, r#"{"event":"step_update","step_update":5}"#, r#"{"event":"result","result":[]}"#, r#"{"event":"init"}"#] {
            let _ = p.line(l);
        }
        let ev = p.line(r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"write_to_file","tool_args":{"TargetFile":"/etc/passwd"}}}"#);
        assert!(!ev.iter().any(|e| matches!(e, AgentEvent::FileEdit { .. })), "outside the project: not a project edit");
        // Chunked input through the splitter gives the same events.
        let sample = include_str!("../testdata/agy_ok.jsonl");
        let mut sp = crate::event::LineSplitter::default();
        let mut p = AgyParser::new(PathBuf::new());
        let mut ev = Vec::new();
        for c in sample.as_bytes().chunks(7) {
            for l in sp.push(c) {
                ev.extend(p.line(&l));
            }
        }
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: true, .. }));
    }

    #[test]
    fn argv_is_safe() {
        let req = RunRequest::new("--dangerously-skip-permissions /plan", "/p", RunMode::ReadOnly);
        let Launch::Process(inv) = Antigravity.launch(&req).unwrap() else { panic!() };
        assert_eq!(inv.args[0], "--print=--dangerously-skip-permissions /plan", "the prompt is the flag's value, one argument");
        assert!(inv.args.iter().skip(1).all(|a| a != "--dangerously-skip-permissions"));
        assert!(inv.args.contains(&"--sandbox".into()) && inv.args.contains(&"--disable-slash-commands".into()));
        let at = inv.args.iter().position(|a| a == "--mode").unwrap();
        assert_eq!(inv.args[at + 1], "plan");
        assert!(inv.stdin.is_none() && !inv.unrestricted);
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.model = Some("gemini-4-argon-high".into());
        req.timeout_secs = Some(5);
        let Launch::Process(inv) = Antigravity.launch(&req).unwrap() else { panic!() };
        assert_eq!(inv.args[at + 1], "accept-edits");
        assert!(inv.args.windows(2).any(|w| w == ["--print-timeout", "10s"]));
        req.model = Some("-x".into());
        assert!(Antigravity.launch(&req).is_err());
        req.model = None;
        req.resume = Some("--continue".into());
        assert!(Antigravity.launch(&req).is_err());
        assert!(Antigravity.launch(&RunRequest::new("x".repeat(MAX_PROMPT_BYTES + 1), "/p", RunMode::Edit)).is_err());
        assert!(Antigravity.launch(&RunRequest::new("  ", "/p", RunMode::Edit)).is_err());
        let mut req = RunRequest::new("x", "/p", RunMode::Edit);
        req.approval = Approval::Unrestricted { confirmed: true };
        let Launch::Process(inv) = Antigravity.launch(&req).unwrap() else { panic!() };
        assert!(inv.unrestricted && inv.args.contains(&"--dangerously-skip-permissions".into()) && !inv.args.contains(&"--sandbox".into()));
    }

    #[test]
    fn mcp_add_uses_double_dash() {
        let b = McpBridge { command: "/opt/mn-mcp-server".into(), args: vec!["--endpoint".into(), "/d/e.json".into()] };
        assert_eq!(mcp_add_args(&b), ["mcp", "add", "makers-notebook", "--", "/opt/mn-mcp-server", "--endpoint", "/d/e.json"]);
    }

    #[test]
    fn detect_states() {
        assert!(!Antigravity.detect(&FakeProbe::default()).installed);
        let models = "Fetching available models...\ngemini-4-argon-high\tGemini 4 Argon (High)\ngemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n";
        let p = FakeProbe::default().with("agy").answer("agy --version", true, "1.5.11\n", "").answer("agy models", true, models, "");
        let d = Antigravity.detect(&p);
        assert!(d.usable());
        assert_eq!(d.models, ["gemini-4-argon-high", "gemini-3.8-flash-low"]);
        assert_eq!(d.logged_in, Some(true));
        let p = FakeProbe::default().with("agy").answer("agy --version", true, "1.5.11\n", "").answer("agy models", false, "", "Error: not logged in");
        let d = Antigravity.detect(&p);
        assert_eq!(d.logged_in, Some(false));
        assert!(!d.usable() && d.problem.is_some());
        let p = FakeProbe::default().with("agy").answer("agy --version", true, "1.5.11\n", "").fail("agy models", "agy did not answer within 15 s");
        let d = Antigravity.detect(&p);
        assert!(d.logged_in.is_none() && d.problem.is_some());
    }
}
