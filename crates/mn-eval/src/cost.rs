//! Spend ledger with a hard cap. Paid runs refuse to start, or stop before
//! the next task, when the cap would be passed.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    pub at: String,
    pub model: String,
    pub task: String,
    pub usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub total_usd: f64,
    #[serde(default)]
    pub entries: Vec<Spend>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Ledger {
    /// Load (or start) the ledger at `path`.
    pub fn open(path: &Path) -> Result<Ledger, String> {
        let mut l = match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str::<Ledger>(&t).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(e) => return Err(e.to_string()),
        };
        l.path = Some(path.to_path_buf());
        Ok(l)
    }

    pub fn in_memory() -> Ledger {
        Ledger::default()
    }

    pub fn add(&mut self, at: &str, model: &str, task: &str, usd: f64) -> Result<(), String> {
        if usd <= 0.0 {
            return Ok(());
        }
        self.total_usd += usd;
        self.entries.push(Spend { at: at.into(), model: model.into(), task: task.into(), usd });
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(p) = &self.path else { return Ok(()) };
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self).unwrap()).map_err(|e| e.to_string())
    }

    pub fn left(&self, cap: f64) -> f64 {
        (cap - self.total_usd).max(0.0)
    }

    /// `Some(reason)` when a task expected to cost `next` would pass `cap`.
    pub fn refuse(&self, cap: f64, next: f64) -> Option<String> {
        if self.total_usd + next > cap {
            Some(format!("cost cap: ${:.4} spent of ${cap:.2}, the next task may cost about ${next:.4}", self.total_usd))
        } else {
            None
        }
    }
}
