//! Push/pull a wiki folder to a GitHub wiki repository (`<repo>.wiki.git`)
//! through the app's VCS layer (mn-vcs). mn-vcs has no clone, so "connect"
//! is init + add remote `origin` + fast-forward pull of the wiki's branch
//! (GitHub wikis use `master`). The user's SSH agent and credential helpers
//! apply because network operations run the `git` CLI.

use std::path::Path;

use mn_vcs::adapter::{self, CommitScope, Engine};
use mn_vcs::remote::{self, SyncOp};
use serde::Serialize;

use crate::{Error, Result};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GitWikiStatus {
    pub is_repo: bool,
    pub remote: Option<String>,
    pub branch: Option<String>,
    /// Changed files not yet pushed (uncommitted).
    pub changes: usize,
    pub looks_like_github_wiki: bool,
}

fn vcs_err(e: impl std::fmt::Display) -> Error {
    Error::Io(e.to_string())
}

pub fn status(dir: &Path) -> GitWikiStatus {
    let mut s = GitWikiStatus { is_repo: false, remote: None, branch: None, changes: 0, looks_like_github_wiki: false };
    if Engine::detect(dir) != Some(Engine::Git) || !dir.join(".git").exists() {
        return s;
    }
    s.is_repo = true;
    if let Ok(r) = remote::remotes(Engine::Git, dir) {
        s.remote = r.into_iter().find(|r| r.name == "origin").map(|r| r.url);
    }
    s.looks_like_github_wiki = s.remote.as_deref().is_some_and(|u| u.trim_end_matches('/').ends_with(".wiki.git"));
    if let Ok(v) = adapter::open_as(dir, Engine::Git) {
        s.branch = v.branches().ok().and_then(|b| b.into_iter().find(|b| b.current).map(|b| b.name));
        s.changes = v.changes().map(|c| c.len()).unwrap_or(0);
    }
    s
}

/// Connect an empty (or new) folder to a wiki remote and pull it.
pub fn connect(dir: &Path, url: &str, ssh_key: Option<&str>) -> Result<String> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err(Error::Invalid("enter the wiki's git URL (https://github.com/<owner>/<repo>.wiki.git)".into()));
    }
    if dir.exists() && std::fs::read_dir(dir).map(|mut r| r.next().is_some()).unwrap_or(true) {
        return Err(Error::Refused(format!("{} is not empty; connect into a new folder", dir.display())));
    }
    adapter::init(dir, Engine::Git).map_err(vcs_err)?;
    remote::add_remote(Engine::Git, dir, "origin", url).map_err(vcs_err)?;
    let mut out = String::new();
    let mut pulled = None;
    let mut last_err = String::new();
    for b in ["master", "main"] {
        match remote::sync(Engine::Git, dir, SyncOp::Pull, Some("origin"), Some(b), ssh_key) {
            Ok(t) => {
                out.push_str(&t);
                pulled = Some(b);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let Some(branch) = pulled else {
        return Err(Error::Io(format!("pull failed: {last_err}")));
    };
    // Name the local branch like the remote one so pushes land where GitHub reads.
    let v = adapter::open_as(dir, Engine::Git).map_err(vcs_err)?;
    let current = v.branches().map_err(vcs_err)?.into_iter().find(|b| b.current).map(|b| b.name);
    if current.as_deref() != Some(branch) {
        v.create_branch(branch).map_err(vcs_err)?;
        v.switch_branch(branch).map_err(vcs_err)?;
    }
    if !url.trim_end_matches('/').ends_with(".wiki.git") {
        out.push_str("\nnote: the URL does not end in .wiki.git; GitHub wikis live at <repo>.wiki.git");
    }
    Ok(out)
}

pub fn pull(dir: &Path, ssh_key: Option<&str>) -> Result<String> {
    if !status(dir).is_repo {
        return Err(Error::Invalid("this wiki folder is not connected to a git remote".into()));
    }
    remote::sync(Engine::Git, dir, SyncOp::Pull, Some("origin"), None, ssh_key).map_err(vcs_err)
}

/// Commit every change (if any) and push the current branch to `origin`.
pub fn push(dir: &Path, message: &str, ssh_key: Option<&str>) -> Result<String> {
    let st = status(dir);
    if !st.is_repo || st.remote.is_none() {
        return Err(Error::Invalid("this wiki folder is not connected to a git remote".into()));
    }
    let mut out = String::new();
    if st.changes > 0 {
        let v = adapter::open_as(dir, Engine::Git).map_err(vcs_err)?;
        let msg = if message.trim().is_empty() { "Update wiki" } else { message };
        let id = v.commit(msg, &CommitScope::All).map_err(vcs_err)?;
        out.push_str(&format!("committed {id}\n"));
    }
    out.push_str(&remote::sync(Engine::Git, dir, SyncOp::Push, Some("origin"), None, ssh_key).map_err(vcs_err)?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> bool {
        Command::new("git").current_dir(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@x").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@x").output().map(|o| o.status.success()).unwrap_or(false)
    }

    #[test]
    fn connect_pull_push_against_a_local_bare_repo() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let bare = d.path().join("proj.wiki.git");
        let seed = d.path().join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        assert!(git(d.path(), &["init", "--bare", "-b", "master", bare.to_str().unwrap()]));
        assert!(git(&seed, &["init", "-b", "master"]));
        std::fs::write(seed.join("Home.md"), "# Home\n").unwrap();
        assert!(git(&seed, &["add", "."]) && git(&seed, &["commit", "-m", "seed"]));
        assert!(git(&seed, &["push", bare.to_str().unwrap(), "master"]));
        let wiki = d.path().join("wiki");
        let url = bare.to_str().unwrap().to_string();
        connect(&wiki, &url, None).unwrap();
        assert_eq!(std::fs::read_to_string(wiki.join("Home.md")).unwrap(), "# Home\n");
        let st = status(&wiki);
        assert!(st.is_repo && st.looks_like_github_wiki);
        assert_eq!(st.branch.as_deref(), Some("master"));
        git(&wiki, &["config", "user.name", "t"]);
        git(&wiki, &["config", "user.email", "t@x"]);
        std::fs::write(wiki.join("New-Page.md"), "# New\n").unwrap();
        assert_eq!(status(&wiki).changes, 1);
        push(&wiki, "Add page", None).unwrap();
        // The seed sees the pushed page after a pull.
        assert!(git(&seed, &["pull", bare.to_str().unwrap(), "master"]));
        assert!(seed.join("New-Page.md").exists());
        std::fs::write(seed.join("Other.md"), "x").unwrap();
        assert!(git(&seed, &["add", "."]) && git(&seed, &["commit", "-m", "other"]) && git(&seed, &["push", bare.to_str().unwrap(), "master"]));
        pull(&wiki, None).unwrap();
        assert!(wiki.join("Other.md").exists());
        assert!(connect(&wiki, &url, None).is_err(), "not empty");
        assert!(push(&d.path().join("seedless"), "x", None).is_err());
    }
}
