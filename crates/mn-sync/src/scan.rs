//! Hash the local files that pass the rules.

use crate::rules::{Rules, Verdict};
use crate::{hash_bytes, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFile {
    pub hash: String,
    pub size: u64,
    /// Modification time in ms, only used to skip re-hashing.
    pub mtime: u64,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub files: BTreeMap<String, LocalFile>,
    /// Paths matched by an include that can't sync, with the reason.
    pub refused: Vec<(String, String)>,
    /// Files over the size limit.
    pub too_big: Vec<String>,
}

/// Modification time for the hash cache. Files modified in the last two
/// seconds get 0 (never trusted), so an edit landing in the same clock tick
/// as an earlier hash can't be missed ("racy" timestamps, as in Git).
pub fn mtime_ms(m: &fs::Metadata) -> u64 {
    let Some(t) = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64) else { return 0 };
    let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    if now.saturating_sub(t) < 2000 {
        0
    } else {
        t
    }
}

/// Walk `root`. `cache` (usually the base manifest) supplies hashes for
/// files whose size and mtime haven't changed.
pub fn scan(root: &Path, rules: &Rules, cache: &BTreeMap<String, LocalFile>) -> Result<Scan> {
    let mut out = Scan::default();
    if !rules.active() {
        return Ok(out);
    }
    walk(root, "", rules, cache, &mut out)?;
    Ok(out)
}

fn walk(dir: &Path, rel: &str, rules: &Rules, cache: &BTreeMap<String, LocalFile>, out: &mut Scan) -> Result<()> {
    let rd = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if rel.is_empty() => return Err(e.into()),
        Err(_) => return Ok(()), // unreadable subfolder: skip
    };
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else { continue }; // non-UTF-8 names don't sync
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if !rules.dir_out(&path) {
                walk(&e.path(), &path, rules, cache, out)?;
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        match rules.verdict(&path) {
            Verdict::Out => continue,
            Verdict::Refused(why) => {
                out.refused.push((path, why));
                continue;
            }
            Verdict::Sync => {}
        }
        let Ok(meta) = e.metadata() else { continue };
        if meta.len() > rules.max_bytes {
            out.too_big.push(path);
            continue;
        }
        let mtime = mtime_ms(&meta);
        let hash = match cache.get(&path) {
            Some(c) if c.size == meta.len() && c.mtime == mtime && mtime != 0 => c.hash.clone(),
            _ => match fs::read(e.path()) {
                Ok(b) => hash_bytes(&b),
                Err(_) => continue,
            },
        };
        out.files.insert(path, LocalFile { hash, size: meta.len(), mtime });
    }
    Ok(())
}
