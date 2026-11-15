//! Per-file version history with reverse line deltas.
//!
//! Layout per file: `latest.txt` (newest text) and `deltas.jsonl`, newest
//! last. Each delta turns version n+1 back into version n, so the newest
//! version is always one read and older ones are reconstructed by walking
//! back. Saves closer together than `merge_window_ms` replace the newest
//! version instead of adding one (autosave writes every second).

use crate::{now_ms, HistoryError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "o")]
enum Op {
    /// Keep n lines of the newer text.
    K { n: usize },
    /// Skip n lines of the newer text.
    D { n: usize },
    /// Insert these lines (with line endings).
    I { l: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Delta {
    /// Time the *older* version was saved.
    ts: u64,
    size: usize,
    ops: Vec<Op>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    path: String,
    latest_ts: u64,
    /// When the newest version started (merging stops after the window).
    latest_started: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Version {
    /// 0 is the newest.
    pub index: usize,
    pub ts: u64,
    pub size: usize,
}

pub struct History {
    dir: PathBuf,
    pub merge_window_ms: u64,
    pub max_versions: usize,
}

fn lines(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

/// Ops that turn `newer` into `older`.
fn reverse_delta(newer: &str, older: &str) -> Vec<Op> {
    let (n, o) = (lines(newer), lines(older));
    let diff = similar::capture_diff_slices(similar::Algorithm::Myers, &n, &o);
    let mut ops: Vec<Op> = Vec::new();
    let mut push = |op: Op| match (ops.last_mut(), &op) {
        (Some(Op::K { n: a }), Op::K { n: b }) => *a += b,
        (Some(Op::D { n: a }), Op::D { n: b }) => *a += b,
        (Some(Op::I { l: a }), Op::I { l: b }) => a.extend(b.iter().cloned()),
        _ => ops.push(op),
    };
    for d in diff {
        match d {
            similar::DiffOp::Equal { len, .. } => push(Op::K { n: len }),
            similar::DiffOp::Delete { old_len, .. } => push(Op::D { n: old_len }),
            similar::DiffOp::Insert { new_index, new_len, .. } => {
                push(Op::I { l: o[new_index..new_index + new_len].iter().map(|s| s.to_string()).collect() })
            }
            similar::DiffOp::Replace { old_len, new_index, new_len, .. } => {
                push(Op::D { n: old_len });
                push(Op::I { l: o[new_index..new_index + new_len].iter().map(|s| s.to_string()).collect() });
            }
        }
    }
    ops
}

fn apply(newer: &str, ops: &[Op]) -> Result<String> {
    let n = lines(newer);
    let mut i = 0;
    let mut out = String::with_capacity(newer.len());
    for op in ops {
        match op {
            Op::K { n: k } => {
                let end = i + k;
                if end > n.len() {
                    return Err(HistoryError::Corrupt("delta keeps past the end".into()));
                }
                out.extend(n[i..end].iter().copied());
                i = end;
            }
            Op::D { n: k } => {
                i += k;
                if i > n.len() {
                    return Err(HistoryError::Corrupt("delta deletes past the end".into()));
                }
            }
            Op::I { l } => l.iter().for_each(|x| out.push_str(x)),
        }
    }
    Ok(out)
}

impl History {
    /// `root` is the history dir for one project.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        History { dir: root.into(), merge_window_ms: 30_000, max_versions: 300 }
    }

    fn file_dir(&self, path: &str) -> PathBuf {
        self.dir.join(crate::key(path))
    }

    fn read_deltas(dir: &Path) -> Result<Vec<Delta>> {
        let Ok(text) = std::fs::read_to_string(dir.join("deltas.jsonl")) else { return Ok(vec![]) };
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| HistoryError::Corrupt(e.to_string())))
            .collect()
    }

    fn write_deltas(dir: &Path, deltas: &[Delta]) -> Result<()> {
        let mut s = String::new();
        for d in deltas {
            s.push_str(&serde_json::to_string(d).expect("serializes"));
            s.push('\n');
        }
        std::fs::write(dir.join("deltas.jsonl"), s)?;
        Ok(())
    }

    /// Record `text` as the newest version of `path`. Returns true if a new
    /// version was added (false: merged into the newest, or unchanged).
    pub fn record(&self, path: &str, text: &str) -> Result<bool> {
        self.record_at(path, text, now_ms())
    }

    pub fn record_at(&self, path: &str, text: &str, ts: u64) -> Result<bool> {
        let dir = self.file_dir(path);
        std::fs::create_dir_all(&dir)?;
        let meta_path = dir.join("meta.json");
        let latest_path = dir.join("latest.txt");
        let prev = std::fs::read_to_string(&latest_path).ok();
        let meta: Option<Meta> = std::fs::read_to_string(&meta_path).ok().and_then(|t| serde_json::from_str(&t).ok());
        let Some(prev) = prev else {
            std::fs::write(&latest_path, text)?;
            std::fs::write(&meta_path, serde_json::to_string(&Meta { path: path.into(), latest_ts: ts, latest_started: ts }).expect("ser"))?;
            return Ok(true);
        };
        if prev == text {
            return Ok(false);
        }
        let meta = meta.unwrap_or(Meta { path: path.into(), latest_ts: ts, latest_started: ts });
        let mut deltas = Self::read_deltas(&dir)?;
        let merge = ts.saturating_sub(meta.latest_started) < self.merge_window_ms && !deltas.is_empty();
        let added = if merge {
            // Re-base the newest delta: it must now turn `text` into the
            // version before the merged run.
            let older = apply(&prev, &deltas.last().expect("non-empty").ops)?;
            let last = deltas.last_mut().expect("non-empty");
            last.ops = reverse_delta(text, &older);
            false
        } else {
            deltas.push(Delta { ts: meta.latest_ts, size: prev.len(), ops: reverse_delta(text, &prev) });
            true
        };
        if deltas.len() > self.max_versions {
            let drop = deltas.len() - self.max_versions;
            deltas.drain(..drop);
        }
        Self::write_deltas(&dir, &deltas)?;
        std::fs::write(&latest_path, text)?;
        let started = if added { ts } else { meta.latest_started };
        std::fs::write(&meta_path, serde_json::to_string(&Meta { path: path.into(), latest_ts: ts, latest_started: started }).expect("ser"))?;
        Ok(added)
    }

    pub fn versions(&self, path: &str) -> Result<Vec<Version>> {
        let dir = self.file_dir(path);
        let Ok(latest) = std::fs::read_to_string(dir.join("latest.txt")) else { return Ok(vec![]) };
        let meta: Meta = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json"))?).map_err(|e| HistoryError::Corrupt(e.to_string()))?;
        let deltas = Self::read_deltas(&dir)?;
        let mut out = vec![Version { index: 0, ts: meta.latest_ts, size: latest.len() }];
        for (i, d) in deltas.iter().rev().enumerate() {
            out.push(Version { index: i + 1, ts: d.ts, size: d.size });
        }
        Ok(out)
    }

    /// Text of version `index` (0 = newest).
    pub fn get(&self, path: &str, index: usize) -> Result<String> {
        let dir = self.file_dir(path);
        let mut text = std::fs::read_to_string(dir.join("latest.txt")).map_err(|_| HistoryError::Invalid(format!("no history for {path}")))?;
        let deltas = Self::read_deltas(&dir)?;
        if index > deltas.len() {
            return Err(HistoryError::Invalid(format!("no version {index}")));
        }
        for d in deltas.iter().rev().take(index) {
            text = apply(&text, &d.ops)?;
        }
        Ok(text)
    }

    /// Unified diff from version `index` to `current`.
    pub fn diff(&self, path: &str, index: usize, current: &str) -> Result<String> {
        let old = self.get(path, index)?;
        Ok(similar::TextDiff::from_lines(old.as_str(), current)
            .unified_diff()
            .context_radius(3)
            .header(&format!("a/{path}"), &format!("b/{path}"))
            .to_string())
    }

    /// Directory holding the stored versions of `path` (for secure erasure when a note becomes encrypted).
    pub fn entry_dir(&self, path: &str) -> PathBuf {
        self.file_dir(path)
    }

    /// Move history when a file is renamed.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (a, b) = (self.file_dir(from), self.file_dir(to));
        if a.exists() && !b.exists() {
            std::fs::rename(a, b)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_round_trip() {
        let cases = [
            ("a\nb\nc\n", "a\nc\n"),
            ("", "x\n"),
            ("x\n", ""),
            ("one\ntwo\nthree", "zero\none\nTWO\nthree\nfour"),
            ("no newline", "no newline\n"),
            ("crlf\r\nline\r\n", "crlf\r\nLINE\r\n"),
        ];
        for (newer, older) in cases {
            assert_eq!(apply(newer, &reverse_delta(newer, older)).unwrap(), older, "{newer:?} -> {older:?}");
        }
    }

    #[test]
    fn versions_merge_and_reconstruct() {
        let d = tempfile::tempdir().unwrap();
        let h = History::new(d.path());
        let p = "notes/plan.md";
        assert!(h.record_at(p, "v1\n", 0).unwrap());
        assert!(!h.record_at(p, "v1\n", 1_000).unwrap(), "unchanged");
        assert!(h.record_at(p, "v1\nv2\n", 100_000).unwrap());
        // Autosave burst within 30 s merges into one version.
        assert!(!h.record_at(p, "v1\nv2\nv3a\n", 105_000).unwrap());
        assert!(!h.record_at(p, "v1\nv2\nv3\n", 110_000).unwrap());
        assert!(h.record_at(p, "v1\nv2\nv3\nv4\n", 200_000).unwrap());
        let v = h.versions(p).unwrap();
        assert_eq!(v.len(), 3, "{v:?}");
        assert_eq!(h.get(p, 0).unwrap(), "v1\nv2\nv3\nv4\n");
        assert_eq!(h.get(p, 1).unwrap(), "v1\nv2\nv3\n");
        assert_eq!(h.get(p, 2).unwrap(), "v1\n");
        assert!(h.get(p, 3).is_err());
        let diff = h.diff(p, 2, "v1\nv2\nv3\nv4\n").unwrap();
        assert!(diff.contains("+v2\n") && diff.contains("--- a/notes/plan.md"));
    }

    #[test]
    fn caps_versions_and_renames() {
        let d = tempfile::tempdir().unwrap();
        let mut h = History::new(d.path());
        h.max_versions = 3;
        for i in 0..10u64 {
            h.record_at("f", &format!("{i}\n"), i * 60_000).unwrap();
        }
        let v = h.versions("f").unwrap();
        assert_eq!(v.len(), 4);
        assert_eq!(h.get("f", 3).unwrap(), "6\n");
        h.rename("f", "g").unwrap();
        assert_eq!(h.get("g", 0).unwrap(), "9\n");
        assert!(h.versions("f").unwrap().is_empty());
    }
}
