//! Version control.
//!
//! - [`status`]: read-only Git status for the v0.1 file tree and status bar.
//! - [`adapter`]: the engine-neutral [`adapter::Vcs`] trait with Git
//!   ([`git`], on git2), Jujutsu ([`jj`], CLI) and Fossil ([`fossil`], CLI).
//! - [`routing`]: path-based multi-engine projects and coordinated commits.
//! - [`diff`] and [`graph`]: shared diff parsing and commit-graph lanes.

pub mod adapter;
pub mod diff;
pub mod fossil;
pub mod hg;
pub mod locks;
pub mod git;
pub mod graph;
pub mod jj;
pub mod remote;
pub mod routing;

use git2::{BranchType, Repository, Status, StatusOptions};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum VcsError {
    #[error("git: {0}")]
    Git(#[from] git2::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    New,
    Modified,
    Deleted,
    Renamed,
    TypeChange,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileStatus {
    pub path: String,
    /// Change in the index (staged), if any.
    pub staged: Option<Change>,
    /// Change in the working tree (unstaged), if any.
    pub unstaged: Option<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoStatus {
    pub root: String,
    /// Branch name, or `None` when HEAD is detached or unborn.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<FileStatus>,
}

fn staged(s: Status) -> Option<Change> {
    if s.is_conflicted() {
        Some(Change::Conflicted)
    } else if s.is_index_new() {
        Some(Change::New)
    } else if s.is_index_modified() {
        Some(Change::Modified)
    } else if s.is_index_deleted() {
        Some(Change::Deleted)
    } else if s.is_index_renamed() {
        Some(Change::Renamed)
    } else if s.is_index_typechange() {
        Some(Change::TypeChange)
    } else {
        None
    }
}

fn unstaged(s: Status) -> Option<Change> {
    if s.is_conflicted() {
        Some(Change::Conflicted)
    } else if s.is_wt_new() {
        Some(Change::New)
    } else if s.is_wt_modified() {
        Some(Change::Modified)
    } else if s.is_wt_deleted() {
        Some(Change::Deleted)
    } else if s.is_wt_renamed() {
        Some(Change::Renamed)
    } else if s.is_wt_typechange() {
        Some(Change::TypeChange)
    } else {
        None
    }
}

/// Status for the repository containing `path`, or `Ok(None)` when `path`
/// is not inside a Git repository.
pub fn status(path: &Path) -> Result<Option<RepoStatus>, VcsError> {
    let repo = match Repository::discover(path) {
        Ok(r) => r,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let root = repo
        .workdir()
        .unwrap_or_else(|| repo.path())
        .to_string_lossy()
        .into_owned();

    let (mut branch, mut head_id, mut upstream, mut ahead, mut behind) = (None, None, None, 0, 0);
    if let Ok(head) = repo.head() {
        head_id = head.target().map(|o| o.to_string()[..12].to_owned());
        if head.is_branch() {
            let name = head.shorthand().ok().map(str::to_owned);
            if let Some(n) = &name {
                if let Ok(b) = repo.find_branch(n, BranchType::Local) {
                    if let Ok(up) = b.upstream() {
                        upstream = up.name().ok().flatten().map(str::to_owned);
                        if let (Some(l), Some(u)) = (head.target(), up.get().target()) {
                            if let Ok((a, b)) = repo.graph_ahead_behind(l, u) {
                                ahead = a;
                                behind = b;
                            }
                        }
                    }
                }
            }
            branch = name;
        }
    } else if let Ok(r) = repo.find_reference("HEAD") {
        // Unborn branch: HEAD points at a ref that has no commit yet.
        branch = r
            .symbolic_target()
            .ok()
            .flatten()
            .map(|t| t.trim_start_matches("refs/heads/").to_owned());
    }

    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .include_ignored(false);
    let mut files: Vec<FileStatus> = repo
        .statuses(Some(&mut opts))?
        .iter()
        .filter_map(|e| {
            let s = e.status();
            let path = e.path().ok()?.to_owned();
            let f = FileStatus { path, staged: staged(s), unstaged: unstaged(s) };
            (f.staged.is_some() || f.unstaged.is_some()).then_some(f)
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(Some(RepoStatus { root, branch, head: head_id, upstream, ahead, behind, files }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reports_none_outside_repo() {
        let d = std::env::temp_dir().join(format!("mn-vcs-none-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        // /tmp might itself be inside a repo on odd systems; only assert no error.
        assert!(status(&d).is_ok());
    }

    #[test]
    fn reports_staged_unstaged_and_untracked() {
        let d = std::env::temp_dir().join(format!("mn-vcs-repo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let repo = Repository::init(&d).unwrap();
        let st = status(&d).unwrap().unwrap();
        assert!(st.head.is_none());
        assert!(st.branch.is_some(), "unborn branch name is reported");

        fs::write(d.join("a.txt"), "1").unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("a.txt")).unwrap();
        idx.write().unwrap();
        let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[]).unwrap();

        fs::write(d.join("a.txt"), "2").unwrap();
        fs::write(d.join("b.txt"), "new").unwrap();
        fs::write(d.join("c.txt"), "staged").unwrap();
        idx.add_path(Path::new("c.txt")).unwrap();
        idx.write().unwrap();

        let st = status(&d).unwrap().unwrap();
        assert_eq!(st.head.as_ref().unwrap().len(), 12);
        let by = |p: &str| st.files.iter().find(|f| f.path == p).unwrap().clone();
        assert_eq!(by("a.txt").unstaged, Some(Change::Modified));
        assert_eq!(by("b.txt").unstaged, Some(Change::New));
        assert_eq!(by("c.txt").staged, Some(Change::New));
        assert_eq!(by("c.txt").unstaged, None);
    }
}
