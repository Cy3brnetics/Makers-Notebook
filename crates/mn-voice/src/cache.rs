//! Phrase cache: `<dir>/<sha256>.wav`, least-recently-used eviction by total
//! size. Recency is the file mtime, touched on every hit, so it survives
//! restarts without an index file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Result;

/// Only short status lines are cached; long replies are one-off.
pub const MAX_CACHED_CHARS: usize = 200;
pub const DEFAULT_MAX_BYTES: u64 = 32 * 1024 * 1024;

pub struct PhraseCache {
    dir: PathBuf,
    max_bytes: u64,
}

impl PhraseCache {
    pub fn new(dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, max_bytes })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        (key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())).then(|| self.dir.join(format!("{key}.wav")))
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let p = self.path(key)?;
        let bytes = fs::read(&p).ok()?;
        if let Ok(f) = fs::File::options().write(true).open(&p) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(bytes)
    }

    pub fn put(&self, key: &str, wav: &[u8]) -> Result<()> {
        let Some(p) = self.path(key) else { return Ok(()) };
        if wav.len() as u64 > self.max_bytes {
            return Ok(());
        }
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, wav)?;
        fs::rename(&tmp, &p)?;
        self.evict()
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries().iter().map(|e| e.1).sum()
    }

    fn entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "wav"))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((e.path(), m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
            })
            .collect()
    }

    /// Delete oldest entries until the total fits.
    pub fn evict(&self) -> Result<()> {
        let mut entries = self.entries();
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        if total <= self.max_bytes {
            return Ok(());
        }
        entries.sort_by_key(|e| e.2);
        for (path, len, _) in entries {
            if total <= self.max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        for (p, _, _) in self.entries() {
            let _ = fs::remove_file(p);
        }
        Ok(())
    }
}
