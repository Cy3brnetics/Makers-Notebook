//! Omnisearch (Phase 1, v0.1): plain SQLite FTS5 with the trigram tokenizer.
//!
//! Spec: `roadmap-detailed.md` §3.4.5. The index is a cache: plain files are
//! the source of truth and the index can be deleted and rebuilt at any time.
//! Notes tagged `#encrypted` are never written to it (§2.2 invariant), even
//! and neither are armored encrypted-note files (Phase 8).

use mn_privacy::has_encrypted_tag;
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Directories never indexed.
const SKIP_DIRS: &[&str] = &[
    ".git", ".jj", ".fossil", ".svn", "node_modules", "target", "build", "dist", ".cache",
    ".pio", "__pycache__",
];
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: String,
    pub snippet: String,
    pub rank: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct IndexStats {
    pub indexed: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub removed: usize,
}

pub struct SearchIndex {
    conn: Connection,
}

/// Default index location for a project: `.maker/cache/search.db`.
pub fn default_index_path(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("search.db")
}

impl SearchIndex {
    pub fn open(path: &Path) -> Result<Self, SearchError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, SearchError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, SearchError> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS files(
               path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS docs USING fts5(
               path UNINDEXED, body, tokenize='trigram');",
        )?;
        Ok(Self { conn })
    }

    /// Insert or replace one document. Returns false if it was refused
    /// (`#encrypted`).
    pub fn put(&mut self, path: &str, body: &str, mtime_ns: i64, size: i64) -> Result<bool, SearchError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM docs WHERE path = ?1", [path])?;
        // Tagged text and armored ciphertext (`mn_vault::note`) both stay out.
        let accepted = !has_encrypted_tag(body) && !mn_vault::note::is_armored(body);
        if accepted {
            tx.execute("INSERT INTO docs(path, body) VALUES (?1, ?2)", [path, body])?;
        }
        tx.execute(
            "INSERT INTO files(path, mtime_ns, size) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET mtime_ns = ?2, size = ?3",
            params![path, mtime_ns, size],
        )?;
        tx.commit()?;
        Ok(accepted)
    }

    /// Remember a file that is not indexed (binary, too large) so the next
    /// pass does not read it again until it changes.
    fn mark_skipped(&mut self, path: &str, mtime_ns: i64, size: i64) -> Result<(), SearchError> {
        self.conn.execute("DELETE FROM docs WHERE path = ?1", [path])?;
        self.conn.execute(
            "INSERT INTO files(path, mtime_ns, size) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET mtime_ns = ?2, size = ?3",
            params![path, mtime_ns, size],
        )?;
        Ok(())
    }

    pub fn remove(&mut self, path: &str) -> Result<(), SearchError> {
        self.conn.execute("DELETE FROM docs WHERE path = ?1", [path])?;
        self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Incrementally index every text file under `root`. Paths are stored
    /// relative to `root` with `/` separators.
    pub fn index_dir(&mut self, root: &Path) -> Result<IndexStats, SearchError> {
        let mut stats = IndexStats::default();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() {
                    if !SKIP_DIRS.contains(&name.as_ref()) && !(name == ".maker" && dir == root) {
                        stack.push(path);
                    }
                    continue;
                }
                if !ft.is_file() {
                    continue;
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let meta = entry.metadata()?;
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i64)
                    .unwrap_or(0);
                let size = meta.len() as i64;
                seen.insert(rel.clone());
                let known: Option<(i64, i64)> = self
                    .conn
                    .query_row(
                        "SELECT mtime_ns, size FROM files WHERE path = ?1",
                        [&rel],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if known == Some((mtime_ns, size)) {
                    stats.unchanged += 1;
                    continue;
                }
                if meta.len() > MAX_FILE_BYTES {
                    self.mark_skipped(&rel, mtime_ns, size)?;
                    stats.skipped += 1;
                    continue;
                }
                let bytes = fs::read(&path)?;
                let (profile, text) = mn_file_engine::profile(&bytes);
                match text {
                    Some(t) if profile.kind == mn_file_engine::FileKind::Text => {
                        if self.put(&rel, &t, mtime_ns, size)? {
                            stats.indexed += 1;
                        } else {
                            stats.skipped += 1;
                        }
                    }
                    _ => {
                        self.mark_skipped(&rel, mtime_ns, size)?;
                        stats.skipped += 1;
                    }
                }
            }
        }
        let stale: Vec<String> = {
            let mut st = self.conn.prepare("SELECT path FROM files")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.filter_map(Result::ok).filter(|p| !seen.contains(p)).collect()
        };
        for p in stale {
            self.remove(&p)?;
            stats.removed += 1;
        }
        Ok(stats)
    }

    /// Drop everything and re-index from disk.
    pub fn rebuild(&mut self, root: &Path) -> Result<IndexStats, SearchError> {
        self.conn.execute_batch("DELETE FROM docs; DELETE FROM files;")?;
        self.index_dir(root)
    }

    /// Substring search. Queries of 3+ characters use the trigram index;
    /// shorter ones fall back to a LIKE scan.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, SearchError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit as i64;
        if q.chars().count() >= 3 {
            // Quote as one phrase so FTS5 operators in user input are literal.
            let phrase = format!("\"{}\"", q.replace('"', "\"\""));
            let mut st = self.conn.prepare(
                "SELECT path, snippet(docs, 1, '\u{1}', '\u{2}', '…', 12), bm25(docs)
                 FROM docs WHERE docs MATCH ?1 ORDER BY bm25(docs) LIMIT ?2",
            )?;
            let rows = st.query_map(params![phrase, limit], |r| {
                Ok(Hit { path: r.get(0)?, snippet: r.get(1)?, rank: r.get(2)? })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        } else {
            let pat = format!(
                "%{}%",
                q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
            );
            let mut st = self.conn.prepare(
                "SELECT path, substr(body, 1, 120), 0.0 FROM docs
                 WHERE body LIKE ?1 ESCAPE '\\' OR path LIKE ?1 ESCAPE '\\' LIMIT ?2",
            )?;
            let rows = st.query_map(params![pat, limit], |r| {
                Ok(Hit { path: r.get(0)?, snippet: r.get(1)?, rank: r.get(2)? })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        }
    }

    pub fn document_count(&self) -> Result<usize, SearchError> {
        Ok(self.conn.query_row("SELECT count(*) FROM docs", [], |r| r.get::<_, i64>(0))? as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mn-search-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_substrings_and_quotes_operators() {
        let mut idx = SearchIndex::open_in_memory().unwrap();
        idx.put("a.md", "Stepper driver TMC2209 tuning notes", 1, 1).unwrap();
        idx.put("b.ino", "analogRead(A0); // NOT OR AND", 1, 1).unwrap();
        let hits = idx.search("2209", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "a.md");
        assert!(hits[0].snippet.contains("\u{1}2209\u{2}"));
        assert_eq!(idx.search("NOT OR", 10).unwrap()[0].path, "b.ino");
        assert_eq!(idx.search("A0", 10).unwrap()[0].path, "b.ino");
        assert!(idx.search("\"unbalanced", 10).unwrap().is_empty());
    }

    #[test]
    fn never_indexes_armored_notes() {
        let mut idx = SearchIndex::open_in_memory().unwrap();
        let armored = "-----BEGIN MAKER ENCRYPTED NOTE-----\nVersion: 1\n\nQUJDREVGR0hJSktMTU5PUA==\n-----END MAKER ENCRYPTED NOTE-----\n";
        assert!(!idx.put("a.md", armored, 1, 1).unwrap());
        assert!(idx.search("QUJDREVG", 10).unwrap().is_empty());
    }

    #[test]
    fn never_indexes_encrypted_notes() {
        let mut idx = SearchIndex::open_in_memory().unwrap();
        assert!(!idx.put("s.md", "wifi password hunter2\n#encrypted", 1, 1).unwrap());
        assert!(idx.put("t.md", "talks about #encrypted-ish things? no: #encryptedness", 1, 1).unwrap());
        assert!(idx.search("hunter2", 10).unwrap().is_empty());
        assert_eq!(idx.document_count().unwrap(), 1);
    }

    #[test]
    fn indexes_directory_incrementally() {
        let root = tmp("dir");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("src/main.ino"), "void setup() { Serial.begin(9600); }").unwrap();
        fs::write(root.join("notes.md"), "# Bench log\nscope probe x10").unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main probe").unwrap();
        fs::write(root.join("fw.bin"), [0u8, 1, 2, 3, 0, 255]).unwrap();
        let mut idx = SearchIndex::open(&default_index_path(&root)).unwrap();
        let s = idx.index_dir(&root).unwrap();
        assert_eq!((s.indexed, s.skipped), (2, 1));
        assert_eq!(idx.search("probe", 10).unwrap().len(), 1);
        let s = idx.index_dir(&root).unwrap();
        assert_eq!((s.indexed, s.unchanged), (0, 3));
        fs::remove_file(root.join("notes.md")).unwrap();
        assert_eq!(idx.index_dir(&root).unwrap().removed, 1);
        assert!(idx.search("probe", 10).unwrap().is_empty());
    }
}
