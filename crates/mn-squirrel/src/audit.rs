//! Per-host action audit log: one JSON object per line in
//! `<app data>/squirrel/audit.jsonl`. Every change Squirrel makes or
//! refuses is recorded (reads are not).

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts: i64,
    pub host: String,
    pub action: String,
    pub target: String,
    /// `ok`, `failed`, `refused`
    pub result: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

pub struct Audit {
    path: PathBuf,
    lock: Mutex<()>,
}

const MAX_BYTES: u64 = 8 << 20;

impl Audit {
    pub fn new(path: PathBuf) -> Self {
        Audit { path, lock: Mutex::new(()) }
    }

    pub fn record(&self, host: &str, action: &str, target: &str, result: &str, detail: &str) {
        let e = AuditEntry { ts: crate::time::now_s(), host: host.into(), action: action.into(), target: target.into(), result: result.into(), detail: detail.chars().take(500).collect() };
        let _g = self.lock.lock().unwrap();
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Keep the log bounded: rotate to audit.jsonl.1 past 8 MB.
        if std::fs::metadata(&self.path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
            let _ = std::fs::rename(&self.path, self.path.with_extension("jsonl.1"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "{}", serde_json::to_string(&e).unwrap_or_default());
        }
    }

    /// Newest first.
    pub fn list(&self, host: Option<&str>, limit: usize) -> Vec<AuditEntry> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let mut v: Vec<AuditEntry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).filter(|e: &AuditEntry| host.is_none_or(|h| e.host == h)).collect();
        v.reverse();
        v.truncate(limit);
        v
    }
}
