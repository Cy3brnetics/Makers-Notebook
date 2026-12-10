//! Observations the daemon makes, kept in `<data>/daemon/observations.jsonl`.
//! The app pulls them when it attaches (`GET /observations?since=`) and
//! feeds each one to the assistant's existing observation path
//! (`assistant::observe`), so they reach the panel, flows and briefings.

use mn_assistant::ambient::ObsKind;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Obs {
    pub seq: u64,
    pub at_ms: u64,
    pub kind: ObsKind,
    pub subject: String,
    pub summary: String,
}

#[derive(Debug)]
pub struct Outbox {
    path: Option<PathBuf>,
    items: Vec<Obs>,
    next: u64,
}

const KEEP: usize = 500;

impl Outbox {
    pub fn load(path: &Path) -> Self {
        let items: Vec<Obs> = std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let next = items.iter().map(|o| o.seq).max().unwrap_or(0) + 1;
        let mut o = Outbox { path: Some(path.to_path_buf()), items, next };
        o.compact();
        o
    }

    pub fn in_memory() -> Self {
        Outbox { path: None, items: vec![], next: 1 }
    }

    fn compact(&mut self) {
        if self.items.len() > KEEP {
            let cut = self.items.len() - KEEP;
            self.items.drain(..cut);
            if let Some(p) = &self.path {
                let text: String = self.items.iter().map(|o| serde_json::to_string(o).unwrap_or_default() + "\n").collect();
                let _ = mn_channels::write_private(p, text.as_bytes());
            }
        }
    }

    pub fn push(&mut self, kind: ObsKind, subject: &str, now_ms: u64) -> Obs {
        let o = Obs { seq: self.next, at_ms: now_ms, summary: kind.summary(), kind, subject: mn_channels::clip(subject, 120) };
        self.next += 1;
        if let Some(p) = &self.path {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{}", serde_json::to_string(&o).unwrap_or_default());
            }
        }
        self.items.push(o.clone());
        self.compact();
        o
    }

    pub fn since(&self, seq: u64) -> Vec<Obs> {
        self.items.iter().filter(|o| o.seq > seq).cloned().collect()
    }

    pub fn last_seq(&self) -> u64 {
        self.next - 1
    }

    pub fn recent(&self, since_ms: u64) -> Vec<Obs> {
        self.items.iter().filter(|o| o.at_ms >= since_ms).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_and_reloads() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("o.jsonl");
        let mut o = Outbox::load(&p);
        o.push(ObsKind::TaskDone { task: "flow nightly".into(), secs: 1, ok: true }, "nightly", 5);
        o.push(ObsKind::HostHealth { host: "rx580".into(), ok: false, detail: "offline".into() }, "rx580", 6);
        let o = Outbox::load(&p);
        assert_eq!(o.since(1).len(), 1);
        assert_eq!(o.last_seq(), 2);
        assert!(o.since(0)[1].summary.contains("rx580"));
    }
}
