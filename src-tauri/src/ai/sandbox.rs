//! The AI sandbox (Phase 8f, ADR 0007): a staging area for AI-proposed file
//! contents, kept outside the project, so nothing the model writes touches a
//! working file until the user merges it hunk by hunk.
//!
//! It is an overlay, not a VCS worktree: only the proposed files are stored
//! (`<data>/ai-sandboxes/<project key>/files/<rel path>`), each with the hash
//! of the working file it was proposed against. That works the same for
//! Git, Jujutsu, Fossil and unversioned projects, starts from what the user
//! has on disk (not from the last commit), and leaves no branches behind.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Staged {
    path: String,
    staged_ms: u64,
    /// BLAKE3 of the working file when this was staged; `None` = the file did not exist.
    base: Option<String>,
    /// Who proposed it (provenance), set only by the app itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<StagedOrigin>,
}

/// Where a staged proposal came from: an agent (a `sandbox_run` the app
/// recorded) or a chat thread (checked against the thread when applied).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StagedOrigin {
    #[serde(default)]
    pub agent: Option<mn_provenance::AgentSpec>,
    #[serde(default)]
    pub run: Option<String>,
    #[serde(default)]
    pub thread: Option<String>,
    /// What produced it, for the review list (`sandbox_run: $ npm test`).
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Manifest {
    /// Absolute project root, so stale sandboxes of deleted projects can be found.
    project: String,
    files: Vec<Staged>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    pub path: String,
    pub staged_ms: u64,
    /// The working file did not exist when this was staged.
    pub new_file: bool,
    /// The working file changed (or appeared, or vanished) since staging.
    pub base_changed: bool,
    pub bytes: u64,
    /// What produced it (`sandbox_run: …`, a chat thread), when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

pub struct Sandbox {
    dir: PathBuf,
    root: PathBuf,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Project-relative, forward slashes, no `..`, not absolute, not inside `.maker` or `.git`.
pub fn safe_rel(path: &str) -> Result<String, String> {
    let p = path.trim().replace('\\', "/");
    let p = p.trim_start_matches("./");
    let bad = p.is_empty()
        || p.starts_with('/')
        || p.contains('\0')
        || p.split('/').any(|s| s.is_empty() || s == "." || s == "..")
        || p.chars().nth(1) == Some(':');
    if bad {
        return Err(format!("'{path}' is not a project-relative path"));
    }
    let first = p.split('/').next().unwrap_or("");
    if [".maker", ".git", ".jj", ".fslckout", ".hg", ".svn"].contains(&first) {
        return Err(format!("'{path}' is inside a tool directory and cannot be staged"));
    }
    Ok(p.to_string())
}

pub fn base_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-sandboxes")
}

impl Sandbox {
    pub fn open(data_dir: &Path, root: &Path) -> Sandbox {
        let key = mn_history::key(&root.to_string_lossy());
        Sandbox { dir: base_dir(data_dir).join(key), root: root.to_path_buf() }
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }

    fn file_path(&self, rel: &str) -> PathBuf {
        self.dir.join("files").join(rel)
    }

    fn load(&self) -> Manifest {
        std::fs::read_to_string(self.manifest_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| Manifest { project: self.root.to_string_lossy().into_owned(), files: vec![] })
    }

    fn save(&self, m: &Manifest) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let tmp = self.dir.join("manifest.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.manifest_path()).map_err(|e| e.to_string())
    }

    fn working_hash(&self, rel: &str) -> Option<String> {
        std::fs::read(self.root.join(rel)).ok().map(|b| hash(&b))
    }

    /// Stage the complete proposed content of one file, with no origin (tests;
    /// the app stages through [`Sandbox::stage_from`]). Staging the same path again replaces it.
    #[cfg(test)]
    pub fn stage(&self, path: &str, text: &str) -> Result<Entry, String> {
        self.stage_from(path, text, None)
    }

    /// Who proposed the staged content of `path`, if the app recorded it.
    pub fn origin(&self, path: &str) -> Option<StagedOrigin> {
        let rel = safe_rel(path).ok()?;
        self.load().files.into_iter().find(|f| f.path == rel).and_then(|f| f.origin)
    }

    /// Stage the complete proposed content of one file, recording who proposed
    /// it. Staging the same path again replaces it.
    pub fn stage_from(&self, path: &str, text: &str, origin: Option<StagedOrigin>) -> Result<Entry, String> {
        let rel = safe_rel(path)?;
        let dest = self.file_path(&rel);
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&dest, text).map_err(|e| e.to_string())?;
        let mut m = self.load();
        m.project = self.root.to_string_lossy().into_owned();
        m.files.retain(|f| f.path != rel);
        m.files.push(Staged { path: rel.clone(), staged_ms: now_ms(), base: self.working_hash(&rel), origin });
        self.save(&m)?;
        self.list().into_iter().find(|e| e.path == rel).ok_or_else(|| "staging failed".to_string())
    }

    pub fn list(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .load()
            .files
            .into_iter()
            .filter_map(|f| {
                let bytes = std::fs::metadata(self.file_path(&f.path)).ok()?.len();
                let base_changed = self.working_hash(&f.path) != f.base;
                let from = f.origin.as_ref().and_then(|o| o.label.clone().or_else(|| o.thread.as_ref().map(|t| format!("chat {t}"))));
                Some(Entry { new_file: f.base.is_none(), base_changed, bytes, path: f.path, staged_ms: f.staged_ms, from })
            })
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    pub fn read(&self, path: &str) -> Result<String, String> {
        let rel = safe_rel(path)?;
        if !self.load().files.iter().any(|f| f.path == rel) {
            return Err(format!("{rel} is not staged in the sandbox"));
        }
        std::fs::read_to_string(self.file_path(&rel)).map_err(|e| format!("{rel}: {e}"))
    }

    /// Remove one staged file (after a merge, or to reject it).
    pub fn drop_file(&self, path: &str) -> Result<bool, String> {
        let rel = safe_rel(path)?;
        let mut m = self.load();
        let before = m.files.len();
        m.files.retain(|f| f.path != rel);
        if m.files.len() == before {
            return Ok(false);
        }
        let _ = std::fs::remove_file(self.file_path(&rel));
        if m.files.is_empty() {
            let _ = std::fs::remove_dir_all(&self.dir);
            return Ok(true);
        }
        self.save(&m)?;
        Ok(true)
    }

    /// Throw the whole sandbox away. Returns how many staged files were dropped.
    pub fn discard(&self) -> usize {
        let n = self.load().files.len();
        let _ = std::fs::remove_dir_all(&self.dir);
        n
    }
}

/// Startup housekeeping: remove sandboxes that are empty, unreadable, or
/// whose project directory no longer exists. Sandboxes with staged files
/// for an existing project are kept, however old. Returns how many were removed.
pub fn cleanup(data_dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(base_dir(data_dir)) else { return 0 };
    let mut removed = 0;
    for e in rd.flatten() {
        let dir = e.path();
        if !dir.is_dir() {
            continue;
        }
        let m: Option<Manifest> = std::fs::read_to_string(dir.join("manifest.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
        let keep = m.is_some_and(|m| !m.files.is_empty() && Path::new(&m.project).is_dir());
        if !keep && std::fs::remove_dir_all(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> (tempfile::TempDir, tempfile::TempDir, Sandbox) {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join("src")).unwrap();
        std::fs::write(proj.path().join("src/main.c"), "int main(){}\n").unwrap();
        let sb = Sandbox::open(data.path(), proj.path());
        (data, proj, sb)
    }

    #[test]
    fn staging_never_touches_the_working_tree() {
        let (_d, proj, sb) = env();
        let e = sb.stage("src/main.c", "int main(){ return 1; }\n").unwrap();
        assert!(!e.new_file && !e.base_changed);
        let n = sb.stage("src/new.c", "int n;\n").unwrap();
        assert!(n.new_file && !n.base_changed);
        assert_eq!(std::fs::read_to_string(proj.path().join("src/main.c")).unwrap(), "int main(){}\n");
        assert!(!proj.path().join("src/new.c").exists());
        assert_eq!(sb.read("src/main.c").unwrap(), "int main(){ return 1; }\n");
        assert_eq!(sb.list().iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["src/main.c", "src/new.c"]);
        // Nothing of the sandbox lives inside the project.
        assert!(!proj.path().join(".maker").exists());
    }

    #[test]
    fn restaging_replaces_and_base_changes_are_flagged() {
        let (_d, proj, sb) = env();
        sb.stage("src/main.c", "v1\n").unwrap();
        sb.stage("./src/main.c", "v2\n").unwrap();
        assert_eq!(sb.list().len(), 1);
        assert_eq!(sb.read("src/main.c").unwrap(), "v2\n");
        std::fs::write(proj.path().join("src/main.c"), "edited by the human\n").unwrap();
        assert!(sb.list()[0].base_changed);
        sb.stage("src/new.c", "n\n").unwrap();
        std::fs::write(proj.path().join("src/new.c"), "appeared\n").unwrap();
        assert!(sb.list().iter().find(|e| e.path == "src/new.c").unwrap().base_changed);
    }

    #[test]
    fn unsafe_paths_are_refused() {
        let (_d, _p, sb) = env();
        for bad in ["../x", "/etc/passwd", "a/../../b", "", "a//b", "C:/x", ".maker/config.json", ".git/config", "a/./b"] {
            assert!(sb.stage(bad, "x").is_err(), "{bad}");
            assert!(sb.read(bad).is_err(), "{bad}");
        }
        assert!(sb.read("src/main.c").is_err(), "not staged");
        assert!(sb.list().is_empty());
    }

    #[test]
    fn drop_discard_and_cleanup() {
        let (data, proj, sb) = env();
        sb.stage("a.txt", "a").unwrap();
        sb.stage("b.txt", "b").unwrap();
        assert!(sb.drop_file("a.txt").unwrap());
        assert!(!sb.drop_file("a.txt").unwrap());
        assert_eq!(sb.list().len(), 1);
        assert_eq!(cleanup(data.path()), 0, "a sandbox with staged files is kept");
        assert!(sb.drop_file("b.txt").unwrap());
        assert!(!sb.dir.exists(), "an emptied sandbox removes itself");

        sb.stage("a.txt", "a").unwrap();
        assert_eq!(sb.discard(), 1);
        assert!(sb.list().is_empty());

        // A sandbox whose project is gone is removed at startup.
        sb.stage("a.txt", "a").unwrap();
        let gone = proj.path().to_path_buf();
        drop(proj);
        assert!(!gone.exists());
        assert_eq!(cleanup(data.path()), 1);
        assert!(!sb.dir.exists());
    }
}
