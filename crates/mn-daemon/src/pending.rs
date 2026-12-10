//! Items waiting for the user: edits proposed while the window was closed,
//! flow approvals, tool calls. Saved in `<data>/daemon/pending.json`.
//! Each item has a small number so a phone can say "approve 3".

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum What {
    /// Write (or append to) a project file.
    Edit { path: String, content: String, append: bool },
    /// A paused flow run waiting for approval.
    FlowWait { flow_path: String, flow_id: String, run_id: String },
    /// A tool the daemon cannot run itself; the app runs it after approval.
    Tool { name: String, args: Value },
    /// A message to someone other than the user (the constitution asks
    /// first); sent when approved.
    Message { channel: String, recipient: String, text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Waiting,
    Approved,
    Denied,
    Applied,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub n: u32,
    pub project: String,
    pub what: What,
    pub summary: String,
    /// Who proposed it: `flow:<id>`, `manager`, …
    pub origin: String,
    pub created_ms: u64,
    pub status: Status,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub decided_ms: Option<u64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct File {
    next: u32,
    items: Vec<Item>,
}

#[derive(Debug)]
pub struct Pending {
    path: Option<PathBuf>,
    f: File,
}

const KEEP_DECIDED: usize = 200;

impl Pending {
    pub fn load(path: &Path) -> Self {
        let f = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Pending { path: Some(path.to_path_buf()), f }
    }

    pub fn in_memory() -> Self {
        Pending { path: None, f: File::default() }
    }

    fn save(&self) {
        if let Some(p) = &self.path {
            let _ = mn_channels::write_private(p, &serde_json::to_vec_pretty(&self.f).unwrap_or_default());
        }
    }

    pub fn add(&mut self, project: &str, what: What, summary: &str, origin: &str, now_ms: u64) -> u32 {
        self.f.next = self.f.next.max(self.f.items.iter().map(|i| i.n).max().unwrap_or(0)) + 1;
        let n = self.f.next;
        self.f.items.push(Item { n, project: project.into(), what, summary: mn_channels::clip(summary, 200), origin: origin.into(), created_ms: now_ms, status: Status::Waiting, result: None, decided_ms: None });
        let decided: Vec<u32> = self.f.items.iter().filter(|i| i.status != Status::Waiting).map(|i| i.n).collect();
        if decided.len() > KEEP_DECIDED {
            let drop: Vec<u32> = decided[..decided.len() - KEEP_DECIDED].to_vec();
            self.f.items.retain(|i| !drop.contains(&i.n));
        }
        self.save();
        n
    }

    pub fn get(&self, n: u32) -> Option<&Item> {
        self.f.items.iter().find(|i| i.n == n)
    }

    pub fn waiting(&self) -> Vec<Item> {
        self.f.items.iter().filter(|i| i.status == Status::Waiting).cloned().collect()
    }

    pub fn all(&self) -> Vec<Item> {
        self.f.items.clone()
    }

    pub fn set(&mut self, n: u32, status: Status, result: Option<String>, now_ms: u64) -> Result<(), String> {
        let it = self.f.items.iter_mut().find(|i| i.n == n).ok_or_else(|| format!("There is no item {n}."))?;
        it.status = status;
        it.result = result;
        it.decided_ms = Some(now_ms);
        self.save();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_survive_reload_and_decisions_stick() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pending.json");
        let mut s = Pending::load(&p);
        let a = s.add("/p", What::Edit { path: "a.txt".into(), content: "x".into(), append: false }, "write a.txt", "flow:f", 1);
        let b = s.add("/p", What::Tool { name: "vcs_commit".into(), args: Value::Null }, "commit", "manager", 2);
        assert_eq!((a, b), (1, 2));
        s.set(1, Status::Denied, None, 3).unwrap();
        let s = Pending::load(&p);
        assert_eq!(s.waiting().len(), 1);
        assert_eq!(s.get(1).unwrap().status, Status::Denied);
        let mut s = s;
        assert_eq!(s.add("/p", What::Tool { name: "x".into(), args: Value::Null }, "x", "m", 4), 3);
        assert!(s.set(99, Status::Approved, None, 5).is_err());
    }
}
