//! Project snapshots: `.tar.zst` archives of the project folder, listed and
//! restored point-in-time. A restore never overwrites the project: it goes
//! to a new folder, or one file at a time on request.

use crate::{HistoryError, Result};
use serde::Serialize;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Folders that are rebuilt from source and would bloat every snapshot.
/// A plain name is skipped at any depth; an entry with a `/` is one folder,
/// relative to the project root. `.maker/cache` is the app's own cache
/// (search index, Claude Code run baselines, which are copies of project
/// files): safe to delete, rebuilt on demand, never part of a snapshot.
pub const DEFAULT_EXCLUDES: &[&str] = &["target", "node_modules", "dist", "build", ".pio", ".cache", "__pycache__", ".venv", ".maker/cache"];

/// True when the folder at project-relative `rel` is left out by `excludes`.
pub fn excluded(rel: &Path, excludes: &[&str]) -> bool {
    excludes.iter().any(|x| if x.contains('/') { rel == Path::new(x) } else { rel.file_name().is_some_and(|n| n == *x) })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub file: String,
    pub path: PathBuf,
    pub created_ms: u64,
    pub label: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Created {
    pub snapshot: Snapshot,
    pub files: usize,
    pub source_bytes: u64,
}

fn safe_label(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    t.trim_matches('-').chars().take(40).collect::<String>()
}

/// Archive `project` into `dir` as `<ms>-<label>.tar.zst`.
pub fn create(project: &Path, dir: &Path, label: &str, excludes: &[&str]) -> Result<Created> {
    std::fs::create_dir_all(dir)?;
    let ms = crate::now_ms();
    let label = safe_label(label);
    let name = format!("{ms}-{}.tar.zst", if label.is_empty() { "manual" } else { &label });
    let path = dir.join(&name);
    let tmp = dir.join(format!("{name}.part"));
    let enc = zstd::stream::write::Encoder::new(std::fs::File::create(&tmp)?, 6)?.auto_finish();
    let mut tar = tar::Builder::new(enc);
    tar.follow_symlinks(false);
    let (mut files, mut source_bytes) = (0usize, 0u64);
    let walker = walkdir::WalkDir::new(project).follow_links(false).into_iter().filter_entry(|e| {
        e.depth() == 0 || !(e.file_type().is_dir() && e.path().strip_prefix(project).is_ok_and(|rel| excluded(rel, excludes)))
    });
    for e in walker {
        let e = e.map_err(|e| HistoryError::Io(std::io::Error::other(e.to_string())))?;
        let rel = e.path().strip_prefix(project).expect("under project");
        if rel.as_os_str().is_empty() || e.file_type().is_dir() {
            continue;
        }
        if e.file_type().is_file() {
            source_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            tar.append_path_with_name(e.path(), rel)?;
            files += 1;
        } else if e.file_type().is_symlink() {
            tar.append_path_with_name(e.path(), rel)?;
        }
    }
    tar.into_inner()?;
    std::fs::rename(&tmp, &path)?;
    let bytes = std::fs::metadata(&path)?.len();
    Ok(Created { snapshot: Snapshot { file: name, path, created_ms: ms, label, bytes }, files, source_bytes })
}

pub fn list(dir: &Path) -> Result<Vec<Snapshot>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(out) };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".tar.zst") else { continue };
        let Some((ms, label)) = stem.split_once('-') else { continue };
        let Ok(ms) = ms.parse() else { continue };
        let label = label.to_string();
        out.push(Snapshot { bytes: e.metadata().map(|m| m.len()).unwrap_or(0), path: e.path(), file: name.clone(), created_ms: ms, label });
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.created_ms));
    Ok(out)
}

/// Keep the newest `keep` snapshots whose label starts with `prefix`.
pub fn prune(dir: &Path, prefix: &str, keep: usize) -> Result<usize> {
    let mut removed = 0;
    for s in list(dir)?.into_iter().filter(|s| s.label.starts_with(prefix)).skip(keep) {
        std::fs::remove_file(&s.path)?;
        removed += 1;
    }
    Ok(removed)
}

fn open(snapshot: &Path) -> Result<tar::Archive<zstd::stream::read::Decoder<'static, std::io::BufReader<std::fs::File>>>> {
    Ok(tar::Archive::new(zstd::stream::read::Decoder::new(std::fs::File::open(snapshot)?)?))
}

pub fn files(snapshot: &Path) -> Result<Vec<(String, u64)>> {
    let mut a = open(snapshot)?;
    let mut out = Vec::new();
    for e in a.entries()? {
        let e = e?;
        if e.header().entry_type().is_file() {
            out.push((e.path()?.to_string_lossy().replace('\\', "/"), e.size()));
        }
    }
    Ok(out)
}

/// Extract the whole snapshot into `target`, which must not exist yet.
pub fn restore_all(snapshot: &Path, target: &Path) -> Result<usize> {
    if target.exists() {
        return Err(HistoryError::Invalid(format!("{} already exists; restore goes to a new folder", target.display())));
    }
    std::fs::create_dir_all(target)?;
    let mut a = open(snapshot)?;
    a.set_preserve_permissions(true);
    let mut n = 0;
    for e in a.entries()? {
        let mut e = e?;
        // tar::Entry::unpack_in refuses paths that escape `target`.
        if e.unpack_in(target)? && e.header().entry_type().is_file() {
            n += 1;
        }
    }
    Ok(n)
}

/// Bytes of one file in a snapshot.
pub fn read_file(snapshot: &Path, rel: &str) -> Result<Vec<u8>> {
    let want = Path::new(rel);
    if want.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(HistoryError::Invalid(format!("invalid path {rel}")));
    }
    let mut a = open(snapshot)?;
    for e in a.entries()? {
        let mut e = e?;
        if e.path()?.as_ref() == want {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            return Ok(buf);
        }
    }
    Err(HistoryError::Invalid(format!("{rel} is not in this snapshot")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(root: &Path, rel: &str, t: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }

    #[test]
    fn create_list_restore() {
        let proj = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        w(proj.path(), "notes/a.md", "hello\n");
        w(proj.path(), "src/main.ino", "void setup(){}\n");
        w(proj.path(), "target/huge.bin", "x");
        w(proj.path(), "node_modules/m/index.js", "x");
        // The app's cache holds copies of project files (run baselines) and
        // the search index; the rest of `.maker` is the project's own.
        w(proj.path(), ".maker/cache/claude-baselines/objects/ab/abcd", "copy of a file");
        w(proj.path(), ".maker/cache/search.db", "x");
        let c = create(proj.path(), store.path(), "before switch!", DEFAULT_EXCLUDES).unwrap();
        assert_eq!(c.files, 2);
        assert_eq!(c.snapshot.label, "before-switch");
        let mut f: Vec<String> = files(&c.snapshot.path).unwrap().into_iter().map(|x| x.0).collect();
        f.sort();
        assert_eq!(f, ["notes/a.md", "src/main.ino"]);
        // Later edits do not change the snapshot.
        w(proj.path(), "notes/a.md", "changed\n");
        assert_eq!(read_file(&c.snapshot.path, "notes/a.md").unwrap(), b"hello\n");
        assert!(read_file(&c.snapshot.path, "../etc/passwd").is_err());
        let target = store.path().join("restored");
        assert_eq!(restore_all(&c.snapshot.path, &target).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(target.join("notes/a.md")).unwrap(), "hello\n");
        assert!(restore_all(&c.snapshot.path, &target).is_err(), "never overwrites");
        assert_eq!(list(store.path()).unwrap().len(), 1);
    }

    #[test]
    fn the_cache_is_left_out_but_the_rest_of_dot_maker_is_kept() {
        let proj = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        w(proj.path(), ".maker/config.json", "{}");
        w(proj.path(), ".maker/ai/tool_audit.jsonl", "{}\n");
        w(proj.path(), ".maker/cache/claude-runs.json", "[]");
        w(proj.path(), ".maker/cache/claude-baselines/manifest.json", "{}");
        // Only the project's own `.maker/cache`: the same names elsewhere are content.
        w(proj.path(), "docs/.maker/cache/kept.txt", "x");
        w(proj.path(), "cache/kept.txt", "x");
        w(proj.path(), "sub/target/dropped.bin", "x");
        let c = create(proj.path(), store.path(), "s", DEFAULT_EXCLUDES).unwrap();
        let mut f: Vec<String> = files(&c.snapshot.path).unwrap().into_iter().map(|x| x.0).collect();
        f.sort();
        assert_eq!(f, [".maker/ai/tool_audit.jsonl", ".maker/config.json", "cache/kept.txt", "docs/.maker/cache/kept.txt"]);
        assert!(DEFAULT_EXCLUDES.contains(&".maker/cache"));
        assert!(excluded(Path::new(".maker/cache"), DEFAULT_EXCLUDES) && excluded(Path::new("a/b/node_modules"), DEFAULT_EXCLUDES));
        assert!(!excluded(Path::new(".maker"), DEFAULT_EXCLUDES) && !excluded(Path::new("x/.maker/cache"), DEFAULT_EXCLUDES));
        // Without excludes everything is archived.
        assert_eq!(create(proj.path(), store.path(), "all", &[]).unwrap().files, 7);
    }

    #[test]
    fn prune_keeps_newest() {
        let proj = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        w(proj.path(), "a", "1");
        for _ in 0..4 {
            create(proj.path(), store.path(), "auto-x", &[]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        create(proj.path(), store.path(), "manual", &[]).unwrap();
        assert_eq!(prune(store.path(), "auto", 2).unwrap(), 2);
        let l = list(store.path()).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].label, "manual");
    }
}
