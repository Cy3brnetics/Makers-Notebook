//! Mercurial and Sapling through their CLIs (roadmap Phase 13). Sapling's
//! `sl` keeps Mercurial's command language, so one adapter serves both: the
//! tool name and repository marker differ (`.hg` / `.sl`).
//!
//! Neither has an index: "stage" starts tracking a file (`add`, or
//! `remove --after` for a deleted one) and "unstage" stops tracking a newly
//! added file (`forget`). Branches are bookmarks. Output is read as JSON
//! (`-Tjson`) with `HGPLAIN` set so user aliases and translations can't
//! change it. The smartlog shows your draft work, bookmarks and the
//! checkout, with the public commits they branch from.

use crate::adapter::*;
use crate::diff::{self, FileDiff};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Mercurial,
    Sapling,
}

pub struct Hg {
    root: PathBuf,
    flavor: Flavor,
    tool: PathBuf,
    user: Option<String>,
}

#[derive(Deserialize)]
struct JStatus {
    path: String,
    status: String,
}

#[derive(Deserialize)]
struct JLog {
    node: String,
    #[serde(default)]
    parents: Vec<String>,
    user: String,
    date: (f64, i64),
    desc: String,
    #[serde(default)]
    bookmarks: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    phase: Option<String>,
}

#[derive(Deserialize)]
struct JBookmark {
    bookmark: String,
    node: String,
    #[serde(default)]
    active: bool,
}

/// The CLI for a flavor: `MN_HG` / `MN_SAPLING` override PATH.
pub fn tool_for(flavor: Flavor) -> PathBuf {
    match flavor {
        Flavor::Mercurial => std::env::var_os("MN_HG").map(PathBuf::from).unwrap_or_else(|| "hg".into()),
        Flavor::Sapling => std::env::var_os("MN_SAPLING").map(PathBuf::from).unwrap_or_else(|| "sl".into()),
    }
}

fn tool_name(f: Flavor) -> &'static str {
    match f {
        Flavor::Mercurial => "hg",
        Flavor::Sapling => "sl",
    }
}

/// Run the CLI in `dir` (used for `init` too).
fn run_in(tool: &Path, flavor: Flavor, dir: &Path, args: &[&str], user: Option<&str>) -> Result<String> {
    let mut cmd = Command::new(tool);
    cmd.args(args).current_dir(dir).stdin(Stdio::null()).env("HGPLAIN", "1").env("SL_AUTOMATION", "1");
    if let Some(u) = user {
        cmd.env("HGUSER", u);
    }
    let out = cmd.output().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { AdapterError::Missing(tool_name(flavor)) } else { AdapterError::Io(e) })?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if msg.is_empty() {
            msg = stdout.trim().to_string();
        }
        return Err(AdapterError::Tool { tool: tool_name(flavor), msg });
    }
    Ok(stdout)
}

/// `sl` is also the name of the steam-locomotive toy on many Linux systems:
/// make sure the binary really is Sapling before running repository commands.
pub fn check_sapling(tool: &Path) -> Result<()> {
    let out = Command::new(tool).arg("--version").stdin(Stdio::null()).output().map_err(|_| AdapterError::Missing("sl"))?;
    let v = String::from_utf8_lossy(&out.stdout);
    if v.contains("Sapling") {
        Ok(())
    } else {
        Err(AdapterError::Invalid(format!("{} is not Sapling (set MN_SAPLING to the Sapling binary)", tool.display())))
    }
}

pub fn init(dir: &Path, flavor: Flavor) -> Result<()> {
    let tool = tool_for(flavor);
    if flavor == Flavor::Sapling {
        check_sapling(&tool)?;
    }
    run_in(&tool, flavor, dir, &["init"], None).map(|_| ())
}

impl Hg {
    pub fn open(dir: &Path, flavor: Flavor) -> Result<Hg> {
        let marker = if flavor == Flavor::Mercurial { ".hg" } else { ".sl" };
        if !dir.join(marker).is_dir() {
            return Err(AdapterError::Invalid(format!("no {} repository at {}", tool_name(flavor), dir.display())));
        }
        let tool = tool_for(flavor);
        if flavor == Flavor::Sapling {
            check_sapling(&tool)?;
        }
        Ok(Hg { root: dir.to_path_buf(), flavor, tool, user: None })
    }

    /// Use a different CLI binary (tests, or a Sapling-compatible client).
    pub fn with_tool(mut self, tool: &Path) -> Self {
        self.tool = tool.to_path_buf();
        self
    }

    pub fn with_user(mut self, user: &str) -> Self {
        self.user = Some(user.to_string());
        self
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        run_in(&self.tool, self.flavor, &self.root, args, self.user.as_deref())
    }

    fn head(&self) -> Option<String> {
        self.run(&["log", "-r", ".", "-T", "{node}"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.chars().all(|c| c == '0'))
    }

    fn commits(&self, args: &[&str]) -> Result<Vec<Commit>> {
        let raw = self.run(args)?;
        let list: Vec<JLog> = if raw.trim().is_empty() { vec![] } else { serde_json::from_str(&raw).map_err(|e| AdapterError::Invalid(format!("{}: {e}", tool_name(self.flavor))))? };
        let head = self.head();
        Ok(list
            .into_iter()
            .map(|c| {
                let mut refs: Vec<String> = c.bookmarks;
                refs.extend(c.tags.into_iter().filter(|t| t != "tip"));
                if c.phase.as_deref() == Some("draft") {
                    refs.push("draft".into());
                }
                Commit {
                    short: c.node.chars().take(12).collect(),
                    head: head.as_deref() == Some(c.node.as_str()),
                    parents: c.parents.into_iter().filter(|p| !p.chars().all(|ch| ch == '0')).collect(),
                    author: c.user,
                    time: c.date.0 as i64,
                    summary: c.desc.lines().next().unwrap_or("").to_string(),
                    refs,
                    id: c.node,
                }
            })
            .collect())
    }

    /// Your work in context: draft commits, bookmarks and the checkout, plus
    /// the public commits they start from (Sapling's `smartlog()` revset; an
    /// equivalent query on Mercurial).
    pub fn smartlog_impl(&self, limit: usize) -> Result<Vec<Commit>> {
        let revset = match self.flavor {
            Flavor::Sapling => "smartlog()".to_string(),
            Flavor::Mercurial => "sort(. or draft() or bookmark() or parents(roots(draft())) or head() and public(), -rev)".to_string(),
        };
        let n = limit.to_string();
        self.commits(&["log", "-r", &revset, "-l", &n, "-Tjson"])
    }

    fn shelve(&self) -> Vec<&'static str> {
        match self.flavor {
            Flavor::Mercurial => vec!["--config", "extensions.shelve="],
            Flavor::Sapling => vec![],
        }
    }
}

impl Vcs for Hg {
    fn engine(&self) -> Engine {
        match self.flavor {
            Flavor::Mercurial => Engine::Mercurial,
            Flavor::Sapling => Engine::Sapling,
        }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn changes(&self) -> Result<Vec<FileChange>> {
        let raw = self.run(&["status", "-Tjson"])?;
        let list: Vec<JStatus> = if raw.trim().is_empty() { vec![] } else { serde_json::from_str(&raw).map_err(|e| AdapterError::Invalid(e.to_string()))? };
        Ok(list
            .into_iter()
            .filter_map(|s| {
                let kind = match s.status.as_str() {
                    "M" => ChangeKind::Modified,
                    "A" => ChangeKind::Added,
                    "R" | "!" => ChangeKind::Deleted,
                    "?" => ChangeKind::Untracked,
                    _ => return None,
                };
                Some(FileChange { path: s.path.replace('\\', "/"), kind, staged: false })
            })
            .collect())
    }

    fn log(&self, limit: usize) -> Result<Vec<Commit>> {
        let n = limit.to_string();
        self.commits(&["log", "-l", &n, "-Tjson"])
    }

    fn diff(&self, path: Option<&str>, _staged: bool) -> Result<Vec<FileDiff>> {
        let mut args = vec!["diff", "--git"];
        if let Some(p) = path {
            validate_paths(&[p.to_string()])?;
            args.push("--");
            args.push(p);
        }
        Ok(diff::parse(&self.run(&args)?))
    }

    fn commit(&self, message: &str, scope: &CommitScope) -> Result<String> {
        if message.trim().is_empty() {
            return Err(AdapterError::Invalid("write a commit message".into()));
        }
        match scope {
            CommitScope::Staged => {
                self.run(&["commit", "-m", message])?;
            }
            CommitScope::All => {
                self.run(&["commit", "-A", "-m", message])?;
            }
            CommitScope::Paths { paths } => {
                validate_paths(paths)?;
                let untracked: Vec<String> = self.changes()?.into_iter().filter(|c| c.kind == ChangeKind::Untracked && paths.contains(&c.path)).map(|c| c.path).collect();
                if !untracked.is_empty() {
                    let mut a = vec!["add", "--"];
                    a.extend(untracked.iter().map(String::as_str));
                    self.run(&a)?;
                }
                let mut a = vec!["commit", "-m", message, "--"];
                a.extend(paths.iter().map(String::as_str));
                self.run(&a)?;
            }
        }
        self.head().ok_or_else(|| AdapterError::Invalid("commit produced no revision".into()))
    }

    fn branches(&self) -> Result<Vec<Branch>> {
        let raw = self.run(&["bookmarks", "-Tjson"])?;
        let list: Vec<JBookmark> = if raw.trim().is_empty() { vec![] } else { serde_json::from_str(&raw).map_err(|e| AdapterError::Invalid(e.to_string()))? };
        Ok(list.into_iter().map(|b| Branch { name: b.bookmark, current: b.active, target: Some(b.node) }).collect())
    }

    fn create_branch(&self, name: &str) -> Result<()> {
        if name.trim().is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
            return Err(AdapterError::Invalid("bookmark names can't be empty, start with - or contain spaces".into()));
        }
        self.run(&["bookmark", "--", name]).map(|_| ())
    }

    fn switch_branch(&self, name: &str) -> Result<()> {
        if name.starts_with('-') {
            return Err(AdapterError::Invalid("bad bookmark name".into()));
        }
        // Sapling spells it `goto`; both accept `update`.
        self.run(&["update", "--", name]).map(|_| ())
    }

    fn file_at(&self, path: &str, rev: Option<&str>) -> Result<Option<Vec<u8>>> {
        validate_paths(&[path.to_string()])?;
        let r = rev.unwrap_or(".");
        if r.starts_with('-') {
            return Err(AdapterError::Invalid("bad revision".into()));
        }
        let mut cmd = Command::new(&self.tool);
        cmd.args(["cat", "-r", r, "--", path]).current_dir(&self.root).env("HGPLAIN", "1").stdin(Stdio::null());
        let out = cmd.output()?;
        Ok(out.status.success().then_some(out.stdout))
    }

    fn file_history(&self, path: &str, limit: usize) -> Result<Vec<Commit>> {
        validate_paths(&[path.to_string()])?;
        let n = limit.to_string();
        self.commits(&["log", "-f", "-l", &n, "-Tjson", "--", path])
    }

    fn stage(&self, paths: &[String]) -> Result<()> {
        validate_paths(paths)?;
        let (gone, present): (Vec<&String>, Vec<&String>) = paths.iter().partition(|p| !self.root.join(p).exists());
        if !present.is_empty() {
            let mut a = vec!["add", "--"];
            a.extend(present.iter().map(|s| s.as_str()));
            self.run(&a)?;
        }
        if !gone.is_empty() {
            let mut a = vec!["remove", "--after", "--"];
            a.extend(gone.iter().map(|s| s.as_str()));
            self.run(&a)?;
        }
        Ok(())
    }

    fn unstage(&self, paths: &[String]) -> Result<()> {
        validate_paths(paths)?;
        let mut a = vec!["forget", "--"];
        a.extend(paths.iter().map(String::as_str));
        self.run(&a).map(|_| ())
    }

    fn stash_push(&self, message: &str) -> Result<()> {
        let mut a = self.shelve();
        a.extend(["shelve", "-m", message]);
        self.run(&a).map(|_| ())
    }

    fn stash_list(&self) -> Result<Vec<Stash>> {
        let mut a = self.shelve();
        a.extend(["shelve", "--list"]);
        let raw = self.run(&a)?;
        Ok(raw
            .lines()
            .enumerate()
            .map(|(i, l)| Stash { index: i, message: l.split_once(')').map(|(_, m)| m.trim()).or_else(|| l.split_whitespace().nth(1)).unwrap_or(l).to_string() })
            .collect())
    }

    fn stash_pop(&self, index: usize) -> Result<()> {
        let names: Vec<String> = {
            let mut a = self.shelve();
            a.extend(["shelve", "--list"]);
            self.run(&a)?.lines().filter_map(|l| l.split_whitespace().next().map(String::from)).collect()
        };
        let name = names.get(index).ok_or_else(|| AdapterError::Invalid("no such shelve".into()))?;
        let mut a = self.shelve();
        a.extend(["unshelve", "--name", name.as_str()]);
        self.run(&a).map(|_| ())
    }

    fn smartlog(&self, limit: usize) -> Result<Vec<Commit>> {
        self.smartlog_impl(limit)
    }

    fn undo(&self) -> Result<()> {
        match self.flavor {
            Flavor::Sapling => self.run(&["undo"]).map(|_| ()),
            Flavor::Mercurial => Err(AdapterError::Unsupported { engine: "hg", what: "undo (Mercurial has no operation log)" }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real Mercurial: `MN_HG=/path/to/hg cargo test -p mn-vcs hg`.
    fn hg() -> Option<PathBuf> {
        let t = tool_for(Flavor::Mercurial);
        Command::new(&t).arg("--version").output().ok().filter(|o| o.status.success()).map(|_| t)
    }

    #[test]
    fn mercurial_end_to_end() {
        let Some(tool) = hg() else {
            eprintln!("hg not available; skipping");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Flavor::Mercurial).unwrap();
        let r = Hg::open(d.path(), Flavor::Mercurial).unwrap().with_tool(&tool).with_user("Ada <ada@example.org>");
        std::fs::write(d.path().join("a.md"), "one\n").unwrap();
        let ch = r.changes().unwrap();
        assert_eq!(ch, vec![FileChange { path: "a.md".into(), kind: ChangeKind::Untracked, staged: false }]);
        r.stage(&["a.md".into()]).unwrap();
        assert_eq!(r.changes().unwrap()[0].kind, ChangeKind::Added);
        let c1 = r.commit("first", &CommitScope::Staged).unwrap();
        r.create_branch("feature").unwrap();
        std::fs::write(d.path().join("a.md"), "one\ntwo\n").unwrap();
        std::fs::write(d.path().join("b.txt"), "new").unwrap();
        let diffs = r.diff(None, false).unwrap();
        assert!(diffs.iter().any(|f| f.path == "a.md"), "diff lists a.md");
        let c2 = r.commit("second with b", &CommitScope::All).unwrap();
        let log = r.log(10).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].id, c2);
        assert!(log[0].head && log[0].parents == vec![c1.clone()]);
        assert!(log[0].refs.contains(&"feature".into()) && log[0].refs.contains(&"draft".into()), "{:?}", log[0].refs);
        assert_eq!(log[0].author, "Ada <ada@example.org>");
        assert_eq!(r.file_at("a.md", Some(&c1)).unwrap().unwrap(), b"one\n");
        assert_eq!(r.file_history("a.md", 10).unwrap().len(), 2);
        let sl = r.smartlog(20).unwrap();
        assert!(sl.iter().any(|c| c.id == c2) && sl.iter().any(|c| c.id == c1), "smartlog shows draft work");
        let b = r.branches().unwrap();
        assert!(b.iter().any(|x| x.name == "feature" && x.current));
        // Shelve (stash) round trip.
        std::fs::write(d.path().join("a.md"), "wip\n").unwrap();
        r.stash_push("wip").unwrap();
        assert!(r.changes().unwrap().is_empty());
        assert_eq!(r.stash_list().unwrap().len(), 1);
        r.stash_pop(0).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("a.md")).unwrap(), "wip\n");
        assert!(matches!(r.undo(), Err(AdapterError::Unsupported { .. })));
        // Bad input never reaches the CLI as an option.
        assert!(r.create_branch("--config=x").is_err());
    }

    #[test]
    fn mercurial_push_pull_merge_conflict() {
        let Some(tool) = hg() else { return };
        use crate::remote::{self, Side, SyncOp};
        let d = tempfile::tempdir().unwrap();
        let (hub, a, b) = (d.path().join("hub"), d.path().join("a"), d.path().join("b"));
        for p in [&hub, &a] {
            std::fs::create_dir_all(p).unwrap();
            init(p, Flavor::Mercurial).unwrap();
        }
        let ra = Hg::open(&a, Flavor::Mercurial).unwrap().with_tool(&tool).with_user("A <a@x>");
        std::fs::write(a.join("f.txt"), "line\n").unwrap();
        ra.commit("base", &CommitScope::All).unwrap();
        remote::add_remote(Engine::Mercurial, &a, "default", hub.to_str().unwrap()).unwrap();
        assert_eq!(remote::remotes(Engine::Mercurial, &a).unwrap()[0].name, "default");
        remote::sync(Engine::Mercurial, &a, SyncOp::Push, None, None, None).unwrap();
        run_in(&tool, Flavor::Mercurial, d.path(), &["clone", "hub", "b"], None).unwrap();
        let rb = Hg::open(&b, Flavor::Mercurial).unwrap().with_tool(&tool).with_user("B <b@x>");
        // Both edit the same line: B pushes first, A pulls and merges with a conflict.
        std::fs::write(b.join("f.txt"), "from b\n").unwrap();
        rb.commit("b edit", &CommitScope::All).unwrap();
        remote::sync(Engine::Mercurial, &b, SyncOp::Push, None, None, None).unwrap();
        std::fs::write(a.join("f.txt"), "from a\n").unwrap();
        ra.commit("a edit", &CommitScope::All).unwrap();
        remote::sync(Engine::Mercurial, &a, SyncOp::Fetch, None, None, None).unwrap();
        let heads: Vec<String> = run_in(&tool, Flavor::Mercurial, &a, &["heads", "-T", "{node}\n"], None).unwrap().lines().map(String::from).collect();
        assert_eq!(heads.len(), 2);
        let other = heads.iter().find(|h| Some(h.as_str()) != ra.head().as_deref()).unwrap().clone();
        let out = remote::merge(Engine::Mercurial, &a, &other).unwrap();
        assert_eq!(out.conflicts, vec!["f.txt"], "{out:?}");
        assert!(remote::merge_in_progress(Engine::Mercurial, &a));
        remote::take_side(Engine::Mercurial, &a, "f.txt", Side::Theirs).unwrap();
        assert!(remote::conflicts(Engine::Mercurial, &a).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "from b\n");
        ra.commit("merge", &CommitScope::All).unwrap();
        remote::create_tag(Engine::Mercurial, &a, "v1.0", "", None).unwrap();
        assert!(remote::tags(Engine::Mercurial, &a).unwrap().iter().any(|t| t.name == "v1.0"));
        remote::remove_remote(Engine::Mercurial, &a, "default").unwrap();
        assert!(remote::remotes(Engine::Mercurial, &a).unwrap().is_empty());
    }

    #[test]
    fn locomotive_is_not_sapling() {
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("sl");
        std::fs::write(&fake, "#!/bin/sh\necho choo choo\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert!(check_sapling(&fake).is_err());
    }
}
