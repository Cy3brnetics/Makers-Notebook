//! Immutable core: model weights cannot change underneath the engine, and no
//! tool or agent can write where weights and the engine live.
//!
//! * **Record and seal.** Once a download or import is verified, its
//!   SHA-256, size, mtime and partial hash (size + first and last MiB, as
//!   [`library::partial_hash`]) are recorded in `<engine dir>/integrity.json`.
//!   Files the engine itself wrote into a writable library (the built-in
//!   store, downloads, imported or transferred copies) are made read-only
//!   (`a-w`, so 0644 becomes 0444). Files indexed in place in someone else's
//!   folder (LM Studio, a read-only library) are never chmodded; they are
//!   recorded on first load instead.
//! * **Check before every load** ([`check_before_load`], [`gate_model`], called
//!   by `ServerSupervisor::start_request`): size and partial hash must match;
//!   when the mtime moved and a full SHA-256 is on record, the file is hashed
//!   in full. A mismatch marks the record `changed` and the model is refused
//!   until the user re-approves it ([`reapprove`]). [`verify_full`] hashes on
//!   demand and also catches edits the fast check cannot see.
//! * **Policy.** [`check_agent_write`] refuses any path inside the engine
//!   folder or a registered model library (resolving `..` and symbolic
//!   links); the app calls it before every tool/agent write and keeps those
//!   folders out of agent sandboxes ([`protected_roots`]).

use crate::library::{self, LibraryModel};
use crate::{now_ms, sha256_file, EngineDir};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// `<engine dir>/integrity.json`.
pub const INTEGRITY_FILE: &str = "integrity.json";
const INTEGRITY_VERSION: u32 = 1;

impl EngineDir {
    /// `<engine dir>/integrity.json`.
    pub fn integrity_file(&self) -> PathBuf {
        self.root.join(INTEGRITY_FILE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightState {
    /// Hashed in full after a verified install, or re-approved.
    Verified,
    /// Recorded on first load (in-place model): partial hash only until [`verify_full`].
    FirstSeen,
    /// No longer matches; refused until re-approved.
    Changed,
}

/// What is known about one weights file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightRecord {
    pub library_id: String,
    /// Path relative to the library root.
    pub rel: String,
    /// Last known absolute path.
    pub path: PathBuf,
    /// Full SHA-256 (lowercase hex); empty while only first seen.
    #[serde(default)]
    pub sha256: String,
    pub bytes: u64,
    pub mtime_ms: u64,
    /// SHA-256 of the size and the first and last MiB.
    pub partial: String,
    /// The engine made the file read-only.
    pub sealed: bool,
    pub state: WeightState,
    pub recorded_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IntegrityFile {
    version: u32,
    records: Vec<WeightRecord>,
}

/// Outcome of a passed load check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadVerdict {
    /// Matches its record.
    Verified,
    /// Had no record; recorded now.
    FirstSeen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FullCheck {
    pub ok: bool,
    pub recorded: String,
    pub actual: String,
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn fast_fields(path: &Path) -> Result<(u64, u64, String), String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((meta.len(), mtime_ms(&meta), library::partial_hash(path)?))
}

/// All records.
pub fn records(dir: &EngineDir) -> Result<Vec<WeightRecord>, String> {
    let p = dir.integrity_file();
    match fs::read(&p) {
        Ok(b) => {
            let f: IntegrityFile = serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
            if f.version > INTEGRITY_VERSION {
                return Err(format!("{} was written by a newer version", p.display()));
            }
            Ok(f.records)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Load, change and save the records under a lock (the app and the CLI may both write).
fn with_records<T>(dir: &EngineDir, f: impl FnOnce(&mut Vec<WeightRecord>) -> Result<T, String>) -> Result<T, String> {
    fs::create_dir_all(dir.root()).map_err(|e| format!("{}: {e}", dir.root().display()))?;
    let lock_path = dir.root().join("integrity.lock");
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    lock.lock().map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let mut recs = records(dir)?;
    let out = f(&mut recs)?;
    let path = dir.integrity_file();
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(&IntegrityFile { version: INTEGRITY_VERSION, records: recs }).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(out)
}

fn upsert(recs: &mut Vec<WeightRecord>, r: WeightRecord) {
    recs.retain(|x| !(x.library_id == r.library_id && x.rel == r.rel));
    recs.push(r);
}

/// Make a file read-only (clear every write bit). Returns whether it really
/// is read-only afterwards (some filesystems, e.g. vfat, ignore modes).
pub fn seal(path: &Path) -> Result<bool, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ro = perms.mode() & !0o222;
        if ro != perms.mode() {
            perms.set_mode(ro);
            fs::set_permissions(path, perms).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    #[cfg(not(unix))]
    {
        if !perms.readonly() {
            perms.set_readonly(true);
            fs::set_permissions(path, perms).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(fs::metadata(path).map(|m| m.permissions().readonly()).unwrap_or(false))
}

/// Give the owner write access back (before the engine itself replaces or deletes a sealed file).
pub fn unseal(path: &Path) -> Result<(), String> {
    let Ok(meta) = fs::metadata(path) else { return Ok(()) };
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if perms.mode() & 0o200 == 0 {
            perms.set_mode(perms.mode() | 0o200);
            fs::set_permissions(path, perms).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    #[cfg(not(unix))]
    {
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(path, perms).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Record a verified install. `sha256` is the hash the download already
/// verified (hashed now when `None`); `seal` when the file lives in a
/// writable library the app owns and was written by the engine.
pub fn record_install(dir: &EngineDir, library_id: &str, rel: &str, path: &Path, sha256: Option<&str>, seal_it: bool) -> Result<WeightRecord, String> {
    let sha = match sha256.map(|s| s.trim().trim_start_matches("sha256:").to_ascii_lowercase()).filter(|s| s.len() == 64) {
        Some(s) => s,
        None => sha256_file(path)?.1,
    };
    // A filesystem that refuses modes still gets the record.
    let sealed = seal_it && seal(path).unwrap_or(false);
    let (bytes, mtime, partial) = fast_fields(path)?;
    let rec = WeightRecord {
        library_id: library_id.to_string(),
        rel: rel.to_string(),
        path: path.to_path_buf(),
        sha256: sha,
        bytes,
        mtime_ms: mtime,
        partial,
        sealed,
        state: WeightState::Verified,
        recorded_ms: now_ms(),
        approved_ms: None,
        problem: None,
    };
    with_records(dir, |recs| {
        upsert(recs, rec.clone());
        Ok(())
    })?;
    Ok(rec)
}

type Checked = Result<Result<LoadVerdict, String>, String>;

/// Mark a record changed and return the refusal.
fn changed(r: &mut WeightRecord, why: String) -> Checked {
    r.state = WeightState::Changed;
    r.problem = Some(why);
    Ok(Err(refusal(r)))
}

fn refusal(r: &WeightRecord) -> String {
    let recorded = if r.sha256.is_empty() { "partial hash on record only".to_string() } else { format!("recorded SHA-256 {}", r.sha256) };
    format!(
        "model file {} changed since it was verified ({}; {recorded}). It was not loaded. If you trust the file as it is now, re-approve it: Models column, select the model, Integrity, Re-approve",
        r.path.display(),
        r.problem.as_deref().unwrap_or("contents differ")
    )
}

/// The fast check before loading one file (see the module docs). `Err` = refuse to load.
pub fn check_before_load(dir: &EngineDir, library_id: &str, rel: &str, path: &Path) -> Result<LoadVerdict, String> {
    let outcome = with_records(dir, |recs| {
        let Some(r) = recs.iter_mut().find(|r| r.library_id == library_id && r.rel == rel) else {
            let (bytes, mtime, partial) = fast_fields(path)?;
            recs.push(WeightRecord {
                library_id: library_id.to_string(),
                rel: rel.to_string(),
                path: path.to_path_buf(),
                sha256: String::new(),
                bytes,
                mtime_ms: mtime,
                partial,
                sealed: false,
                state: WeightState::FirstSeen,
                recorded_ms: now_ms(),
                approved_ms: None,
                problem: None,
            });
            return Ok(Ok(LoadVerdict::FirstSeen));
        };
        r.path = path.to_path_buf();
        if r.state == WeightState::Changed {
            return Ok(Err(refusal(r)));
        }
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) => return Ok(Err(format!("model file {} cannot be read: {e}", path.display()))),
        };
        if meta.len() != r.bytes {
            return changed(r, format!("size {} bytes, recorded {}", meta.len(), r.bytes));
        }
        if library::partial_hash(path)? != r.partial {
            return changed(r, "the first or last MiB differs".into());
        }
        let mtime = mtime_ms(&meta);
        if mtime != r.mtime_ms {
            // The timestamp moved: with a full hash on record, only it can tell.
            if !r.sha256.is_empty() && sha256_file(path)?.1 != r.sha256 {
                return changed(r, "modified (full SHA-256 differs)".into());
            }
            r.mtime_ms = mtime;
        }
        Ok(Ok(LoadVerdict::Verified))
    })?;
    outcome
}

/// Check every file a model load uses (weights, split shards, and the projector when present).
pub fn gate_model(dir: &EngineDir, model: &LibraryModel) -> Result<(), String> {
    let depth = Path::new(&model.entry.path).components().count();
    let root = model.abs_path.ancestors().nth(depth).map(Path::to_path_buf).unwrap_or_default();
    let mut files: Vec<(String, PathBuf)> = vec![(model.entry.path.clone(), model.abs_path.clone())];
    files.extend(model.extra_files.iter().map(|r| (r.clone(), root.join(r))));
    if let (Some(rel), Some(abs)) = (&model.entry.mmproj, &model.mmproj_abs) {
        if abs.is_file() {
            files.push((rel.clone(), abs.clone()));
        }
    }
    for (rel, abs) in files {
        check_before_load(dir, &model.library_id, &rel, &abs)?;
    }
    Ok(())
}

/// Hash the whole file and compare with the record. A mismatch marks the
/// record `changed` (loads are refused until [`reapprove`]); a first-seen
/// record whose fast fields still match gets its full hash filled in.
pub fn verify_full(dir: &EngineDir, library_id: &str, rel: &str, path: &Path) -> Result<FullCheck, String> {
    let (_, actual) = sha256_file(path)?;
    let (bytes, mtime, partial) = fast_fields(path)?;
    with_records(dir, |recs| {
        let Some(r) = recs.iter_mut().find(|r| r.library_id == library_id && r.rel == rel) else {
            recs.push(WeightRecord {
                library_id: library_id.to_string(),
                rel: rel.to_string(),
                path: path.to_path_buf(),
                sha256: actual.clone(),
                bytes,
                mtime_ms: mtime,
                partial,
                sealed: false,
                state: WeightState::FirstSeen,
                recorded_ms: now_ms(),
                approved_ms: None,
                problem: None,
            });
            return Ok(FullCheck { ok: true, recorded: actual.clone(), actual: actual.clone() });
        };
        r.path = path.to_path_buf();
        let ok = if r.sha256.is_empty() {
            let same = r.bytes == bytes && r.partial == partial && r.state != WeightState::Changed;
            if same {
                r.sha256 = actual.clone();
                r.mtime_ms = mtime;
            }
            same
        } else {
            r.sha256 == actual && r.state != WeightState::Changed
        };
        if !ok {
            r.state = WeightState::Changed;
            r.problem = Some("full SHA-256 check failed".into());
        } else if r.sha256 == actual {
            r.mtime_ms = mtime;
        }
        Ok(FullCheck { ok, recorded: r.sha256.clone(), actual: actual.clone() })
    })
}

/// The user accepts the file as it is now: hash it in full, record it as
/// verified and seal it again if the engine owns it.
pub fn reapprove(dir: &EngineDir, library_id: &str, rel: &str, path: &Path) -> Result<WeightRecord, String> {
    let sealed_before = records(dir)?.iter().any(|r| r.library_id == library_id && r.rel == rel && r.sealed);
    let (_, sha) = sha256_file(path)?;
    let sealed = sealed_before && seal(path).unwrap_or(false);
    let (bytes, mtime, partial) = fast_fields(path)?;
    let rec = WeightRecord {
        library_id: library_id.to_string(),
        rel: rel.to_string(),
        path: path.to_path_buf(),
        sha256: sha,
        bytes,
        mtime_ms: mtime,
        partial,
        sealed,
        state: WeightState::Verified,
        recorded_ms: now_ms(),
        approved_ms: Some(now_ms()),
        problem: None,
    };
    with_records(dir, |recs| {
        upsert(recs, rec.clone());
        Ok(())
    })?;
    Ok(rec)
}

/// Drop the record of a deleted file.
pub fn forget(dir: &EngineDir, library_id: &str, rel: &str) -> Result<(), String> {
    with_records(dir, |recs| {
        recs.retain(|r| !(r.library_id == library_id && r.rel == rel));
        Ok(())
    })
}

/// Drop the record(s) of a file by its absolute path.
pub fn forget_path(dir: &EngineDir, path: &Path) -> Result<(), String> {
    with_records(dir, |recs| {
        recs.retain(|r| r.path != path);
        Ok(())
    })
}

/// A file moved within a filesystem (same bytes): keep its record under the
/// new library and path, sealed when the engine owns the destination.
pub fn relocate(dir: &EngineDir, from: &Path, to_library: &str, to_rel: &str, to: &Path, seal_it: bool) -> Result<(), String> {
    let sealed = seal_it && seal(to).unwrap_or(false);
    with_records(dir, |recs| {
        if let Some(i) = recs.iter().position(|r| r.path == from) {
            let mut r = recs.remove(i);
            r.library_id = to_library.to_string();
            r.rel = to_rel.to_string();
            r.path = to.to_path_buf();
            r.sealed = r.sealed || sealed;
            upsert(recs, r);
        }
        Ok(())
    })
}

// ------------------------------------------------------------------ policy

/// Folders no tool or agent may ever write: the engine folder (weights,
/// runtime binaries, settings) and every registered model library (offline
/// ones at their last known path). Canonical where they exist.
pub fn protected_roots(dir: &EngineDir) -> Vec<PathBuf> {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut v = vec![canon(dir.root())];
    if let Ok(libs) = library::load_libraries(dir) {
        for l in libs {
            let p = canon(&l.path);
            if !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

/// Canonical form of a path that may not exist yet: the longest existing
/// ancestor is resolved (symbolic links, `..`), the rest must be plain names.
fn resolve_target(target: &Path) -> Result<PathBuf, String> {
    let abs = if target.is_absolute() { target.to_path_buf() } else { std::env::current_dir().map_err(|e| e.to_string())?.join(target) };
    let mut existing = abs.clone();
    let mut rest = Vec::new();
    while fs::symlink_metadata(&existing).is_err() {
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => return Err(format!("{} cannot be resolved", target.display())),
        }
    }
    let mut out = existing.canonicalize().map_err(|e| format!("{}: {e}", existing.display()))?;
    for name in rest.into_iter().rev() {
        match Path::new(&name).components().next() {
            Some(Component::Normal(_)) => out.push(name),
            _ => return Err(format!("{} cannot be resolved", target.display())),
        }
    }
    Ok(out)
}

/// Refuse a tool or agent write to `target` inside the engine folder or a
/// model library. Unresolvable paths are refused too.
pub fn check_agent_write(dir: &EngineDir, target: &Path) -> Result<(), String> {
    let t = resolve_target(target).map_err(|e| format!("{e}; refusing a write that might reach the model engine"))?;
    for root in protected_roots(dir) {
        if t.starts_with(&root) {
            return Err(format!(
                "{} is inside {}, which holds model weights or the model engine; tools and agents never write there",
                target.display(),
                root.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealing_and_records_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path().join("engine"));
        let p = tmp.path().join("m.gguf");
        fs::write(&p, vec![3u8; 4096]).unwrap();
        let r = record_install(&dir, "default", "a/m.gguf", &p, None, true).unwrap();
        assert!(fs::metadata(&p).unwrap().permissions().readonly());
        assert_eq!(records(&dir).unwrap(), vec![r.clone()]);
        unseal(&p).unwrap();
        assert!(!fs::metadata(&p).unwrap().permissions().readonly());
        let moved = tmp.path().join("n.gguf");
        fs::rename(&p, &moved).unwrap();
        relocate(&dir, &p, "usb", "b/n.gguf", &moved, true).unwrap();
        let rs = records(&dir).unwrap();
        assert_eq!((rs[0].library_id.as_str(), rs[0].rel.as_str()), ("usb", "b/n.gguf"));
        assert_eq!(check_before_load(&dir, "usb", "b/n.gguf", &moved).unwrap(), LoadVerdict::Verified);
        forget(&dir, "usb", "b/n.gguf").unwrap();
        assert!(records(&dir).unwrap().is_empty());
    }

    #[test]
    fn unresolvable_targets_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path().join("engine"));
        fs::create_dir_all(dir.models_dir()).unwrap();
        assert!(check_agent_write(&dir, &tmp.path().join("nope/../engine/models/x.gguf")).is_err());
        assert!(check_agent_write(&dir, &tmp.path().join("work/a.txt")).is_ok());
    }
}
