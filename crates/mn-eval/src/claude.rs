//! Cloud small tier: Claude Haiku through the `claude` CLI (`claude -p`).
//!
//! The CLI runs in the task's work copy with only file tools (no Bash), the
//! app's core system prompt and a per-task budget. Cost and tokens come from
//! the CLI's own `result` line.

use crate::check::{ToolCall, Transcript};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Claude Code tools that stand in for the app's tools a task offers.
pub fn tools_for(app_tools: &[String]) -> Vec<&'static str> {
    let mut out = Vec::new();
    let read = ["read_file_lines", "search_project", "file_outline", "project_overview", "list_notes", "list_tasks", "cad_info", "circuit_summary", "note_backlinks"];
    let write = ["edit_file", "write_file", "insert_at_line", "append_to_file", "cad_set_parameter", "complete_task", "add_task"];
    if app_tools.iter().any(|t| read.contains(&t.as_str()) || write.contains(&t.as_str())) {
        out.extend(["Read", "Glob", "Grep"]);
    }
    if app_tools.iter().any(|t| write.contains(&t.as_str())) {
        out.extend(["Edit", "Write"]);
    }
    out
}

/// Environment variables of an enclosing Claude Code session, removed so the
/// child is a plain, separate CLI run.
pub const PARENT_ENV: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_EFFORT",
];

/// The argument list (without the program name).
pub fn args(model: &str, system: &str, prompt: &str, tools: &[&str], budget_usd: f64) -> Vec<String> {
    vec![
        "-p".into(),
        "--model".into(),
        model.into(),
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--tools".into(),
        tools.join(","),
        "--permission-mode".into(),
        "acceptEdits".into(),
        "--setting-sources".into(),
        "".into(),
        "--strict-mcp-config".into(),
        "--no-session-persistence".into(),
        "--max-budget-usd".into(),
        format!("{budget_usd:.4}"),
        "--system-prompt".into(),
        system.into(),
        "--".into(),
        prompt.into(),
    ]
}

/// Parse `stream-json` output into a transcript (answer, tool calls, cost).
pub fn parse_stream(out: &str) -> Transcript {
    let mut t = Transcript::default();
    let mut last_text = String::new();
    let mut got_result = false;
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("assistant") => {
                for c in v["message"]["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("tool_use") => t.tool_calls.push(ToolCall { name: c["name"].as_str().unwrap_or("").into(), ok: true }),
                        Some("text") => last_text = c["text"].as_str().unwrap_or("").into(),
                        _ => {}
                    }
                }
            }
            Some("result") => {
                got_result = true;
                t.cost_usd = v["total_cost_usd"].as_f64().unwrap_or(0.0);
                let u = &v["usage"];
                t.input_tokens = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"].iter().map(|k| u[k].as_u64().unwrap_or(0)).sum();
                t.output_tokens = u["output_tokens"].as_u64().unwrap_or(0);
                t.ms = v["duration_ms"].as_u64().unwrap_or(0);
                t.answer = v["result"].as_str().map(str::to_string).unwrap_or_else(|| last_text.clone());
                if v["is_error"].as_bool() == Some(true) {
                    let sub = v["subtype"].as_str().unwrap_or("error");
                    t.error = Some(format!("claude CLI: {sub}"));
                }
            }
            _ => {}
        }
    }
    if !got_result {
        t.answer = last_text;
        t.error = Some("claude CLI: no result line".into());
    }
    t
}

/// The CLI is on PATH and answers `--version`.
pub fn available() -> Result<(), String> {
    match Command::new("claude").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(s) if s.success() => Ok(()),
        _ => Err("the claude CLI is not installed".into()),
    }
}

/// Run one task in `workdir`. Blocks until done or `timeout`.
pub fn run(model: &str, system: &str, prompt: &str, app_tools: &[String], budget_usd: f64, workdir: &Path, timeout: Duration) -> Transcript {
    let tools = tools_for(app_tools);
    let mut cmd = Command::new("claude");
    cmd.args(args(model, system, prompt, &tools, budget_usd)).current_dir(workdir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for k in PARENT_ENV {
        cmd.env_remove(k);
    }
    let started = Instant::now();
    let out = match crate::proc::run_with_timeout(cmd, timeout) {
        Ok(o) => o,
        Err(e) => return Transcript { error: Some(e), ms: started.elapsed().as_millis() as u64, ..Default::default() },
    };
    let mut t = parse_stream(&out.stdout);
    if t.ms == 0 {
        t.ms = started.elapsed().as_millis() as u64;
    }
    if t.error.is_some() && !out.stderr.trim().is_empty() {
        t.error = Some(format!("{} ({})", t.error.unwrap(), out.stderr.trim().chars().take(200).collect::<String>()));
    }
    t
}
