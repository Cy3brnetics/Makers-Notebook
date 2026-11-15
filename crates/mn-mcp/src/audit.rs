//! Append-only audit trail: `.maker/ai/tool_audit.jsonl`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditRecord {
    pub ts_ms: u64,
    pub tool: String,
    pub origin: String,
    pub device: Option<String>,
    pub args: String,
    /// allowed | approved | approval_denied | refused | invalid_args | unknown_tool
    pub decision: String,
    /// ok | error | pending | not_run
    pub status: String,
    pub detail: Option<String>,
}

pub fn path(root: &Path) -> PathBuf {
    root.join(".maker").join("ai").join("tool_audit.jsonl")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Short single-line rendering of arguments for the log.
pub fn summarize(args: &Value) -> String {
    let s = args.to_string();
    if s.chars().count() > 200 {
        format!("{}...", s.chars().take(200).collect::<String>())
    } else {
        s
    }
}

pub fn append(root: &Path, rec: &AuditRecord) -> std::io::Result<()> {
    let p = path(root);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p)?;
    let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
    line.push('\n');
    f.write_all(line.as_bytes())
}

/// Newest `limit` records, oldest first. Unparseable lines are skipped.
pub fn read(root: &Path, limit: usize) -> Vec<AuditRecord> {
    let Ok(text) = std::fs::read_to_string(path(root)) else {
        return Vec::new();
    };
    let mut v: Vec<AuditRecord> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    if v.len() > limit {
        v.drain(..v.len() - limit);
    }
    v
}
