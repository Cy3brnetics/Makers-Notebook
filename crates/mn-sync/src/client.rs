//! One sync pass: scan, compare with the base manifest and the hub, act.

use crate::merge::{conflict_name, merge3, mergeable};
use crate::plan::{decide, Action};
use crate::rules::{Rules, Verdict};
use crate::scan::{mtime_ms, scan, LocalFile};
use crate::{check_path, hash_bytes, PutResult, Remote, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// Device-local sync state: `.maker/sync/state.json` (never synced).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Hub revision seen at the end of the last pass.
    pub rev: u64,
    /// Last agreed version of each file.
    pub base: BTreeMap<String, LocalFile>,
}

pub const STATE_REL: &str = ".maker/sync/state.json";

impl State {
    pub fn load(root: &Path) -> State {
        fs::read(root.join(STATE_REL)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        write_atomic(&root.join(STATE_REL), &serde_json::to_vec_pretty(self).expect("state serializes"))
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Report {
    pub rev: u64,
    pub uploaded: Vec<String>,
    pub downloaded: Vec<String>,
    /// (path, trash entry `<stamp>/<path>`)
    pub trashed: Vec<(String, String)>,
    pub deleted_remote: Vec<String>,
    pub merged: Vec<String>,
    /// (path, conflict copy)
    pub conflicts: Vec<(String, String)>,
    /// (path, reason)
    pub skipped: Vec<(String, String)>,
    /// Something changed on the hub mid-pass; run again.
    pub retry: bool,
    /// Sync is off for this project (VCS tree without includes).
    pub inactive: bool,
}

impl Report {
    pub fn changed_local(&self) -> Vec<String> {
        let mut v: Vec<String> = self.downloaded.iter().chain(&self.merged).cloned().collect();
        v.extend(self.trashed.iter().map(|t| t.0.clone()));
        v.extend(self.conflicts.iter().flat_map(|c| [c.0.clone(), c.1.clone()]));
        v
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".mn-sync-tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn local_entry(abs: &Path, hash: String) -> LocalFile {
    let m = fs::metadata(abs).ok();
    LocalFile { hash, size: m.as_ref().map(|m| m.len()).unwrap_or(0), mtime: m.as_ref().map(mtime_ms).unwrap_or(0) }
}

/// Run one pass. `device` names this machine in conflict copies.
pub fn sync_once(root: &Path, rules: &Rules, remote: &mut dyn Remote, device: &str) -> Result<Report> {
    sync_held(root, rules, remote, device, &BTreeSet::new())
}

/// Like [`sync_once`], but never writes local files in `held` (open in an
/// editor with unsaved edits): their remote changes wait until the editor
/// saves, and are then merged three-way instead of being overwritten.
pub fn sync_held(root: &Path, rules: &Rules, remote: &mut dyn Remote, device: &str, held: &BTreeSet<String>) -> Result<Report> {
    let mut rep = Report::default();
    let mut state = State::load(root);
    if !rules.active() {
        rep.inactive = true;
        return Ok(rep);
    }
    let local = scan(root, rules, &state.base)?;
    let manifest = remote.manifest()?;
    rep.rev = manifest.rev;

    // Paths whose local state is unknown: never treat them as deleted.
    let mut unknown: BTreeSet<String> = local.too_big.iter().cloned().collect();
    for p in &local.too_big {
        rep.skipped.push((p.clone(), format!("larger than {} MiB", rules.max_bytes / 1024 / 1024)));
    }
    for (p, why) in &local.refused {
        unknown.insert(p.clone());
        rep.skipped.push((p.clone(), why.clone()));
    }

    let mut remote_files = BTreeMap::new();
    for (p, f) in &manifest.files {
        if check_path(p).is_err() {
            rep.skipped.push((p.clone(), "unsafe path on the server".into()));
            continue;
        }
        match rules.verdict(p) {
            Verdict::Sync => {
                remote_files.insert(p.clone(), f.clone());
            }
            Verdict::Out => {}
            Verdict::Refused(why) => {
                unknown.insert(p.clone());
                if !rep.skipped.iter().any(|s| &s.0 == p) {
                    rep.skipped.push((p.clone(), why));
                }
            }
        }
    }
    // Base entries for paths that are now out of scope are forgotten.
    state.base.retain(|p, _| matches!(rules.verdict(p), Verdict::Sync) || unknown.contains(p));

    let all: BTreeSet<String> = local.files.keys().chain(state.base.keys()).chain(remote_files.keys()).cloned().collect();
    // Case-insensitive file systems can't hold paths that differ only by case.
    let mut seen_lower: HashMap<String, String> = HashMap::new();
    let remote_hashes: BTreeSet<&str> = manifest.files.values().map(|f| f.hash.as_str()).collect();
    let mut by_hash: HashMap<String, String> = HashMap::new();
    for (p, f) in &local.files {
        by_hash.entry(f.hash.clone()).or_insert_with(|| p.clone());
    }
    let now = chrono::Local::now();
    let conflict_stamp = now.format("%Y-%m-%d %H%M").to_string();
    let trash_stamp = now.format("%Y%m%d-%H%M%S%.3f").to_string();

    for path in all {
        if unknown.contains(&path) {
            continue;
        }
        if let Some(first) = seen_lower.get(&path.to_lowercase()) {
            rep.skipped.push((path.clone(), format!("differs from {first} only in letter case")));
            continue;
        }
        seen_lower.insert(path.to_lowercase(), path.clone());

        let l = local.files.get(&path).map(|f| f.hash.as_str());
        let b_owned = state.base.get(&path).map(|f| f.hash.clone());
        let b = b_owned.as_deref();
        let r = remote_files.get(&path).map(|f| f.hash.as_str());
        let abs = root.join(&path);
        let action = decide(l, b, r);
        if held.contains(&path) && matches!(action, Action::Download | Action::TrashLocal | Action::Merge) {
            rep.skipped.push((path.clone(), "open with unsaved edits; syncs after you save".into()));
            continue;
        }
        let step: Result<()> = (|| {
            match action {
                Action::Adopt => match local.files.get(&path) {
                    Some(f) => {
                        state.base.insert(path.clone(), f.clone());
                    }
                    None => {
                        state.base.remove(&path);
                    }
                },
                Action::Download => {
                    let want = r.expect("download has a remote hash").to_string();
                    if current_hash(&abs) != l.map(str::to_string) {
                        rep.skipped.push((path.clone(), "edited during sync; next pass".into()));
                        rep.retry = true;
                        return Ok(());
                    }
                    let bytes = match by_hash.get(&want).and_then(|p| fs::read(root.join(p)).ok()).filter(|b| hash_bytes(b) == want) {
                        Some(b) => b,
                        None => remote.get(&path)?,
                    };
                    if hash_bytes(&bytes) != want {
                        rep.retry = true;
                        return Ok(()); // changed again on the hub
                    }
                    write_atomic(&abs, &bytes)?;
                    state.base.insert(path.clone(), local_entry(&abs, want));
                    rep.downloaded.push(path.clone());
                }
                Action::TrashLocal => {
                    if current_hash(&abs) != l.map(str::to_string) {
                        rep.retry = true;
                        return Ok(());
                    }
                    let to = root.join(".maker/trash").join(&trash_stamp).join(&path);
                    fs::create_dir_all(to.parent().expect("has parent"))?;
                    fs::rename(&abs, &to)?;
                    state.base.remove(&path);
                    rep.trashed.push((path.clone(), format!("{trash_stamp}/{path}")));
                }
                Action::Upload => {
                    let f = local.files.get(&path).expect("upload has a local file");
                    match upload(remote, root, &path, &f.hash, r, &remote_hashes)? {
                        PutResult::Ok { .. } => {
                            state.base.insert(path.clone(), f.clone());
                            rep.uploaded.push(path.clone());
                        }
                        _ => rep.retry = true,
                    }
                }
                Action::DeleteRemote => match remote.delete(&path, r.expect("delete has a remote hash"))? {
                    PutResult::Ok { .. } => {
                        state.base.remove(&path);
                        rep.deleted_remote.push(path.clone());
                    }
                    _ => rep.retry = true,
                },
                Action::Merge => {
                    let r = r.expect("merge has a remote hash").to_string();
                    let ours = fs::read(&abs)?;
                    let theirs = remote.get(&path)?;
                    if hash_bytes(&theirs) != r {
                        rep.retry = true;
                        return Ok(());
                    }
                    let base = match b {
                        Some(h) => remote.blob(h)?,
                        None => None,
                    };
                    let merged = match (base.as_deref().and_then(mergeable), mergeable(&ours), mergeable(&theirs)) {
                        (Some(bs), Some(o), Some(t)) => merge3(bs, o, t),
                        _ => None,
                    };
                    if let Some(m) = merged {
                        let h = hash_bytes(m.as_bytes());
                        write_atomic(&abs, m.as_bytes())?;
                        match upload(remote, root, &path, &h, Some(&r), &remote_hashes)? {
                            PutResult::Ok { .. } => {
                                state.base.insert(path.clone(), local_entry(&abs, h));
                                rep.merged.push(path.clone());
                            }
                            _ => rep.retry = true,
                        }
                    } else {
                        // Keep both: the hub's version keeps the path.
                        // A free name: two conflicts on one file within the
                        // same minute used to get the same name, and the
                        // second copy overwrote the first (found by the
                        // multi-device property test, tests/prop_converge.rs).
                        let taken = |c: &str| root.join(c).exists() || manifest.files.contains_key(c);
                        let mut copy = conflict_name(&path, device, &conflict_stamp);
                        let mut n = 2;
                        while taken(&copy) {
                            copy = conflict_name(&path, device, &format!("{conflict_stamp} {n}"));
                            n += 1;
                        }
                        let copy_abs = root.join(&copy);
                        write_atomic(&copy_abs, &ours)?;
                        write_atomic(&abs, &theirs)?;
                        state.base.insert(path.clone(), local_entry(&abs, r.clone()));
                        let ch = hash_bytes(&ours);
                        if let PutResult::Ok { .. } = upload(remote, root, &copy, &ch, None, &remote_hashes)? {
                            state.base.insert(copy.clone(), local_entry(&copy_abs, ch));
                        }
                        rep.conflicts.push((path.clone(), copy));
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = step {
            rep.skipped.push((path.clone(), e.to_string()));
        }
    }
    state.rev = manifest.rev.max(state.rev);
    state.save(root)?;
    Ok(rep)
}

fn current_hash(abs: &Path) -> Option<String> {
    fs::read(abs).ok().map(|b| hash_bytes(&b))
}

/// Conditional upload, reusing a blob the hub already has when possible.
fn upload(remote: &mut dyn Remote, root: &Path, path: &str, hash: &str, if_match: Option<&str>, known: &BTreeSet<&str>) -> Result<PutResult> {
    if known.contains(hash) {
        let r = remote.put(path, hash, None, if_match)?;
        if r != PutResult::NeedData {
            return Ok(r);
        }
    }
    let bytes = fs::read(root.join(path))?;
    if hash_bytes(&bytes) != hash {
        return Ok(PutResult::Conflict { current: None }); // edited during the pass
    }
    remote.put(path, hash, Some(&bytes), if_match)
}
