//! Signed project snapshots: a manifest of every project file (SHA-256 and
//! size) and its SSHSIG, in `.maker/signatures/`. Verifying lists what was
//! added, removed or changed since.

use crate::sign::{self, Signer, Verdict};
use serde::Serialize;
use ssh_key::PrivateKey;
use std::path::{Path, PathBuf};

pub const DIR: &str = ".maker/signatures";

/// Folders that are rebuilt, private to this machine, or the signatures themselves.
pub const SKIP: &[&str] = &[".git", ".hg", ".jj", "node_modules", "target", "build", "dist", ".pio", ".venv", "venv", "__pycache__", ".maker/signatures", ".maker/history", ".maker/snapshots", ".maker/cache"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Manifest {
    pub project: String,
    pub created: String,
    pub entries: Vec<Entry>,
}

pub fn skipped(rel: &str) -> bool {
    SKIP.iter().any(|s| rel == *s || rel.starts_with(&format!("{s}/")))
}

/// Every file under `root` that belongs in a snapshot, as sorted project-relative paths.
pub fn project_files(root: &Path) -> Vec<(String, PathBuf)> {
    let repo = git2::Repository::open(root).ok();
    let mut out = Vec::new();
    let mut it = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(Ok(e)) = it.next() {
        let Ok(rel) = e.path().strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            continue;
        }
        let ignored = repo.as_ref().is_some_and(|r| r.is_path_ignored(Path::new(&rel)).unwrap_or(false));
        if skipped(&rel) || ignored {
            if e.file_type().is_dir() {
                it.skip_current_dir();
            }
            continue;
        }
        if e.file_type().is_file() && !rel.contains('\n') {
            out.push((rel, e.path().to_path_buf()));
        }
    }
    out.sort();
    out
}

pub fn build(root: &Path, created: &str) -> std::io::Result<Manifest> {
    let mut entries = Vec::new();
    for (rel, path) in project_files(root) {
        let (size, sha256) = sign::sha256_file(&path)?;
        entries.push(Entry { path: rel, size, sha256 });
    }
    let project = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Manifest { project, created: created.to_string(), entries })
}

impl Manifest {
    pub fn to_text(&self) -> String {
        let mut s = format!("# Maker's Notebook project manifest v1\n# project: {}\n# created: {}\n# files: {}\n", self.project, self.created, self.entries.len());
        for e in &self.entries {
            s.push_str(&format!("{}  {}  {}\n", e.sha256, e.size, e.path));
        }
        s
    }

    pub fn parse(text: &str) -> Result<Manifest, String> {
        if !text.starts_with("# Maker's Notebook project manifest v1") {
            return Err("not a project manifest".into());
        }
        let header = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("# {k}: "))).unwrap_or("").to_string();
        let mut entries = Vec::new();
        for l in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let mut parts = l.splitn(3, "  ");
            match (parts.next(), parts.next().and_then(|s| s.parse().ok()), parts.next()) {
                (Some(sha), Some(size), Some(path)) if sha.len() == 64 => entries.push(Entry { path: path.to_string(), size, sha256: sha.to_string() }),
                _ => return Err(format!("bad manifest line: {l}")),
            }
        }
        Ok(Manifest { project: header("project"), created: header("created"), entries })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Diff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

impl Diff {
    pub fn is_clean(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

pub fn diff(old: &Manifest, new: &Manifest) -> Diff {
    use std::collections::BTreeMap;
    let a: BTreeMap<&str, &Entry> = old.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let b: BTreeMap<&str, &Entry> = new.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut d = Diff::default();
    for (p, e) in &b {
        match a.get(p) {
            None => d.added.push(p.to_string()),
            Some(o) if o.sha256 != e.sha256 => d.changed.push(p.to_string()),
            _ => {}
        }
    }
    d.removed = a.keys().filter(|p| !b.contains_key(*p)).map(|p| p.to_string()).collect();
    d
}

/// Write `<root>/.maker/signatures/<stamp>.manifest` and its `.sig`.
pub fn sign_snapshot(key: &PrivateKey, root: &Path, created: &str, stamp: &str) -> Result<(PathBuf, usize), String> {
    let m = build(root, created).map_err(|e| e.to_string())?;
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{stamp}.manifest"));
    let text = m.to_text();
    std::fs::write(&path, &text).map_err(|e| e.to_string())?;
    std::fs::write(sign::sig_path(&path), sign::sign_bytes(key, sign::NS_FILE, text.as_bytes())?).map_err(|e| e.to_string())?;
    Ok((path, m.entries.len()))
}

/// The newest manifest in the project, if any.
pub fn latest(root: &Path) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root.join(DIR)).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "manifest")).collect();
    v.sort();
    v.pop()
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotCheck {
    pub manifest: String,
    pub created: String,
    pub files: usize,
    pub verdict: Verdict,
    pub diff: Diff,
}

/// Check a manifest's signature and compare it with the project as it is now.
pub fn verify_snapshot(root: &Path, manifest: &Path, trusted: &[Signer]) -> Result<SnapshotCheck, String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let verdict = match std::fs::read_to_string(sign::sig_path(manifest)) {
        Ok(pem) => sign::check_bytes(&pem, text.as_bytes(), sign::NS_FILE, trusted),
        Err(_) => Verdict::Unsigned,
    };
    let old = Manifest::parse(&text)?;
    let now = build(root, "").map_err(|e| e.to_string())?;
    Ok(SnapshotCheck {
        manifest: manifest.strip_prefix(root).unwrap_or(manifest).display().to_string(),
        created: old.created.clone(),
        files: old.entries.len(),
        verdict,
        diff: diff(&old, &now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_sign_verify_and_diff() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("src")).unwrap();
        std::fs::create_dir_all(r.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(r.join(".maker/history")).unwrap();
        std::fs::write(r.join("src/main.cpp"), "int main(){}").unwrap();
        std::fs::write(r.join("README.md"), "# hi").unwrap();
        std::fs::write(r.join("node_modules/x/i.js"), "x").unwrap();
        std::fs::write(r.join(".maker/history/h"), "x").unwrap();
        let key = ssh_key::PrivateKey::random(&mut rand::rng(), ssh_key::Algorithm::Ed25519).unwrap();
        let me = Signer { name: "gabe".into(), key: key.public_key().clone(), namespaces: None };
        let (path, n) = sign_snapshot(&key, r, "2026-11-18T23:00:00Z", "20261118-230000Z").unwrap();
        assert_eq!(n, 2, "skips node_modules and history");
        assert_eq!(latest(r).unwrap(), path);
        let c = verify_snapshot(r, &path, std::slice::from_ref(&me)).unwrap();
        assert!(matches!(c.verdict, Verdict::Trusted { .. }));
        assert!(c.diff.is_clean(), "the signatures folder itself is not part of the snapshot: {:?}", c.diff);
        std::fs::write(r.join("src/main.cpp"), "int main(){return 1;}").unwrap();
        std::fs::write(r.join("new file.txt"), "n").unwrap();
        std::fs::remove_file(r.join("README.md")).unwrap();
        let c = verify_snapshot(r, &path, &[me]).unwrap();
        assert_eq!(c.diff, Diff { added: vec!["new file.txt".into()], removed: vec!["README.md".into()], changed: vec!["src/main.cpp".into()] });
        // a tampered manifest no longer verifies
        let t = std::fs::read_to_string(&path).unwrap().replace("README.md", "README.mx");
        std::fs::write(&path, t).unwrap();
        assert!(matches!(verify_snapshot(r, &path, &[]).unwrap().verdict, Verdict::Invalid { .. }));
    }

    #[test]
    fn respects_gitignore() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git2::Repository::init(r).unwrap();
        std::fs::write(r.join(".gitignore"), "secrets.txt\nout/\n").unwrap();
        std::fs::create_dir_all(r.join("out")).unwrap();
        std::fs::write(r.join("secrets.txt"), "s").unwrap();
        std::fs::write(r.join("out/a.bin"), "s").unwrap();
        std::fs::write(r.join("keep.txt"), "k").unwrap();
        let files: Vec<String> = project_files(r).into_iter().map(|(p, _)| p).collect();
        assert_eq!(files, vec![".gitignore".to_string(), "keep.txt".to_string()]);
    }
}
