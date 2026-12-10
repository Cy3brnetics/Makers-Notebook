//! Which paths sync (ADR 0017 decisions 5 and 6).

use crate::{Error, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The `sync` section of the project config (shared settings) plus the
/// device-local part (`server`, `project`, `device`) from config.local.json.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    /// Globs synced inside a VCS working tree (must be VCS-ignored).
    pub include: Vec<String>,
    /// Extra globs never synced.
    pub exclude: Vec<String>,
    pub max_file_mb: Option<u64>,
}

/// Never synced, whatever the settings: device-local state, secrets, caches,
/// VCS metadata.
pub const NEVER: &[&str] = &[
    ".maker/config.local.json",
    ".maker/workspace.json",
    ".maker/ai_budget.json",
    ".maker/sync/**",
    ".maker/cache/**",
    ".maker/snapshots/**",
    ".maker/history/**",
    ".maker/trash/**",
    ".maker/secrets/**",
    ".maker/vault/**",
    "**/.git/**",
    ".git/**",
    "**/.jj/**",
    ".jj/**",
    "**/.hg/**",
    ".hg/**",
    "**/.svn/**",
    ".svn/**",
    "**/.DS_Store",
    "**/*.mn-sync-tmp",
    "**/*.mn-tmp",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsKind {
    None,
    Git,
    Jj,
    Mercurial,
    Svn,
}

pub struct Rules {
    never: GlobSet,
    exclude: GlobSet,
    include: Option<GlobSet>,
    pub max_bytes: u64,
    pub vcs: VcsKind,
    git: Option<(git2::Repository, PathBuf)>,
}

/// Why a path is not synced (shown to the user for includes that can't apply).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Sync,
    /// Silently out of scope (never-list, outside includes, VCS-owned).
    Out,
    /// Matched an include but can't sync; the reason is reported.
    Refused(String),
}

fn set(globs: &[impl AsRef<str>]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for g in globs {
        b.add(Glob::new(g.as_ref()).map_err(|e| Error::Config(format!("glob {}: {e}", g.as_ref())))?);
    }
    b.build().map_err(|e| Error::Config(e.to_string()))
}

/// The VCS whose working tree contains `root`, walking up.
pub fn detect_vcs(root: &Path) -> VcsKind {
    let mut d = Some(root);
    while let Some(p) = d {
        if p.join(".git").exists() {
            return VcsKind::Git; // includes colocated jj (it honours .gitignore)
        }
        if p.join(".jj").is_dir() {
            return VcsKind::Jj;
        }
        if p.join(".hg").is_dir() {
            return VcsKind::Mercurial;
        }
        if p.join(".svn").is_dir() {
            return VcsKind::Svn;
        }
        d = p.parent();
    }
    VcsKind::None
}

impl Rules {
    pub fn new(root: &Path, cfg: &SyncConfig) -> Result<Rules> {
        let vcs = detect_vcs(root);
        let include = if cfg.include.is_empty() { None } else { Some(set(&cfg.include)?) };
        if include.is_some() && matches!(vcs, VcsKind::Jj | VcsKind::Mercurial | VcsKind::Svn) {
            return Err(Error::Config(format!(
                "sync.include needs Git: this project is in a {vcs:?} working tree, whose ignore rules the app can't check yet, so it does not sync"
            )));
        }
        let git = if vcs == VcsKind::Git {
            let repo = git2::Repository::discover(root).map_err(|e| Error::Config(format!("git: {e}")))?;
            let wd = repo.workdir().ok_or_else(|| Error::Config("bare git repository".into()))?;
            let prefix = root
                .canonicalize()?
                .strip_prefix(wd.canonicalize()?)
                .map(Path::to_path_buf)
                .unwrap_or_default();
            Some((repo, prefix))
        } else {
            None
        };
        Ok(Rules {
            never: set(NEVER)?,
            exclude: set(&cfg.exclude)?,
            include,
            max_bytes: cfg.max_file_mb.unwrap_or(256) * 1024 * 1024,
            vcs,
            git,
        })
    }

    /// Does the project sync at all? (Off inside a VCS tree without includes.)
    pub fn active(&self) -> bool {
        self.vcs == VcsKind::None || self.include.is_some()
    }

    /// Cheap check used while walking: may anything under this directory sync?
    pub fn dir_out(&self, rel: &str) -> bool {
        self.never.is_match(format!("{rel}/x")) || self.exclude.is_match(rel)
    }

    pub fn verdict(&self, rel: &str) -> Verdict {
        if self.never.is_match(rel) || self.exclude.is_match(rel) {
            return Verdict::Out;
        }
        if self.vcs == VcsKind::None {
            return Verdict::Sync;
        }
        let Some(inc) = &self.include else { return Verdict::Out };
        if !inc.is_match(rel) {
            return Verdict::Out;
        }
        let Some((repo, prefix)) = &self.git else { return Verdict::Out };
        let in_repo = prefix.join(rel);
        if let Ok(idx) = repo.index() {
            if idx.get_path(&in_repo, 0).is_some() {
                return Verdict::Refused("tracked by Git, so Git syncs it (sync stopped for this file)".into());
            }
        }
        match repo.is_path_ignored(&in_repo) {
            Ok(true) => Verdict::Sync,
            Ok(false) => Verdict::Refused("matches sync.include but is not ignored by Git: add it to .gitignore to sync it".into()),
            Err(e) => Verdict::Refused(format!("git: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn plain_folder_syncs_everything_but_the_never_list() {
        let d = tempfile::tempdir().unwrap();
        let r = Rules::new(d.path(), &SyncConfig::default()).unwrap();
        assert!(r.active());
        assert_eq!(r.verdict("notes/a.md"), Verdict::Sync);
        assert_eq!(r.verdict(".maker/config.json"), Verdict::Sync);
        assert_eq!(r.verdict(".maker/notes.keyring.json"), Verdict::Sync);
        for p in [".maker/cache/claude-baselines/objects/ab/abcd", ".maker/snapshots/s/x.tar", ".maker/history/k/v1"] {
            assert_ne!(r.verdict(p), Verdict::Sync, "{p}");
        }
        for out in [".maker/config.local.json", ".maker/secrets/k", ".maker/trash/1/a.md", "sub/.git/HEAD", ".maker/cache/search.db", "a.md.mn-sync-tmp"] {
            assert_eq!(r.verdict(out), Verdict::Out, "{out}");
        }
        assert!(r.dir_out(".maker/trash"));
        assert!(!r.dir_out("notes"));
    }

    #[test]
    fn git_tree_is_off_until_ignored_paths_are_included() {
        let d = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(d.path()).unwrap();
        fs::write(d.path().join(".gitignore"), "scratch/\n").unwrap();
        fs::create_dir_all(d.path().join("scratch")).unwrap();
        fs::create_dir_all(d.path().join("notes")).unwrap();
        fs::write(d.path().join("scratch/a.txt"), "x").unwrap();
        fs::write(d.path().join("scratch/forced.txt"), "x").unwrap();
        fs::write(d.path().join("notes/b.md"), "x").unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("scratch/forced.txt")).unwrap();
        idx.write().unwrap();

        let off = Rules::new(d.path(), &SyncConfig::default()).unwrap();
        assert_eq!(off.vcs, VcsKind::Git);
        assert!(!off.active());
        assert_eq!(off.verdict("notes/b.md"), Verdict::Out);

        let cfg = SyncConfig { include: vec!["scratch/**".into(), "notes/**".into()], ..Default::default() };
        let on = Rules::new(d.path(), &cfg).unwrap();
        assert!(on.active());
        assert_eq!(on.verdict("scratch/a.txt"), Verdict::Sync);
        assert!(matches!(on.verdict("scratch/forced.txt"), Verdict::Refused(m) if m.contains("tracked")));
        assert!(matches!(on.verdict("notes/b.md"), Verdict::Refused(m) if m.contains("not ignored")));
        assert_eq!(on.verdict("README.md"), Verdict::Out);
    }

    #[test]
    fn project_in_a_subfolder_of_the_repo() {
        let d = tempfile::tempdir().unwrap();
        git2::Repository::init(d.path()).unwrap();
        fs::write(d.path().join(".gitignore"), "proj/logs/\n").unwrap();
        fs::create_dir_all(d.path().join("proj/logs")).unwrap();
        let cfg = SyncConfig { include: vec!["logs/**".into()], ..Default::default() };
        let r = Rules::new(&d.path().join("proj"), &cfg).unwrap();
        assert_eq!(r.verdict("logs/run.csv"), Verdict::Sync);
    }

    #[test]
    fn includes_refused_for_vcs_we_cannot_check() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join(".hg")).unwrap();
        let cfg = SyncConfig { include: vec!["x/**".into()], ..Default::default() };
        assert!(Rules::new(d.path(), &cfg).is_err());
        let off = Rules::new(d.path(), &SyncConfig::default()).unwrap();
        assert!(!off.active());
    }
}
