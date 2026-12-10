//! Short-lived cache for read-only tool results.
//!
//! Small models re-run the same `read_file` / `search` several times in one
//! turn. [`ResultCache`] answers repeats from memory, keyed by
//! `(tool, canonical JSON args)` so key order and whitespace do not matter.
//! Only tools registered as read-only are stored; any other tool call is
//! treated as state-changing and clears the cache, and
//! [`ResultCache::invalidate_paths`] drops entries that touched a changed
//! file (or anything under a changed directory). Entries expire after a TTL
//! and the cache is bounded by bytes with least-recently-used eviction.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::canonical_json;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub invalidations: u64,
    pub entries: usize,
    pub bytes: usize,
}

impl CacheStats {
    pub fn hit_rate(&self) -> f32 {
        let total = self.hits + self.misses;
        if total == 0 { 0.0 } else { self.hits as f32 / total as f32 }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    result: String,
    paths: Vec<String>,
    stored: Instant,
    used: u64,
}

#[derive(Debug, Clone)]
pub struct ResultCache {
    max_bytes: usize,
    ttl: Duration,
    read_only: HashSet<String>,
    entries: HashMap<String, Entry>,
    bytes: usize,
    tick: u64,
    stats: CacheStats,
}

fn key(tool: &str, args: &Value) -> String {
    format!("{tool}\u{0}{}", canonical_json(args))
}

fn norm_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    let p = p.strip_prefix("./").unwrap_or(&p);
    p.trim_end_matches('/').to_string()
}

fn overlaps(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

impl ResultCache {
    /// `read_only`: names of tools whose results may be cached.
    pub fn new(max_bytes: usize, ttl: Duration, read_only: &[&str]) -> Self {
        Self {
            max_bytes,
            ttl,
            read_only: read_only.iter().map(|s| s.to_string()).collect(),
            entries: HashMap::new(),
            bytes: 0,
            tick: 0,
            stats: CacheStats::default(),
        }
    }

    pub fn is_read_only(&self, tool: &str) -> bool {
        self.read_only.contains(tool)
    }

    pub fn get(&mut self, tool: &str, args: &Value) -> Option<String> {
        self.get_at(tool, args, Instant::now())
    }

    /// `get` with an explicit clock (for tests and replay).
    pub fn get_at(&mut self, tool: &str, args: &Value, now: Instant) -> Option<String> {
        let k = key(tool, args);
        let expired = self.entries.get(&k).is_some_and(|e| now.duration_since(e.stored) > self.ttl);
        if expired {
            self.remove(&k);
        }
        self.tick += 1;
        match self.entries.get_mut(&k) {
            Some(e) => {
                e.used = self.tick;
                self.stats.hits += 1;
                Some(e.result.clone())
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// Store a result. `paths`: files/directories the result was read from
    /// (for [`ResultCache::invalidate_paths`]). Ignored for tools that are
    /// not read-only and for results larger than the whole cache.
    pub fn put(&mut self, tool: &str, args: &Value, result: &str, paths: &[&str]) {
        self.put_at(tool, args, result, paths, Instant::now());
    }

    pub fn put_at(&mut self, tool: &str, args: &Value, result: &str, paths: &[&str], now: Instant) {
        if !self.is_read_only(tool) || result.len() > self.max_bytes {
            return;
        }
        let k = key(tool, args);
        self.remove(&k);
        let size = k.len() + result.len();
        while self.bytes + size > self.max_bytes {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone()) else { break };
            self.remove(&oldest);
            self.stats.evictions += 1;
        }
        self.tick += 1;
        self.bytes += size;
        self.entries.insert(k, Entry { result: result.to_string(), paths: paths.iter().map(|p| norm_path(p)).collect(), stored: now, used: self.tick });
    }

    /// Tell the cache a tool is about to run (or ran). A tool that is not
    /// read-only may change anything, so the cache is cleared. Returns true
    /// when it cleared.
    pub fn on_tool_call(&mut self, tool: &str) -> bool {
        if self.is_read_only(tool) {
            return false;
        }
        if !self.entries.is_empty() {
            self.stats.invalidations += self.entries.len() as u64;
        }
        self.clear();
        true
    }

    /// Drop entries that read any of `paths` (a directory also drops
    /// everything under it, and a file drops listings of its directories).
    /// Entries stored without paths are dropped too: they may depend on
    /// anything. Returns how many were dropped.
    pub fn invalidate_paths(&mut self, paths: &[&str]) -> usize {
        let changed: Vec<String> = paths.iter().map(|p| norm_path(p)).collect();
        let doomed: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, e)| e.paths.is_empty() || e.paths.iter().any(|p| changed.iter().any(|c| overlaps(p, c))))
            .map(|(k, _)| k.clone())
            .collect();
        for k in &doomed {
            self.remove(k);
        }
        self.stats.invalidations += doomed.len() as u64;
        doomed.len()
    }

    /// Start of a new user turn: per-turn caching clears everything.
    pub fn new_turn(&mut self) {
        self.clear();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats { entries: self.entries.len(), bytes: self.bytes, ..self.stats }
    }

    fn remove(&mut self, k: &str) {
        if let Some(e) = self.entries.remove(k) {
            self.bytes -= k.len() + e.result.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cache() -> ResultCache {
        ResultCache::new(10_000, Duration::from_secs(60), &["read_file", "search", "list_dir"])
    }

    #[test]
    fn hits_ignore_key_order_and_count() {
        let mut c = cache();
        c.put("read_file", &json!({"path":"a.txt","max":10}), "hello", &["a.txt"]);
        assert_eq!(c.get("read_file", &json!({"max":10,"path":"a.txt"})).as_deref(), Some("hello"));
        assert_eq!(c.get("read_file", &json!({"path":"b.txt"})), None);
        let s = c.stats();
        assert_eq!((s.hits, s.misses, s.entries), (1, 1, 1));
        assert_eq!(s.hit_rate(), 0.5);
    }

    #[test]
    fn only_read_only_tools_are_stored() {
        let mut c = cache();
        c.put("write_file", &json!({"path":"a"}), "ok", &["a"]);
        assert_eq!(c.get("write_file", &json!({"path":"a"})), None);
        assert_eq!(c.stats().entries, 0);
    }

    #[test]
    fn state_changing_call_clears() {
        let mut c = cache();
        c.put("search", &json!({"q":"servo"}), "3 hits", &[]);
        assert!(!c.on_tool_call("read_file"));
        assert_eq!(c.stats().entries, 1);
        assert!(c.on_tool_call("write_file"));
        assert_eq!(c.get("search", &json!({"q":"servo"})), None);
        assert_eq!(c.stats().invalidations, 1);
    }

    #[test]
    fn path_invalidation() {
        let mut c = cache();
        c.put("read_file", &json!({"path":"src/main.cpp"}), "code", &["./src/main.cpp"]);
        c.put("read_file", &json!({"path":"notes/a.md"}), "note", &["notes/a.md"]);
        c.put("list_dir", &json!({"path":"src"}), "main.cpp", &["src/"]);
        c.put("search", &json!({"q":"x"}), "hits", &[]);
        assert_eq!(c.invalidate_paths(&["src/main.cpp"]), 3, "file, its directory listing, and the path-less search");
        assert_eq!(c.get("read_file", &json!({"path":"notes/a.md"})).as_deref(), Some("note"));
        assert_eq!(c.invalidate_paths(&["notes"]), 1, "a directory drops what is under it");
        assert_eq!(c.stats().entries, 0);
    }

    #[test]
    fn ttl_and_lru_bounds() {
        let mut c = ResultCache::new(200, Duration::from_secs(5), &["read_file"]);
        let t0 = Instant::now();
        c.put_at("read_file", &json!({"p":1}), &"a".repeat(60), &["1"], t0);
        assert!(c.get_at("read_file", &json!({"p":1}), t0 + Duration::from_secs(4)).is_some());
        assert!(c.get_at("read_file", &json!({"p":1}), t0 + Duration::from_secs(6)).is_none(), "expired");
        // LRU: touch 1, then adding 3 evicts 2
        c.put_at("read_file", &json!({"p":1}), &"a".repeat(60), &[], t0);
        c.put_at("read_file", &json!({"p":2}), &"b".repeat(60), &[], t0);
        assert!(c.get_at("read_file", &json!({"p":1}), t0).is_some());
        c.put_at("read_file", &json!({"p":3}), &"c".repeat(60), &[], t0);
        assert!(c.get_at("read_file", &json!({"p":2}), t0).is_none());
        assert!(c.get_at("read_file", &json!({"p":1}), t0).is_some());
        assert!(c.stats().bytes <= 200);
        assert_eq!(c.stats().evictions, 1);
        // larger than the whole cache: not stored
        c.put_at("read_file", &json!({"p":4}), &"d".repeat(500), &[], t0);
        assert!(c.get_at("read_file", &json!({"p":4}), t0).is_none());
        c.new_turn();
        assert_eq!(c.stats().entries, 0);
    }
}
