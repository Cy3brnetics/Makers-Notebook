//! Engine-neutral VCS model and the adapter trait (roadmap §3.10, Phase 6).

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("git: {0}")]
    Git(#[from] git2::Error),
    #[error("{0} is not installed or not on PATH")]
    Missing(&'static str),
    #[error("{tool} failed: {msg}")]
    Tool { tool: &'static str, msg: String },
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{engine} does not support {what}")]
    Unsupported { engine: &'static str, what: &'static str },
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, AdapterError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Git,
    Jj,
    Fossil,
    Mercurial,
    Sapling,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Git => "git",
            Engine::Jj => "jj",
            Engine::Fossil => "fossil",
            Engine::Mercurial => "hg",
            Engine::Sapling => "sl",
        }
    }

    /// Detect which engine owns `dir` itself (not a parent).
    pub fn detect(dir: &Path) -> Option<Engine> {
        if dir.join(".jj").is_dir() {
            Some(Engine::Jj)
        } else if dir.join(".fslckout").is_file() || dir.join("_FOSSIL_").is_file() {
            Some(Engine::Fossil)
        } else if dir.join(".sl").is_dir() {
            Some(Engine::Sapling)
        } else if dir.join(".hg").is_dir() {
            Some(Engine::Mercurial)
        } else if dir.join(".git").exists() {
            Some(Engine::Git)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChange {
    /// Path relative to the engine root, `/`-separated.
    pub path: String,
    pub kind: ChangeKind,
    /// True when the change is in the index (Git only; jj and Fossil have no index).
    pub staged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub id: String,
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    /// Seconds since the Unix epoch.
    pub time: i64,
    pub summary: String,
    /// Branch, bookmark or tag names pointing here.
    pub refs: Vec<String>,
    /// True for the checked-out commit (jj: the working-copy commit `@`).
    pub head: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stash {
    pub index: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operation {
    pub id: String,
    pub description: String,
}

/// What a commit should include.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommitScope {
    /// Git: the index. jj and Fossil: every change.
    Staged,
    /// Only these paths (relative to the engine root).
    Paths { paths: Vec<String> },
    /// Every change, including untracked files (they are added first).
    All,
}

/// One engine instance rooted at a directory.
pub trait Vcs: Send {
    fn engine(&self) -> Engine;
    fn root(&self) -> &Path;
    fn changes(&self) -> Result<Vec<FileChange>>;
    fn log(&self, limit: usize) -> Result<Vec<Commit>>;
    /// Unified diff of the working copy (Git: `staged` selects index vs worktree).
    fn diff(&self, path: Option<&str>, staged: bool) -> Result<Vec<crate::diff::FileDiff>>;
    fn commit(&self, message: &str, scope: &CommitScope) -> Result<String>;
    fn branches(&self) -> Result<Vec<Branch>>;
    fn create_branch(&self, name: &str) -> Result<()>;
    fn switch_branch(&self, name: &str) -> Result<()>;

    /// Bytes of a file at a revision (`None` = the commit the working copy is
    /// based on: Git `HEAD`, jj `@-`, Fossil `current`). The path is relative
    /// to the engine root. `Ok(None)` when the file does not exist there.
    fn file_at(&self, _path: &str, _rev: Option<&str>) -> Result<Option<Vec<u8>>> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "reading files at a revision" })
    }
    /// Recent commits (newest first) that changed `path`.
    fn file_history(&self, _path: &str, _limit: usize) -> Result<Vec<Commit>> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "file history" })
    }

    fn stage(&self, _paths: &[String]) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "staging (no index)" })
    }
    fn unstage(&self, _paths: &[String]) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "staging (no index)" })
    }
    fn stash_push(&self, _message: &str) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "stash" })
    }
    fn stash_list(&self) -> Result<Vec<Stash>> {
        Ok(vec![])
    }
    fn stash_pop(&self, _index: usize) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "stash" })
    }
    /// Operation log for undo (jj only).
    fn operations(&self, _limit: usize) -> Result<Vec<Operation>> {
        Ok(vec![])
    }
    /// Your draft work in context (Mercurial and Sapling).
    fn smartlog(&self, _limit: usize) -> Result<Vec<Commit>> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "smartlog" })
    }
    fn redo(&self) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "redo" })
    }
    fn undo(&self) -> Result<()> {
        Err(AdapterError::Unsupported { engine: self.engine().name(), what: "undo" })
    }
}

/// Open the engine that owns `dir`.
pub fn open(dir: &Path) -> Result<Box<dyn Vcs>> {
    open_as(dir, Engine::detect(dir).ok_or_else(|| AdapterError::Invalid(format!("no repository at {}", dir.display())))?)
}

pub fn open_as(dir: &Path, engine: Engine) -> Result<Box<dyn Vcs>> {
    Ok(match engine {
        Engine::Git => Box::new(crate::git::Git::open(dir)?),
        Engine::Jj => Box::new(crate::jj::Jj::open(dir)?),
        Engine::Fossil => Box::new(crate::fossil::Fossil::open(dir)?),
        Engine::Mercurial => Box::new(crate::hg::Hg::open(dir, crate::hg::Flavor::Mercurial)?),
        Engine::Sapling => Box::new(crate::hg::Hg::open(dir, crate::hg::Flavor::Sapling)?),
    })
}

/// Create a new repository of `engine` at `dir`.
pub fn init(dir: &Path, engine: Engine) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    match engine {
        Engine::Git => {
            git2::Repository::init(dir)?;
        }
        Engine::Jj => {
            run_tool("jj", dir, &["git", "init", "."])?;
        }
        Engine::Fossil => {
            // Keep the repository file inside the checkout so the project is
            // self-contained; it is ignored by the routing isolation rules.
            run_tool("fossil", dir, &["init", ".repo.fossil"])?;
            run_tool("fossil", dir, &["open", "--force", ".repo.fossil"])?;
        }
        Engine::Mercurial => crate::hg::init(dir, crate::hg::Flavor::Mercurial)?,
        Engine::Sapling => crate::hg::init(dir, crate::hg::Flavor::Sapling)?,
    }
    Ok(())
}

pub(crate) fn run_tool(tool: &'static str, dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new(tool).args(args).current_dir(dir).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AdapterError::Missing(tool)
        } else {
            AdapterError::Io(e)
        }
    })?;
    if !out.status.success() {
        let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if msg.is_empty() {
            msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
        return Err(AdapterError::Tool { tool, msg });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

pub(crate) fn validate_ref_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains("..")
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c));
    if bad {
        return Err(AdapterError::Invalid(format!("invalid branch name {name:?}")));
    }
    Ok(())
}

/// Reject revision strings that could be read as options or contain control
/// characters (they are passed to CLIs as arguments).
pub(crate) fn validate_rev(rev: &str) -> Result<()> {
    if rev.is_empty() || rev.starts_with('-') || rev.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AdapterError::Invalid(format!("invalid revision {rev:?}")));
    }
    Ok(())
}

/// Reject paths that would escape the engine root or look like options.
pub(crate) fn validate_paths(paths: &[String]) -> Result<()> {
    for p in paths {
        let pp = Path::new(p);
        if p.is_empty()
            || p.starts_with('-')
            || pp.is_absolute()
            || pp.components().any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(AdapterError::Invalid(format!("invalid path {p:?}")));
        }
    }
    Ok(())
}

/// Tests only: point jj and fossil at a private config dir so they do not
/// write per-repo state into the user's real `~/.config`.
#[cfg(test)]
pub(crate) fn isolate_tool_config() {
    static ONCE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("mn-vcs-test-config-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("temp config dir");
        // SAFETY: set once, before any test spawns a tool that reads it.
        std::env::set_var("XDG_CONFIG_HOME", &d);
        // Pre-initialize fossil's global configuration db sequentially so
        // parallel test threads don't race on CREATE TABLE global_config.
        let _ = std::process::Command::new("fossil")
            .args(["all", "list"])
            .env("XDG_CONFIG_HOME", &d)
            .output();
        d
    });
}
