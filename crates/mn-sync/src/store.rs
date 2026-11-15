//! The hub's storage for one project.
//!
//! ```text
//! <dir>/files/<path>            current files, plain (readable by the operator)
//! <dir>/meta/index.json         path → hash, size, rev; and the project rev
//! <dir>/meta/log.jsonl          one line per accepted change
//! <dir>/meta/blobs/<hh>/<hash>  versions kept for merges and recovery
//! ```

use crate::client::write_atomic;
use crate::{check_path, hash_bytes, Error, PutResult, Remote, RemoteFile, RemoteManifest, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub rev: u64,
    pub path: String,
    pub hash: Option<String>,
    pub size: u64,
    pub device: String,
    /// Unix seconds.
    pub time: u64,
}

pub struct Store {
    dir: PathBuf,
    index: RemoteManifest,
}

/// Keep at least this many versions per path…
pub const KEEP_VERSIONS: usize = 20;
/// …and everything newer than this.
pub const KEEP_SECS: u64 = 30 * 24 * 3600;

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Project ids name folders on the hub: lowercase letters, digits, `-`, `_`.
pub fn check_project_id(id: &str) -> Result<()> {
    if !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        Ok(())
    } else {
        Err(Error::BadPath(format!("project id {id:?}: use a-z, 0-9, - and _")))
    }
}

impl Store {
    /// Open (or create) a project folder, then reconcile the index with
    /// `files/`: files changed, added or removed on the server's disk while
    /// it was stopped (an operator copying files in) become new revisions.
    pub fn open(dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir.join("files"))?;
        fs::create_dir_all(dir.join("meta/blobs"))?;
        let index = match fs::read(dir.join("meta/index.json")) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| Error::Remote(format!("index.json: {e}")))?,
            Err(_) => RemoteManifest::default(),
        };
        let mut s = Store { dir: dir.to_path_buf(), index };
        let mut found = Vec::new();
        collect(&dir.join("files"), "", &mut found);
        let on_disk: BTreeSet<String> = found.iter().map(|f| f.0.clone()).collect();
        let gone: Vec<String> = s.index.files.keys().filter(|p| !on_disk.contains(*p)).cloned().collect();
        for (rel, _) in &found {
            s.note_disk(rel, "server-disk")?;
        }
        for p in gone {
            s.note_disk(&p, "server-disk")?;
        }
        s.save_index()?;
        Ok(s)
    }

    /// Record whatever is now on disk at `path` (written or deleted by the
    /// server itself, e.g. the browser editor) as a new revision if it
    /// differs from the index. Returns the new revision, if any.
    pub fn note_disk(&mut self, path: &str, device: &str) -> Result<Option<u64>> {
        check_path(path)?;
        let abs = self.dir.join("files").join(path);
        let now = match fs::metadata(&abs) {
            Ok(m) if m.is_file() => {
                let b = fs::read(&abs)?;
                Some((hash_bytes(&b), b))
            }
            _ => None,
        };
        let cur = self.index.files.get(path).map(|f| f.hash.clone());
        if now.as_ref().map(|n| &n.0) == cur.as_ref() {
            return Ok(None);
        }
        self.index.rev += 1;
        let rev = self.index.rev;
        let (hash, size) = match &now {
            Some((h, b)) => {
                if let Some(bp) = self.blob_path(h) {
                    if !bp.exists() {
                        write_atomic(&bp, b)?;
                    }
                }
                self.index.files.insert(path.to_string(), RemoteFile { hash: h.clone(), size: b.len() as u64, rev });
                (Some(h.clone()), b.len() as u64)
            }
            None => {
                self.index.files.remove(path);
                (None, 0)
            }
        };
        self.save_index()?;
        self.log(&LogEntry { rev, path: path.into(), hash, size, device: device.into(), time: now_secs() })?;
        Ok(Some(rev))
    }

    pub fn files_dir(&self) -> PathBuf {
        self.dir.join("files")
    }

    pub fn manifest(&self) -> RemoteManifest {
        self.index.clone()
    }

    pub fn current(&self, path: &str) -> Option<&RemoteFile> {
        self.index.files.get(path)
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        check_path(path)?;
        if !self.index.files.contains_key(path) {
            return Err(Error::Remote(format!("{path}: not found")));
        }
        Ok(fs::read(self.dir.join("files").join(path))?)
    }

    fn blob_path(&self, hash: &str) -> Option<PathBuf> {
        (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| self.dir.join("meta/blobs").join(&hash[..2]).join(hash))
    }

    pub fn blob(&self, hash: &str) -> Option<Vec<u8>> {
        fs::read(self.blob_path(hash)?).ok()
    }

    fn save_index(&self) -> Result<()> {
        write_atomic(&self.dir.join("meta/index.json"), &serde_json::to_vec(&self.index).expect("index serializes"))
    }

    fn log(&self, e: &LogEntry) -> Result<()> {
        let mut f = fs::OpenOptions::new().create(true).append(true).open(self.dir.join("meta/log.jsonl"))?;
        writeln!(f, "{}", serde_json::to_string(e).expect("log serializes"))?;
        Ok(())
    }

    pub fn history(&self) -> Vec<LogEntry> {
        fs::read_to_string(self.dir.join("meta/log.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    pub fn put(&mut self, path: &str, hash: &str, data: Option<&[u8]>, if_match: Option<&str>, device: &str) -> Result<PutResult> {
        check_path(path)?;
        let current = self.index.files.get(path).map(|f| f.hash.clone());
        if current.as_deref() != if_match {
            return Ok(PutResult::Conflict { current });
        }
        let bytes = match data {
            Some(d) => {
                if hash_bytes(d) != hash {
                    return Err(Error::Remote("content does not match its hash".into()));
                }
                d.to_vec()
            }
            None => match self.blob(hash) {
                Some(b) => b,
                None => return Ok(PutResult::NeedData),
            },
        };
        // A file can't replace a folder or sit under a file.
        if self.index.files.keys().any(|p| p.starts_with(&format!("{path}/")))
            || path.match_indices('/').any(|(i, _)| self.index.files.contains_key(&path[..i]))
        {
            return Err(Error::Remote(format!("{path}: clashes with an existing file or folder")));
        }
        write_atomic(&self.dir.join("files").join(path), &bytes)?;
        if let Some(bp) = self.blob_path(hash) {
            if !bp.exists() {
                write_atomic(&bp, &bytes)?;
            }
        }
        self.index.rev += 1;
        let rev = self.index.rev;
        self.index.files.insert(path.to_string(), RemoteFile { hash: hash.to_string(), size: bytes.len() as u64, rev });
        self.save_index()?;
        self.log(&LogEntry { rev, path: path.into(), hash: Some(hash.into()), size: bytes.len() as u64, device: device.into(), time: now_secs() })?;
        Ok(PutResult::Ok { rev })
    }

    pub fn delete(&mut self, path: &str, if_match: &str, device: &str) -> Result<PutResult> {
        check_path(path)?;
        let current = self.index.files.get(path).map(|f| f.hash.clone());
        if current.as_deref() != Some(if_match) {
            return Ok(PutResult::Conflict { current });
        }
        let abs = self.dir.join("files").join(path);
        let _ = fs::remove_file(&abs);
        let files = self.dir.join("files");
        let mut d = abs.parent();
        while let Some(p) = d {
            if p == files || fs::remove_dir(p).is_err() {
                break;
            }
            d = p.parent();
        }
        self.index.rev += 1;
        let rev = self.index.rev;
        self.index.files.remove(path);
        self.save_index()?;
        self.log(&LogEntry { rev, path: path.into(), hash: None, size: 0, device: device.into(), time: now_secs() })?;
        Ok(PutResult::Ok { rev })
    }

    /// Drop kept versions older than [`KEEP_SECS`] beyond the newest
    /// [`KEEP_VERSIONS`] per path. Returns the number of blobs removed.
    pub fn prune(&mut self, now: u64) -> Result<usize> {
        let log = self.history();
        let mut per_path: HashMap<&str, Vec<&LogEntry>> = HashMap::new();
        for e in &log {
            per_path.entry(&e.path).or_default().push(e);
        }
        let mut keep: BTreeSet<String> = self.index.files.values().map(|f| f.hash.clone()).collect();
        for entries in per_path.values() {
            for (i, e) in entries.iter().rev().enumerate() {
                if i < KEEP_VERSIONS || now.saturating_sub(e.time) < KEEP_SECS {
                    if let Some(h) = &e.hash {
                        keep.insert(h.clone());
                    }
                }
            }
        }
        let mut removed = 0;
        for shard in fs::read_dir(self.dir.join("meta/blobs"))?.flatten() {
            for b in fs::read_dir(shard.path())?.flatten() {
                if !keep.contains(&b.file_name().to_string_lossy().to_string()) && fs::remove_file(b.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
}

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else { continue };
        let p = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        match e.file_type() {
            Ok(t) if t.is_dir() => collect(&e.path(), &p, out),
            Ok(t) if t.is_file() && !p.ends_with(".mn-sync-tmp") => out.push((p, e.path())),
            _ => {}
        }
    }
}

/// In-process [`Remote`] over a store (tests, and the server's own client).
pub struct Local<'a> {
    pub store: &'a mut Store,
    pub device: String,
}

impl Remote for Local<'_> {
    fn manifest(&mut self) -> Result<RemoteManifest> {
        Ok(self.store.manifest())
    }
    fn get(&mut self, path: &str) -> Result<Vec<u8>> {
        self.store.read(path)
    }
    fn blob(&mut self, hash: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.store.blob(hash))
    }
    fn put(&mut self, path: &str, hash: &str, data: Option<&[u8]>, if_match: Option<&str>) -> Result<PutResult> {
        self.store.put(path, hash, data, if_match, &self.device)
    }
    fn delete(&mut self, path: &str, if_match: &str) -> Result<PutResult> {
        self.store.delete(path, if_match, &self.device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rules, SyncConfig};
    use crate::sync_once;

    struct World {
        _t: tempfile::TempDir,
        hub: Store,
        a: PathBuf,
        b: PathBuf,
    }

    fn world() -> World {
        let t = tempfile::tempdir().unwrap();
        let hub = Store::open(&t.path().join("hub")).unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        World { _t: t, hub, a, b }
    }

    fn sync(w: &mut World, which: char) -> crate::Report {
        let root = if which == 'a' { w.a.clone() } else { w.b.clone() };
        let rules = Rules::new(&root, &SyncConfig::default()).unwrap();
        let mut r = Local { store: &mut w.hub, device: which.to_string() };
        sync_once(&root, &rules, &mut r, &format!("dev-{which}")).unwrap()
    }

    fn put(root: &Path, p: &str, s: &str) {
        let f = root.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, s).unwrap();
        // mtime resolution: make sure edits are seen even within one ms
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    fn read(root: &Path, p: &str) -> String {
        fs::read_to_string(root.join(p)).unwrap()
    }

    #[test]
    fn edits_flow_both_ways() {
        let mut w = world();
        put(&w.a, "notes/a.md", "one\n");
        put(&w.a, ".maker/config.local.json", "{\"port\":\"/dev/ttyACM0\"}");
        put(&w.a, ".maker/secrets/token", "s3cret");
        let r = sync(&mut w, 'a');
        assert_eq!(r.uploaded, vec!["notes/a.md"]);
        sync(&mut w, 'b');
        assert_eq!(read(&w.b, "notes/a.md"), "one\n");
        assert!(!w.b.join(".maker/config.local.json").exists());
        assert!(!w.b.join(".maker/secrets/token").exists());
        assert!(!w.hub.files_dir().join(".maker/secrets/token").exists());

        put(&w.b, "notes/a.md", "two\n");
        sync(&mut w, 'b');
        let r = sync(&mut w, 'a');
        assert_eq!(r.downloaded, vec!["notes/a.md"]);
        assert_eq!(read(&w.a, "notes/a.md"), "two\n");
        // Nothing left to do.
        let r = sync(&mut w, 'a');
        assert!(r.uploaded.is_empty() && r.downloaded.is_empty());
    }

    #[test]
    fn remote_delete_goes_to_trash_and_edit_beats_delete() {
        let mut w = world();
        put(&w.a, "x.md", "x\n");
        put(&w.a, "y.md", "y\n");
        sync(&mut w, 'a');
        sync(&mut w, 'b');
        fs::remove_file(w.a.join("x.md")).unwrap();
        fs::remove_file(w.a.join("y.md")).unwrap();
        let r = sync(&mut w, 'a');
        assert_eq!(r.deleted_remote.len(), 2);
        put(&w.b, "y.md", "y edited\n");
        let r = sync(&mut w, 'b');
        assert_eq!(r.trashed.len(), 1, "{r:?}");
        assert!(!w.b.join("x.md").exists());
        assert_eq!(read(&w.b, &format!(".maker/trash/{}", r.trashed[0].1)), "x\n");
        assert_eq!(r.uploaded, vec!["y.md"], "edit beats delete");
        sync(&mut w, 'a');
        assert_eq!(read(&w.a, "y.md"), "y edited\n");
    }

    #[test]
    fn concurrent_text_edits_merge() {
        let mut w = world();
        put(&w.a, "n.md", "title\n\na\nb\nc\nd\n");
        sync(&mut w, 'a');
        sync(&mut w, 'b');
        put(&w.a, "n.md", "TITLE\n\na\nb\nc\nd\n");
        put(&w.b, "n.md", "title\n\na\nb\nc\nd\ne\n");
        sync(&mut w, 'a');
        let r = sync(&mut w, 'b');
        assert_eq!(r.merged, vec!["n.md"], "{r:?}");
        assert_eq!(read(&w.b, "n.md"), "TITLE\n\na\nb\nc\nd\ne\n");
        sync(&mut w, 'a');
        assert_eq!(read(&w.a, "n.md"), "TITLE\n\na\nb\nc\nd\ne\n");
    }

    #[test]
    fn overlapping_edits_keep_both() {
        let mut w = world();
        put(&w.a, "n.md", "line\n");
        sync(&mut w, 'a');
        sync(&mut w, 'b');
        put(&w.a, "n.md", "from a\n");
        put(&w.b, "n.md", "from b\n");
        sync(&mut w, 'a');
        let r = sync(&mut w, 'b');
        assert_eq!(r.conflicts.len(), 1, "{r:?}");
        let copy = &r.conflicts[0].1;
        assert!(copy.starts_with("n (conflict dev-b "), "{copy}");
        assert_eq!(read(&w.b, "n.md"), "from a\n", "the hub's version keeps the path");
        assert_eq!(read(&w.b, copy), "from b\n");
        sync(&mut w, 'a');
        assert_eq!(read(&w.a, copy), "from b\n", "the copy reaches the other device");
    }

    #[test]
    fn binary_conflict_and_rename_reuses_blob() {
        let mut w = world();
        fs::write(w.a.join("p.png"), [0x89u8, 0, 1, 2]).unwrap();
        sync(&mut w, 'a');
        sync(&mut w, 'b');
        fs::write(w.a.join("p.png"), [0x89u8, 0, 9, 9]).unwrap();
        fs::write(w.b.join("p.png"), [0x89u8, 0, 7, 7]).unwrap();
        sync(&mut w, 'a');
        let r = sync(&mut w, 'b');
        assert_eq!(r.conflicts.len(), 1);
        // Rename on a: the hub reuses the blob it already has.
        fs::rename(w.a.join("p.png"), w.a.join("q.png")).unwrap();
        let r = sync(&mut w, 'a');
        assert_eq!(r.uploaded, vec!["q.png"]);
        assert_eq!(r.deleted_remote, vec!["p.png"]);
        let r = sync(&mut w, 'b');
        assert!(r.downloaded.contains(&"q.png".to_string()), "{r:?}");
        assert!(!w.b.join("p.png").exists());
    }

    #[test]
    fn held_files_wait_for_the_save_then_merge() {
        let mut w = world();
        put(&w.a, "n.md", "one\n\ntwo\n\nthree\n");
        sync(&mut w, 'a');
        sync(&mut w, 'b');
        put(&w.a, "n.md", "ONE\n\ntwo\n\nthree\n");
        sync(&mut w, 'a');
        // b has n.md open with unsaved edits: the download waits.
        let held: BTreeSet<String> = ["n.md".to_string()].into();
        let rules = Rules::new(&w.b, &SyncConfig::default()).unwrap();
        let r = crate::sync_held(&w.b, &rules, &mut Local { store: &mut w.hub, device: "b".into() }, "dev-b", &held).unwrap();
        assert!(r.downloaded.is_empty());
        assert_eq!(read(&w.b, "n.md"), "one\n\ntwo\n\nthree\n");
        // The editor saves; the next pass merges both edits.
        put(&w.b, "n.md", "one\n\ntwo\n\nTHREE\n");
        let r = sync(&mut w, 'b');
        assert_eq!(r.merged, vec!["n.md"]);
        assert_eq!(read(&w.b, "n.md"), "ONE\n\ntwo\n\nTHREE\n");
    }

    #[test]
    fn stale_upload_is_refused() {
        let mut w = world();
        let h1 = hash_bytes(b"1");
        assert_eq!(w.hub.put("f", &h1, Some(b"1"), None, "x").unwrap(), PutResult::Ok { rev: 1 });
        // Creating again without If-Match fails.
        assert!(matches!(w.hub.put("f", &h1, Some(b"1"), None, "x").unwrap(), PutResult::Conflict { .. }));
        // Wrong base fails.
        let h2 = hash_bytes(b"2");
        assert!(matches!(w.hub.put("f", &h2, Some(b"2"), Some("nope"), "x").unwrap(), PutResult::Conflict { .. }));
        // Lying about the hash fails.
        assert!(w.hub.put("f", &h2, Some(b"3"), Some(&h1), "x").is_err());
        // No data and unknown blob.
        assert_eq!(w.hub.put("g", &hash_bytes(b"zz"), None, None, "x").unwrap(), PutResult::NeedData);
        // File/folder clash.
        assert!(w.hub.put("f/inner", &h1, Some(b"1"), None, "x").is_err());
        assert!(w.hub.put("../evil", &h1, Some(b"1"), None, "x").is_err());
    }

    #[test]
    fn index_rebuilds_from_seeded_files_and_prune_keeps_recent() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("files/sub")).unwrap();
        fs::write(t.path().join("files/sub/a.txt"), "a").unwrap();
        let s = Store::open(t.path()).unwrap();
        assert_eq!(s.manifest().files.len(), 1);
        // Changes made on disk while stopped are picked up on the next open.
        drop(s);
        fs::write(t.path().join("files/sub/b.txt"), "b").unwrap();
        fs::write(t.path().join("files/sub/a.txt"), "a2").unwrap();
        let s2 = Store::open(t.path()).unwrap();
        assert_eq!(s2.manifest().files.len(), 2);
        assert_eq!(s2.manifest().rev, 3);
        drop(s2);
        fs::remove_file(t.path().join("files/sub/b.txt")).unwrap();
        let mut s = Store::open(t.path()).unwrap();
        assert_eq!(s.manifest().files.len(), 1);
        assert_eq!(s.manifest().rev, 4);
        let mut prev = s.current("sub/a.txt").unwrap().hash.clone();
        for i in 0..25 {
            let d = format!("v{i}");
            let h = hash_bytes(d.as_bytes());
            s.put("sub/a.txt", &h, Some(d.as_bytes()), Some(&prev), "x").unwrap();
            prev = h;
        }
        assert_eq!(s.prune(now_secs()).unwrap(), 0, "all recent");
        let removed = s.prune(now_secs() + KEEP_SECS + 10).unwrap();
        assert_eq!(removed, 7, "27 versions (a, a2, v0..v24), keep 20");
        assert!(s.blob(&prev).is_some());
    }

    #[test]
    fn project_ids() {
        assert!(check_project_id("bench-1_a").is_ok());
        assert!(check_project_id("../x").is_err());
        assert!(check_project_id("Big").is_err());
    }
}
