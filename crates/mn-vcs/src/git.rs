//! Git adapter on `git2`.

use crate::adapter::*;
use crate::diff::{self, FileDiff};
use git2::{BranchType, DiffFormat, DiffOptions, IndexAddOption, Repository, Signature, Sort, StatusOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Git {
    root: PathBuf,
    repo: Mutex<Repository>,
}

impl Git {
    pub fn open(dir: &Path) -> Result<Self> {
        let repo = Repository::open(dir)?;
        let root = repo.workdir().ok_or_else(|| AdapterError::Invalid("bare repository".into()))?.to_path_buf();
        Ok(Git { root, repo: Mutex::new(repo) })
    }

    fn signature(repo: &Repository) -> Result<Signature<'static>> {
        Ok(repo.signature().or_else(|_| Signature::now("Maker's Notebook", "maker@localhost"))?)
    }
}

fn kind(s: git2::Status, staged: bool) -> Option<ChangeKind> {
    if s.is_conflicted() {
        return Some(ChangeKind::Conflicted);
    }
    if staged {
        if s.is_index_new() {
            Some(ChangeKind::Added)
        } else if s.is_index_modified() || s.is_index_typechange() {
            Some(ChangeKind::Modified)
        } else if s.is_index_deleted() {
            Some(ChangeKind::Deleted)
        } else if s.is_index_renamed() {
            Some(ChangeKind::Renamed)
        } else {
            None
        }
    } else if s.is_wt_new() {
        Some(ChangeKind::Untracked)
    } else if s.is_wt_modified() || s.is_wt_typechange() {
        Some(ChangeKind::Modified)
    } else if s.is_wt_deleted() {
        Some(ChangeKind::Deleted)
    } else if s.is_wt_renamed() {
        Some(ChangeKind::Renamed)
    } else {
        None
    }
}

fn patch_text(d: &git2::Diff) -> Result<String> {
    let mut out = String::new();
    d.print(DiffFormat::Patch, |_, _, l| {
        match l.origin() {
            '+' | '-' | ' ' => out.push(l.origin()),
            _ => {}
        }
        out.push_str(&String::from_utf8_lossy(l.content()));
        true
    })?;
    Ok(out)
}

impl Vcs for Git {
    fn engine(&self) -> Engine {
        Engine::Git
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn changes(&self) -> Result<Vec<FileChange>> {
        let repo = self.repo.lock().unwrap();
        let mut o = StatusOptions::new();
        o.include_untracked(true).recurse_untracked_dirs(true).renames_head_to_index(true);
        let mut out = Vec::new();
        for e in repo.statuses(Some(&mut o))?.iter() {
            let Ok(path) = e.path() else { continue };
            let s = e.status();
            if let Some(k) = kind(s, true) {
                out.push(FileChange { path: path.into(), kind: k, staged: true });
            }
            if let Some(k) = kind(s, false) {
                if !(k == ChangeKind::Conflicted && s.is_conflicted() && out.last().is_some_and(|f: &FileChange| f.path == path)) {
                    out.push(FileChange { path: path.into(), kind: k, staged: false });
                }
            }
        }
        Ok(out)
    }

    fn log(&self, limit: usize) -> Result<Vec<Commit>> {
        let repo = self.repo.lock().unwrap();
        let mut refs: HashMap<git2::Oid, Vec<String>> = HashMap::new();
        for b in repo.branches(Some(BranchType::Local))? {
            let (b, _) = b?;
            if let (Some(name), Some(t)) = (b.name()?, b.get().target()) {
                refs.entry(t).or_default().push(name.to_string());
            }
        }
        for t in repo.tag_names(None)?.iter().filter_map(|t| t.ok().flatten()) {
            if let Ok(o) = repo.revparse_single(&format!("refs/tags/{t}")).and_then(|o| o.peel_to_commit()) {
                refs.entry(o.id()).or_default().push(format!("tag: {t}"));
            }
        }
        let head = repo.head().ok().and_then(|h| h.target());
        let mut walk = repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        if head.is_none() && refs.is_empty() {
            return Ok(vec![]);
        }
        if let Some(h) = head {
            walk.push(h)?;
        }
        walk.push_glob("refs/heads")?;
        let mut out = Vec::new();
        for oid in walk.take(limit) {
            let oid = oid?;
            let c = repo.find_commit(oid)?;
            let id = oid.to_string();
            out.push(Commit {
                short: short(&id),
                parents: c.parent_ids().map(|p| p.to_string()).collect(),
                author: c.author().name().unwrap_or("").to_string(),
                time: c.time().seconds(),
                summary: c.summary().ok().flatten().unwrap_or("").to_string(),
                refs: refs.remove(&oid).unwrap_or_default(),
                head: Some(oid) == head,
                id,
            });
        }
        Ok(out)
    }

    fn file_at(&self, path: &str, rev: Option<&str>) -> Result<Option<Vec<u8>>> {
        validate_paths(&[path.to_string()])?;
        let rev = rev.unwrap_or("HEAD");
        validate_rev(rev)?;
        let repo = self.repo.lock().unwrap();
        let tree = match repo.revparse_single(rev).and_then(|o| o.peel_to_tree()) {
            Ok(t) => t,
            // Unborn HEAD: nothing was ever committed.
            Err(e) if rev == "HEAD" && e.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
            Err(e) if rev == "HEAD" && e.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match tree.get_path(Path::new(path)) {
            Ok(e) => Ok(Some(repo.find_blob(e.id())?.content().to_vec())),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn file_history(&self, path: &str, limit: usize) -> Result<Vec<Commit>> {
        validate_paths(&[path.to_string()])?;
        let repo = self.repo.lock().unwrap();
        let Some(head) = repo.head().ok().and_then(|h| h.target()) else { return Ok(vec![]) };
        let blob_in = |c: &git2::Commit| -> Option<git2::Oid> { c.tree().ok()?.get_path(Path::new(path)).ok().map(|e| e.id()) };
        let mut walk = repo.revwalk()?;
        walk.set_sorting(Sort::TIME)?;
        walk.push(head)?;
        let mut out = Vec::new();
        // Bounded scan so a huge history cannot stall the UI.
        for oid in walk.take(5000) {
            let oid = oid?;
            let c = repo.find_commit(oid)?;
            let here = blob_in(&c);
            let changed = if c.parent_count() == 0 { here.is_some() } else { c.parents().any(|p| blob_in(&p) != here) };
            if !changed {
                continue;
            }
            let id = oid.to_string();
            out.push(Commit {
                short: short(&id),
                parents: c.parent_ids().map(|p| p.to_string()).collect(),
                author: c.author().name().unwrap_or("").to_string(),
                time: c.time().seconds(),
                summary: c.summary().ok().flatten().unwrap_or("").to_string(),
                refs: vec![],
                head: oid == head,
                id,
            });
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    fn diff(&self, path: Option<&str>, staged: bool) -> Result<Vec<FileDiff>> {
        let repo = self.repo.lock().unwrap();
        let mut o = DiffOptions::new();
        o.include_untracked(!staged).recurse_untracked_dirs(true).show_untracked_content(true);
        if let Some(p) = path {
            o.pathspec(p);
        }
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        let d = if staged {
            repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut o))?
        } else {
            repo.diff_index_to_workdir(None, Some(&mut o))?
        };
        Ok(diff::parse(&patch_text(&d)?))
    }

    fn stage(&self, paths: &[String]) -> Result<()> {
        validate_paths(paths)?;
        let repo = self.repo.lock().unwrap();
        let mut idx = repo.index()?;
        for p in paths {
            if self.root.join(p).exists() {
                idx.add_all([p.as_str()], IndexAddOption::DEFAULT, None)?;
            } else {
                idx.remove_all([p.as_str()], None)?;
            }
        }
        idx.write()?;
        Ok(())
    }

    fn unstage(&self, paths: &[String]) -> Result<()> {
        validate_paths(paths)?;
        let repo = self.repo.lock().unwrap();
        match repo.head().ok().and_then(|h| h.peel_to_commit().ok()) {
            Some(c) => repo.reset_default(Some(c.as_object()), paths.iter().map(String::as_str))?,
            None => {
                let mut idx = repo.index()?;
                for p in paths {
                    idx.remove_path(Path::new(p))?;
                }
                idx.write()?;
            }
        }
        Ok(())
    }

    fn commit(&self, message: &str, scope: &CommitScope) -> Result<String> {
        if message.trim().is_empty() {
            return Err(AdapterError::Invalid("empty commit message".into()));
        }
        match scope {
            CommitScope::Staged => {}
            CommitScope::Paths { paths } => self.stage(paths)?,
            CommitScope::All => {
                let repo = self.repo.lock().unwrap();
                let mut idx = repo.index()?;
                idx.add_all(["*"], IndexAddOption::DEFAULT, None)?;
                idx.update_all(["*"], None)?;
                idx.write()?;
            }
        }
        let repo = self.repo.lock().unwrap();
        let mut idx = repo.index()?;
        if idx.has_conflicts() {
            return Err(AdapterError::Invalid("resolve the merge conflicts first".into()));
        }
        let tree = repo.find_tree(idx.write_tree()?)?;
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        // A merge in progress: MERGE_HEAD commits become extra parents.
        let mut merge_heads: Vec<git2::Commit> = Vec::new();
        if repo.state() == git2::RepositoryState::Merge {
            let text = std::fs::read_to_string(repo.path().join("MERGE_HEAD")).unwrap_or_default();
            for line in text.lines() {
                if let Ok(oid) = git2::Oid::from_str(line.trim()) {
                    merge_heads.push(repo.find_commit(oid)?);
                }
            }
        }
        if let Some(p) = &parent {
            if p.tree_id() == tree.id() && merge_heads.is_empty() {
                return Err(AdapterError::Invalid("nothing to commit".into()));
            }
        } else if tree.is_empty() {
            return Err(AdapterError::Invalid("nothing to commit".into()));
        }
        let sig = Self::signature(&repo)?;
        let parents: Vec<&git2::Commit> = parent.iter().chain(merge_heads.iter()).collect();
        let id = if ssh_signing_on(&repo) {
            // As `git commit` does with commit.gpgsign and gpg.format=ssh.
            let buf = repo.commit_create_buffer(&sig, &sig, message, &tree, &parents)?;
            let text = buf.as_str().map_err(|_| AdapterError::Invalid("commit message is not UTF-8".into()))?.to_string();
            let signature = ssh_sign_buffer(&repo, &text)?;
            let oid = repo.commit_signed(&text, &signature, Some("gpgsig"))?;
            advance_head(&repo, oid, message)?;
            oid
        } else {
            repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents)?
        };
        if !merge_heads.is_empty() {
            repo.cleanup_state()?;
        }
        Ok(id.to_string())
    }

    fn branches(&self) -> Result<Vec<Branch>> {
        let repo = self.repo.lock().unwrap();
        let mut out = Vec::new();
        for b in repo.branches(Some(BranchType::Local))? {
            let (b, _) = b?;
            out.push(Branch {
                name: b.name()?.unwrap_or("").to_string(),
                current: b.is_head(),
                target: b.get().target().map(|t| t.to_string()),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn create_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        let repo = self.repo.lock().unwrap();
        let head = repo.head()?.peel_to_commit()?;
        repo.branch(name, &head, false)?;
        Ok(())
    }

    fn switch_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        let repo = self.repo.lock().unwrap();
        let b = repo.find_branch(name, BranchType::Local)?;
        let refname = b.get().name()?.to_string();
        let tree = b.get().peel_to_tree()?;
        // Safe checkout refuses to overwrite local changes.
        repo.checkout_tree(tree.as_object(), Some(git2::build::CheckoutBuilder::new().safe()))?;
        repo.set_head(&refname)?;
        Ok(())
    }

    fn stash_push(&self, message: &str) -> Result<()> {
        let mut repo = self.repo.lock().unwrap();
        let sig = Self::signature(&repo)?;
        repo.stash_save(&sig, message, Some(git2::StashFlags::INCLUDE_UNTRACKED))?;
        Ok(())
    }

    fn stash_list(&self) -> Result<Vec<Stash>> {
        let mut repo = self.repo.lock().unwrap();
        let mut out = Vec::new();
        repo.stash_foreach(|i, msg, _| {
            out.push(Stash { index: i, message: msg.to_string() });
            true
        })?;
        Ok(out)
    }

    fn stash_pop(&self, index: usize) -> Result<()> {
        let mut repo = self.repo.lock().unwrap();
        repo.stash_pop(index, None)?;
        Ok(())
    }
}

/// Append patterns to `.git/info/exclude` (local, never committed).
pub fn exclude(root: &Path, patterns: &[String]) -> Result<()> {
    let repo = Repository::open(root)?;
    let path = repo.path().join("info").join("exclude");
    std::fs::create_dir_all(path.parent().expect("has parent"))?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut text = existing.clone();
    for p in patterns {
        if !existing.lines().any(|l| l.trim() == p) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(p);
            text.push('\n');
        }
    }
    if text != existing {
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// `commit.gpgsign` with `gpg.format = ssh` in the repository's config.
fn ssh_signing_on(repo: &Repository) -> bool {
    repo.config().is_ok_and(|c| c.get_bool("commit.gpgsign").unwrap_or(false) && c.get_string("gpg.format").is_ok_and(|f| f == "ssh"))
}

/// Sign a commit buffer the way git does for SSH: run
/// `gpg.ssh.program -Y sign -n git -f <key> [-U] <file>` and read `<file>.sig`.
fn ssh_sign_buffer(repo: &Repository, buffer: &str) -> Result<String> {
    let cfg = repo.config()?;
    let program = cfg.get_string("gpg.ssh.program").unwrap_or_else(|_| "ssh-keygen".into());
    let key = cfg.get_string("user.signingkey").map_err(|_| AdapterError::Invalid("commit signing is on but user.signingkey is not set".into()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mn-sign-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let result = (|| -> Result<String> {
        let buf_path = dir.join("buffer");
        std::fs::write(&buf_path, buffer)?;
        let mut cmd = std::process::Command::new(&program);
        cmd.args(["-Y", "sign", "-n", "git", "-f"]);
        if let Some(literal) = key.strip_prefix("key::") {
            let kp = dir.join("key.pub");
            std::fs::write(&kp, literal)?;
            cmd.arg(&kp).arg("-U");
        } else if let Some(rest) = key.strip_prefix("~/") {
            cmd.arg(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest));
        } else {
            cmd.arg(&key);
        }
        cmd.arg(&buf_path).stdin(std::process::Stdio::null());
        if let Some(wd) = repo.workdir() {
            cmd.current_dir(wd);
        }
        let out = cmd.output().map_err(|e| AdapterError::Invalid(format!("could not run {program} to sign the commit: {e}")))?;
        if !out.status.success() {
            return Err(AdapterError::Invalid(format!("signing the commit failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
        }
        Ok(std::fs::read_to_string(dir.join("buffer.sig"))?)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Point HEAD (or the branch it names, even an unborn one) at a new commit.
fn advance_head(repo: &Repository, oid: git2::Oid, message: &str) -> Result<()> {
    let head = repo.find_reference("HEAD")?;
    let log = format!("commit: {}", message.lines().next().unwrap_or(""));
    match head.symbolic_target()? {
        Some(target) => {
            let target = target.to_string();
            repo.reference(&target, oid, true, &log)?;
        }
        None => repo.set_head_detached(oid)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_cycle() {
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Git).unwrap();
        let g = Git::open(d.path()).unwrap();
        assert!(g.log(10).unwrap().is_empty());
        std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
        let ch = g.changes().unwrap();
        assert_eq!(ch, vec![FileChange { path: "a.txt".into(), kind: ChangeKind::Untracked, staged: false }]);
        assert!(g.commit("x", &CommitScope::Staged).is_err(), "nothing staged");
        g.stage(&["a.txt".into()]).unwrap();
        assert!(g.changes().unwrap()[0].staged);
        assert_eq!(g.diff(None, true).unwrap()[0].added, 1);
        g.unstage(&["a.txt".into()]).unwrap();
        assert!(!g.changes().unwrap()[0].staged);
        let c1 = g.commit("first", &CommitScope::All).unwrap();
        assert!(g.changes().unwrap().is_empty());

        std::fs::write(d.path().join("a.txt"), "one\ntwo\n").unwrap();
        let df = g.diff(Some("a.txt"), false).unwrap();
        assert_eq!((df[0].added, df[0].removed), (1, 0));
        g.commit("second", &CommitScope::Paths { paths: vec!["a.txt".into()] }).unwrap();

        g.create_branch("feature").unwrap();
        assert!(g.create_branch("bad name").is_err());
        g.switch_branch("feature").unwrap();
        std::fs::write(d.path().join("f.txt"), "f\n").unwrap();
        std::fs::write(d.path().join("a.txt"), "feature\n").unwrap();
        g.commit("on feature", &CommitScope::All).unwrap();
        let br = g.branches().unwrap();
        assert!(br.iter().any(|b| b.name == "feature" && b.current));
        let log = g.log(10).unwrap();
        assert_eq!(log.len(), 3);
        assert!(log[0].head && log[0].refs.contains(&"feature".to_string()));
        assert_eq!(log[2].id, c1);
        let main = br.iter().find(|b| !b.current).unwrap().name.clone();
        g.switch_branch(&main).unwrap();
        assert!(!d.path().join("f.txt").exists());

        // Safe checkout refuses to clobber local edits to a file that differs
        // between the branches.
        std::fs::write(d.path().join("a.txt"), "dirty\n").unwrap();
        assert!(g.switch_branch("feature").is_err());

        g.stash_push("wip").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).unwrap(), "one\ntwo\n");
        assert_eq!(g.stash_list().unwrap().len(), 1);
        g.stash_pop(0).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).unwrap(), "dirty\n");
        assert!(g.undo().is_err());
    }

    #[test]
    fn rejects_option_like_paths() {
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Git).unwrap();
        let g = Git::open(d.path()).unwrap();
        assert!(g.stage(&["../x".into()]).is_err());
        assert!(g.stage(&["--force".into()]).is_err());
    }

    #[test]
    fn file_at_revisions_and_history() {
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Git).unwrap();
        let g = Git::open(d.path()).unwrap();
        assert_eq!(g.file_at("m.stl", None).unwrap(), None, "unborn HEAD");
        assert!(g.file_history("m.stl", 5).unwrap().is_empty());
        std::fs::write(d.path().join("m.stl"), [0u8, 1, 2, 255]).unwrap();
        let c1 = g.commit("v1", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("other.txt"), "x").unwrap();
        g.commit("unrelated", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("m.stl"), [9u8, 9]).unwrap();
        let c3 = g.commit("v2", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("m.stl"), "dirty").unwrap();
        assert_eq!(g.file_at("m.stl", None).unwrap().unwrap(), vec![9u8, 9], "HEAD, not the working copy");
        assert_eq!(g.file_at("m.stl", Some(&c1)).unwrap().unwrap(), vec![0u8, 1, 2, 255]);
        assert_eq!(g.file_at("other.txt", Some(&c1)).unwrap(), None);
        assert!(g.file_at("m.stl", Some("nope")).is_err());
        assert!(g.file_at("../x", None).is_err());
        assert!(g.file_at("m.stl", Some("--help")).is_err());
        let h = g.file_history("m.stl", 10).unwrap();
        assert_eq!(h.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [c3.as_str(), c1.as_str()]);
        assert_eq!(g.file_history("m.stl", 1).unwrap().len(), 1);
    }

    /// With commit.gpgsign and gpg.format=ssh, commits made here carry an SSH signature git accepts.
    #[test]
    fn signs_commits_like_git_when_configured() {
        use std::process::Command;
        if Command::new("ssh-keygen").arg("-?").output().is_err() || Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let r = d.path().join("repo");
        std::fs::create_dir_all(&r).unwrap();
        let key = d.path().join("id");
        assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "t", "-f"]).arg(&key).status().unwrap().success());
        let pubkey = std::fs::read_to_string(d.path().join("id.pub")).unwrap();
        let repo = Repository::init(&r).unwrap();
        {
            let mut c = repo.config().unwrap();
            c.set_str("user.name", "Gabe").unwrap();
            c.set_str("user.email", "g@example.org").unwrap();
            c.set_str("gpg.format", "ssh").unwrap();
            c.set_bool("commit.gpgsign", true).unwrap();
            c.set_str("user.signingkey", key.to_str().unwrap()).unwrap();
            std::fs::write(d.path().join("allowed"), format!("g@example.org {pubkey}")).unwrap();
            c.set_str("gpg.ssh.allowedSignersFile", d.path().join("allowed").to_str().unwrap()).unwrap();
        }
        drop(repo);
        let g = Git::open(&r).unwrap();
        std::fs::write(r.join("a.txt"), "a").unwrap();
        let id = g.commit("first", &CommitScope::All).unwrap();
        std::fs::write(r.join("a.txt"), "b").unwrap();
        g.commit("second", &CommitScope::All).unwrap();
        let out = Command::new("git").args(["log", "--format=%G?%x09%s"]).current_dir(&r).output().unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert_eq!(log.trim(), "G\tsecond\nG\tfirst", "git must see good signatures: {log}");
        let repo = Repository::open(&r).unwrap();
        assert!(repo.extract_signature(&git2::Oid::from_str(&id).unwrap(), None).is_ok());
    }
}
