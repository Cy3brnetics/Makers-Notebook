//! The `claude` command line for one headless run, and where to find the CLI.
//!
//! The prompt is never an argument: it is written to the child's stdin, so it
//! cannot be mistaken for a flag and cannot be swallowed by the variadic
//! `--allowedTools`.

use serde_json::json;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Name of the app's MCP bridge inside a run (`mcp__makers-notebook__*`).
pub const MCP_SERVER: &str = "makers-notebook";
/// Gateway tool that answers Claude Code's permission requests.
pub const PROMPT_TOOL: &str = "approve_agent_action";

/// Tools that only read. Always allowed.
pub const READ_TOOLS: [&str; 4] = ["Read", "Glob", "Grep", "LS"];

/// Shell commands allowed without asking in a fresh project. The user edits
/// this list per project in the Claude Code column.
pub const DEFAULT_ALLOW: [&str; 5] =
    ["Bash(npm run check:*)", "Bash(npx svelte-check:*)", "Bash(npx vitest:*)", "Bash(cargo check:*)", "Bash(cargo test:*)"];

pub const MAX_ALLOW: usize = 64;

/// How to start the app's MCP bridge (`mn-mcp-server --endpoint FILE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBridge {
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunOptions {
    /// Session id to continue (`--resume`).
    pub resume: Option<String>,
    pub model: Option<String>,
    pub max_turns: Option<u32>,
    /// Stop when the run has cost this much (`--max-budget-usd`).
    pub max_usd: Option<f64>,
    /// Use only the app's bridge, not the MCP servers and connectors of the
    /// user's Claude account or of the project (`--strict-mcp-config`).
    pub strict_mcp: bool,
    /// Extra settings for this run: a file, or inline JSON (`--settings`).
    /// Carries the privacy firewall's deny rules (`firewall.rs`).
    pub settings: Option<String>,
    /// Extra permission rules, usually `Bash(<command>:*)`.
    pub allow: Vec<String>,
    /// Present when the bridge binary and the app's endpoint file exist.
    pub bridge: Option<McpBridge>,
    /// Send everything not allowed above to the app's approval prompt
    /// (needs `bridge`). Otherwise such requests are denied by Claude Code.
    pub ask: bool,
}

impl RunOptions {
    /// True when permission requests reach the app's approval prompt.
    pub fn asks(&self) -> bool {
        self.ask && self.bridge.is_some()
    }
}

/// Full name of the permission tool as Claude Code sees it.
pub fn prompt_tool_name() -> String {
    format!("mcp__{MCP_SERVER}__{PROMPT_TOOL}")
}

/// A session id is a UUID today; accept any short id that cannot be a flag.
pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A model alias or full name (`sonnet`, `claude-…`, `opus[1m]`).
pub fn valid_model(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:[]@/".contains(c))
}

/// A permission rule: `Tool` or `Tool(specifier)`. Never something the CLI
/// would read as a flag, and nothing with control characters.
pub fn valid_rule(s: &str) -> bool {
    let Some(first) = s.chars().next() else { return false };
    if !first.is_ascii_alphabetic() || s.len() > 200 || s.chars().any(char::is_control) {
        return false;
    }
    match s.find('(') {
        None => s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        Some(i) => s.ends_with(')') && i + 2 < s.len() && s[..i].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
    }
}

/// Trim, drop invalid and duplicate rules, keep order. Returns the kept
/// rules and the rejected entries (for the UI to show).
pub fn clean_allow<S: AsRef<str>>(list: &[S]) -> (Vec<String>, Vec<String>) {
    let mut keep: Vec<String> = Vec::new();
    let mut bad = Vec::new();
    for raw in list {
        let s = raw.as_ref().trim();
        if s.is_empty() {
            continue;
        }
        if !valid_rule(s) || keep.len() >= MAX_ALLOW {
            bad.push(s.to_string());
        } else if !keep.iter().any(|k| k == s) {
            keep.push(s.to_string());
        }
    }
    (keep, bad)
}

/// The `--mcp-config` value: the app's bridge as the one extra server.
pub fn mcp_config_json(bridge: &McpBridge) -> String {
    json!({ "mcpServers": { MCP_SERVER: { "type": "stdio", "command": bridge.command, "args": bridge.args } } }).to_string()
}

/// Arguments after the program name. Fails on anything that could turn into
/// a flag (resume id, model, rules).
pub fn build_args(o: &RunOptions) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "acceptEdits"].map(String::from).to_vec();
    if let Some(id) = &o.resume {
        if !valid_session_id(id) {
            return Err(format!("not a session id: {id:?}"));
        }
        a.extend(["--resume".into(), id.clone()]);
    }
    if let Some(m) = &o.model {
        if !valid_model(m) {
            return Err(format!("not a model name: {m:?}"));
        }
        a.extend(["--model".into(), m.clone()]);
    }
    if let Some(n) = o.max_turns {
        a.extend(["--max-turns".into(), n.clamp(1, 500).to_string()]);
    }
    if let Some(usd) = o.max_usd {
        if !usd.is_finite() || usd <= 0.0 {
            return Err(format!("not a cost limit: {usd}"));
        }
        // The CLI takes dollars; less than a cent would read as "nothing".
        a.extend(["--max-budget-usd".into(), format!("{:.2}", usd.max(0.01))]);
    }
    if let Some(s) = &o.settings {
        if s.is_empty() || s.starts_with('-') || s.chars().any(char::is_control) {
            return Err("not a settings file or JSON".into());
        }
        a.extend(["--settings".into(), s.clone()]);
    }
    if o.strict_mcp {
        a.push("--strict-mcp-config".into());
    }
    if let Some(b) = &o.bridge {
        a.extend(["--mcp-config".into(), mcp_config_json(b)]);
        if o.ask {
            a.extend(["--permission-prompt-tool".into(), prompt_tool_name()]);
        }
    }
    // Variadic, so it goes last.
    a.push("--allowedTools".into());
    a.extend(READ_TOOLS.map(String::from));
    if o.bridge.is_some() {
        // The app's own tools: read-only ones run, state-changing ones ask in
        // the gateway. Without this every one of them would ask twice.
        a.push(format!("mcp__{MCP_SERVER}"));
    }
    let (allow, bad) = clean_allow(&o.allow);
    if let Some(b) = bad.first() {
        return Err(format!("not a permission rule: {b:?}"));
    }
    a.extend(allow);
    Ok(a)
}

/// Where `claude` may be: every `PATH` entry, then the usual install places
/// (a desktop launcher often has a shorter `PATH` than the user's shell).
pub fn candidates(path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    let mut dirs: Vec<PathBuf> = path_var.map(|p| std::env::split_paths(p).filter(|d| !d.as_os_str().is_empty()).collect()).unwrap_or_default();
    if let Some(h) = home {
        dirs.extend([h.join(".local/bin"), h.join(".claude/local"), h.join(".npm-global/bin")]);
    }
    if cfg!(unix) {
        dirs.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/opt/homebrew/bin")]);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        for n in names {
            let p = d.join(n);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// `2.1.326 (Claude Code)` -> `2.1.326`.
pub fn parse_version(out: &str) -> Option<String> {
    let w = out.split_whitespace().next()?;
    (w.chars().next()?.is_ascii_digit() && w.contains('.')).then(|| w.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> McpBridge {
        McpBridge { command: "/opt/mn/mn-mcp-server".into(), args: vec!["--endpoint".into(), "/data/mcp endpoint.json".into()] }
    }

    #[test]
    fn default_run_allows_edits_reads_and_listed_commands_only() {
        let o = RunOptions { allow: DEFAULT_ALLOW.map(String::from).to_vec(), ..Default::default() };
        assert_eq!(
            build_args(&o).unwrap(),
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "Read",
                "Glob",
                "Grep",
                "LS",
                "Bash(npm run check:*)",
                "Bash(npx svelte-check:*)",
                "Bash(npx vitest:*)",
                "Bash(cargo check:*)",
                "Bash(cargo test:*)"
            ]
        );
        assert!(!o.asks());
    }

    #[test]
    fn bridge_adds_mcp_config_prompt_tool_and_server_allow() {
        let o = RunOptions { resume: Some("b962aa11-afee-4f1a-8b56-e84e26441235".into()), model: Some("sonnet".into()), max_turns: Some(30), bridge: Some(bridge()), ask: true, ..Default::default() };
        let a = build_args(&o).unwrap();
        let at = |flag: &str| a.iter().position(|x| x == flag).unwrap_or_else(|| panic!("{flag} missing in {a:?}"));
        assert_eq!(a[at("--resume") + 1], "b962aa11-afee-4f1a-8b56-e84e26441235");
        assert_eq!(a[at("--model") + 1], "sonnet");
        assert_eq!(a[at("--max-turns") + 1], "30");
        assert_eq!(a[at("--permission-prompt-tool") + 1], "mcp__makers-notebook__approve_agent_action");
        let cfg: serde_json::Value = serde_json::from_str(&a[at("--mcp-config") + 1]).unwrap();
        assert_eq!(cfg["mcpServers"]["makers-notebook"]["command"], "/opt/mn/mn-mcp-server");
        assert_eq!(cfg["mcpServers"]["makers-notebook"]["args"][1], "/data/mcp endpoint.json");
        // The variadic flag is last and everything after it is a rule.
        let tools = &a[at("--allowedTools") + 1..];
        assert_eq!(tools, ["Read", "Glob", "Grep", "LS", "mcp__makers-notebook"]);
        assert!(o.asks());
    }

    #[test]
    fn bridge_without_ask_has_no_prompt_tool() {
        let a = build_args(&RunOptions { bridge: Some(bridge()), ask: false, ..Default::default() }).unwrap();
        assert!(a.contains(&"--mcp-config".to_string()));
        assert!(!a.contains(&"--permission-prompt-tool".to_string()));
        // Asking needs the bridge.
        let o = RunOptions { ask: true, ..Default::default() };
        assert!(!o.asks());
        assert!(!build_args(&o).unwrap().contains(&"--permission-prompt-tool".to_string()));
    }

    #[test]
    fn nothing_user_supplied_can_become_a_flag() {
        for resume in ["--dangerously-skip-permissions", "", "a b", "x;y"] {
            assert!(build_args(&RunOptions { resume: Some(resume.into()), ..Default::default() }).is_err(), "{resume}");
        }
        for model in ["--bare", "", "son net"] {
            assert!(build_args(&RunOptions { model: Some(model.into()), ..Default::default() }).is_err(), "{model}");
        }
        for rule in ["--dangerously-skip-permissions", "-p", "Bash(", "(x)", "Bash()", "Ba sh", "Bash(ls)\n--bare"] {
            assert!(build_args(&RunOptions { allow: vec![rule.into()], ..Default::default() }).is_err(), "{rule}");
        }
        // No flag is ever the permission bypass.
        let a = build_args(&RunOptions { allow: vec!["Bash(git status:*)".into()], bridge: Some(bridge()), ask: true, ..Default::default() }).unwrap();
        assert!(!a.iter().any(|x| x.contains("skip-permissions") || x == "bypassPermissions"));
    }

    #[test]
    fn clean_allow_trims_dedupes_and_reports_rejects() {
        let (keep, bad) = clean_allow(&["  Bash(cargo check:*) ", "", "Bash(cargo check:*)", "WebFetch(domain:docs.rs)", "mcp__github__get_issue", "--x", "Bash(npm test)"]);
        assert_eq!(keep, ["Bash(cargo check:*)", "WebFetch(domain:docs.rs)", "mcp__github__get_issue", "Bash(npm test)"]);
        assert_eq!(bad, ["--x"]);
        assert!(DEFAULT_ALLOW.iter().all(|r| valid_rule(r)));
    }

    #[test]
    fn guardrail_flags_limits_settings_and_strict_mcp() {
        let o = RunOptions {
            max_turns: Some(40),
            max_usd: Some(1.5),
            strict_mcp: true,
            settings: Some("/data/claude/abc.run-settings.json".into()),
            bridge: Some(bridge()),
            ask: true,
            ..Default::default()
        };
        let a = build_args(&o).unwrap();
        let at = |flag: &str| a.iter().position(|x| x == flag).unwrap_or_else(|| panic!("{flag} missing in {a:?}"));
        assert_eq!(a[at("--max-turns") + 1], "40");
        assert_eq!(a[at("--max-budget-usd") + 1], "1.50");
        assert_eq!(a[at("--settings") + 1], "/data/claude/abc.run-settings.json");
        // Every flag sits before the variadic allow-list, which would swallow it.
        assert!(at("--strict-mcp-config") < at("--allowedTools") && at("--settings") < at("--allowedTools") && at("--mcp-config") < at("--allowedTools"));
        // Off by default in the builder; the runner's settings turn it on.
        let plain = build_args(&RunOptions::default()).unwrap();
        assert!(!plain.iter().any(|x| x == "--strict-mcp-config" || x == "--settings" || x == "--max-budget-usd"));
        // Inline JSON is one argument.
        let inline = build_args(&RunOptions { settings: Some(r#"{"permissions":{"deny":["Read(./**/.env*)"]}}"#.into()), ..Default::default() }).unwrap();
        assert!(inline.contains(&r#"{"permissions":{"deny":["Read(./**/.env*)"]}}"#.to_string()));
        assert_eq!(build_args(&RunOptions { max_usd: Some(0.001), ..Default::default() }).unwrap()[7], "0.01");
        for bad in [f64::NAN, 0.0, -1.0, f64::INFINITY] {
            assert!(build_args(&RunOptions { max_usd: Some(bad), ..Default::default() }).is_err(), "{bad}");
        }
        for bad in ["", "--dangerously-skip-permissions", "a\nb"] {
            assert!(build_args(&RunOptions { settings: Some(bad.into()), ..Default::default() }).is_err(), "{bad}");
        }
    }

    #[test]
    fn max_turns_is_clamped() {
        let a = build_args(&RunOptions { max_turns: Some(0), ..Default::default() }).unwrap();
        assert_eq!(a[a.iter().position(|x| x == "--max-turns").unwrap() + 1], "1");
    }

    #[cfg(unix)]
    #[test]
    fn candidates_cover_path_then_install_locations() {
        let c = candidates(Some(OsStr::new("/usr/bin::/home/u/.local/bin")), Some(Path::new("/home/u")));
        assert_eq!(c[0], PathBuf::from("/usr/bin/claude"));
        assert_eq!(c[1], PathBuf::from("/home/u/.local/bin/claude"));
        assert!(c.contains(&PathBuf::from("/home/u/.claude/local/claude")));
        assert!(c.contains(&PathBuf::from("/usr/local/bin/claude")));
        assert_eq!(c.iter().filter(|p| p.as_path() == Path::new("/home/u/.local/bin/claude")).count(), 1);
        assert!(!candidates(None, None).is_empty());
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("2.1.326 (Claude Code)\n").as_deref(), Some("2.1.326"));
        assert_eq!(parse_version("command not found"), None);
        assert_eq!(parse_version(""), None);
    }
}
