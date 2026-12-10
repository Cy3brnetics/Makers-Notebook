//! The sandbox's copy-on-write workdir: copy the project's files into a
//! private folder (never following symbolic links, leaving out secrets,
//! version control and dependency/build folders), then report what a run
//! changed in the copy so the app can review it like any other change.

use super::SandboxError;
use crate::util::sha256_hex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path};
use std::time::Duration;

/// Folders never copied or reported, at any depth.
pub const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", ".jj", "node_modules", "target", ".venv", "venv", "__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".tox", ".pio", ".gradle", ".next", ".svelte-kit", ".turbo", ".cache", ".maker", ".direnv"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOptions {
    /// Copy `.env` files, keys and credential files too (off by default).
    pub include_env_files: bool,
    pub max_total_bytes: u64,
    pub max_files: usize,
    /// Larger files are left out (and listed).
    pub max_file_bytes: u64,
}

impl Default for CopyOptions {
    fn default() -> Self {
        CopyOptions { include_env_files: false, max_total_bytes: 512 * 1024 * 1024, max_files: 50_000, max_file_bytes: 100 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileMeta {
    pub size: u64,
    pub sha256: String,
    pub executable: bool,
    /// Target, for a symbolic link.
    pub symlink: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Manifest {
    /// Project-relative path (`/` separators) → what was copied.
    pub files: BTreeMap<String, FileMeta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CopySummary {
    pub files: usize,
    pub bytes: u64,
    /// "git" (tracked + untracked, not ignored) or "walk".
    pub source: String,
    pub skipped_secrets: Vec<String>,
    /// Absolute links and links leaving the project.
    pub skipped_symlinks: Vec<String>,
    pub skipped_large: Vec<String>,
    /// Sockets, devices, submodules and files that vanished.
    pub skipped_other: usize,
}

/// Is this file name a secret the sandbox should not see by default?
pub fn secret_file(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    if l == ".env" || (l.starts_with(".env.") && !matches!(l.as_str(), ".env.example" | ".env.sample" | ".env.template" | ".env.dist")) {
        return true;
    }
    if l.ends_with(".pub") {
        return false;
    }
    const EXT: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".asc", ".gpg"];
    const NAMES: &[&str] = &[".npmrc", ".pypirc", ".netrc", ".git-credentials", ".htpasswd", "secrets.h", "secrets.py", "secrets.toml", "credentials.json"];
    EXT.iter().any(|e| l.ends_with(e)) || NAMES.contains(&l.as_str()) || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|k| l.starts_with(k))
}

fn skipped(rel: &str) -> bool {
    rel.split('/').any(|seg| SKIP_DIRS.contains(&seg))
}

fn io(e: impl std::fmt::Display) -> SandboxError {
    SandboxError::Io(e.to_string())
}

/// Paths from `git ls-files` (tracked plus untracked-but-not-ignored),
/// relative to `root`; `None` when `root` is not in a git work tree.
fn git_files(root: &Path) -> Option<Vec<String>> {
    let git = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("git")).find(|g| g.is_file()))?;
    let root_s = root.to_string_lossy().to_string();
    let out = crate::runtime::run_cmd(&git, &["-C", &root_s, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], Duration::from_secs(60), None).ok()?;
    if !out.ok() {
        return None;
    }
    let mut v: Vec<String> = out.stdout.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect();
    v.sort();
    v.dedup();
    Some(v)
}

fn walk(root: &Path, rel: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(if rel.is_empty() { root.to_path_buf() } else { root.join(rel) }) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(root, &path, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// Does a relative link at `rel` (pointing to `target`) stay inside the root?
fn link_inside(rel: &str, target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let mut depth: i64 = rel.split('/').count() as i64 - 1;
    for c in target.components() {
        match c {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn is_exec(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_exec(_m: &std::fs::Metadata) -> bool {
    false
}

/// Create `dir` and its missing parents under `base`, each writable by
/// every user (the container runs as uid 65532; `base`'s parent is private).
fn make_dirs(base: &Path, rel_dir: &str, made: &mut BTreeSet<String>) -> Result<(), SandboxError> {
    let mut cur = String::new();
    for seg in rel_dir.split('/').filter(|s| !s.is_empty()) {
        if !cur.is_empty() {
            cur.push('/');
        }
        cur.push_str(seg);
        if made.insert(cur.clone()) {
            let p = base.join(&cur);
            match std::fs::create_dir(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io(format!("{}: {e}", p.display()))),
            }
            set_mode(&p, 0o777).map_err(io)?;
        }
    }
    Ok(())
}

fn hash_copy(src: &Path, dst: &Path) -> std::io::Result<(u64, String)> {
    let mut r = std::fs::File::open(src)?;
    let mut w = std::fs::File::create(dst)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        w.write_all(&buf[..k])?;
        n += k as u64;
    }
    w.flush()?;
    let d = h.finalize();
    Ok((n, d.iter().map(|b| format!("{b:02x}")).collect()))
}

fn hash_file(p: &Path) -> std::io::Result<String> {
    let mut r = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Copy the project into `dest` (created). Returns what was copied.
pub fn copy_project(root: &Path, dest: &Path, opts: &CopyOptions) -> Result<(Manifest, CopySummary), SandboxError> {
    std::fs::create_dir_all(dest).map_err(io)?;
    set_mode(dest, 0o777).map_err(io)?;
    let (paths, source) = match git_files(root) {
        Some(p) => (p, "git"),
        None => {
            let mut v = Vec::new();
            walk(root, "", &mut v);
            v.sort();
            (v, "walk")
        }
    };
    let mut manifest = Manifest::default();
    let mut summary = CopySummary { source: source.into(), ..CopySummary::default() };
    let mut made = BTreeSet::new();
    for rel in paths {
        if rel.is_empty() || rel.contains('\0') || rel.starts_with('/') || rel.split('/').any(|s| s == ".." || s.is_empty()) || skipped(&rel) {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if !opts.include_env_files && secret_file(name) {
            summary.skipped_secrets.push(rel.clone());
            continue;
        }
        let src = root.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            summary.skipped_other += 1;
            continue;
        };
        let parent = rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let ft = meta.file_type();
        if ft.is_symlink() {
            let target = std::fs::read_link(&src).map_err(io)?;
            if !link_inside(&rel, &target) {
                summary.skipped_symlinks.push(rel.clone());
                continue;
            }
            #[cfg(unix)]
            {
                make_dirs(dest, parent, &mut made)?;
                std::os::unix::fs::symlink(&target, dest.join(&rel)).map_err(io)?;
                let t = target.to_string_lossy().to_string();
                manifest.files.insert(rel.clone(), FileMeta { size: 0, sha256: sha256_hex(t.as_bytes()), executable: false, symlink: Some(t) });
                summary.files += 1;
            }
            #[cfg(not(unix))]
            summary.skipped_symlinks.push(rel.clone());
            continue;
        }
        if !ft.is_file() {
            summary.skipped_other += 1;
            continue;
        }
        if meta.len() > opts.max_file_bytes {
            summary.skipped_large.push(rel.clone());
            continue;
        }
        summary.bytes += meta.len();
        summary.files += 1;
        if summary.bytes > opts.max_total_bytes || summary.files > opts.max_files {
            return Err(SandboxError::TooLarge(format!(
                "more than {} MB or {} files to copy (raise the limits, or add folders to .gitignore)",
                opts.max_total_bytes / (1024 * 1024),
                opts.max_files
            )));
        }
        make_dirs(dest, parent, &mut made)?;
        let dst = dest.join(&rel);
        let (size, sha) = hash_copy(&src, &dst).map_err(|e| io(format!("{rel}: {e}")))?;
        let exec = is_exec(&meta);
        set_mode(&dst, if exec { 0o777 } else { 0o666 }).map_err(io)?;
        manifest.files.insert(rel, FileMeta { size, sha256: sha, executable: exec, symlink: None });
    }
    Ok((manifest, summary))
}

// ------------------------------------------------------------------- diff

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChange {
    /// Project-relative, `/` separators.
    pub path: String,
    pub kind: ChangeKind,
    pub before: Option<FileMeta>,
    pub after: Option<FileMeta>,
    /// Text before the run (from the project, only if it still matches what
    /// was copied) and after it, for small UTF-8 files.
    pub before_text: Option<String>,
    pub after_text: Option<String>,
    /// One side is not UTF-8 text.
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOptions {
    pub max_changes: usize,
    /// Per file, per side.
    pub max_text_bytes: u64,
    pub max_total_text: u64,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions { max_changes: 500, max_text_bytes: 256 * 1024, max_total_text: 4 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Diff {
    pub changes: Vec<FileChange>,
    /// More than `max_changes` files changed.
    pub truncated: bool,
    /// New files in dependency/build folders or matching .gitignore (not listed).
    pub ignored_new: usize,
    pub notes: Vec<String>,
}

fn walk_all(root: &Path, rel: &str, files: &mut Vec<String>, ignored: &mut usize) {
    let Ok(rd) = std::fs::read_dir(if rel.is_empty() { root.to_path_buf() } else { root.join(rel) }) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                *ignored += count_files(&root.join(&path));
            } else {
                walk_all(root, &path, files, ignored);
            }
        } else {
            files.push(path);
        }
    }
}

fn count_files(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten().map(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { count_files(&e.path()) } else { 1 }).sum()
}

fn meta_of(p: &Path) -> Option<FileMeta> {
    let m = std::fs::symlink_metadata(p).ok()?;
    if m.file_type().is_symlink() {
        let t = std::fs::read_link(p).ok()?.to_string_lossy().to_string();
        return Some(FileMeta { size: 0, sha256: sha256_hex(t.as_bytes()), executable: false, symlink: Some(t) });
    }
    if !m.is_file() {
        return None;
    }
    Some(FileMeta { size: m.len(), sha256: hash_file(p).ok()?, executable: is_exec(&m), symlink: None })
}

/// New paths that the project's .gitignore rules ignore (git repos only).
fn git_ignored(root: &Path, paths: &[String]) -> BTreeSet<String> {
    let Some(git) = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("git")).find(|g| g.is_file())) else { return BTreeSet::new() };
    if paths.is_empty() {
        return BTreeSet::new();
    }
    let root_s = root.to_string_lossy().to_string();
    let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain(std::iter::once(0))).collect();
    match crate::runtime::run_cmd(&git, &["-C", &root_s, "check-ignore", "--no-index", "--stdin", "-z"], Duration::from_secs(60), Some(&input)) {
        Ok(o) if o.code == Some(0) => o.stdout.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect(),
        _ => BTreeSet::new(),
    }
}

fn read_text(p: &Path, max: u64) -> (Option<String>, bool) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (None, false) };
    if !m.is_file() {
        return (None, false);
    }
    let Ok(bytes) = std::fs::read(p) else { return (None, false) };
    let binary = bytes.contains(&0) || std::str::from_utf8(&bytes).is_err();
    if binary || m.len() > max {
        return (None, binary);
    }
    (String::from_utf8(bytes).ok(), false)
}

/// Compare the workdir after a run with what was copied in.
pub fn diff_workdir(project_root: &Path, work: &Path, manifest: &Manifest, opts: &DiffOptions) -> Result<Diff, SandboxError> {
    let mut files = Vec::new();
    let mut ignored = 0usize;
    walk_all(work, "", &mut files, &mut ignored);
    files.sort();
    let mut changes: Vec<FileChange> = Vec::new();
    let mut added = Vec::new();
    let present: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut unreadable = Vec::new();
    for rel in &files {
        let Some(after) = meta_of(&work.join(rel)) else {
            if std::fs::symlink_metadata(work.join(rel)).is_ok_and(|m| m.is_file() || m.file_type().is_symlink()) {
                unreadable.push(rel.clone());
            }
            continue;
        };
        match manifest.files.get(rel) {
            Some(before) if *before == after => {}
            Some(before) => changes.push(FileChange { path: rel.clone(), kind: ChangeKind::Modified, before: Some(before.clone()), after: Some(after), before_text: None, after_text: None, binary: false }),
            None => added.push((rel.clone(), after)),
        }
    }
    let names: Vec<String> = added.iter().map(|(p, _)| p.clone()).collect();
    let ignored_by_git = git_ignored(project_root, &names);
    for (rel, after) in added {
        if ignored_by_git.contains(&rel) {
            ignored += 1;
            continue;
        }
        changes.push(FileChange { path: rel, kind: ChangeKind::Added, before: None, after: Some(after), before_text: None, after_text: None, binary: false });
    }
    for (rel, before) in &manifest.files {
        if !present.contains(rel.as_str()) {
            changes.push(FileChange { path: rel.clone(), kind: ChangeKind::Deleted, before: Some(before.clone()), after: None, before_text: None, after_text: None, binary: false });
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    let truncated = changes.len() > opts.max_changes;
    changes.truncate(opts.max_changes);

    let mut notes = Vec::new();
    if !unreadable.is_empty() {
        notes.push(format!("could not read {} file(s) the command left in the copy: {}", unreadable.len(), unreadable.iter().take(10).cloned().collect::<Vec<_>>().join(", ")));
    }
    let mut budget = opts.max_total_text;
    let mut over_budget = false;
    for c in &mut changes {
        if let Some(b) = &c.before {
            if b.symlink.is_none() {
                let p = project_root.join(&c.path);
                match hash_file(&p) {
                    Ok(h) if h == b.sha256 => {
                        let (t, bin) = read_text(&p, opts.max_text_bytes);
                        c.binary |= bin;
                        c.before_text = t;
                    }
                    _ => notes.push(format!("{} changed in the project during the run; its pre-run text is not available", c.path)),
                }
            }
        }
        if let Some(a) = &c.after {
            if a.symlink.is_none() {
                let (t, bin) = read_text(&work.join(&c.path), opts.max_text_bytes);
                c.binary |= bin;
                c.after_text = t;
            }
        }
        let used = c.before_text.as_ref().map_or(0, |t| t.len()) as u64 + c.after_text.as_ref().map_or(0, |t| t.len()) as u64;
        if used > budget {
            c.before_text = None;
            c.after_text = None;
            over_budget = true;
        } else {
            budget -= used;
        }
    }
    if over_budget {
        notes.push(format!("text of some changed files left out (over {} MB in total); keep the workdir to read them", opts.max_total_text / (1024 * 1024)));
    }
    Ok(Diff { changes, truncated, ignored_new: ignored, notes })
}

/// True when something in `dir` is owned by another user (so the container
/// made it and it needs its permissions opened before the host can read or
/// remove it).
#[cfg(unix)]
pub fn has_foreign_files(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata(dir).map(|m| m.uid()).unwrap_or(0);
    fn walk(d: &Path, me: u32) -> bool {
        let Ok(rd) = std::fs::read_dir(d) else { return true };
        for e in rd.flatten() {
            let Ok(m) = e.path().symlink_metadata() else { return true };
            if m.uid() != me {
                return true;
            }
            if m.is_dir() && walk(&e.path(), me) {
                return true;
            }
        }
        false
    }
    walk(dir, me)
}

#[cfg(not(unix))]
pub fn has_foreign_files(_dir: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets() {
        for yes in [".env", ".env.local", ".env.production", "server.pem", "tls.key", "id_rsa", "id_ed25519", ".npmrc", "secrets.h", "creds.p12"] {
            assert!(secret_file(yes), "{yes}");
        }
        for no in [".env.example", "id_rsa.pub", "main.rs", "keyboard.c", "README.md", "monkey.py"] {
            assert!(!secret_file(no), "{no}");
        }
    }

    #[test]
    fn links() {
        assert!(link_inside("a/b", Path::new("c")));
        assert!(link_inside("a/b", Path::new("../c")));
        assert!(!link_inside("a/b", Path::new("../../c")));
        assert!(!link_inside("a", Path::new("/etc/passwd")));
        assert!(link_inside("a/b/c", Path::new("../x/../../y")));
    }
}
