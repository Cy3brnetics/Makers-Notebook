//! Self-hosting roadmap S3: what one run changed, separable from every
//! other uncommitted change in the tree.
//!
//! # Design
//!
//! Everything lives in `.maker/cache/claude-baselines/` (safe to delete).
//! [`begin`] makes sure `.maker/.gitignore` ignores `cache/`, so a
//! `git add -A` never stages the store. Version control is never involved: no git command is run and
//! nothing under `.git` is read or written, so it also works in projects
//! that use another engine or none.
//!
//! * `objects/ab/<blake3>`: a content-addressed store of file contents. A
//!   file's bytes are stored once, however many runs refer to them.
//! * `manifest.json`: the newest [`Manifest`] (path, size, times, hash) of
//!   the project. It is the stat cache for the next capture: a file whose
//!   size and times are unchanged is not read again.
//! * `runs/<id>.before.json`: the manifest taken just before the run's
//!   process is started.
//! * `runs/<id>.changes.json`: written when the run ends ([`finish`]): the
//!   files whose manifest entry differs, with their entries before and after
//!   and the review decisions made since (`review.rs`).
//!
//! A capture walks the project (not following symbolic links) and skips the
//! folders named in `excludes` at any depth, anything named `.git`, and the
//! app's own `.maker/cache`, `.maker/workspace.json` and `.maker/.gitignore`. Every file up to
//! [`Limits::max_saved`] is hashed and its content stored, so the first
//! capture costs one copy of the project's small files and later captures
//! only what changed. That is what makes the pre-run content of a file
//! available however the run changed it (edit tool, shell command, build
//! script).
//!
//! # Guarantees
//!
//! * Added, modified and deleted files are all detected, whatever changed
//!   them, by comparing the manifest before and after the run. Files up to
//!   the size limit are compared by content hash, larger ones by size and
//!   modification time.
//! * For a file up to the size limit the exact pre-run bytes are kept while
//!   the run is retained ([`KEEP_RUNS`] runs).
//! * Secrets are never copied: a file whose name is a credential
//!   ([`mn_privacy::is_secret_path`]: `.env*`, `*.pem`, `id_*`, ...) or whose
//!   content holds a private key ([`mn_privacy::has_private_key`]) is
//!   tracked by hash only. A copy would be named by its hash, escape the
//!   user's `.gitignore` and could be pushed. Its changes are listed but
//!   cannot be shown or undone. Stores written before this rule are scrubbed
//!   once ([`scrub`]).
//!
//! # Limits
//!
//! * A file larger than the size limit, or one met after a capture has
//!   stored [`Limits::budget`] new bytes, has no saved content. The change
//!   is still listed, but it cannot be shown or undone, and the review says
//!   so. [`Baseline::save_before_edit`] narrows this: when an edit tool
//!   names such a file, its content is saved then, if it is provably still
//!   the pre-run content.
//! * Anything else that writes into the project while the run is in
//!   progress (the user, a build watcher) is attributed to the run.
//! * Excluded folders, symbolic links, empty folders and permission-only
//!   changes are not tracked.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Runs whose changes stay reviewable.
pub const KEEP_RUNS: usize = 20;
/// Logs the app appends to inside the project; not part of any run's changes.
/// The provenance ledger and the published agent keys are appended by the app
/// while a run works (signed chat replies, tool calls, the run's own records),
/// so they are never shown as the agent's changes either.
pub const APP_LOGS: [&str; 5] = [".maker/ai/tool_audit.jsonl", ".maker/ai/agent_runs.jsonl", ".maker/ai/usage.jsonl", ".maker/provenance/ledger.jsonl", ".maker/agents/allowed_signers"];
/// Changed files listed for one run.
pub const MAX_CHANGES: usize = 2_000;
/// Largest file saved when an edit tool is about to change it.
const MAX_LATE: u64 = 256 << 20;
/// A file modified this close to a capture is hashed again next time: its
/// timestamp may not move on a second write (coarse filesystem clocks).
const RACY_NS: i64 = 2_000_000_000;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Files up to this size are hashed and their content stored.
    pub max_saved: u64,
    /// New bytes one capture may add to the store.
    pub budget: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_saved: 4 << 20, budget: 512 << 20 }
    }
}

/// One file as a capture saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub size: u64,
    /// Modification time, nanoseconds since the epoch.
    pub mtime: i64,
    /// Inode change time (Unix; 0 elsewhere). Unlike `mtime` a program
    /// cannot set it, so it catches rewrites that restore the timestamp.
    #[serde(default)]
    pub ctime: i64,
    /// Unix permission bits (0 elsewhere).
    #[serde(default)]
    pub mode: u32,
    /// blake3 of the content; absent for files over the size limit.
    #[serde(default)]
    pub hash: Option<String>,
    /// The content is in the store under `hash`.
    #[serde(default)]
    pub saved: bool,
}

/// Project-relative path (`/` separators) to entry.
pub type Files = BTreeMap<String, Entry>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// When the capture started, nanoseconds since the epoch.
    pub captured: i64,
    pub files: Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
    pub before: Option<Entry>,
    pub after: Option<Entry>,
}

/// What the user decided about one changed file (see `review.rs`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    /// Hunks whose pre-run lines were put back.
    #[serde(default)]
    pub rejected: BTreeSet<usize>,
    /// The whole file was put back (or removed, or restored).
    #[serde(default)]
    pub whole: bool,
    /// Hunks marked as reviewed and kept.
    #[serde(default)]
    pub accepted: BTreeSet<usize>,
    #[serde(default)]
    pub accepted_file: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunChanges {
    pub run: String,
    pub finished_ms: u64,
    pub changes: Vec<Change>,
    /// More than [`MAX_CHANGES`] files changed; the rest is not listed.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub decisions: BTreeMap<String, Decision>,
}

/// The state of the project just before a run, held while the run is live.
#[derive(Debug, Clone)]
pub struct Baseline {
    pub id: String,
    pub before: Manifest,
}

// --------------------------------------------------------------------- paths

pub fn dir(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("claude-baselines")
}

fn runs_dir(root: &Path) -> PathBuf {
    dir(root).join("runs")
}

fn before_file(root: &Path, id: &str) -> PathBuf {
    runs_dir(root).join(format!("{id}.before.json"))
}

fn changes_file(root: &Path, id: &str) -> PathBuf {
    runs_dir(root).join(format!("{id}.changes.json"))
}

fn manifest_file(root: &Path) -> PathBuf {
    dir(root).join("manifest.json")
}

fn object(root: &Path, hash: &str) -> PathBuf {
    dir(root).join("objects").join(&hash[..2]).join(hash)
}

/// Run ids become file names; anything else is refused.
pub fn valid_id(id: &str) -> Result<(), String> {
    if !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(())
    } else {
        Err("not a run id".into())
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn now_ns() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0)
}

/// Write through a temp file so a crash never leaves half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    write_atomic(path, &serde_json::to_vec(value).map_err(std::io::Error::other)?)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

// --------------------------------------------------------------------- store

pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Hash of a file's content, read in pieces.
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match f.read(&mut buf)? {
            0 => break,
            n => {
                hasher.update(&buf[..n]);
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Store `bytes` under `hash` unless already there. False when the budget
/// is used up or the store cannot be written.
fn put(root: &Path, rel: &str, hash: &str, bytes: &[u8], budget: &mut u64) -> bool {
    if is_secret(rel, bytes) {
        return false;
    }
    let path = object(root, hash);
    if path.is_file() {
        return true;
    }
    if bytes.len() as u64 > *budget || write_atomic(&path, bytes).is_err() {
        return false;
    }
    *budget -= bytes.len() as u64;
    true
}

/// A file the store must never hold a copy of.
fn is_secret(rel: &str, bytes: &[u8]) -> bool {
    mn_privacy::is_secret_path(rel) || mn_privacy::has_private_key(bytes)
}

/// Marker: this store has been scrubbed of secret copies.
const SCRUBBED: &str = "scrubbed-v1";

/// Remove copies of secrets saved before [`put`] refused them: objects
/// referenced under a credential file name in the newest manifest or any
/// run, and objects whose content holds a private key. Runs once per store.
/// Returns how many objects were removed.
pub fn scrub(root: &Path) -> usize {
    let marker = dir(root).join(SCRUBBED);
    if marker.is_file() || !dir(root).is_dir() {
        return 0;
    }
    let mut doomed: HashSet<String> = HashSet::new();
    let by_path = |doomed: &mut HashSet<String>, files: &Files| {
        for (rel, e) in files {
            if mn_privacy::is_secret_path(rel) {
                doomed.extend(e.hash.clone());
            }
        }
    };
    if let Some(m) = read_json::<Manifest>(&manifest_file(root)) {
        by_path(&mut doomed, &m.files);
    }
    for e in std::fs::read_dir(runs_dir(root)).into_iter().flatten().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".before.json") {
            if let Some(m) = read_json::<Manifest>(&p) {
                by_path(&mut doomed, &m.files);
            }
        } else if name.ends_with(".changes.json") {
            if let Some(c) = read_json::<RunChanges>(&p) {
                for ch in c.changes.iter().filter(|c| mn_privacy::is_secret_path(&c.path)) {
                    doomed.extend(ch.before.as_ref().and_then(|e| e.hash.clone()));
                    doomed.extend(ch.after.as_ref().and_then(|e| e.hash.clone()));
                }
            }
        }
    }
    let mut removed = 0;
    for shard in std::fs::read_dir(dir(root).join("objects")).into_iter().flatten().flatten() {
        for obj in std::fs::read_dir(shard.path()).into_iter().flatten().flatten() {
            let name = obj.file_name().to_string_lossy().into_owned();
            let bad = doomed.contains(&name) || std::fs::read(obj.path()).is_ok_and(|b| mn_privacy::has_private_key(&b));
            if bad && std::fs::remove_file(obj.path()).is_ok() {
                removed += 1;
            }
        }
    }
    let _ = write_atomic(&marker, b"");
    removed
}

/// A stored content, checked against its name so a damaged store can never
/// be restored into the project.
pub fn read_object(root: &Path, hash: &str) -> Result<Vec<u8>, String> {
    if !valid_hash(hash) {
        return Err("not a content hash".into());
    }
    let bytes = std::fs::read(object(root, hash)).map_err(|e| format!("the saved content is missing from the baseline store: {e}"))?;
    if hash_bytes(&bytes) != hash {
        return Err("the saved content in the baseline store is damaged".into());
    }
    Ok(bytes)
}

// ------------------------------------------------------------------- capture

fn stat(md: &std::fs::Metadata) -> Entry {
    let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0);
    #[cfg(unix)]
    let (ctime, mode) = {
        use std::os::unix::fs::MetadataExt;
        (md.ctime().saturating_mul(1_000_000_000).saturating_add(md.ctime_nsec()), md.mode() & 0o7777)
    };
    #[cfg(not(unix))]
    let (ctime, mode) = (0, 0);
    Entry { size: md.len(), mtime, ctime, mode, hash: None, saved: false }
}

fn same_stat(a: &Entry, b: &Entry) -> bool {
    a.size == b.size && a.mtime == b.mtime && a.ctime == b.ctime
}

/// The project-relative name of `path`, or `None` when it is not UTF-8
/// (such a name would not survive the trip through JSON and the UI).
fn rel_of(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    let parts = parts?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn tracked(root: &Path, e: &walkdir::DirEntry, excludes: &[&str]) -> bool {
    if e.depth() == 0 {
        return true;
    }
    let name = e.file_name();
    if name == ".git" || (e.file_type().is_dir() && excludes.iter().any(|x| name == *x)) {
        return false;
    }
    // The app's own files: the cache (this store, the search index), the
    // layout it rewrites while the user works and the ignore file that keeps
    // the cache out of version control (written by `begin`).
    if e.depth() == 2 {
        if let Ok(rel) = e.path().strip_prefix(root) {
            if rel == Path::new(".maker/cache") || rel == Path::new(".maker/workspace.json") || rel == Path::new(".maker/.gitignore") {
                return false;
            }
        }
    }
    // The app's append-only logs: written by the app while a run works (and
    // when its checks are recorded), never something to review or put back.
    if e.depth() == 3 {
        if let Ok(rel) = e.path().strip_prefix(root) {
            if APP_LOGS.iter().any(|l| rel == Path::new(l)) {
                return false;
            }
        }
    }
    true
}

/// A digest of the project's tracked files as they are now: paths and
/// contents (size and modification time for files over the size limit).
/// Two equal fingerprints mean nothing a run or a check could care about
/// has changed in between. Reads only files whose size or times differ
/// from the last capture; stores nothing.
pub fn fingerprint(root: &Path, excludes: &[&str], limits: &Limits) -> String {
    let cache: Option<Manifest> = read_json(&manifest_file(root));
    let mut hasher = blake3::Hasher::new();
    let walker = walkdir::WalkDir::new(root).follow_links(false).sort_by_file_name().into_iter().filter_entry(|e| tracked(root, e, excludes));
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let (Some(rel), Ok(md)) = (rel_of(root, e.path()), e.metadata()) else { continue };
        let entry = stat(&md);
        let known = cache.as_ref().and_then(|c| c.files.get(&rel).filter(|p| same_stat(p, &entry) && entry.mtime < c.captured - RACY_NS)).and_then(|p| p.hash.clone());
        let content = match known {
            Some(h) => h,
            None if entry.size <= limits.max_saved => hash_file(e.path()).unwrap_or_else(|_| format!("unreadable:{}:{}", entry.size, entry.mtime)),
            None => format!("large:{}:{}", entry.size, entry.mtime),
        };
        hasher.update(rel.as_bytes());
        hasher.update(&[0]);
        hasher.update(content.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}

/// Walk the project and describe every tracked file. `cache` is an earlier
/// manifest: entries whose size and times still match are reused unread.
pub fn capture(root: &Path, excludes: &[&str], cache: Option<&Manifest>, limits: &Limits) -> Manifest {
    let captured = now_ns();
    let mut budget = limits.budget;
    let mut files = Files::new();
    let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|e| tracked(root, e, excludes));
    // Unreadable folders and files are skipped, never fatal.
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let (Some(rel), Ok(md)) = (rel_of(root, e.path()), e.metadata()) else { continue };
        let mut entry = stat(&md);
        let cached = cache.and_then(|c| c.files.get(&rel).filter(|p| same_stat(p, &entry) && entry.mtime < c.captured - RACY_NS));
        if let Some(p) = cached {
            entry.hash = p.hash.clone();
            entry.saved = p.saved && p.hash.as_deref().is_some_and(|h| object(root, h).is_file());
        }
        let wanted = entry.size <= limits.max_saved;
        if wanted && !entry.saved && (cached.is_none() || entry.size <= budget) {
            if let Ok(bytes) = std::fs::read(e.path()) {
                let hash = hash_bytes(&bytes);
                entry.saved = put(root, &rel, &hash, &bytes, &mut budget);
                entry.hash = Some(hash);
            }
        }
        files.insert(rel, entry);
    }
    Manifest { captured, files }
}

/// The files that differ between two manifests, in path order.
pub fn diff(before: &Files, after: &Files) -> Vec<Change> {
    let mut out = Vec::new();
    for (path, b) in before {
        match after.get(path) {
            None => out.push(Change { path: path.clone(), kind: Kind::Deleted, before: Some(b.clone()), after: None }),
            Some(a) => {
                let changed = match (&b.hash, &a.hash) {
                    (Some(x), Some(y)) => x != y,
                    _ => b.size != a.size || b.mtime != a.mtime,
                };
                if changed {
                    out.push(Change { path: path.clone(), kind: Kind::Modified, before: Some(b.clone()), after: Some(a.clone()) });
                }
            }
        }
    }
    for (path, a) in after {
        if !before.contains_key(path) {
            out.push(Change { path: path.clone(), kind: Kind::Added, before: None, after: Some(a.clone()) });
        }
    }
    out.sort_by(|x, y| x.path.cmp(&y.path));
    out
}

// ----------------------------------------------------------------- lifecycle

/// Record the project's state for run `id`. Call before its process starts.
pub fn begin(root: &Path, id: &str, excludes: &[&str], limits: &Limits) -> Result<Baseline, String> {
    valid_id(id)?;
    std::fs::create_dir_all(runs_dir(root)).map_err(|e| format!("cannot create the baseline folder: {e}"))?;
    mn_privacy::ensure_maker_gitignore(root, true).map_err(|e| format!("cannot write .maker/.gitignore (the baseline store must stay out of version control): {e}"))?;
    scrub(root);
    let cache: Option<Manifest> = read_json(&manifest_file(root));
    let before = capture(root, excludes, cache.as_ref(), limits);
    write_json(&before_file(root, id), &before).map_err(|e| format!("cannot save the baseline: {e}"))?;
    let _ = write_json(&manifest_file(root), &before);
    prune(root, KEEP_RUNS);
    Ok(Baseline { id: id.to_string(), before })
}

impl Baseline {
    /// Called when an edit tool names `rel`: if the baseline has no content
    /// for it (too large, or the budget ran out), save it now. The copy is
    /// kept only when the file is provably still as the baseline saw it, so
    /// a tool that already ran can never plant its output as "before".
    pub fn save_before_edit(&mut self, root: &Path, rel: &str) -> bool {
        let Some(entry) = self.before.files.get_mut(rel) else { return false };
        if entry.saved || entry.size > MAX_LATE {
            return entry.saved;
        }
        let path = root.join(rel);
        let unchanged = |e: &Entry| std::fs::symlink_metadata(&path).is_ok_and(|md| md.is_file() && same_stat(&stat(&md), e));
        if !unchanged(entry) {
            return false;
        }
        let Ok(bytes) = std::fs::read(&path) else { return false };
        let hash = hash_bytes(&bytes);
        if entry.hash.as_ref().is_some_and(|h| *h != hash) || !unchanged(entry) {
            return false;
        }
        let mut unlimited = u64::MAX;
        if !put(root, rel, &hash, &bytes, &mut unlimited) {
            return false;
        }
        entry.hash = Some(hash);
        entry.saved = true;
        let _ = write_json(&before_file(root, &self.id), &self.before);
        true
    }
}

/// Close the run: capture the project again and keep what differs.
pub fn finish(root: &Path, baseline: &Baseline, excludes: &[&str], limits: &Limits, now_ms: u64) -> Result<RunChanges, String> {
    valid_id(&baseline.id)?;
    let after = capture(root, excludes, Some(&baseline.before), limits);
    let mut changes = diff(&baseline.before.files, &after.files);
    let truncated = changes.len() > MAX_CHANGES;
    changes.truncate(MAX_CHANGES);
    let out = RunChanges { run: baseline.id.clone(), finished_ms: now_ms, changes, truncated, decisions: BTreeMap::new() };
    save_changes(root, &out)?;
    let _ = write_json(&manifest_file(root), &after);
    let _ = std::fs::remove_file(before_file(root, &baseline.id));
    Ok(out)
}

/// Forget the baseline of a run that never started.
pub fn discard(root: &Path, id: &str) {
    if valid_id(id).is_ok() {
        let _ = std::fs::remove_file(before_file(root, id));
    }
}

/// The baseline of a run whose end was never recorded (the app closed while
/// it was in progress).
pub fn unfinished(root: &Path, id: &str) -> Option<Baseline> {
    valid_id(id).ok()?;
    Some(Baseline { id: id.to_string(), before: read_json(&before_file(root, id))? })
}

/// What run `id` changed, while its baseline is retained.
pub fn load_changes(root: &Path, id: &str) -> Option<RunChanges> {
    valid_id(id).ok()?;
    read_json(&changes_file(root, id))
}

pub fn save_changes(root: &Path, changes: &RunChanges) -> Result<(), String> {
    valid_id(&changes.run)?;
    write_json(&changes_file(root, &changes.run), changes).map_err(|e| format!("cannot save the run's changes: {e}"))
}

/// Keep the newest `keep` runs and drop stored contents nothing refers to.
/// Run ids start with their start time, so name order is age order.
pub fn prune(root: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(runs_dir(root)) else { return };
    let names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let id_of = |n: &str| n.strip_suffix(".before.json").or_else(|| n.strip_suffix(".changes.json")).map(str::to_string);
    let mut ids: Vec<String> = names.iter().filter_map(|n| id_of(n)).collect::<BTreeSet<_>>().into_iter().collect();
    ids.sort_by(|a, b| b.cmp(a));
    let kept: HashSet<&String> = ids.iter().take(keep).collect();
    for n in &names {
        if id_of(n).is_none_or(|id| !kept.contains(&id)) {
            let _ = std::fs::remove_file(runs_dir(root).join(n));
        }
    }

    let mut used: HashSet<String> = HashSet::new();
    let mut add = |e: Option<&Entry>| used.extend(e.and_then(|e| e.hash.clone()));
    let Some(newest) = read_json::<Manifest>(&manifest_file(root)) else { return };
    newest.files.values().for_each(|e| add(Some(e)));
    for id in &kept {
        if let Some(m) = read_json::<Manifest>(&before_file(root, id)) {
            m.files.values().for_each(|e| add(Some(e)));
        }
        if let Some(c) = load_changes(root, id) {
            for ch in &c.changes {
                add(ch.before.as_ref());
                add(ch.after.as_ref());
            }
        }
    }
    let Ok(shards) = std::fs::read_dir(dir(root).join("objects")) else { return };
    for shard in shards.flatten() {
        let Ok(objects) = std::fs::read_dir(shard.path()) else { continue };
        for o in objects.flatten() {
            if !used.contains(o.file_name().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(o.path());
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub const EXCLUDES: &[&str] = &["target", "node_modules"];

    pub fn write(root: &Path, rel: &str, content: impl AsRef<[u8]>) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    pub fn read(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap()
    }

    /// Run `act` as if it were run `id`, and return what it changed.
    pub fn run(root: &Path, id: &str, limits: &Limits, act: impl FnOnce()) -> RunChanges {
        let b = begin(root, id, EXCLUDES, limits).unwrap();
        act();
        finish(root, &b, EXCLUDES, limits, 1).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn the_fingerprint_follows_content_not_timestamps_and_ignores_app_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "src/a.rs", "fn a() {}\n");
        write(root, "notes.md", "hello\n");
        let limits = Limits::default();
        let f0 = fingerprint(root, EXCLUDES, &limits);
        assert_eq!(f0.len(), 64);
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f0);
        // Rewriting the same content is not a change.
        write(root, "notes.md", "hello\n");
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f0);
        // Build output, the cache, the layout and the app's logs do not count.
        write(root, "target/debug/x", "1");
        write(root, ".maker/cache/claude-runs.json", "[]");
        write(root, ".maker/workspace.json", "{}");
        write(root, ".maker/ai/agent_runs.jsonl", "{}\n");
        write(root, ".maker/ai/tool_audit.jsonl", "{}\n");
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f0);
        // A run's baseline in between changes nothing either.
        let changes = run(root, "run-1", &limits, || {});
        assert!(changes.changes.is_empty());
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f0);
        // An edit, a new file and a removed file each do.
        write(root, "src/a.rs", "fn b() {}\n");
        let f1 = fingerprint(root, EXCLUDES, &limits);
        assert_ne!(f1, f0);
        write(root, "src/new.rs", "");
        let f2 = fingerprint(root, EXCLUDES, &limits);
        assert_ne!(f2, f1);
        std::fs::remove_file(root.join("src/new.rs")).unwrap();
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f1);
        write(root, "src/a.rs", "fn a() {}\n");
        assert_eq!(fingerprint(root, EXCLUDES, &limits), f0);
        // Other files under .maker/ai are project content.
        write(root, ".maker/ai/pool.json", "{}");
        assert_ne!(fingerprint(root, EXCLUDES, &limits), f0);
    }

    #[test]
    fn the_apps_logs_are_never_a_runs_change() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.txt", "1");
        let changes = run(d.path(), "run-1", &Limits::default(), || {
            write(d.path(), ".maker/ai/tool_audit.jsonl", "{}\n");
            write(d.path(), ".maker/ai/agent_runs.jsonl", "{}\n");
            // The app signs while the run works: ledger appends and new published keys.
            write(d.path(), ".maker/provenance/ledger.jsonl", "{}\n");
            write(d.path(), ".maker/agents/allowed_signers", "# card\n");
            write(d.path(), ".maker/ai/registry.json", "{}");
            write(d.path(), "a.txt", "2");
        });
        assert_eq!(kinds(&changes), [(".maker/ai/registry.json", Kind::Added), ("a.txt", Kind::Modified)]);
    }

    fn kinds(c: &RunChanges) -> Vec<(&str, Kind)> {
        c.changes.iter().map(|c| (c.path.as_str(), c.kind)).collect()
    }

    #[test]
    fn capture_honours_the_excludes_and_saves_small_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "src/a.rs", "fn a() {}\n");
        write(root, "docs/big.bin", vec![7u8; 5_000]);
        write(root, "target/debug/app", "x");
        write(root, "web/node_modules/pkg/index.js", "x");
        write(root, ".git/HEAD", "ref: refs/heads/main\n");
        write(root, "vendor/lib/.git", "gitdir: ../../.git/modules/lib\n");
        write(root, ".maker/cache/search.db", "x");
        write(root, ".maker/workspace.json", "{}");
        write(root, ".maker/config.json", "{}");
        let m = capture(root, EXCLUDES, None, &Limits { max_saved: 1_000, budget: 1 << 20 });
        assert_eq!(m.files.keys().map(String::as_str).collect::<Vec<_>>(), [".maker/config.json", "docs/big.bin", "src/a.rs"]);
        let a = &m.files["src/a.rs"];
        assert_eq!((a.size, a.saved), (10, true));
        assert_eq!(read_object(root, a.hash.as_ref().unwrap()).unwrap(), b"fn a() {}\n");
        // Over the size limit: tracked by size and time only.
        let big = &m.files["docs/big.bin"];
        assert_eq!((big.size, big.hash.clone(), big.saved), (5_000, None, false));
        // Nothing was written outside the app's cache folder.
        assert!(!root.join(".git/index").exists());
    }

    const PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----\n";

    fn stored_objects(root: &Path) -> Vec<Vec<u8>> {
        walkdir::WalkDir::new(dir(root).join("objects")).into_iter().flatten().filter(|e| e.file_type().is_file()).map(|e| std::fs::read(e.path()).unwrap()).collect()
    }

    #[test]
    fn secrets_are_tracked_by_hash_but_never_copied() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, ".env", "TOKEN=abc\n");
        write(root, "deploy/id_ed25519", PEM);
        write(root, "certs/server.pem", "x");
        write(root, "notes/how-to.md", format!("pasted by mistake:\n{PEM}"));
        write(root, "src/a.rs", "fn a() {}\n");
        let mut b = begin(root, "r1", EXCLUDES, &Limits::default()).unwrap();
        for rel in [".env", "deploy/id_ed25519", "certs/server.pem", "notes/how-to.md"] {
            let e = &b.before.files[rel];
            assert!(e.hash.is_some() && !e.saved, "{rel}: {e:?}");
            assert!(!b.save_before_edit(root, rel), "{rel}: late save must refuse too");
        }
        assert!(b.before.files["src/a.rs"].saved);
        let objs = stored_objects(root);
        assert_eq!(objs, vec![b"fn a() {}\n".to_vec()], "only the ordinary file is stored");
        // A change to a secret is still detected.
        write(root, ".env", "TOKEN=rotated\n");
        let c = finish(root, &b, EXCLUDES, &Limits::default(), 1).unwrap();
        assert_eq!(c.changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), [".env"]);
        assert!(stored_objects(root).iter().all(|o| !String::from_utf8_lossy(o).contains("TOKEN")));
        // And the store is ignored by git.
        let gi = std::fs::read_to_string(root.join(".maker/.gitignore")).unwrap();
        assert!(gi.lines().any(|l| l == "/cache/"), "{gi}");
    }

    #[test]
    fn scrub_removes_secret_copies_left_by_older_versions() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "src/a.rs", "fn a() {}\n");
        write(root, "k/id_rsa", "not pem but named like a key");
        write(root, "notes/n.md", PEM);
        // An older store: copies saved without the secret rule.
        let mut m = capture(root, EXCLUDES, None, &Limits::default());
        for (rel, body) in [("k/id_rsa", "not pem but named like a key"), ("notes/n.md", PEM)] {
            let h = hash_bytes(body.as_bytes());
            write_atomic(&object(root, &h), body.as_bytes()).unwrap();
            let e = m.files.get_mut(rel).unwrap();
            e.hash = Some(h);
            e.saved = true;
        }
        write_json(&manifest_file(root), &m).unwrap();
        assert_eq!(stored_objects(root).len(), 3);
        assert_eq!(scrub(root), 2);
        assert_eq!(stored_objects(root), vec![b"fn a() {}\n".to_vec()]);
        assert_eq!(scrub(root), 0, "runs once");
        // The next baseline does not trust the stale `saved` flags.
        let b = begin(root, "r2", EXCLUDES, &Limits::default()).unwrap();
        assert!(!b.before.files["notes/n.md"].saved && !b.before.files["k/id_rsa"].saved);
        assert_eq!(stored_objects(root).len(), 1);
    }

    #[test]
    fn a_run_reports_added_modified_and_deleted_files_whatever_changed_them() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "keep.txt", "same\n");
        write(root, "edit.txt", "one\n");
        write(root, "gone.txt", "bye\n");
        write(root, "target/out", "1");
        // No edit tool is involved anywhere here: plain writes, as a shell command would do.
        let c = run(root, "run-1", &Limits::default(), || {
            write(root, "edit.txt", "two\n");
            write(root, "sub/new.txt", "hi\n");
            std::fs::remove_file(root.join("gone.txt")).unwrap();
            write(root, "target/out", "2");
        });
        assert_eq!(kinds(&c), [("edit.txt", Kind::Modified), ("gone.txt", Kind::Deleted), ("sub/new.txt", Kind::Added)]);
        // Before and after contents are both retrievable.
        let edit = &c.changes[0];
        assert_eq!(read_object(root, edit.before.as_ref().unwrap().hash.as_ref().unwrap()).unwrap(), b"one\n");
        assert_eq!(read_object(root, edit.after.as_ref().unwrap().hash.as_ref().unwrap()).unwrap(), b"two\n");
        assert_eq!(read_object(root, c.changes[1].before.as_ref().unwrap().hash.as_ref().unwrap()).unwrap(), b"bye\n");
        assert_eq!(load_changes(root, "run-1").unwrap(), c);
        assert!(!before_file(root, "run-1").exists());
        assert!(load_changes(root, "run-2").is_none() && load_changes(root, "../x").is_none());
    }

    #[test]
    fn a_rewrite_of_the_same_size_within_the_same_instant_is_still_seen() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "aaaa\n");
        // The file was written just before the capture, so the cache does not vouch for it.
        let c = run(root, "run-1", &Limits::default(), || write(root, "a.txt", "bbbb\n"));
        assert_eq!(kinds(&c), [("a.txt", Kind::Modified)]);
        // And a run that changes nothing reports nothing.
        assert!(run(root, "run-2", &Limits::default(), || {}).changes.is_empty());
    }

    #[test]
    fn an_old_unchanged_file_is_not_read_again() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "content\n");
        let limits = Limits::default();
        let mut first = capture(root, EXCLUDES, None, &limits);
        // Pretend the capture happened long after the file was written, and
        // plant a marker hash: a second capture must take it from the cache.
        first.captured += 10 * RACY_NS;
        let marker = "0".repeat(64);
        first.files.get_mut("a.txt").unwrap().hash = Some(marker.clone());
        write(root, &format!(".maker/cache/claude-baselines/objects/00/{marker}"), "x");
        let second = capture(root, EXCLUDES, Some(&first), &limits);
        assert_eq!((second.files["a.txt"].hash.as_deref(), second.files["a.txt"].saved), (Some(marker.as_str()), true));
        // A changed size is never served from the cache.
        write(root, "a.txt", "content!\n");
        let third = capture(root, EXCLUDES, Some(&first), &limits);
        assert_eq!(third.files["a.txt"].hash, Some(hash_bytes(b"content!\n")));
    }

    #[test]
    fn large_files_are_detected_but_not_saved_unless_an_edit_tool_names_them_first() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let limits = Limits { max_saved: 8, budget: 1 << 20 };
        write(root, "big.txt", "a long line of text\n");
        write(root, "big2.txt", "another long line\n");
        let mut b = begin(root, "run-1", EXCLUDES, &limits).unwrap();
        assert!(!b.before.files["big.txt"].saved);
        // The edit tool's request arrives before it runs: the content is saved then.
        assert!(b.save_before_edit(root, "big.txt"));
        assert!(!b.save_before_edit(root, "missing.txt"));
        write(root, "big.txt", "a long line of text, edited\n");
        // Too late for this one: it was already rewritten (by a shell command, say).
        write(root, "big2.txt", "another long line, edited\n");
        assert!(!b.save_before_edit(root, "big2.txt"));
        let c = finish(root, &b, EXCLUDES, &limits, 1).unwrap();
        assert_eq!(kinds(&c), [("big.txt", Kind::Modified), ("big2.txt", Kind::Modified)]);
        let before = c.changes[0].before.as_ref().unwrap();
        assert!(before.saved);
        assert_eq!(read_object(root, before.hash.as_ref().unwrap()).unwrap(), b"a long line of text\n");
        assert!(!c.changes[1].before.as_ref().unwrap().saved);
    }

    #[test]
    fn the_budget_stops_saving_but_not_detecting() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "0123456789");
        write(root, "b.txt", "abcdefghij");
        let limits = Limits { max_saved: 100, budget: 15 };
        let c = run(root, "run-1", &limits, || {
            write(root, "a.txt", "0123456789!");
            write(root, "b.txt", "abcdefghij!");
        });
        assert_eq!(c.changes.len(), 2);
        let saved: Vec<bool> = c.changes.iter().map(|c| c.before.as_ref().unwrap().saved).collect();
        assert_eq!(saved.iter().filter(|s| **s).count(), 1, "{saved:?}");
    }

    #[test]
    fn old_runs_and_unreferenced_contents_are_dropped() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "v0\n");
        let limits = Limits::default();
        for i in 1..=4 {
            run(root, &format!("run-{i}"), &limits, || write(root, "a.txt", format!("v{i}\n")));
        }
        let object_of = |text: &str| object(root, &hash_bytes(text.as_bytes()));
        assert!(object_of("v0\n").is_file());
        prune(root, 2);
        assert!(load_changes(root, "run-1").is_none() && load_changes(root, "run-2").is_none());
        assert!(load_changes(root, "run-3").is_some() && load_changes(root, "run-4").is_some());
        // run-3 went from v2 to v3, run-4 from v3 to v4; v0 and v1 are unreachable.
        assert!(!object_of("v0\n").exists() && !object_of("v1\n").exists());
        assert!(object_of("v2\n").is_file() && object_of("v3\n").is_file() && object_of("v4\n").is_file());
    }

    #[test]
    fn a_run_the_app_never_closed_can_be_finished_later() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "one\n");
        begin(root, "run-1", EXCLUDES, &Limits::default()).unwrap();
        write(root, "a.txt", "two\n");
        let b = unfinished(root, "run-1").unwrap();
        let c = finish(root, &b, EXCLUDES, &Limits::default(), 5).unwrap();
        assert_eq!(kinds(&c), [("a.txt", Kind::Modified)]);
        assert!(unfinished(root, "run-1").is_none());
    }

    #[test]
    fn a_damaged_store_is_never_handed_out() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "a.txt", "one\n");
        let m = capture(root, EXCLUDES, None, &Limits::default());
        let hash = m.files["a.txt"].hash.clone().unwrap();
        std::fs::write(object(root, &hash), b"tampered").unwrap();
        assert!(read_object(root, &hash).unwrap_err().contains("damaged"));
        assert!(read_object(root, "../../etc/passwd").is_err());
    }
}
