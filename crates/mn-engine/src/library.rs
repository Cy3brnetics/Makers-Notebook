//! Model libraries on any drive (ADR 0024, "Model libraries on other drives").
//!
//! - `<engine dir>/libraries.json` (versioned): the registered libraries. The
//!   built-in store (`<engine dir>/models`, indexed by `models/index.json`) is
//!   always the `default` library.
//! - `<engine dir>/library-index.json`: models found in the other libraries,
//!   imported **in place** (never copied, never written next to the model),
//!   keyed by library id + relative path, with size, mtime and a partial hash
//!   (SHA-256 of the size and the first and last 1 MiB).
//! - A library whose drive is unplugged is *offline*: its models stay in the
//!   index ("on drive X — not connected") and come back when the filesystem
//!   with the same UUID is mounted again, even under another mount path.
//! - [`transfer_model`]: copy/move a model (+ projector and split shards)
//!   between libraries: free-space check, resumable `.mnpart`, SHA-256
//!   verification of the written file against the source, atomic rename.

use crate::bench::BenchResult;
use crate::drive::{self, DriveInfo, DriveKind, VolumeTable};
use crate::gguf;
use crate::runplan;
use crate::store::{self, ModelEntry, ModelSource};
use crate::{hex_encode, now_ms, EngineDir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Current `libraries.json` format version.
pub const LIBRARIES_VERSION: u32 = 1;
/// Current `library-index.json` format version.
pub const LIBRARY_INDEX_VERSION: u32 = 1;
/// Id of the built-in store library (`<engine dir>/models`).
pub const DEFAULT_LIBRARY_ID: &str = "default";
/// Smallest `.gguf` indexed by a library scan (1 MiB).
pub const LIBRARY_MIN_BYTES: u64 = 1024 * 1024;
/// Bytes hashed at each end of a file for the partial hash (1 MiB).
pub const PARTIAL_HASH_SPAN: u64 = 1024 * 1024;
/// Extra free space required on the destination beyond the files (64 MiB).
pub const FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// Suffix for in-progress transfer files.
pub const PART_SUFFIX: &str = ".mnpart";

/// Where a library lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    Internal,
    External,
    Network,
}

/// One registered model library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    /// Last known absolute path (canonical when added).
    pub path: PathBuf,
    pub kind: LibraryKind,
    /// The user marked it read-only: the engine never writes into it.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub added_ms: u64,
    #[serde(default)]
    pub last_seen_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_label: Option<String>,
    /// Path of the library inside its filesystem (finds it under a new mount point).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_path: Option<String>,
    /// Mount source when added (`/dev/sdb1`, `nas:/export`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_type: Option<String>,
    #[serde(default = "unknown_drive")]
    pub drive: DriveKind,
    #[serde(default)]
    pub rotational: bool,
    #[serde(default)]
    pub removable: bool,
    /// Default destination for new downloads (exactly one library has it).
    #[serde(default)]
    pub preferred_for_new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench: Option<BenchResult>,
}

fn unknown_drive() -> DriveKind {
    DriveKind::Unknown
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LibrariesFile {
    version: u32,
    libraries: Vec<Library>,
}

/// GGUF facts kept in the index so offline models still show sizes and MoE info.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GgufBrief {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u32>,
    #[serde(default)]
    pub expert_count: u32,
    #[serde(default)]
    pub expert_used_count: u32,
}

/// A model indexed in place in a non-default library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryIndexEntry {
    pub library_id: String,
    /// `path`, `mmproj` are relative to the library root.
    #[serde(flatten)]
    pub entry: ModelEntry,
    #[serde(default)]
    pub mtime_ms: u64,
    #[serde(default)]
    pub partial_hash: String,
    /// Further split shards (`-00002-of-0000N.gguf`, ...), relative paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gguf: Option<GgufBrief>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LibraryIndexFile {
    version: u32,
    entries: Vec<LibraryIndexEntry>,
}

/// Drive badge shown next to a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveBadge {
    #[serde(rename = "type")]
    pub kind: DriveKind,
    pub removable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// A model in any library, merged for listing and serving.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryModel {
    #[serde(flatten)]
    pub entry: ModelEntry,
    pub library_id: String,
    pub library_name: String,
    pub library_kind: LibraryKind,
    pub abs_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj_abs: Option<PathBuf>,
    pub online: bool,
    pub read_only: bool,
    pub on_drive: DriveBadge,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gguf: Option<GgufBrief>,
}

impl LibraryModel {
    /// All files belonging to the model (model, shards, projector), absolute.
    pub fn all_files(&self, root: &Path) -> Vec<PathBuf> {
        let mut v = vec![self.abs_path.clone()];
        v.extend(self.extra_files.iter().map(|r| root.join(r)));
        if let Some(m) = &self.mmproj_abs {
            v.push(m.clone());
        }
        v
    }
}

/// A library with its live status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryView {
    #[serde(flatten)]
    pub library: Library,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<PathBuf>,
    pub free_bytes: u64,
    pub total_bytes: u64,
    /// Read-only by user choice, `ro` mount, or no write permission.
    pub effective_read_only: bool,
    pub model_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_info: Option<DriveInfo>,
}

impl EngineDir {
    /// `<engine dir>/libraries.json`.
    pub fn libraries_file(&self) -> PathBuf {
        self.root.join("libraries.json")
    }

    /// `<engine dir>/library-index.json`.
    pub fn library_index_file(&self) -> PathBuf {
        self.root.join("library-index.json")
    }
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &json).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The built-in store as a library record.
pub fn default_library(dir: &EngineDir) -> Library {
    Library {
        id: DEFAULT_LIBRARY_ID.into(),
        name: "Built-in store".into(),
        path: dir.models_dir(),
        kind: LibraryKind::Internal,
        read_only: false,
        added_ms: 0,
        last_seen_ms: 0,
        volume_uuid: None,
        volume_label: None,
        volume_path: None,
        volume_source: None,
        fs_type: None,
        drive: DriveKind::Unknown,
        rotational: false,
        removable: false,
        preferred_for_new: true,
        bench: None,
    }
}

fn normalize(dir: &EngineDir, mut libs: Vec<Library>) -> Vec<Library> {
    let mut default = match libs.iter().position(|l| l.id == DEFAULT_LIBRARY_ID) {
        Some(i) => libs.remove(i),
        None => default_library(dir),
    };
    // The built-in store follows the engine dir and is never read-only.
    default.path = dir.models_dir();
    default.read_only = false;
    let mut seen = BTreeSet::new();
    libs.retain(|l| !l.id.is_empty() && seen.insert(l.id.clone()));
    libs.insert(0, default);
    let preferred: Vec<usize> = libs.iter().enumerate().filter(|(_, l)| l.preferred_for_new).map(|(i, _)| i).collect();
    let keep = preferred.first().copied().unwrap_or(0);
    for (i, l) in libs.iter_mut().enumerate() {
        l.preferred_for_new = i == keep;
    }
    libs
}

/// Parse `libraries.json` text, migrating older shapes:
/// a bare JSON array (pre-versioned) or a versioned object. A newer version is an error
/// (so an older app never overwrites a newer file).
pub fn parse_libraries(dir: &EngineDir, text: &str) -> Result<Vec<Library>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("libraries.json: {e}"))?;
    let libs: Vec<Library> = match &v {
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(migrate_v0_item)
            .collect(),
        serde_json::Value::Object(o) => {
            let ver = o.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            if ver > LIBRARIES_VERSION {
                return Err(format!(
                    "libraries.json version {ver} is newer than this app supports ({LIBRARIES_VERSION})"
                ));
            }
            let f: LibrariesFile = serde_json::from_value(v.clone()).map_err(|e| format!("libraries.json: {e}"))?;
            f.libraries
        }
        _ => return Err("libraries.json: expected an object".into()),
    };
    Ok(normalize(dir, libs))
}

/// v0 items: `{id?, name?, path, read_only?}` from the unversioned list.
fn migrate_v0_item(it: &serde_json::Value) -> Option<Library> {
    let path = PathBuf::from(it.get("path")?.as_str()?);
    let id = it
        .get("id")
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| library_id_for(&path, 0));
    let name = it
        .get("name")
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| default_name(&path));
    Some(Library {
        id,
        name,
        kind: LibraryKind::Internal,
        read_only: it.get("read_only").and_then(|x| x.as_bool()).unwrap_or(false),
        preferred_for_new: false,
        ..Library { path, ..default_library(&EngineDir::new("/")) }
    })
}

/// Load `libraries.json` (the default library alone when absent).
pub fn load_libraries(dir: &EngineDir) -> Result<Vec<Library>, String> {
    let path = dir.libraries_file();
    match fs::read_to_string(&path) {
        Ok(text) => parse_libraries(dir, &text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(normalize(dir, Vec::new())),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Save `libraries.json` atomically.
pub fn save_libraries(dir: &EngineDir, libs: &[Library]) -> Result<(), String> {
    let libs = normalize(dir, libs.to_vec());
    atomic_write_json(&dir.libraries_file(), &LibrariesFile { version: LIBRARIES_VERSION, libraries: libs })
}

/// Load `library-index.json` (empty when absent).
pub fn load_library_index(dir: &EngineDir) -> Result<Vec<LibraryIndexEntry>, String> {
    let path = dir.library_index_file();
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let f: LibraryIndexFile = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if f.version > LIBRARY_INDEX_VERSION {
        return Err(format!("{}: version {} is newer than supported", path.display(), f.version));
    }
    Ok(f.entries)
}

/// Save `library-index.json` atomically.
pub fn save_library_index(dir: &EngineDir, entries: &[LibraryIndexEntry]) -> Result<(), String> {
    atomic_write_json(
        &dir.library_index_file(),
        &LibraryIndexFile { version: LIBRARY_INDEX_VERSION, entries: entries.to_vec() },
    )
}

fn default_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn library_id_for(path: &Path, salt: u64) -> String {
    let mut h = Sha256::new();
    h.update(path.to_string_lossy().as_bytes());
    h.update(salt.to_le_bytes());
    format!("lib-{}", &hex_encode(&h.finalize())[..10])
}

// ------------------------------------------------------------------ path safety

/// Check that `rel` is a plain relative path (no `..`, no root, no prefix, no NUL).
pub fn validate_rel_path(rel: &str) -> Result<(), String> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') {
        return Err(format!("unsafe relative path {rel:?}"));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(format!("unsafe relative path {rel:?} (absolute)"));
    }
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            _ => return Err(format!("unsafe relative path {rel:?}")),
        }
    }
    Ok(())
}

/// Join `rel` under `root`; if the target exists, resolve symlinks and require
/// it to stay inside the (canonical) library root.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_rel_path(rel)?;
    let joined = root.join(rel);
    let canon_root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
    // Check the deepest existing ancestor (the file itself when it exists).
    let mut probe = joined.clone();
    loop {
        if fs::symlink_metadata(&probe).is_ok() {
            let canon = probe
                .canonicalize()
                .map_err(|e| format!("{}: {e}", probe.display()))?;
            if !canon.starts_with(&canon_root) {
                return Err(format!(
                    "{} resolves outside the library ({})",
                    joined.display(),
                    canon.display()
                ));
            }
            break;
        }
        if !probe.pop() || probe == *root {
            break;
        }
    }
    Ok(joined)
}

const FORBIDDEN_ROOTS: &[&str] = &["/proc", "/sys", "/dev", "/boot", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/var/lib"];

/// Validate a folder the user wants to add as a library; returns its canonical path.
pub fn validate_library_path(dir: &EngineDir, existing: &[Library], path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    let canon = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    if !canon.is_dir() {
        return Err(format!("{} is not a folder", canon.display()));
    }
    if canon.parent().is_none() {
        return Err("the filesystem root cannot be a model library".into());
    }
    for f in FORBIDDEN_ROOTS {
        if canon.starts_with(f) {
            return Err(format!("{} is a system folder", canon.display()));
        }
    }
    if let Ok(engine_root) = dir.root().canonicalize() {
        if canon.starts_with(&engine_root) || engine_root.starts_with(&canon) {
            return Err(format!("{} overlaps the engine folder {}", canon.display(), engine_root.display()));
        }
    }
    for l in existing {
        let other = l.path.canonicalize().unwrap_or_else(|_| l.path.clone());
        if canon.starts_with(&other) || other.starts_with(&canon) {
            return Err(format!("{} overlaps the library \"{}\" ({})", canon.display(), l.name, other.display()));
        }
    }
    Ok(canon)
}

// ------------------------------------------------------------------ status

/// Resolution of a library against the current mounts.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub online: bool,
    pub path: Option<PathBuf>,
    pub drive: Option<DriveInfo>,
    pub note: Option<String>,
}

/// Decide whether `lib` is online and where (handles changed mount paths).
pub fn resolve_library(lib: &Library, table: &VolumeTable) -> Resolved {
    if lib.id == DEFAULT_LIBRARY_ID {
        let probe_at = existing_ancestor(&lib.path);
        return Resolved { online: true, path: Some(lib.path.clone()), drive: Some(drive::probe_path(table, &probe_at)), note: None };
    }
    let label = lib.volume_label.clone().unwrap_or_else(|| lib.name.clone());
    let offline = |note: String| Resolved { online: false, path: None, drive: None, note: Some(note) };
    let here = lib.path.is_dir().then(|| drive::probe_path(table, &lib.path));
    match (&lib.volume_uuid, &lib.volume_source) {
        (Some(uuid), _) => {
            if let Some(info) = &here {
                if info.volume_uuid.as_deref() == Some(uuid.as_str()) {
                    return Resolved { online: true, path: Some(lib.path.clone()), drive: here, note: None };
                }
            }
            if let Some(vp) = &lib.volume_path {
                for cand in table.locate(uuid, vp) {
                    if cand.is_dir() {
                        let info = drive::probe_path(table, &cand);
                        let note = Some(format!("drive is now mounted at {}", cand.display()));
                        return Resolved { online: true, path: Some(cand), drive: Some(info), note };
                    }
                }
            }
            offline(format!("on drive \"{label}\" — not connected"))
        }
        (None, Some(src)) => match &here {
            Some(info) if info.device.as_deref() == Some(src.as_str()) => {
                Resolved { online: true, path: Some(lib.path.clone()), drive: here, note: None }
            }
            Some(_) => offline(format!("\"{label}\" ({src}) is not mounted")),
            None => offline(format!("\"{label}\" ({src}) is not mounted")),
        },
        (None, None) => match here {
            Some(info) => Resolved { online: true, path: Some(lib.path.clone()), drive: Some(info), note: None },
            None => offline(format!("folder {} not found", lib.path.display())),
        },
    }
}

fn existing_ancestor(p: &Path) -> PathBuf {
    let mut cur = p.to_path_buf();
    while !cur.exists() {
        if !cur.pop() {
            return PathBuf::from("/");
        }
    }
    cur
}

fn effective_read_only(lib: &Library, r: &Resolved) -> bool {
    if lib.id == DEFAULT_LIBRARY_ID {
        return false;
    }
    lib.read_only
        || r.drive.as_ref().is_some_and(|d| d.read_only_mount)
        || r.path.as_ref().is_some_and(|p| !drive::dir_writable(p))
}

/// Resolve every library, persist moved paths / `last_seen_ms`, and count models.
pub fn library_views(dir: &EngineDir, table: &VolumeTable) -> Result<Vec<LibraryView>, String> {
    let mut libs = load_libraries(dir)?;
    let index = load_library_index(dir)?;
    let default_count = store::load_index(dir)?.len();
    let mut changed = false;
    let mut out = Vec::with_capacity(libs.len());
    for lib in libs.iter_mut() {
        let r = resolve_library(lib, table);
        if r.online && lib.id != DEFAULT_LIBRARY_ID {
            if let Some(p) = &r.path {
                if *p != lib.path {
                    lib.path = p.clone();
                    changed = true;
                }
            }
            let now = now_ms();
            if now.saturating_sub(lib.last_seen_ms) > 60_000 {
                lib.last_seen_ms = now;
                changed = true;
            }
        }
        if let Some(d) = &r.drive {
            if lib.id == DEFAULT_LIBRARY_ID && (lib.drive != d.kind || lib.removable != d.removable) {
                lib.drive = d.kind;
                lib.removable = d.removable;
                lib.rotational = d.rotational.unwrap_or(false);
                changed = true;
            }
        }
        let model_count = if lib.id == DEFAULT_LIBRARY_ID {
            default_count
        } else {
            index.iter().filter(|e| e.library_id == lib.id).count()
        };
        out.push(LibraryView {
            online: r.online,
            resolved_path: r.path.clone(),
            free_bytes: r.drive.as_ref().map(|d| d.free_bytes).unwrap_or(0),
            total_bytes: r.drive.as_ref().map(|d| d.total_bytes).unwrap_or(0),
            effective_read_only: effective_read_only(lib, &r),
            model_count,
            note: r.note.clone(),
            drive_info: r.drive.clone(),
            library: lib.clone(),
        });
    }
    if changed {
        save_libraries(dir, &libs)?;
    }
    Ok(out)
}

/// Register `path` as a library. Detects drive type, UUID and writability.
pub fn add_library(
    dir: &EngineDir,
    table: &VolumeTable,
    path: &Path,
    name: Option<&str>,
    read_only: bool,
) -> Result<Library, String> {
    let mut libs = load_libraries(dir)?;
    let canon = validate_library_path(dir, &libs, path)?;
    let info = drive::probe_path(table, &canon);
    let kind = if info.is_network() {
        LibraryKind::Network
    } else if info.removable {
        LibraryKind::External
    } else {
        LibraryKind::Internal
    };
    let now = now_ms();
    let mut salt = now;
    let mut id = library_id_for(&canon, salt);
    while libs.iter().any(|l| l.id == id) {
        salt += 1;
        id = library_id_for(&canon, salt);
    }
    let lib = Library {
        id,
        name: name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| {
            match &info.volume_label {
                Some(l) => format!("{} ({l})", default_name(&canon)),
                None => default_name(&canon),
            }
        }),
        path: canon.clone(),
        kind,
        read_only: read_only || info.read_only_mount || !drive::dir_writable(&canon),
        added_ms: now,
        last_seen_ms: now,
        volume_uuid: info.volume_uuid.clone(),
        volume_label: info.volume_label.clone(),
        volume_path: info.volume_path.clone(),
        volume_source: info.device.clone(),
        fs_type: info.fs_type.clone(),
        drive: info.kind,
        rotational: info.rotational.unwrap_or(false),
        removable: info.removable,
        preferred_for_new: false,
        bench: None,
    };
    libs.push(lib.clone());
    save_libraries(dir, &libs)?;
    Ok(lib)
}

/// Unregister a library (its files are never touched). The default cannot be removed.
pub fn remove_library(dir: &EngineDir, id: &str) -> Result<Library, String> {
    if id == DEFAULT_LIBRARY_ID {
        return Err("the built-in store cannot be removed".into());
    }
    let mut libs = load_libraries(dir)?;
    let pos = libs.iter().position(|l| l.id == id).ok_or_else(|| format!("unknown library {id:?}"))?;
    let removed = libs.remove(pos);
    save_libraries(dir, &libs)?;
    let mut index = load_library_index(dir)?;
    index.retain(|e| e.library_id != id);
    save_library_index(dir, &index)?;
    Ok(removed)
}

/// Rename, set read-only, or make the default for new downloads.
pub fn update_library(
    dir: &EngineDir,
    id: &str,
    name: Option<&str>,
    read_only: Option<bool>,
    preferred_for_new: Option<bool>,
) -> Result<Library, String> {
    let mut libs = load_libraries(dir)?;
    let idx = libs.iter().position(|l| l.id == id).ok_or_else(|| format!("unknown library {id:?}"))?;
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        libs[idx].name = n.to_string();
    }
    if let Some(ro) = read_only {
        if id == DEFAULT_LIBRARY_ID && ro {
            return Err("the built-in store cannot be read-only".into());
        }
        libs[idx].read_only = ro;
        if ro && libs[idx].preferred_for_new {
            libs[idx].preferred_for_new = false;
            libs[0].preferred_for_new = true;
        }
    }
    if preferred_for_new == Some(true) {
        if libs[idx].read_only {
            return Err(format!("\"{}\" is read-only; new downloads cannot go there", libs[idx].name));
        }
        for (i, l) in libs.iter_mut().enumerate() {
            l.preferred_for_new = i == idx;
        }
    }
    save_libraries(dir, &libs)?;
    let out = load_libraries(dir)?;
    out.into_iter().find(|l| l.id == id).ok_or_else(|| format!("unknown library {id:?}"))
}

/// Store a benchmark result on a library.
pub fn record_bench(dir: &EngineDir, id: &str, result: BenchResult) -> Result<(), String> {
    let mut libs = load_libraries(dir)?;
    let lib = libs.iter_mut().find(|l| l.id == id).ok_or_else(|| format!("unknown library {id:?}"))?;
    lib.bench = Some(result);
    save_libraries(dir, &libs)
}

// ------------------------------------------------------------------ scanning

/// SHA-256 of the size and the first and last [`PARTIAL_HASH_SPAN`] bytes.
pub fn partial_hash(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    let mut h = Sha256::new();
    h.update(len.to_le_bytes());
    let mut buf = vec![0u8; PARTIAL_HASH_SPAN.min(len) as usize];
    f.read_exact(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
    h.update(&buf);
    if len > PARTIAL_HASH_SPAN {
        let tail_start = len.saturating_sub(PARTIAL_HASH_SPAN).max(PARTIAL_HASH_SPAN);
        f.seek(SeekFrom::Start(tail_start)).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut tail = Vec::new();
        f.take(PARTIAL_HASH_SPAN).read_to_end(&mut tail).map_err(|e| format!("{}: {e}", path.display()))?;
        h.update(&tail);
    }
    Ok(hex_encode(&h.finalize()))
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Parse `name-00001-of-00003.gguf` → `(stem "name", index 1, count 3)`.
pub fn split_shard(file: &str) -> Option<(&str, u32, u32)> {
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF"))?;
    let (rest, count) = stem.rsplit_once("-of-")?;
    let (base, idx) = rest.rsplit_once('-')?;
    if idx.len() != 5 || count.len() != 5 {
        return None;
    }
    Some((base, idx.parse().ok()?, count.parse().ok()?))
}

/// Report of a library scan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanReport {
    pub library_id: String,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub skipped: Vec<String>,
}

/// Walk `root` (depth ≤ 6) for files; real directories only, symlinked files
/// only when they resolve inside the root. Hidden entries are skipped.
fn walk_files(canon_root: &Path, dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for e in items {
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let p = e.path();
        let Ok(meta) = fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            match p.canonicalize() {
                Ok(c) if c.starts_with(canon_root) && c.is_file() => out.push(p),
                _ => {}
            }
        } else if meta.is_dir() {
            walk_files(canon_root, &p, depth + 1, out);
        } else if meta.is_file() {
            out.push(p);
        }
    }
}

fn brief(meta: &gguf::GgufMetadata) -> GgufBrief {
    GgufBrief {
        architecture: meta.architecture.clone(),
        block_count: meta.block_count,
        context_length: meta.context_length,
        expert_count: meta.expert_count,
        expert_used_count: meta.expert_used_count,
    }
}

fn rel_of(root: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(root).ok()?;
    let s = r.to_str()?.to_string();
    validate_rel_path(&s).ok()?;
    Some(s)
}

/// A model found by a scan, before merging into the index.
struct Found {
    rel: String,
    repo: String,
    file: String,
    id: String,
    mmproj_rel: Option<String>,
    extra: Vec<String>,
    bytes: u64,
    sha256: String,
}

fn scan_gguf_layout(root: &Path, canon_root: &Path, skipped: &mut Vec<String>) -> Vec<Found> {
    let mut files = Vec::new();
    walk_files(canon_root, root, 0, &mut files);
    let all: BTreeSet<PathBuf> = files.iter().cloned().collect();
    let mut out = Vec::new();
    for path in &files {
        let Some(file) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let lower = file.to_ascii_lowercase();
        if !lower.ends_with(".gguf") || lower.starts_with("mmproj") {
            continue;
        }
        let Ok(meta) = fs::metadata(path) else { continue };
        if meta.len() < LIBRARY_MIN_BYTES {
            continue;
        }
        let mut extra = Vec::new();
        let mut bytes = meta.len();
        if let Some((base, idx, count)) = split_shard(&file) {
            if idx != 1 {
                continue;
            }
            for k in 2..=count {
                let sib = path.with_file_name(format!("{base}-{k:05}-of-{count:05}.gguf"));
                if !all.contains(&sib) {
                    skipped.push(format!("{}: missing shard {k} of {count}", path.display()));
                    extra.clear();
                    break;
                }
                bytes += fs::metadata(&sib).map(|m| m.len()).unwrap_or(0);
                if let Some(r) = rel_of(root, &sib) {
                    extra.push(r);
                }
            }
            if extra.len() as u32 + 1 != count {
                continue;
            }
        }
        match gguf::read_metadata(path) {
            Ok(m) if m.architecture.as_deref() == Some("clip") => continue,
            Ok(_) => {}
            Err(e) => {
                skipped.push(e);
                continue;
            }
        }
        let Some(rel) = rel_of(root, path) else { continue };
        let comps: Vec<&str> = rel.split('/').collect();
        let repo = if comps.len() >= 3 {
            format!("{}/{}", comps[comps.len() - 3], comps[comps.len() - 2])
        } else if comps.len() == 2 {
            format!("local/{}", comps[0])
        } else if let Some(cat) = crate::catalog::find_by_repo_and_file("", &file) {
            cat.repo
        } else {
            // A model folder added directly as the library: use its name.
            format!("local/{}", root.file_name().and_then(|n| n.to_str()).unwrap_or("models"))
        };
        let id_file = match split_shard(&file) {
            Some((base, _, _)) => format!("{base}.gguf"),
            None => file.clone(),
        };
        let id = store::derive_model_id(&repo, &id_file);
        let mmproj_rel = path
            .parent()
            .and_then(store::find_sibling_mmproj)
            .and_then(|p| rel_of(root, &p));
        out.push(Found { rel, repo, file, id, mmproj_rel, extra, bytes, sha256: String::new() });
    }
    out
}

/// Ollama layout: `manifests/<registry>/<namespace>/<name>/<tag>` JSON → `blobs/sha256-<hex>`.
fn scan_ollama_layout(root: &Path, canon_root: &Path, skipped: &mut Vec<String>) -> Vec<Found> {
    let manifests = root.join("manifests");
    let mut files = Vec::new();
    walk_files(canon_root, &manifests, 0, &mut files);
    let mut out = Vec::new();
    for mf in files {
        let Ok(text) = fs::read_to_string(&mf) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Some(layers) = v.get("layers").and_then(|l| l.as_array()) else { continue };
        let blob_rel = |mt: &str| -> Option<(String, String)> {
            let l = layers.iter().find(|l| l.get("mediaType").and_then(|m| m.as_str()) == Some(mt))?;
            let digest = l.get("digest")?.as_str()?;
            let hex = digest.strip_prefix("sha256:")?;
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some((format!("blobs/sha256-{hex}"), hex.to_ascii_lowercase()))
        };
        let Some((model_rel, sha)) = blob_rel("application/vnd.ollama.image.model") else { continue };
        let blob = root.join(&model_rel);
        let Ok(meta) = fs::metadata(&blob) else {
            skipped.push(format!("{}: blob {model_rel} missing", mf.display()));
            continue;
        };
        if gguf::read_metadata(&blob).is_err() {
            skipped.push(format!("{model_rel}: not a GGUF blob"));
            continue;
        }
        let rel_mf = mf.strip_prefix(&manifests).unwrap_or(&mf);
        let comps: Vec<String> = rel_mf.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        if comps.len() < 2 {
            continue;
        }
        let tag = comps[comps.len() - 1].clone();
        let name = comps[comps.len() - 2].clone();
        let ns = comps.get(comps.len().wrapping_sub(3)).cloned().unwrap_or_default();
        let model = if ns.is_empty() || ns == "library" { name.clone() } else { format!("{ns}/{name}") };
        let safe_name = model.replace('/', "-");
        out.push(Found {
            rel: model_rel,
            repo: format!("ollama/{safe_name}"),
            file: format!("{safe_name}-{tag}.gguf"),
            id: format!("{model}:{tag}"),
            mmproj_rel: blob_rel("application/vnd.ollama.image.projector").map(|(r, _)| r),
            extra: Vec::new(),
            bytes: meta.len(),
            sha256: sha,
        });
    }
    out
}

/// Scan an online, non-default library in place and merge into the index.
/// Never writes into the library. Entries whose files disappeared are removed
/// only while the library is online.
pub fn scan_library(dir: &EngineDir, table: &VolumeTable, library_id: &str) -> Result<ScanReport, String> {
    if library_id == DEFAULT_LIBRARY_ID {
        return Err("the built-in store is indexed by downloads and imports; scan another library".into());
    }
    let libs = load_libraries(dir)?;
    let lib = libs.iter().find(|l| l.id == library_id).ok_or_else(|| format!("unknown library {library_id:?}"))?;
    let r = resolve_library(lib, table);
    let root = match (r.online, r.path) {
        (true, Some(p)) => p,
        _ => return Err(r.note.unwrap_or_else(|| format!("library \"{}\" is offline", lib.name))),
    };
    let canon_root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
    let mut report = ScanReport { library_id: library_id.into(), ..Default::default() };
    let mut found = scan_gguf_layout(&root, &canon_root, &mut report.skipped);
    if root.join("manifests").is_dir() && root.join("blobs").is_dir() {
        found.extend(scan_ollama_layout(&root, &canon_root, &mut report.skipped));
    }

    let mut index = load_library_index(dir)?;
    let mut keep: Vec<LibraryIndexEntry> = index.iter().filter(|e| e.library_id != library_id).cloned().collect();
    let old: Vec<LibraryIndexEntry> = index.drain(..).filter(|e| e.library_id == library_id).collect();
    let mut seen = BTreeSet::new();
    for f in found {
        if !seen.insert(f.rel.clone()) {
            continue;
        }
        let abs = root.join(&f.rel);
        let Ok(meta) = fs::metadata(&abs) else { continue };
        let mtime = mtime_ms(&meta);
        if let Some(prev) = old.iter().find(|e| e.entry.path == f.rel) {
            if prev.entry.bytes == f.bytes && prev.mtime_ms == mtime && !prev.partial_hash.is_empty() {
                let mut e = prev.clone();
                e.entry.mmproj = f.mmproj_rel.clone();
                e.extra_files = f.extra.clone();
                keep.push(e);
                report.unchanged += 1;
                continue;
            }
        }
        let ph = match partial_hash(&abs) {
            Ok(h) => h,
            Err(e) => {
                report.skipped.push(e);
                continue;
            }
        };
        let gg = gguf::read_metadata(&abs).ok().map(|m| brief(&m));
        let prev = old.iter().find(|e| e.entry.path == f.rel);
        let entry = LibraryIndexEntry {
            library_id: library_id.into(),
            entry: ModelEntry {
                id: f.id,
                path: f.rel,
                bytes: f.bytes,
                // A full hash recorded earlier only stays valid if the partial hash still matches.
                sha256: prev
                    .filter(|p| p.partial_hash == ph)
                    .map(|p| p.entry.sha256.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(f.sha256),
                source: ModelSource::Import,
                repo: f.repo,
                file: f.file,
                mmproj: f.mmproj_rel,
                added_ms: prev.map(|p| p.entry.added_ms).unwrap_or_else(now_ms),
            },
            mtime_ms: mtime,
            partial_hash: ph,
            extra_files: f.extra,
            gguf: gg,
        };
        if prev.is_some() {
            report.updated += 1;
        } else {
            report.added += 1;
        }
        keep.push(entry);
    }
    report.removed = old.iter().filter(|e| !seen.contains(&e.entry.path)).count();
    save_library_index(dir, &keep)?;
    Ok(report)
}

// ------------------------------------------------------------------ listing

fn badge(lib: &Library, r: &Resolved) -> DriveBadge {
    let (kind, removable) = match &r.drive {
        Some(d) => (d.kind, d.removable),
        None => (lib.drive, lib.removable),
    };
    DriveBadge { kind, removable, label: lib.volume_label.clone() }
}

/// All models in all libraries (offline ones included, flagged `online: false`).
pub fn list_models(dir: &EngineDir, table: &VolumeTable) -> Result<Vec<LibraryModel>, String> {
    let libs = load_libraries(dir)?;
    let index = load_library_index(dir)?;
    let mut out = Vec::new();
    for lib in &libs {
        let r = resolve_library(lib, table);
        let ro = effective_read_only(lib, &r);
        let root = r.path.clone().unwrap_or_else(|| lib.path.clone());
        let b = badge(lib, &r);
        let entries: Vec<(ModelEntry, Vec<String>, Option<GgufBrief>)> = if lib.id == DEFAULT_LIBRARY_ID {
            store::load_index(dir)?.into_iter().map(|e| (e, Vec::new(), None)).collect()
        } else {
            index
                .iter()
                .filter(|e| e.library_id == lib.id)
                .map(|e| (e.entry.clone(), e.extra_files.clone(), e.gguf.clone()))
                .collect()
        };
        for (entry, extra_files, gg) in entries {
            out.push(LibraryModel {
                abs_path: root.join(&entry.path),
                mmproj_abs: entry.mmproj.as_ref().map(|m| root.join(m)),
                library_id: lib.id.clone(),
                library_name: lib.name.clone(),
                library_kind: lib.kind,
                online: r.online,
                read_only: ro,
                on_drive: b.clone(),
                extra_files,
                gguf: gg,
                entry,
            });
        }
    }
    Ok(out)
}

/// Bench speed (or a typical value for the drive class) used to rank libraries.
pub fn library_speed(lib: &Library) -> f64 {
    lib.bench
        .as_ref()
        .map(|b| b.seq_read_mbps)
        .filter(|s| *s > 0.0)
        .unwrap_or_else(|| runplan::typical_read_mbps(lib.drive, lib.rotational).0)
}

/// Find the model to serve: an explicit library, else the built-in store copy,
/// else the fastest online library that has it.
pub fn resolve_model(
    dir: &EngineDir,
    table: &VolumeTable,
    id: &str,
    library: Option<&str>,
) -> Result<LibraryModel, String> {
    let all = list_models(dir, table)?;
    let libs = load_libraries(dir)?;
    let mut cands: Vec<&LibraryModel> = all
        .iter()
        .filter(|m| m.entry.id == id && library.is_none_or(|l| m.library_id == l))
        .collect();
    if cands.is_empty() {
        return Err(match library {
            Some(l) => format!("model {id:?} is not in library {l:?}"),
            None => format!(
                "model {id:?} is not installed (run 'mn-engine pull {id}' or 'mn-engine import' first)"
            ),
        });
    }
    let speed = |lib_id: &str| libs.iter().find(|l| l.id == lib_id).map(library_speed).unwrap_or(0.0);
    cands.sort_by(|a, b| {
        let ka = (a.online, a.library_id == DEFAULT_LIBRARY_ID);
        let kb = (b.online, b.library_id == DEFAULT_LIBRARY_ID);
        kb.cmp(&ka).then(speed(&b.library_id).total_cmp(&speed(&a.library_id)))
    });
    let best = cands[0];
    if !best.online {
        let lib = libs.iter().find(|l| l.id == best.library_id);
        let label = lib.and_then(|l| l.volume_label.clone()).unwrap_or_else(|| best.library_name.clone());
        return Err(format!("model {id:?} is on drive \"{label}\" — not connected. Plug the drive in and try again."));
    }
    if !best.abs_path.is_file() {
        return Err(format!("model file for {id:?} is missing at {}", best.abs_path.display()));
    }
    Ok(best.clone())
}

/// Register one already-present file of an online, non-default library in the index
/// (used after downloads and transfers into that library).
pub fn index_file_in_library(
    dir: &EngineDir,
    library_id: &str,
    root: &Path,
    entry: ModelEntry,
    extra_files: Vec<String>,
) -> Result<LibraryIndexEntry, String> {
    let abs = safe_join(root, &entry.path)?;
    let meta = fs::metadata(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
    let rec = LibraryIndexEntry {
        library_id: library_id.into(),
        mtime_ms: mtime_ms(&meta),
        partial_hash: partial_hash(&abs)?,
        gguf: gguf::read_metadata(&abs).ok().map(|m| brief(&m)),
        extra_files,
        entry,
    };
    let mut index = load_library_index(dir)?;
    index.retain(|e| !(e.library_id == library_id && e.entry.path == rec.entry.path));
    index.push(rec.clone());
    save_library_index(dir, &index)?;
    Ok(rec)
}

// ------------------------------------------------------------------ transfers

/// Copy keeps the source; move deletes it after the copy is verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Copy,
    Move,
}

/// A copy/move request: model `path` (relative, as listed) in `from`, to library `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRequest {
    pub from: String,
    pub path: String,
    pub to: String,
    pub mode: TransferMode,
}

/// Fail unless `available` covers `required` plus [`FREE_SPACE_MARGIN`].
pub fn check_free_space(required: u64, available: u64, target: &str) -> Result<(), String> {
    let need = required.saturating_add(FREE_SPACE_MARGIN);
    if available < need {
        return Err(format!(
            "not enough free space on {target}: need {:.1} GB, {:.1} GB free",
            need as f64 / 1e9,
            available as f64 / 1e9
        ));
    }
    Ok(())
}

fn part_path(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_os_string();
    s.push(PART_SUFFIX);
    PathBuf::from(s)
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Progress callback for transfers: `(phase, done, total)` where phase is
/// `"copy"` or `"verify"` and the byte counts cover all files of the model.
pub type TransferProgress<'a> = &'a dyn Fn(&str, u64, u64);

/// Copy `src` to `dst` through `dst.mnpart` (resumed when present), then
/// re-read the written file and compare its SHA-256 with the source's
/// (and with `expected_sha256` when known). Returns the SHA-256.
pub fn copy_verified(
    src: &Path,
    dst: &Path,
    expected_sha256: Option<&str>,
    cancel: &AtomicBool,
    base_done: u64,
    grand_total: u64,
    progress: TransferProgress<'_>,
) -> Result<String, String> {
    const CHUNK: usize = 4 * 1024 * 1024;
    let src_len = fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?.len();
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let part = part_path(dst);
    let mut resume = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if resume > src_len {
        let _ = fs::remove_file(&part);
        resume = 0;
    }
    let mut input = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let read_err = |e: std::io::Error| -> String {
        if e.raw_os_error() == Some(libc::EIO) || e.raw_os_error() == Some(libc::ENODEV) {
            format!("read error on {} ({e}): the source drive may have been disconnected", src.display())
        } else {
            format!("{}: {e}", src.display())
        }
    };
    // Hash the source prefix already present in the .mnpart (verified at the end).
    let mut hashed = 0u64;
    while hashed < resume {
        if cancel.load(Ordering::SeqCst) {
            return Err("transfer cancelled".into());
        }
        let n = ((resume - hashed) as usize).min(CHUNK);
        input.read_exact(&mut buf[..n]).map_err(read_err)?;
        hasher.update(&buf[..n]);
        hashed += n as u64;
        progress("copy", base_done + hashed, grand_total);
    }
    let mut out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(|e| format!("{}: {e}", part.display()))?;
    let mut done = resume;
    loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = out.flush();
            return Err("transfer cancelled (resume later; the partial copy is kept)".into());
        }
        let n = input.read(&mut buf).map_err(read_err)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", part.display()))?;
        done += n as u64;
        progress("copy", base_done + done, grand_total);
    }
    out.sync_all().map_err(|e| format!("{}: {e}", part.display()))?;
    drop(out);
    let src_sha = hex_encode(&hasher.finalize());

    // Verify what landed on the destination drive.
    let written_len = fs::metadata(&part).map_err(|e| format!("{}: {e}", part.display()))?.len();
    if written_len != src_len {
        let _ = fs::remove_file(&part);
        return Err(format!("size mismatch after copy: {} has {written_len} bytes, source {src_len}", dst.display()));
    }
    let mut vf = File::open(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    crate::bench::drop_cache(&vf);
    let mut vh = Sha256::new();
    let mut vdone = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("transfer cancelled (resume later; the partial copy is kept)".into());
        }
        let n = vf.read(&mut buf).map_err(|e| format!("{}: {e}", part.display()))?;
        if n == 0 {
            break;
        }
        vh.update(&buf[..n]);
        vdone += n as u64;
        progress("verify", base_done + src_len + vdone, grand_total);
    }
    let dst_sha = hex_encode(&vh.finalize());
    if dst_sha != src_sha {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "verification failed for {}: written SHA-256 {dst_sha} differs from source {src_sha} (partial copy discarded; try again)",
            dst.display()
        ));
    }
    if let Some(exp) = expected_sha256.map(|s| s.trim_start_matches("sha256:")).filter(|s| !s.is_empty()) {
        if !exp.eq_ignore_ascii_case(&src_sha) {
            let _ = fs::remove_file(&part);
            return Err(format!("source {} does not match its recorded SHA-256 {exp} (got {src_sha})", src.display()));
        }
    }
    fs::rename(&part, dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    if let Some(parent) = dst.parent() {
        sync_dir(parent);
    }
    Ok(src_sha)
}

#[cfg(unix)]
fn same_device(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_device(_a: &Path, _b: &Path) -> bool {
    false
}

fn safe_seg(s: &str) -> Result<&str, String> {
    if s.is_empty() || s == "." || s == ".." || s.contains('/') || s.contains('\\') || s.contains('\0') {
        return Err(format!("unsafe path segment {s:?}"));
    }
    Ok(s)
}

/// Copy or move a model between libraries (see module docs). `busy` lists files
/// that must not be moved (the running model).
pub fn transfer_model(
    dir: &EngineDir,
    table: &VolumeTable,
    req: &TransferRequest,
    busy: &[PathBuf],
    cancel: &AtomicBool,
    progress: TransferProgress<'_>,
) -> Result<LibraryModel, String> {
    if req.from == req.to {
        return Err("source and destination are the same library".into());
    }
    validate_rel_path(&req.path)?;
    let views = library_views(dir, table)?;
    let src_view = views.iter().find(|v| v.library.id == req.from).ok_or_else(|| format!("unknown library {:?}", req.from))?;
    let dst_view = views.iter().find(|v| v.library.id == req.to).ok_or_else(|| format!("unknown library {:?}", req.to))?;
    let src_root = match (&src_view.resolved_path, src_view.online) {
        (Some(p), true) => p.clone(),
        _ => return Err(format!("\"{}\" is not connected", src_view.library.name)),
    };
    let dst_root = match (&dst_view.resolved_path, dst_view.online) {
        (Some(p), true) => p.clone(),
        _ => return Err(format!("\"{}\" is not connected", dst_view.library.name)),
    };
    if dst_view.effective_read_only {
        return Err(format!("\"{}\" is read-only", dst_view.library.name));
    }
    if req.mode == TransferMode::Move && src_view.effective_read_only {
        return Err(format!("\"{}\" is read-only; use Copy instead of Move", src_view.library.name));
    }
    let model = list_models(dir, table)?
        .into_iter()
        .find(|m| m.library_id == req.from && m.entry.path == req.path)
        .ok_or_else(|| format!("no model at {:?} in \"{}\"", req.path, src_view.library.name))?;

    // Source files (validated to stay inside the source library).
    let src_model = safe_join(&src_root, &model.entry.path)?;
    let mut src_files: Vec<(PathBuf, String)> = Vec::new();
    let (owner, repo_name) = model.entry.repo.split_once('/').unwrap_or(("local", model.entry.repo.as_str()));
    let (owner, repo_name) = (safe_seg(owner)?, safe_seg(repo_name)?);
    let file_name = safe_seg(&model.entry.file)?;
    let dst_model_rel = format!("{owner}/{repo_name}/{file_name}");
    src_files.push((src_model.clone(), dst_model_rel.clone()));
    let mut dst_extra = Vec::new();
    for extra in &model.extra_files {
        let p = safe_join(&src_root, extra)?;
        let name = p.file_name().and_then(|n| n.to_str()).ok_or("bad shard name")?.to_string();
        let rel = format!("{owner}/{repo_name}/{}", safe_seg(&name)?);
        dst_extra.push(rel.clone());
        src_files.push((p, rel));
    }
    let mut dst_mmproj = None;
    if let Some(mm) = &model.entry.mmproj {
        let p = safe_join(&src_root, mm)?;
        if p.is_file() {
            let name = p.file_name().and_then(|n| n.to_str()).ok_or("bad projector name")?.to_string();
            let rel = format!("{owner}/{repo_name}/{}", safe_seg(&name)?);
            dst_mmproj = Some(rel.clone());
            src_files.push((p, rel));
        }
    }
    if req.mode == TransferMode::Move {
        for (p, _) in &src_files {
            let canon = p.canonicalize().unwrap_or_else(|_| p.clone());
            if busy.iter().any(|b| b == p || b.canonicalize().map(|c| c == canon).unwrap_or(false)) {
                return Err(format!("{} is running; stop it before moving", model.entry.id));
            }
        }
    }
    // Destination conflicts.
    if req.to == DEFAULT_LIBRARY_ID {
        if let Some(existing) = store::find_installed(dir, &model.entry.id)? {
            if existing.path != dst_model_rel {
                return Err(format!(
                    "the built-in store already has {} at {}",
                    model.entry.id, existing.path
                ));
            }
        }
    }
    let mut dst_paths = Vec::new();
    for (_, rel) in &src_files {
        dst_paths.push(safe_join(&dst_root, rel)?);
    }
    for ((src, _), dst) in src_files.iter().zip(&dst_paths) {
        if dst.exists() && dst.canonicalize().ok() == src.canonicalize().ok() {
            return Err(format!("{} is the same file as the source", dst.display()));
        }
    }

    let sizes: Vec<u64> = src_files.iter().map(|(p, _)| fs::metadata(p).map(|m| m.len()).unwrap_or(0)).collect();
    let total: u64 = sizes.iter().sum();
    let same_fs = same_device(&src_root, &dst_root);
    let fast_rename = req.mode == TransferMode::Move && same_fs;
    if !fast_rename {
        let already: u64 = dst_paths
            .iter()
            .map(|d| fs::metadata(part_path(d)).map(|m| m.len()).unwrap_or(0))
            .sum();
        let free = drive::fs_space(&dst_root).map(|(_, f)| f).unwrap_or(u64::MAX);
        check_free_space(total.saturating_sub(already), free, &dst_view.library.name)?;
    }

    // A projector shared with another model of the source library stays put.
    let mm_shared = model.entry.mmproj.as_ref().is_some_and(|m| {
        if req.from == DEFAULT_LIBRARY_ID {
            store::load_index(dir)
                .map(|l| l.iter().any(|e| e.path != model.entry.path && e.mmproj.as_ref() == Some(m)))
                .unwrap_or(true)
        } else {
            load_library_index(dir)
                .map(|l| {
                    l.iter().any(|e| {
                        e.library_id == req.from && e.entry.path != model.entry.path && e.entry.mmproj.as_ref() == Some(m)
                    })
                })
                .unwrap_or(true)
        }
    });
    let mut model_sha = model.entry.sha256.clone();
    if fast_rename {
        let n = src_files.len();
        for (i, ((src, _), dst)) in src_files.iter().zip(&dst_paths).enumerate() {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            if dst.exists() {
                return Err(format!("{} already exists", dst.display()));
            }
            let is_shared_mm = dst_mmproj.is_some() && i == n - 1 && mm_shared;
            let rel = &src_files[i].1;
            if is_shared_mm {
                fs::copy(src, dst).map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
                let _ = crate::integrity::record_install(dir, &req.to, rel, dst, None, true);
            } else {
                fs::rename(src, dst).map_err(|e| format!("move {} -> {}: {e}", src.display(), dst.display()))?;
                let _ = crate::integrity::relocate(dir, src, &req.to, rel, dst, true);
            }
        }
        progress("copy", total, total);
    } else {
        let grand = total.saturating_mul(2);
        let mut base = 0u64;
        for (i, ((src, _), dst)) in src_files.iter().zip(&dst_paths).enumerate() {
            let expected = (i == 0).then_some(model.entry.sha256.as_str()).filter(|s| !s.is_empty());
            // Copy progress counts source bytes; verify progress follows each copy.
            let sha = copy_verified(src, dst, expected, cancel, base, grand, &|phase, d, t| {
                progress(phase, d, t)
            })?;
            // Immutable core: the verified copy is recorded and sealed.
            let _ = crate::integrity::record_install(dir, &req.to, &src_files[i].1, dst, Some(&sha), true);
            if i == 0 {
                model_sha = sha;
            }
            base += sizes[i] * 2;
        }
    }

    // Register at the destination.
    let new_entry = ModelEntry {
        id: model.entry.id.clone(),
        path: dst_model_rel.clone(),
        bytes: total - dst_mmproj.as_ref().map(|_| *sizes.last().unwrap_or(&0)).unwrap_or(0),
        sha256: model_sha,
        source: model.entry.source,
        repo: format!("{owner}/{repo_name}"),
        file: file_name.to_string(),
        mmproj: dst_mmproj.clone(),
        added_ms: now_ms(),
    };
    if req.to == DEFAULT_LIBRARY_ID {
        store::upsert_entry(dir, new_entry.clone())?;
    } else {
        index_file_in_library(dir, &req.to, &dst_root, new_entry.clone(), dst_extra.clone())?;
    }

    // Move: drop the source files and index entry.
    if req.mode == TransferMode::Move {
        if req.from == DEFAULT_LIBRARY_ID {
            let mut list = store::load_index(dir)?;
            list.retain(|e| e.path != model.entry.path);
            store::save_index(dir, &list)?;
        } else {
            let mut index = load_library_index(dir)?;
            index.retain(|e| !(e.library_id == req.from && e.entry.path == model.entry.path));
            save_library_index(dir, &index)?;
        }
        if !fast_rename {
            remove_sources(&src_files, dst_mmproj.is_some(), mm_shared);
            for (p, _) in src_files.iter().filter(|(p, _)| !p.exists()) {
                let _ = crate::integrity::forget_path(dir, p);
            }
        }
    }

    let out = list_models(dir, table)?
        .into_iter()
        .find(|m| m.library_id == req.to && m.entry.path == dst_model_rel)
        .ok_or_else(|| "transferred model is missing from the index".to_string())?;
    Ok(out)
}

fn remove_sources(src_files: &[(PathBuf, String)], has_mmproj: bool, mmproj_shared: bool) {
    let n = src_files.len();
    for (i, (p, _)) in src_files.iter().enumerate() {
        let is_mm = has_mmproj && i == n - 1;
        if is_mm && mmproj_shared {
            continue;
        }
        let _ = crate::integrity::unseal(p);
        let _ = fs::remove_file(p);
    }
}

/// Fastest online writable library other than `exclude` ("Pin to fast drive").
pub fn pick_fastest_library<'a>(views: &'a [LibraryView], exclude: &str) -> Option<&'a LibraryView> {
    views
        .iter()
        .filter(|v| v.online && !v.effective_read_only && v.library.id != exclude)
        .max_by(|a, b| library_speed(&a.library).total_cmp(&library_speed(&b.library)))
}

/// Slowest online writable external/network library other than `exclude` ("Archive to drive").
pub fn pick_archive_library<'a>(views: &'a [LibraryView], exclude: &str) -> Option<&'a LibraryView> {
    views
        .iter()
        .filter(|v| v.online && !v.effective_read_only && v.library.id != exclude && v.library.kind != LibraryKind::Internal)
        .min_by(|a, b| library_speed(&a.library).total_cmp(&library_speed(&b.library)))
}

/// True when the file at `path` can still be read at both ends (drive present).
pub fn model_file_readable(path: &Path) -> bool {
    let Ok(f) = File::open(path) else { return false };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return false };
    let mut buf = [0u8; 4096];
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        if f.read_at(&mut buf, 0).is_err() {
            return false;
        }
        if len > 4096 && f.read_at(&mut buf, len - 4096).is_err() {
            return false;
        }
        true
    }
    #[cfg(not(unix))]
    {
        let mut f = f;
        let _ = len;
        f.read(&mut buf).is_ok()
    }
}

/// Size of the opt-in write test file (256 MiB, or 1/10 of free space if smaller).
pub const WRITE_TEST_BYTES: u64 = 256 * 1024 * 1024;

/// Benchmark a library: read its largest model file (uncached, ≤ ~1 GiB / 10 s);
/// with `write_test`, also time a temp-file write in the library folder (deleted
/// afterwards; refused for read-only libraries). The result is stored on the library.
pub fn bench_library(
    dir: &EngineDir,
    table: &VolumeTable,
    library_id: &str,
    write_test: bool,
    cancel: &AtomicBool,
    progress: crate::bench::BenchProgress<'_>,
) -> Result<BenchResult, String> {
    let views = library_views(dir, table)?;
    let v = views.iter().find(|v| v.library.id == library_id).ok_or_else(|| format!("unknown library {library_id:?}"))?;
    let root = match (&v.resolved_path, v.online) {
        (Some(p), true) => p.clone(),
        _ => return Err(v.note.clone().unwrap_or_else(|| format!("\"{}\" is not connected", v.library.name))),
    };
    let largest = list_models(dir, table)?
        .into_iter()
        .filter(|m| m.library_id == library_id && m.abs_path.is_file())
        .max_by_key(|m| fs::metadata(&m.abs_path).map(|x| x.len()).unwrap_or(0));
    let mut result = match &largest {
        Some(m) => {
            let shown = m.abs_path.strip_prefix(&root).unwrap_or(&m.abs_path).display().to_string();
            Some(crate::bench::bench_read_file(&m.abs_path, &shown, crate::bench::BenchLimits::default(), cancel, progress)?)
        }
        None => None,
    };
    if write_test {
        if v.effective_read_only {
            return Err(format!("\"{}\" is read-only; the write test is not allowed", v.library.name));
        }
        let bytes = WRITE_TEST_BYTES.min(v.free_bytes / 10).max(16 * 1024 * 1024);
        check_free_space(bytes, v.free_bytes, &v.library.name)?;
        progress("write", 0, bytes);
        match result.as_mut() {
            Some(r) => r.write_mbps = Some(crate::bench::bench_write(&root, bytes, cancel)?),
            None => {
                // No model to read: read the fresh temp file back (uncached) instead.
                let (w, mut r) = crate::bench::bench_write_and_read(
                    &root,
                    bytes,
                    crate::bench::BenchLimits::default(),
                    cancel,
                    progress,
                )?;
                r.write_mbps = Some(w);
                result = Some(r);
            }
        }
        progress("write", bytes, bytes);
    }
    let r = result.ok_or_else(|| {
        format!("\"{}\" has no model file to read; add a model or run the write test", v.library.name)
    })?;
    record_bench(dir, library_id, r.clone())?;
    Ok(r)
}

/// Download a model into a library (the built-in store goes through
/// [`store::pull_model`]); other libraries get the file under
/// `<root>/<owner>/<repo>/<file>` and an index entry.
#[allow(clippy::too_many_arguments)]
pub fn pull_into_library(
    dir: &EngineDir,
    table: &VolumeTable,
    library_id: &str,
    spec: &str,
    base_url: &str,
    include_mmproj: bool,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(u64, u64),
) -> Result<LibraryModel, String> {
    if library_id == DEFAULT_LIBRARY_ID {
        let e = store::pull_model(dir, spec, base_url, include_mmproj, cancel, on_progress)?;
        return list_models(dir, table)?
            .into_iter()
            .find(|m| m.library_id == DEFAULT_LIBRARY_ID && m.entry.path == e.path)
            .ok_or_else(|| "downloaded model missing from the index".into());
    }
    let views = library_views(dir, table)?;
    let v = views.iter().find(|v| v.library.id == library_id).ok_or_else(|| format!("unknown library {library_id:?}"))?;
    let root = match (&v.resolved_path, v.online) {
        (Some(p), true) => p.clone(),
        _ => return Err(format!("\"{}\" is not connected", v.library.name)),
    };
    if v.effective_read_only {
        return Err(format!("\"{}\" is read-only", v.library.name));
    }
    if let Some(cat) = crate::catalog::find_by_id(spec) {
        check_free_space(cat.bytes, v.free_bytes, &v.library.name)?;
    }
    let entry = store::pull_into_root(&root, spec, base_url, include_mmproj, cancel, on_progress)?;
    store::record_installed(dir, library_id, &root, &entry);
    let rec = index_file_in_library(dir, library_id, &root, entry, Vec::new())?;
    list_models(dir, table)?
        .into_iter()
        .find(|m| m.library_id == library_id && m.entry.path == rec.entry.path)
        .ok_or_else(|| "downloaded model missing from the index".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal valid GGUF v3 header (+ padding to `len`).
    pub(crate) fn write_gguf(path: &Path, arch: &str, blocks: u32, experts: u32, len: u64) {
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&1u64.to_le_bytes());
        let mut kvs: Vec<Vec<u8>> = Vec::new();
        let key = |k: &str| {
            let mut e = Vec::new();
            e.extend_from_slice(&(k.len() as u64).to_le_bytes());
            e.extend_from_slice(k.as_bytes());
            e
        };
        let mut e = key("general.architecture");
        e.extend_from_slice(&8u32.to_le_bytes());
        e.extend_from_slice(&(arch.len() as u64).to_le_bytes());
        e.extend_from_slice(arch.as_bytes());
        kvs.push(e);
        let mut e = key(&format!("{arch}.block_count"));
        e.extend_from_slice(&4u32.to_le_bytes());
        e.extend_from_slice(&blocks.to_le_bytes());
        kvs.push(e);
        if experts > 0 {
            let mut e = key(&format!("{arch}.expert_count"));
            e.extend_from_slice(&4u32.to_le_bytes());
            e.extend_from_slice(&experts.to_le_bytes());
            kvs.push(e);
        }
        b.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
        for kv in kvs {
            b.extend_from_slice(&kv);
        }
        // Deterministic non-zero body so hashes differ per file.
        let mut x: u32 = blocks.wrapping_mul(2654435761) ^ (len as u32);
        while (b.len() as u64) < len {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            b.push((x & 0xff) as u8);
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b).unwrap();
    }

    fn canon(p: &Path) -> PathBuf {
        p.canonicalize().unwrap()
    }

    /// Fake table: an exfat USB filesystem with `uuid` mounted at `mount`.
    fn usb_table(mount: Option<&Path>, uuid: &str) -> VolumeTable {
        let lsblk = format!(
            r#"{{"blockdevices":[{{"name":"sdx","tran":"usb","rota":false,"rm":true,"model":"T7","type":"disk","children":[
            {{"name":"sdx1","path":"/dev/sdx1","uuid":"{uuid}","label":"T7","type":"part","mountpoints":[]}}]}}]}}"#
        );
        let mi = match mount {
            Some(m) => format!("1 1 8:1 / {} rw,nosuid - exfat /dev/sdx1 rw\n", m.display()),
            None => String::new(),
        };
        VolumeTable::from_texts(&mi, Some(&lsblk))
    }

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn libraries_json_round_trip_and_migration() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path().join("engine"));
        // Absent: just the default library, preferred for new downloads.
        let libs = load_libraries(&dir).unwrap();
        assert_eq!(libs.len(), 1);
        assert_eq!(libs[0].id, DEFAULT_LIBRARY_ID);
        assert!(libs[0].preferred_for_new);
        assert_eq!(libs[0].path, dir.models_dir());

        let ext = tmp.path().join("ext");
        fs::create_dir_all(&ext).unwrap();
        let added = add_library(&dir, &VolumeTable::default(), &ext, Some("Spare SSD"), false).unwrap();
        let text = fs::read_to_string(dir.libraries_file()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], LIBRARIES_VERSION);
        let loaded = load_libraries(&dir).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1], added);
        assert_eq!(loaded[1].name, "Spare SSD");

        update_library(&dir, &added.id, None, None, Some(true)).unwrap();
        let l = load_libraries(&dir).unwrap();
        assert!(!l[0].preferred_for_new && l[1].preferred_for_new);
        // Read-only libraries cannot be the download default; it falls back.
        update_library(&dir, &added.id, None, Some(true), None).unwrap();
        let l = load_libraries(&dir).unwrap();
        assert!(l[0].preferred_for_new && !l[1].preferred_for_new && l[1].read_only);
        assert!(update_library(&dir, &added.id, None, None, Some(true)).is_err());
        assert!(update_library(&dir, DEFAULT_LIBRARY_ID, None, Some(true), None).is_err());

        // v0: unversioned array without the default library.
        let v0 = r#"[{"path":"/media/old/models","name":"Old","read_only":true},{"id":"lib-x","path":"/srv/m"}]"#;
        let m = parse_libraries(&dir, v0).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].id, DEFAULT_LIBRARY_ID);
        assert!(m[0].preferred_for_new);
        assert_eq!(m[1].name, "Old");
        assert!(m[1].read_only);
        assert!(m[1].id.starts_with("lib-"));
        assert_eq!(m[2].id, "lib-x");
        assert_eq!(m[2].name, "m");

        // Newer versions are refused (never overwritten by an older app).
        assert!(parse_libraries(&dir, r#"{"version":99,"libraries":[]}"#).is_err());
        assert!(parse_libraries(&dir, "\"x\"").is_err());

        assert!(remove_library(&dir, DEFAULT_LIBRARY_ID).is_err());
        remove_library(&dir, &added.id).unwrap();
        assert_eq!(load_libraries(&dir).unwrap().len(), 1);
        assert!(ext.is_dir(), "removing a library never touches its folder");
    }

    #[test]
    fn path_validation_rejects_traversal_symlink_escape_and_overlaps() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("lib");
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a/m.gguf"), b"x").unwrap();
        for bad in ["../x", "/etc/passwd", "a/../../x", "", "a\\b", "./a"] {
            assert!(validate_rel_path(bad).is_err(), "{bad}");
        }
        assert!(safe_join(&root, "a/m.gguf").is_ok());
        assert!(safe_join(&root, "a/new/dir/file.gguf").is_ok(), "non-existing destination inside root");
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside.gguf");
            fs::write(&outside, b"secret").unwrap();
            std::os::unix::fs::symlink(&outside, root.join("a/link.gguf")).unwrap();
            assert!(safe_join(&root, "a/link.gguf").unwrap_err().contains("outside the library"));
            std::os::unix::fs::symlink(tmp.path(), root.join("esc")).unwrap();
            assert!(safe_join(&root, "esc/outside.gguf").is_err());
            // A library added *through* a symlink is fine: the root is canonicalized.
            let alias = tmp.path().join("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            let dir = EngineDir::new(tmp.path().join("engine"));
            let c = validate_library_path(&dir, &[], &alias).unwrap();
            assert_eq!(c, canon(&root));
        }
        let dir = EngineDir::new(tmp.path().join("engine"));
        fs::create_dir_all(dir.models_dir()).unwrap();
        assert!(validate_library_path(&dir, &[], Path::new("relative/x")).is_err());
        assert!(validate_library_path(&dir, &[], Path::new("/")).is_err());
        assert!(validate_library_path(&dir, &[], Path::new("/proc")).is_err());
        assert!(validate_library_path(&dir, &[], &dir.models_dir()).is_err(), "inside engine dir");
        let libs = load_libraries(&dir).unwrap();
        let mut with = libs.clone();
        with.push(Library { id: "x".into(), path: canon(&root), ..default_library(&dir) });
        assert!(validate_library_path(&dir, &with, &root.join("a")).is_err(), "nested in existing library");
        assert!(validate_library_path(&dir, &with, tmp.path()).is_err(), "contains existing library");
    }

    #[test]
    fn offline_and_online_by_uuid_when_mount_path_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = canon(tmp.path());
        let dir = EngineDir::new(base.join("engine"));
        let m1 = base.join("media/T7");
        fs::create_dir_all(m1.join("models/unsloth/Qwen3.5-2B-GGUF")).unwrap();
        write_gguf(&m1.join("models/unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf"), "qwen35", 24, 0, 2 * MIB);

        let t1 = usb_table(Some(&m1), "1234-ABCD");
        let lib = add_library(&dir, &t1, &m1.join("models"), None, false).unwrap();
        assert_eq!(lib.kind, LibraryKind::External);
        assert_eq!(lib.drive, DriveKind::Usb);
        assert!(lib.removable);
        assert_eq!(lib.volume_uuid.as_deref(), Some("1234-ABCD"));
        assert_eq!(lib.volume_path.as_deref(), Some("/models"));
        assert_eq!(lib.name, "models (T7)");
        let rep = scan_library(&dir, &t1, &lib.id).unwrap();
        assert_eq!(rep.added, 1);

        // Unplugged: the folder may linger as an empty mount point, but the
        // filesystem there is not the recorded UUID → offline, model kept.
        let t_none = usb_table(None, "1234-ABCD");
        let views = library_views(&dir, &t_none).unwrap();
        let v = views.iter().find(|v| v.library.id == lib.id).unwrap();
        assert!(!v.online);
        assert!(v.note.as_ref().unwrap().contains("not connected"), "{:?}", v.note);
        let models = list_models(&dir, &t_none).unwrap();
        let m = models.iter().find(|m| m.library_id == lib.id).unwrap();
        assert!(!m.online);
        assert_eq!(m.on_drive.kind, DriveKind::Usb);
        assert!(m.on_drive.removable);
        let err = resolve_model(&dir, &t_none, "Qwen3.5-2B:UD-Q4_K_XL", None).unwrap_err();
        assert!(err.contains("not connected"), "{err}");
        assert!(scan_library(&dir, &t_none, &lib.id).is_err(), "offline scan refused");
        assert_eq!(load_library_index(&dir).unwrap().len(), 1, "offline models never dropped");

        // Re-plugged under a different mount path: found by UUID, path updated.
        let m2 = base.join("run/media/u/T7");
        fs::create_dir_all(m2.parent().unwrap()).unwrap();
        fs::rename(&m1, &m2).unwrap();
        let t2 = usb_table(Some(&m2), "1234-ABCD");
        let views = library_views(&dir, &t2).unwrap();
        let v = views.iter().find(|v| v.library.id == lib.id).unwrap();
        assert!(v.online);
        assert_eq!(v.resolved_path.as_deref(), Some(m2.join("models").as_path()));
        assert_eq!(load_libraries(&dir).unwrap()[1].path, m2.join("models"), "new path persisted");
        let r = resolve_model(&dir, &t2, "Qwen3.5-2B:UD-Q4_K_XL", None).unwrap();
        assert!(r.abs_path.starts_with(&m2));

        // A different drive mounted at the old path is not mistaken for ours.
        let t_other = usb_table(Some(&m2), "FFFF-0000");
        let v = library_views(&dir, &t_other).unwrap().into_iter().find(|v| v.library.id == lib.id).unwrap();
        assert!(!v.online);
    }

    #[test]
    fn in_place_scan_of_lmstudio_and_ollama_layouts_never_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = canon(tmp.path());
        let dir = EngineDir::new(base.join("engine"));
        let lm = base.join("lmstudio");
        write_gguf(&lm.join("lmstudio-community/Qwen3-4B-GGUF/Qwen3-4B-Q4_K_M.gguf"), "qwen3", 36, 0, 2 * MIB);
        write_gguf(&lm.join("lmstudio-community/Qwen3-4B-GGUF/mmproj-F16.gguf"), "clip", 1, 0, 2 * MIB);
        write_gguf(&lm.join("unsloth/Big-GGUF/Big-Q4_K_M-00001-of-00002.gguf"), "qwen3moe", 48, 128, 2 * MIB);
        write_gguf(&lm.join("unsloth/Big-GGUF/Big-Q4_K_M-00002-of-00002.gguf"), "qwen3moe", 48, 128, 3 * MIB);
        fs::write(lm.join("unsloth/Big-GGUF/notes.txt"), b"hi").unwrap();
        fs::write(lm.join("lmstudio-community/tiny.gguf"), b"GGUF").unwrap();
        fs::create_dir_all(lm.join(".cache")).unwrap();
        write_gguf(&lm.join(".cache/hidden.gguf"), "llama", 4, 0, 2 * MIB);
        // Ollama: manifest + blob.
        let blob_hex = "a".repeat(64);
        write_gguf(&lm.join(format!("blobs/sha256-{blob_hex}")), "llama", 16, 0, 2 * MIB);
        fs::create_dir_all(lm.join("manifests/registry.ollama.ai/library/llama3.2")).unwrap();
        fs::write(
            lm.join("manifests/registry.ollama.ai/library/llama3.2/3b"),
            format!(r#"{{"layers":[{{"mediaType":"application/vnd.ollama.image.model","digest":"sha256:{blob_hex}","size":1}}]}}"#),
        )
        .unwrap();

        let snapshot = |p: &Path| -> Vec<(PathBuf, u64)> {
            let mut v = Vec::new();
            let mut files = Vec::new();
            walk_all(p, &mut files);
            for f in files {
                v.push((f.clone(), fs::metadata(&f).unwrap().len()));
            }
            v.sort();
            v
        };
        fn walk_all(p: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(p).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk_all(&p, out) } else { out.push(p) }
            }
        }
        let before = snapshot(&lm);

        let table = VolumeTable::default();
        let lib = add_library(&dir, &table, &lm, Some("LM Studio"), true).unwrap();
        assert!(lib.read_only);
        let rep = scan_library(&dir, &table, &lib.id).unwrap();
        assert_eq!(rep.added, 3, "{rep:?}");
        let idx = load_library_index(&dir).unwrap();
        let q = idx.iter().find(|e| e.entry.id == "Qwen3-4B:Q4_K_M").unwrap();
        assert_eq!(q.entry.repo, "lmstudio-community/Qwen3-4B-GGUF");
        assert_eq!(q.entry.mmproj.as_deref(), Some("lmstudio-community/Qwen3-4B-GGUF/mmproj-F16.gguf"));
        assert_eq!(q.partial_hash.len(), 64);
        assert_eq!(q.gguf.as_ref().unwrap().block_count, Some(36));
        let big = idx.iter().find(|e| e.entry.path.contains("00001-of-00002")).unwrap();
        assert_eq!(big.extra_files, vec!["unsloth/Big-GGUF/Big-Q4_K_M-00002-of-00002.gguf"]);
        assert_eq!(big.entry.bytes, 5 * MIB);
        assert_eq!(big.gguf.as_ref().unwrap().expert_count, 128);
        let ol = idx.iter().find(|e| e.entry.id == "llama3.2:3b").unwrap();
        assert_eq!(ol.entry.path, format!("blobs/sha256-{blob_hex}"));
        assert_eq!(ol.entry.file, "llama3.2-3b.gguf");
        assert_eq!(ol.entry.sha256, blob_hex);

        // Rescan: unchanged entries are not re-hashed; a changed file is updated;
        // a deleted file (library online) is removed.
        let rep2 = scan_library(&dir, &table, &lib.id).unwrap();
        assert_eq!((rep2.added, rep2.updated, rep2.unchanged, rep2.removed), (0, 0, 3, 0));
        assert_eq!(snapshot(&lm), before, "scanning never writes into the library");

        let models = list_models(&dir, &table).unwrap();
        let m = models.iter().find(|m| m.entry.id == "Qwen3-4B:Q4_K_M").unwrap();
        assert!(m.online && m.read_only);
        assert_eq!(m.abs_path, lm.join("lmstudio-community/Qwen3-4B-GGUF/Qwen3-4B-Q4_K_M.gguf"));
    }

    fn setup_two_libraries() -> (tempfile::TempDir, EngineDir, Library, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = canon(tmp.path());
        let dir = EngineDir::new(base.join("engine"));
        let rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf";
        write_gguf(&dir.model_path(rel), "qwen35", 24, 0, 6 * MIB + 123);
        write_gguf(&dir.model_path("unsloth/Qwen3.5-2B-GGUF/mmproj-F16.gguf"), "clip", 1, 0, 2 * MIB);
        store::upsert_entry(
            &dir,
            ModelEntry {
                id: "Qwen3.5-2B:UD-Q4_K_XL".into(),
                path: rel.into(),
                bytes: 6 * MIB + 123,
                sha256: String::new(),
                source: ModelSource::Hf,
                repo: "unsloth/Qwen3.5-2B-GGUF".into(),
                file: "Qwen3.5-2B-UD-Q4_K_XL.gguf".into(),
                mmproj: Some("unsloth/Qwen3.5-2B-GGUF/mmproj-F16.gguf".into()),
                added_ms: 1,
            },
        )
        .unwrap();
        let ext = base.join("ssd");
        fs::create_dir_all(&ext).unwrap();
        let lib = add_library(&dir, &VolumeTable::default(), &ext, Some("Fast SSD"), false).unwrap();
        (tmp, dir, lib, ext)
    }

    #[test]
    fn copy_and_move_verify_resume_and_refuse() {
        let (_tmp, dir, lib, ext) = setup_two_libraries();
        let table = VolumeTable::default();
        let rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf".to_string();
        let src = dir.model_path(&rel);
        let cancel = AtomicBool::new(false);

        // Refusals: same library, unknown path, running model on move.
        let mut req = TransferRequest { from: DEFAULT_LIBRARY_ID.into(), path: rel.clone(), to: DEFAULT_LIBRARY_ID.into(), mode: TransferMode::Copy };
        assert!(transfer_model(&dir, &table, &req, &[], &cancel, &|_, _, _| {}).is_err());
        req.to = lib.id.clone();
        req.path = "../escape.gguf".into();
        assert!(transfer_model(&dir, &table, &req, &[], &cancel, &|_, _, _| {}).is_err());
        req.path = rel.clone();
        req.mode = TransferMode::Move;
        let err = transfer_model(&dir, &table, &req, std::slice::from_ref(&src), &cancel, &|_, _, _| {}).unwrap_err();
        assert!(err.contains("running"), "{err}");
        assert!(check_free_space(10 * 1_000_000_000, 5 * 1_000_000_000, "USB").unwrap_err().contains("not enough free space"));
        assert!(check_free_space(1_000, 1_000 + FREE_SPACE_MARGIN, "x").is_ok());

        // Resume: a correct prefix in .mnpart is continued.
        let dst = ext.join(&rel);
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        let data = fs::read(&src).unwrap();
        fs::write(part_path(&dst), &data[..3 * MIB as usize]).unwrap();
        req.mode = TransferMode::Copy;
        let phases = std::sync::Mutex::new(BTreeSet::new());
        let last = std::sync::Mutex::new((0u64, 0u64));
        let out = transfer_model(&dir, &table, &req, &[], &cancel, &|p, d, t| {
            phases.lock().unwrap().insert(p.to_string());
            *last.lock().unwrap() = (d, t);
        })
        .unwrap();
        assert_eq!(fs::read(&dst).unwrap(), data);
        assert!(!part_path(&dst).exists());
        assert_eq!(out.library_id, lib.id);
        assert_eq!(out.entry.sha256, crate::store::sha256_bytes(&data));
        assert_eq!(out.entry.mmproj.as_deref(), Some("unsloth/Qwen3.5-2B-GGUF/mmproj-F16.gguf"));
        assert!(ext.join("unsloth/Qwen3.5-2B-GGUF/mmproj-F16.gguf").is_file());
        assert_eq!(*phases.lock().unwrap(), ["copy".to_string(), "verify".to_string()].into_iter().collect());
        let (d, t) = *last.lock().unwrap();
        assert_eq!(d, t, "progress reaches 100%");
        assert!(src.exists(), "copy keeps the source");

        // Two copies now: serving prefers the built-in store copy.
        let r = resolve_model(&dir, &table, "Qwen3.5-2B:UD-Q4_K_XL", None).unwrap();
        assert_eq!(r.library_id, DEFAULT_LIBRARY_ID);
        let r = resolve_model(&dir, &table, "Qwen3.5-2B:UD-Q4_K_XL", Some(&lib.id)).unwrap();
        assert_eq!(r.library_id, lib.id);

        // A corrupted resume prefix is detected and discarded.
        fs::remove_file(&dst).unwrap();
        let mut bad = data[..2 * MIB as usize].to_vec();
        bad[100] ^= 0xff;
        fs::write(part_path(&dst), &bad).unwrap();
        let err = copy_verified(&src, &dst, None, &cancel, 0, 1, &|_, _, _| {}).unwrap_err();
        assert!(err.contains("verification failed"), "{err}");
        assert!(!part_path(&dst).exists() && !dst.exists());
        // Wrong expected hash is refused too.
        assert!(copy_verified(&src, &dst, Some(&"0".repeat(64)), &cancel, 0, 1, &|_, _, _| {}).is_err());
        // Cancel keeps the partial file for a later resume.
        let c = AtomicBool::new(true);
        assert!(copy_verified(&src, &dst, None, &c, 0, 1, &|_, _, _| {}).unwrap_err().contains("cancelled"));
        copy_verified(&src, &dst, None, &cancel, 0, 1, &|_, _, _| {}).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), data);

        // Move back from the SSD library to... it is already in the store at that path:
        // moving the store copy out instead (same fs here → fast rename).
        let (_t2, dir2, lib2, ext2) = setup_two_libraries();
        let mv = TransferRequest { from: DEFAULT_LIBRARY_ID.into(), path: rel.clone(), to: lib2.id.clone(), mode: TransferMode::Move };
        let moved = transfer_model(&dir2, &table, &mv, &[], &cancel, &|_, _, _| {}).unwrap();
        assert!(!dir2.model_path(&rel).exists(), "move removes the source");
        assert!(ext2.join(&rel).is_file());
        assert!(store::load_index(&dir2).unwrap().is_empty());
        assert_eq!(moved.library_id, lib2.id);

        // Read-only destination refused; read-only source can only be copied.
        update_library(&dir2, &lib2.id, None, Some(true), None).unwrap();
        let back = TransferRequest { from: lib2.id.clone(), path: rel.clone(), to: DEFAULT_LIBRARY_ID.into(), mode: TransferMode::Move };
        assert!(transfer_model(&dir2, &table, &back, &[], &cancel, &|_, _, _| {}).unwrap_err().contains("read-only"));
        let to_ro = TransferRequest { from: DEFAULT_LIBRARY_ID.into(), path: rel.clone(), to: lib2.id.clone(), mode: TransferMode::Copy };
        assert!(transfer_model(&dir2, &table, &to_ro, &[], &cancel, &|_, _, _| {}).unwrap_err().contains("read-only"));
        let copy_back = TransferRequest { mode: TransferMode::Copy, ..back };
        let c = transfer_model(&dir2, &table, &copy_back, &[], &cancel, &|_, _, _| {}).unwrap();
        assert_eq!(c.library_id, DEFAULT_LIBRARY_ID);
        assert!(ext2.join(&rel).is_file(), "read-only source untouched");
    }

    #[test]
    fn fastest_and_archive_picks() {
        let mk = |id: &str, kind: LibraryKind, drive: DriveKind, bench: Option<f64>, ro: bool, online: bool| LibraryView {
            library: Library {
                id: id.into(),
                kind,
                drive,
                bench: bench.map(|s| BenchResult {
                    seq_read_mbps: s,
                    rand_read_mbps: s / 2.0,
                    rand_4k_iops: 1.0,
                    method: "o_direct".into(),
                    bytes_read: 1,
                    elapsed_ms: 1,
                    file: "f".into(),
                    at_ms: 1,
                    write_mbps: None,
                }),
                ..default_library(&EngineDir::new("/e"))
            },
            online,
            resolved_path: None,
            free_bytes: 0,
            total_bytes: 0,
            effective_read_only: ro,
            model_count: 0,
            note: None,
            drive_info: None,
        };
        let views = vec![
            mk("default", LibraryKind::Internal, DriveKind::Ssd, None, false, true),
            mk("nvme", LibraryKind::Internal, DriveKind::Nvme, Some(3000.0), false, true),
            mk("usb", LibraryKind::External, DriveKind::Usb, Some(400.0), false, true),
            mk("hdd", LibraryKind::External, DriveKind::Hdd, None, false, true),
            mk("gone", LibraryKind::External, DriveKind::Nvme, Some(9000.0), false, false),
            mk("ro", LibraryKind::Internal, DriveKind::Nvme, Some(5000.0), true, true),
        ];
        assert_eq!(pick_fastest_library(&views, "usb").unwrap().library.id, "nvme");
        assert_eq!(pick_fastest_library(&views, "nvme").unwrap().library.id, "default");
        assert_eq!(pick_archive_library(&views, "nvme").unwrap().library.id, "hdd");
        assert_eq!(pick_archive_library(&views, "hdd").unwrap().library.id, "usb");
        assert_eq!(split_shard("Big-Q4_K_M-00001-of-00003.gguf"), Some(("Big-Q4_K_M", 1, 3)));
        assert_eq!(split_shard("Big-Q4_K_M.gguf"), None);
    }

    #[test]
    fn partial_hash_covers_size_head_and_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.gguf");
        write_gguf(&p, "llama", 4, 0, 3 * MIB);
        let h1 = partial_hash(&p).unwrap();
        let mut d = fs::read(&p).unwrap();
        let n = d.len();
        d[n - 10] ^= 1;
        fs::write(&p, &d).unwrap();
        assert_ne!(partial_hash(&p).unwrap(), h1, "tail change detected");
        d[n - 10] ^= 1;
        d[(3 * MIB / 2) as usize] ^= 1;
        fs::write(&p, &d).unwrap();
        assert_eq!(partial_hash(&p).unwrap(), h1, "middle is not hashed (by design)");
        assert!(model_file_readable(&p));
        assert!(!model_file_readable(&tmp.path().join("missing.gguf")));
        let small = tmp.path().join("s");
        fs::write(&small, b"abc").unwrap();
        assert_eq!(partial_hash(&small).unwrap().len(), 64);
    }
}
