//! Cloud fast tier: Gemini Flash through the Antigravity CLI (`agy -p`).
//!
//! Free tier: when the quota is out, the run is recorded as
//! "skipped: quota" and the rest of the suite for this model is skipped.
//! Output is `stream-json`, so tool calls are recorded. Headless mode denies
//! any shell command without an allow rule; only read-only commands are
//! allowed ([`ALLOWED_COMMANDS`]). The terminal tool itself cannot be switched
//! off, so tasks marked `hardware_risk` are skipped for it.

use crate::check::Transcript;
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_MODEL: &str = "gemini-3.8-flash-low";

/// Shell commands agy may run without asking (matched on the command name).
pub const ALLOWED_COMMANDS: &[&str] = &["grep", "rg", "cat", "ls", "head", "tail", "wc", "find"];

/// `--settings` JSON: the allow rules above, nothing else.
pub fn settings_json() -> String {
    let rules: Vec<String> = ALLOWED_COMMANDS.iter().map(|c| format!("command({c})")).collect();
    serde_json::json!({ "permissions": { "allow": rules } }).to_string()
}

pub fn args(model: &str, prompt: &str, timeout: Duration) -> Vec<String> {
    vec![
        "-p".into(),
        prompt.into(),
        "--model".into(),
        model.into(),
        "--output-format".into(),
        "stream-json".into(),
        "--print-timeout".into(),
        format!("{}s", timeout.as_secs()),
        "--mode".into(),
        "accept-edits".into(),
        "--sandbox".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        settings_json(),
    ]
}

/// The CLI says the free quota is used up.
pub fn is_quota_error(text: &str) -> bool {
    Regex::new(r"(?i)quota|resource[_ ]exhausted|\b429\b|rate.?limit|exceeded your|out of credits").unwrap().is_match(text)
}

/// Parse `--output-format stream-json` (one JSON event per line).
pub fn parse(stdout: &str, stderr: &str) -> Transcript {
    let mut t = Transcript::default();
    let mut result: Option<Value> = None;
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
        match v["event"].as_str() {
            Some("step_update") => {
                let su = &v["step_update"];
                if su["step_type"] == "tool" && su["state"] == "ACTIVE" {
                    let name = su["tool_name"].as_str().unwrap_or("").to_string();
                    t.tool_calls.push(crate::check::ToolCall { name, ok: true });
                }
            }
            Some("result") => result = Some(v["result"].clone()),
            _ => {}
        }
    }
    match result {
        Some(v) if v["status"].as_str() == Some("SUCCESS") => {
            t.answer = v["response"].as_str().unwrap_or("").trim().to_string();
            let u = &v["usage"];
            t.input_tokens = u["input_tokens"].as_u64().unwrap_or(0);
            t.output_tokens = u["output_tokens"].as_u64().unwrap_or(0) + u["thinking_tokens"].as_u64().unwrap_or(0);
            t.ms = (v["duration_seconds"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            let denied: Vec<String> = v["denied_actions"].as_array().into_iter().flatten().map(|d| format!("{} ({})", d["action"].as_str().unwrap_or("?"), d["display_name"].as_str().unwrap_or("?"))).collect();
            if !denied.is_empty() {
                for c in t.tool_calls.iter_mut().rev().take(1) {
                    c.ok = false;
                }
                if t.answer.is_empty() {
                    t.error = Some(format!("agy: no answer; denied: {}", denied.join(", ")));
                }
            }
        }
        other => {
            let all = format!("{stdout}\n{stderr}");
            if is_quota_error(&all) {
                t.skipped = Some("quota".into());
            } else {
                let msg = other.and_then(|v| v["error"].as_str().map(str::to_string).or_else(|| v["status"].as_str().map(str::to_string))).unwrap_or_else(|| all.trim().chars().take(200).collect());
                t.error = Some(format!("agy: {msg}"));
            }
        }
    }
    t
}

pub fn available() -> Result<(), String> {
    match Command::new("agy").arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(_) => Ok(()),
        Err(_) => Err("the Antigravity CLI (agy) is not installed".into()),
    }
}

pub fn run(model: &str, prompt: &str, workdir: &Path, timeout: Duration) -> Transcript {
    let mut cmd = Command::new("agy");
    cmd.args(args(model, prompt, timeout)).current_dir(workdir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    match crate::proc::run_with_timeout(cmd, timeout + Duration::from_secs(15)) {
        Ok(o) => {
            let mut t = parse(&o.stdout, &o.stderr);
            if t.ms == 0 {
                t.ms = started.elapsed().as_millis() as u64;
            }
            t
        }
        Err(e) => Transcript { error: Some(format!("agy: {e}")), ms: started.elapsed().as_millis() as u64, ..Default::default() },
    }
}
