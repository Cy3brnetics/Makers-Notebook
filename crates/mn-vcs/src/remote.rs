//! Remotes, sync, tags, merges and conflict resolution (Phase 6, §3.10).
//!
//! Network operations go through each engine's own CLI (`git`, `jj git`,
//! `fossil`), so the user's SSH agent, `~/.ssh/config` and credential
//! helpers work as usual. A key from the app's vault can be supplied per
//! call as `ssh_key`: it is written to a 0600 file in a private temp dir
//! for the duration of the command and then shredded (Git and jj only).

use crate::adapter::{AdapterError, Engine, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub name: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncOp {
    Fetch,
    Pull,
    Push,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeOutcome {
    pub merged: bool,
    pub conflicts: Vec<String>,
    pub output: String,
}

fn tool(e: Engine) -> &'static str {
    match e {
        Engine::Git => "git",
        Engine::Jj => "jj",
        Engine::Fossil => "fossil",
        Engine::Mercurial => "hg",
        Engine::Sapling => "sl",
    }
}

/// Names that go to a CLI as one argument must not look like options.
fn arg(x: &str, what: &str) -> Result<()> {
    if x.is_empty() || x.starts_with('-') || x.contains(['\n', '\0', ' ']) || x.len() > 200 {
        return Err(AdapterError::Invalid(format!("'{x}' is not a valid {what}")));
    }
    Ok(())
}

/// A private key on disk only while a command runs.
struct KeyFile {
    dir: PathBuf,
    file: PathBuf,
}

impl KeyFile {
    fn new(openssh: &str) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("mn-ssh-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
        std::fs::create_dir(&dir)?;
        let file = dir.join("id");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file)?;
            std::io::Write::write_all(&mut f, openssh.as_bytes())?;
        }
        #[cfg(not(unix))]
        std::fs::write(&file, openssh)?;
        Ok(KeyFile { dir, file })
    }

    fn ssh_command(&self) -> String {
        format!("ssh -i '{}' -o IdentitiesOnly=yes -o BatchMode=yes", self.file.display())
    }
}

impl Drop for KeyFile {
    fn drop(&mut self) {
        if let Ok(len) = std::fs::metadata(&self.file).map(|m| m.len()) {
            let _ = std::fs::write(&self.file, vec![0u8; len as usize]);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(e: Engine, root: &Path, args: &[&str], key: Option<&KeyFile>) -> Result<String> {
    let t = tool(e);
    let hgish = matches!(e, Engine::Mercurial | Engine::Sapling);
    let mut cmd = match e {
        Engine::Mercurial => Command::new(crate::hg::tool_for(crate::hg::Flavor::Mercurial)),
        Engine::Sapling => Command::new(crate::hg::tool_for(crate::hg::Flavor::Sapling)),
        _ => Command::new(t),
    };
    if hgish {
        cmd.env("HGPLAIN", "1");
        if let Some(k) = key {
            cmd.arg("--config").arg(format!("ui.ssh={}", k.ssh_command()));
        }
    }
    cmd.args(args).current_dir(root).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null());
    if let (Some(k), false) = (key, hgish) {
        cmd.env("GIT_SSH_COMMAND", k.ssh_command());
    }
    if e == Engine::Fossil {
        cmd.env("FOSSIL_USER", std::env::var("USER").unwrap_or_else(|_| "maker".into()));
    }
    let out = cmd.output().map_err(|err| if err.kind() == std::io::ErrorKind::NotFound { AdapterError::Missing(t) } else { AdapterError::Io(err) })?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        return Err(AdapterError::Tool { tool: t, msg: text.trim().chars().take(2000).collect() });
    }
    Ok(text)
}

pub fn remotes(e: Engine, root: &Path) -> Result<Vec<Remote>> {
    let mut out: Vec<Remote> = Vec::new();
    match e {
        Engine::Git => {
            for l in run(e, root, &["remote", "-v"], None)?.lines() {
                let mut it = l.split_whitespace();
                if let (Some(n), Some(u)) = (it.next(), it.next()) {
                    if !out.iter().any(|r| r.name == n) {
                        out.push(Remote { name: n.into(), url: u.into() });
                    }
                }
            }
        }
        Engine::Jj => {
            for l in run(e, root, &["git", "remote", "list"], None)?.lines() {
                if let Some((n, u)) = l.split_once(' ') {
                    out.push(Remote { name: n.trim().into(), url: u.trim().into() });
                }
            }
        }
        Engine::Fossil => {
            let t = run(e, root, &["remote"], None).unwrap_or_default();
            let u = t.trim();
            if !u.is_empty() && !u.starts_with("off") && !u.contains("no remote") {
                out.push(Remote { name: "default".into(), url: u.into() });
            }
        }
        Engine::Mercurial | Engine::Sapling => {
            for l in run(e, root, &["paths"], None).unwrap_or_default().lines() {
                if let Some((n, u)) = l.split_once(" = ") {
                    out.push(Remote { name: n.trim().into(), url: u.trim().into() });
                }
            }
        }
    }
    Ok(out)
}

/// Mercurial and Sapling have no command to add a path: edit the repo config.
fn hg_config(e: Engine, root: &Path) -> PathBuf {
    if e == Engine::Sapling {
        root.join(".sl").join("config")
    } else {
        root.join(".hg").join("hgrc")
    }
}

fn hg_set_path(e: Engine, root: &Path, name: &str, url: Option<&str>) -> Result<()> {
    let p = hg_config(e, root);
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut out = Vec::new();
    let mut in_paths = false;
    let mut done = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_paths && !done {
                if let Some(u) = url {
                    out.push(format!("{name} = {u}"));
                }
                done = true;
            }
            in_paths = t == "[paths]";
        } else if in_paths && t.split_once('=').is_some_and(|(k, _)| k.trim() == name) {
            continue;
        }
        out.push(line.to_string());
    }
    if !done {
        if !in_paths {
            if url.is_none() {
                return std::fs::write(&p, out.join("\n") + "\n").map_err(Into::into);
            }
            out.push("[paths]".into());
        }
        if let Some(u) = url {
            out.push(format!("{name} = {u}"));
        }
    }
    std::fs::write(&p, out.join("\n") + "\n")?;
    Ok(())
}

pub fn add_remote(e: Engine, root: &Path, name: &str, url: &str) -> Result<()> {
    arg(name, "remote name")?;
    arg(url, "remote URL")?;
    match e {
        Engine::Git => run(e, root, &["remote", "add", name, url], None).map(drop),
        Engine::Jj => run(e, root, &["git", "remote", "add", name, url], None).map(drop),
        Engine::Fossil => run(e, root, &["remote", url], None).map(drop),
        Engine::Mercurial | Engine::Sapling => hg_set_path(e, root, name, Some(url)),
    }
}

pub fn remove_remote(e: Engine, root: &Path, name: &str) -> Result<()> {
    arg(name, "remote name")?;
    match e {
        Engine::Git => run(e, root, &["remote", "remove", name], None).map(drop),
        Engine::Jj => run(e, root, &["git", "remote", "remove", name], None).map(drop),
        Engine::Fossil => run(e, root, &["remote", "off"], None).map(drop),
        Engine::Mercurial | Engine::Sapling => hg_set_path(e, root, name, None),
    }
}

/// Fetch, pull or push. `branch` is the Git branch or jj bookmark (current when `None`).
/// Pull is fast-forward only for Git: diverged histories need an explicit merge.
pub fn sync(e: Engine, root: &Path, op: SyncOp, remote: Option<&str>, branch: Option<&str>, ssh_key: Option<&str>) -> Result<String> {
    if let Some(r) = remote {
        arg(r, "remote name")?;
    }
    if let Some(b) = branch {
        arg(b, "branch name")?;
    }
    let key = match ssh_key {
        Some(k) if e != Engine::Fossil => Some(KeyFile::new(k)?),
        _ => None,
    };
    let k = key.as_ref();
    match (e, op) {
        (Engine::Git, SyncOp::Fetch) => run(e, root, &["fetch", "--prune", remote.unwrap_or("--all")], k),
        (Engine::Git, SyncOp::Pull) => {
            let mut a = vec!["pull", "--ff-only"];
            if let Some(r) = remote {
                a.push(r);
                if let Some(b) = branch {
                    a.push(b);
                }
            }
            run(e, root, &a, k)
        }
        (Engine::Git, SyncOp::Push) => {
            let r = remote.unwrap_or("origin");
            let cur;
            let b = match branch {
                Some(b) => b,
                None => {
                    cur = run(e, root, &["rev-parse", "--abbrev-ref", "HEAD"], None)?.trim().to_string();
                    if cur == "HEAD" {
                        return Err(AdapterError::Invalid("detached HEAD: switch to a branch before pushing".into()));
                    }
                    &cur
                }
            };
            run(e, root, &["push", "--set-upstream", r, b], k)
        }
        (Engine::Jj, SyncOp::Fetch) | (Engine::Jj, SyncOp::Pull) => {
            let mut a = vec!["git", "fetch"];
            if let Some(r) = remote {
                a.extend(["--remote", r]);
            }
            run(e, root, &a, k)
        }
        (Engine::Jj, SyncOp::Push) => {
            let mut a = vec!["git", "push"];
            if let Some(r) = remote {
                a.extend(["--remote", r]);
            }
            match branch {
                Some(b) => a.extend(["--bookmark", b]),
                None => a.push("--tracked"),
            }
            run(e, root, &a, k)
        }
        (Engine::Fossil, SyncOp::Fetch) => run(e, root, &["pull"], None),
        (Engine::Fossil, SyncOp::Pull) => {
            let mut t = run(e, root, &["pull"], None)?;
            t.push_str(&run(e, root, &["update"], None)?);
            Ok(t)
        }
        (Engine::Fossil, SyncOp::Push) => run(e, root, &["push"], None),
        (Engine::Mercurial | Engine::Sapling, SyncOp::Fetch) => run(e, root, &["pull", remote.unwrap_or("default")], k),
        (Engine::Mercurial | Engine::Sapling, SyncOp::Pull) => {
            let mut t = run(e, root, &["pull", remote.unwrap_or("default")], k)?;
            // Update to the new tip of the current bookmark/branch, never across a merge.
            match run(e, root, &["update", "--check"], None) {
                Ok(u) => t.push_str(&u),
                Err(AdapterError::Tool { msg, .. }) => t.push_str(&format!("\n(not updated: {msg})")),
                Err(err) => return Err(err),
            }
            Ok(t)
        }
        (Engine::Mercurial, SyncOp::Push) => {
            let mut a = vec!["push"];
            if let Some(b) = branch {
                a.extend(["-B", b]);
            }
            a.push(remote.unwrap_or("default"));
            match run(e, root, &a, k) {
                Err(AdapterError::Tool { msg, .. }) if msg.contains("no changes found") => Ok(msg),
                r => r,
            }
        }
        (Engine::Sapling, SyncOp::Push) => {
            let b = branch.ok_or_else(|| AdapterError::Invalid("Sapling pushes to a named remote bookmark: choose one".into()))?;
            run(e, root, &["push", "--to", b, remote.unwrap_or("default")], k)
        }
    }
}

pub fn tags(e: Engine, root: &Path) -> Result<Vec<Tag>> {
    let mut out = Vec::new();
    match e {
        Engine::Git => {
            let t = run(e, root, &["tag", "--list", "--sort=-creatordate", "--format=%(refname:short)%09%(objectname:short)%09%(contents:subject)"], None)?;
            for l in t.lines() {
                let mut it = l.splitn(3, '\t');
                if let Some(n) = it.next().filter(|n| !n.is_empty()) {
                    out.push(Tag { name: n.into(), target: it.next().unwrap_or("").into(), message: it.next().unwrap_or("").into() });
                }
            }
        }
        Engine::Jj => {
            for l in run(e, root, &["tag", "list"], None)?.lines() {
                if let Some((n, rest)) = l.split_once(':') {
                    out.push(Tag { name: n.trim().into(), target: rest.split_whitespace().next().unwrap_or("").into(), message: String::new() });
                }
            }
        }
        Engine::Fossil => {
            for l in run(e, root, &["tag", "list"], None)?.lines().map(str::trim).filter(|l| !l.is_empty()) {
                out.push(Tag { name: l.into(), target: String::new(), message: String::new() });
            }
        }
        Engine::Mercurial | Engine::Sapling => {
            #[derive(serde::Deserialize)]
            struct T {
                tag: String,
                node: String,
            }
            let raw = run(e, root, &["tags", "-Tjson"], None)?;
            let list: Vec<T> = serde_json::from_str(raw.trim()).unwrap_or_default();
            out.extend(list.into_iter().filter(|t| t.tag != "tip").map(|t| Tag { name: t.tag, target: t.node.chars().take(12).collect(), message: String::new() }));
        }
    }
    Ok(out)
}

/// Create a tag on `rev` (current commit when `None`).
pub fn create_tag(e: Engine, root: &Path, name: &str, message: &str, rev: Option<&str>) -> Result<()> {
    arg(name, "tag name")?;
    if let Some(r) = rev {
        arg(r, "revision")?;
    }
    match e {
        Engine::Git => {
            let msg = if message.trim().is_empty() { name } else { message };
            let mut a = vec!["tag", "-a", name, "-m", msg];
            if let Some(r) = rev {
                a.push(r);
            }
            run(e, root, &a, None).map(drop)
        }
        Engine::Jj => Err(AdapterError::Unsupported { engine: "jj", what: "creating tags (use a bookmark)" }),
        Engine::Fossil => run(e, root, &["tag", "add", name, rev.unwrap_or("current")], None).map(drop),
        Engine::Mercurial | Engine::Sapling => {
            let msg = if message.trim().is_empty() { format!("Added tag {name}") } else { message.to_string() };
            let mut a = vec!["tag", "-m", msg.as_str()];
            if let Some(r) = rev {
                a.extend(["-r", r]);
            }
            a.extend(["--", name]);
            run(e, root, &a, None).map(drop)
        }
    }
}

pub fn push_tag(e: Engine, root: &Path, remote: &str, name: &str, ssh_key: Option<&str>) -> Result<String> {
    arg(remote, "remote name")?;
    arg(name, "tag name")?;
    match e {
        Engine::Git => {
            let key = ssh_key.map(KeyFile::new).transpose()?;
            run(e, root, &["push", remote, &format!("refs/tags/{name}")], key.as_ref())
        }
        Engine::Fossil => run(e, root, &["push"], None),
        Engine::Jj => Err(AdapterError::Unsupported { engine: "jj", what: "pushing tags" }),
        // Tags are commits to .hgtags: pushing the history pushes them.
        Engine::Mercurial | Engine::Sapling => {
            let key = ssh_key.map(KeyFile::new).transpose()?;
            run(e, root, &["push", remote], key.as_ref())
        }
    }
}

/// Paths with unresolved conflicts.
pub fn conflicts(e: Engine, root: &Path) -> Result<Vec<String>> {
    Ok(match e {
        Engine::Git => run(e, root, &["diff", "--name-only", "--diff-filter=U"], None)?.lines().map(str::to_string).filter(|l| !l.is_empty()).collect(),
        Engine::Jj => match run(e, root, &["resolve", "--list"], None) {
            Ok(t) => t.lines().filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect(),
            Err(AdapterError::Tool { msg, .. }) if msg.contains("No conflicts") => vec![],
            Err(err) => return Err(err),
        },
        Engine::Fossil => {
            let t = run(e, root, &["changes", "--conflict"], None).unwrap_or_default();
            t.lines().filter_map(|l| l.trim().strip_prefix("CONFLICT").map(|p| p.trim().to_string())).collect()
        }
        Engine::Mercurial | Engine::Sapling => {
            #[derive(serde::Deserialize)]
            struct R {
                path: String,
                mergestatus: String,
            }
            let raw = run(e, root, &["resolve", "--list", "-Tjson"], None).unwrap_or_default();
            let list: Vec<R> = serde_json::from_str(raw.trim()).unwrap_or_default();
            list.into_iter().filter(|r| r.mergestatus.eq_ignore_ascii_case("u")).map(|r| r.path).collect()
        }
    })
}

pub fn merge_in_progress(e: Engine, root: &Path) -> bool {
    match e {
        Engine::Git => root.join(".git").join("MERGE_HEAD").exists(),
        Engine::Mercurial => root.join(".hg").join("merge").join("state2").exists() || root.join(".hg").join("merge").join("state").exists(),
        Engine::Sapling => root.join(".sl").join("merge").join("state2").exists(),
        _ => false,
    }
}

/// Merge `branch` into the current branch (Git, Fossil) or create a merge
/// commit of `@` and `branch` (jj). Conflicts are reported, not an error.
pub fn merge(e: Engine, root: &Path, branch: &str) -> Result<MergeOutcome> {
    arg(branch, "branch name")?;
    let r = match e {
        Engine::Git => run(e, root, &["merge", "--no-ff", "--no-edit", branch], None),
        Engine::Jj => run(e, root, &["new", "@", branch, "-m", &format!("merge {branch}")], None),
        Engine::Fossil => run(e, root, &["merge", branch], None),
        Engine::Mercurial | Engine::Sapling => run(e, root, &["merge", "--tool", ":merge", "--", branch], None),
    };
    let output = match r {
        Ok(t) => t,
        Err(AdapterError::Tool { msg, .. }) if msg.contains("CONFLICT") || msg.contains("conflict") => msg,
        Err(err) => return Err(err),
    };
    let conflicts = conflicts(e, root)?;
    // Git and jj record the merge themselves; Fossil needs a commit.
    // Fossil, Mercurial and Sapling leave the merge to be committed.
    let merged = conflicts.is_empty() && matches!(e, Engine::Git | Engine::Jj);
    Ok(MergeOutcome { merged, conflicts, output })
}

/// Resolve one conflicted file by taking one side.
pub fn take_side(e: Engine, root: &Path, path: &str, side: Side) -> Result<()> {
    if path.starts_with('-') || path.contains("..") || Path::new(path).is_absolute() {
        return Err(AdapterError::Invalid(format!("'{path}' is not a project path")));
    }
    match e {
        Engine::Git => {
            run(e, root, &["checkout", if side == Side::Ours { "--ours" } else { "--theirs" }, "--", path], None)?;
            run(e, root, &["add", "--", path], None).map(drop)
        }
        Engine::Jj => run(e, root, &["resolve", "--tool", if side == Side::Ours { ":ours" } else { ":theirs" }, path], None).map(drop),
        Engine::Fossil => Err(AdapterError::Unsupported { engine: "fossil", what: "taking one side (edit the file and commit)" }),
        Engine::Mercurial | Engine::Sapling => run(e, root, &["resolve", "--tool", if side == Side::Ours { ":local" } else { ":other" }, "--", path], None).map(drop),
    }
}

/// Mark a file resolved after editing it by hand.
pub fn mark_resolved(e: Engine, root: &Path, path: &str) -> Result<()> {
    if path.starts_with('-') || path.contains("..") {
        return Err(AdapterError::Invalid(format!("'{path}' is not a project path")));
    }
    let text = std::fs::read_to_string(root.join(path)).unwrap_or_default();
    if text.lines().any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>")) {
        return Err(AdapterError::Invalid(format!("{path} still has conflict markers")));
    }
    match e {
        Engine::Git => run(e, root, &["add", "--", path], None).map(drop),
        Engine::Mercurial | Engine::Sapling => run(e, root, &["resolve", "--mark", "--", path], None).map(drop),
        // jj and Fossil notice resolved content on the next snapshot/commit.
        _ => Ok(()),
    }
}

pub fn abort_merge(e: Engine, root: &Path) -> Result<()> {
    match e {
        Engine::Git => run(e, root, &["merge", "--abort"], None).map(drop),
        Engine::Jj => run(e, root, &["undo"], None).map(drop),
        Engine::Fossil => run(e, root, &["revert"], None).map(drop),
        Engine::Mercurial => run(e, root, &["merge", "--abort"], None).map(drop),
        Engine::Sapling => run(e, root, &["goto", "--clean", "."], None).map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let o = Command::new("git").args(args).current_dir(dir).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn repo(dir: &Path) {
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.name", "T"]);
        git(dir, &["config", "user.email", "t@example.com"]);
    }

    #[test]
    fn git_push_pull_tags_merge_and_conflicts() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let bare = d.path().join("origin.git");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        let a = d.path().join("a");
        std::fs::create_dir(&a).unwrap();
        repo(&a);
        std::fs::write(a.join("f.txt"), "one\n").unwrap();
        git(&a, &["add", "."]);
        git(&a, &["commit", "-qm", "first"]);
        add_remote(Engine::Git, &a, "origin", bare.to_str().unwrap()).unwrap();
        assert_eq!(remotes(Engine::Git, &a).unwrap()[0].name, "origin");
        assert!(add_remote(Engine::Git, &a, "--upload-pack=x", "y").is_err());
        sync(Engine::Git, &a, SyncOp::Push, Some("origin"), None, None).unwrap();

        // A second clone pushes a change; the first pulls it.
        let b = d.path().join("b");
        git(d.path(), &["clone", "-q", bare.to_str().unwrap(), "b"]);
        git(&b, &["config", "user.name", "T"]);
        git(&b, &["config", "user.email", "t@example.com"]);
        std::fs::write(b.join("f.txt"), "one\ntwo\n").unwrap();
        git(&b, &["commit", "-qam", "second"]);
        sync(Engine::Git, &b, SyncOp::Push, None, None, None).unwrap();
        sync(Engine::Git, &a, SyncOp::Pull, Some("origin"), Some("main"), None).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "one\ntwo\n");

        create_tag(Engine::Git, &a, "v0.1.0", "first release", None).unwrap();
        assert_eq!(tags(Engine::Git, &a).unwrap()[0].name, "v0.1.0");
        push_tag(Engine::Git, &a, "origin", "v0.1.0", None).unwrap();

        // Conflict: both sides edit the same line.
        git(&a, &["checkout", "-qb", "feature"]);
        std::fs::write(a.join("f.txt"), "one\nFEATURE\n").unwrap();
        git(&a, &["commit", "-qam", "feature"]);
        git(&a, &["checkout", "-q", "main"]);
        std::fs::write(a.join("f.txt"), "one\nMAIN\n").unwrap();
        git(&a, &["commit", "-qam", "main edit"]);
        let m = merge(Engine::Git, &a, "feature").unwrap();
        assert!(!m.merged && m.conflicts == vec!["f.txt"], "{m:?}");
        assert!(merge_in_progress(Engine::Git, &a));
        assert!(mark_resolved(Engine::Git, &a, "f.txt").is_err(), "markers still present");
        take_side(Engine::Git, &a, "f.txt", Side::Theirs).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "one\nFEATURE\n");
        assert!(conflicts(Engine::Git, &a).unwrap().is_empty());
        // Commit through the adapter (git2): the merge head becomes a second parent.
        let v = crate::git::Git::open(&a).unwrap();
        crate::adapter::Vcs::commit(&v, "Merge feature", &crate::adapter::CommitScope::Staged).unwrap();
        assert!(!merge_in_progress(Engine::Git, &a));
        let p = Command::new("git").args(["log", "-1", "--format=%P"]).current_dir(&a).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&p.stdout).split_whitespace().count(), 2, "merge commit has two parents");

        // Abort path.
        git(&a, &["checkout", "-qb", "f2"]);
        std::fs::write(a.join("f.txt"), "x\n").unwrap();
        git(&a, &["commit", "-qam", "x"]);
        git(&a, &["checkout", "-q", "main"]);
        std::fs::write(a.join("f.txt"), "y\n").unwrap();
        git(&a, &["commit", "-qam", "y"]);
        assert!(!merge(Engine::Git, &a, "f2").unwrap().conflicts.is_empty());
        abort_merge(Engine::Git, &a).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "y\n");
    }

    #[test]
    fn jj_fetch_push_merge() {
        if Command::new("jj").arg("--version").output().is_err() {
            return;
        }
        crate::adapter::isolate_tool_config();
        let d = tempfile::tempdir().unwrap();
        let bare = d.path().join("origin.git");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        let a = d.path().join("a");
        std::fs::create_dir(&a).unwrap();
        let jj = |args: &[&str]| {
            let o = Command::new("jj").args(args).current_dir(&a).output().unwrap();
            assert!(o.status.success(), "jj {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        jj(&["git", "init"]);
        jj(&["config", "set", "--repo", "user.name", "T"]);
        jj(&["config", "set", "--repo", "user.email", "t@example.com"]);
        std::fs::write(a.join("f.txt"), "one\n").unwrap();
        jj(&["commit", "-m", "first"]);
        jj(&["bookmark", "create", "main", "-r", "@-"]);
        add_remote(Engine::Jj, &a, "origin", bare.to_str().unwrap()).unwrap();
        assert_eq!(remotes(Engine::Jj, &a).unwrap()[0].name, "origin");
        sync(Engine::Jj, &a, SyncOp::Push, Some("origin"), Some("main"), None).unwrap();
        let heads = Command::new("git").args(["log", "--oneline", "main"]).current_dir(&bare).output().unwrap();
        assert!(String::from_utf8_lossy(&heads.stdout).contains("first"));
        sync(Engine::Jj, &a, SyncOp::Fetch, Some("origin"), None, None).unwrap();
        // A clean jj merge commit of @ and a bookmark.
        jj(&["new", "main", "-m", "side"]);
        std::fs::write(a.join("g.txt"), "g\n").unwrap();
        jj(&["bookmark", "create", "side", "-r", "@"]);
        jj(&["new", "main"]);
        let m = merge(Engine::Jj, &a, "side").unwrap();
        assert!(m.merged && m.conflicts.is_empty(), "{m:?}");
        assert!(create_tag(Engine::Jj, &a, "v1", "", None).is_err());
    }

    #[test]
    fn key_file_is_private_and_removed() {
        let k = KeyFile::new("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n").unwrap();
        let (dir, file) = (k.dir.clone(), k.file.clone());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(k.ssh_command().contains("IdentitiesOnly=yes"));
        drop(k);
        assert!(!dir.exists());
    }

    #[test]
    fn rejects_option_like_names() {
        let d = tempfile::tempdir().unwrap();
        assert!(sync(Engine::Git, d.path(), SyncOp::Push, Some("--receive-pack=evil"), None, None).is_err());
        assert!(create_tag(Engine::Git, d.path(), "-d", "", None).is_err());
        assert!(take_side(Engine::Git, d.path(), "../x", Side::Ours).is_err());
    }
}
