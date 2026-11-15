//! Fossil adapter through the `fossil` CLI (roadmap §2.5 R8).
//!
//! Fossil has no index. "Stage" means start tracking a new file (`fossil
//! add`) or record a deletion (`fossil rm`); "unstage" stops tracking a
//! newly added file. History is read with SQL against the repository.

use crate::adapter::*;
use crate::diff::{self, FileDiff};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Fossil {
    root: PathBuf,
    user: Option<String>,
}


impl Fossil {
    pub fn open(dir: &Path) -> Result<Self> {
        if !(dir.join(".fslckout").is_file() || dir.join("_FOSSIL_").is_file()) {
            return Err(AdapterError::Invalid(format!("no fossil checkout at {}", dir.display())));
        }
        Ok(Fossil { root: dir.to_path_buf(), user: None })
    }

    pub fn with_user(mut self, user: &str) -> Self {
        self.user = Some(user.to_string());
        self
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let mut cmd = Command::new("fossil");
        cmd.args(args).current_dir(&self.root).stdin(Stdio::null());
        if let Some(u) = &self.user {
            cmd.env("FOSSIL_USER", u);
        }
        let out = cmd.output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AdapterError::Missing("fossil")
            } else {
                AdapterError::Io(e)
            }
        })?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if msg.is_empty() {
                msg = stdout.trim().to_string();
            }
            return Err(AdapterError::Tool { tool: "fossil", msg });
        }
        Ok(stdout)
    }

    fn checkout_id(&self) -> Option<String> {
        let info = self.run(&["info"]).ok()?;
        info.lines()
            .find_map(|l| l.strip_prefix("checkout:"))
            .and_then(|r| r.split_whitespace().next())
            .map(String::from)
    }

    fn log_where(&self, clause: &str, limit: usize) -> Result<Vec<Commit>> {
        // `fossil sql` escapes control characters on output (char(31)
        // prints as "^_"), so free-text fields are hex-encoded and the
        // separator is a plain '|' that cannot occur in hex or ids.
        let sql = format!(
            "SELECT blob.uuid||'|'||\
             coalesce((SELECT group_concat(p.uuid) FROM plink JOIN blob p ON p.rid=plink.pid WHERE plink.cid=event.objid ORDER BY plink.isprim DESC),'')||'|'||\
             hex(coalesce(event.user,''))||'|'||CAST((event.mtime-2440587.5)*86400 AS INT)||'|'||\
             hex(coalesce(event.comment,''))||'|'||\
             hex(coalesce((SELECT group_concat(substr(tag.tagname,5),char(10)) FROM tagxref JOIN tag USING(tagid) WHERE tagxref.rid=event.objid AND tag.tagname LIKE 'sym-%' AND tagxref.tagtype>0),'')) \
             FROM event JOIN blob ON blob.rid=event.objid WHERE event.type='ci' AND ({clause}) ORDER BY event.mtime DESC LIMIT {limit}"
        );
        let head = self.checkout_id();
        let raw = self.run(&["sql", "--readonly", &sql])?;
        Ok(raw
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.trim().split('|').collect();
                if f.len() < 6 {
                    return None;
                }
                let comment = unhex(f[4]);
                Some(Commit {
                    short: short(f[0]),
                    // `fossil info` prints a truncated hash.
                    head: head.as_deref().is_some_and(|h| !h.is_empty() && f[0].starts_with(h)),
                    id: f[0].to_string(),
                    parents: f[1].split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
                    author: unhex(f[2]),
                    time: f[3].parse().unwrap_or(0),
                    summary: comment.lines().next().unwrap_or("").to_string(),
                    refs: unhex(f[5]).lines().filter(|s| !s.is_empty()).map(String::from).collect(),
                })
            })
            .collect())
    }

    fn untracked(&self) -> Result<Vec<String>> {
        Ok(self
            .run(&["extras"])?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.ends_with(".fossil") && !l.ends_with(".fossil-journal"))
            .map(String::from)
            .collect())
    }
}

fn unhex(h: &str) -> String {
    let bytes: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).ok()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Vcs for Fossil {
    fn engine(&self) -> Engine {
        Engine::Fossil
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn changes(&self) -> Result<Vec<FileChange>> {
        let mut out = Vec::new();
        for line in self.run(&["changes"])?.lines() {
            let Some((code, rest)) = line.split_once(char::is_whitespace) else { continue };
            let path = rest.trim();
            let kind = match code {
                "ADDED" => ChangeKind::Added,
                "EDITED" | "UPDATED_BY_MERGE" | "ADDED_BY_MERGE" | "EXECUTABLE" | "UNEXEC" => ChangeKind::Modified,
                "DELETED" | "MISSING" => ChangeKind::Deleted,
                "RENAMED" => ChangeKind::Renamed,
                "CONFLICT" => ChangeKind::Conflicted,
                _ => continue,
            };
            let path = path.rsplit_once(" -> ").map(|(_, n)| n).unwrap_or(path).to_string();
            out.push(FileChange { path, kind, staged: false });
        }
        for p in self.untracked()? {
            out.push(FileChange { path: p, kind: ChangeKind::Untracked, staged: false });
        }
        Ok(out)
    }

    fn log(&self, limit: usize) -> Result<Vec<Commit>> {
        self.log_where("1", limit)
    }

    fn file_at(&self, path: &str, rev: Option<&str>) -> Result<Option<Vec<u8>>> {
        validate_paths(&[path.to_string()])?;
        let rev = rev.unwrap_or("current");
        validate_rev(rev)?;
        let mut cmd = Command::new("fossil");
        cmd.args(["cat", "-r", rev, "--", path]).current_dir(&self.root).stdin(Stdio::null());
        let out = cmd.output().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { AdapterError::Missing("fossil") } else { AdapterError::Io(e) })?;
        if out.status.success() {
            return Ok(Some(out.stdout));
        }
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if msg.contains("not found") || msg.contains("does not exist") || msg.contains("no such") || msg.contains("not a file") {
            Ok(None)
        } else {
            Err(AdapterError::Tool { tool: "fossil", msg })
        }
    }

    fn file_history(&self, path: &str, limit: usize) -> Result<Vec<Commit>> {
        validate_paths(&[path.to_string()])?;
        let q = path.replace('\'', "''");
        self.log_where(
            &format!("event.objid IN (SELECT mlink.mid FROM mlink JOIN filename ON filename.fnid=mlink.fnid WHERE filename.name='{q}')"),
            limit,
        )
    }

    fn diff(&self, path: Option<&str>, _staged: bool) -> Result<Vec<FileDiff>> {
        let mut args = vec!["diff", "--unified"];
        if let Some(p) = path {
            validate_paths(&[p.to_string()])?;
            args.push(p);
        }
        Ok(diff::parse(&self.run(&args)?))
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
            let mut a = vec!["rm", "--soft", "--"];
            a.extend(gone.iter().map(|s| s.as_str()));
            self.run(&a)?;
        }
        Ok(())
    }

    fn unstage(&self, paths: &[String]) -> Result<()> {
        validate_paths(paths)?;
        let mut a = vec!["rm", "--soft", "--"];
        a.extend(paths.iter().map(String::as_str));
        self.run(&a)?;
        Ok(())
    }

    fn commit(&self, message: &str, scope: &CommitScope) -> Result<String> {
        if message.trim().is_empty() {
            return Err(AdapterError::Invalid("empty commit message".into()));
        }
        let mut files: Vec<String> = Vec::new();
        match scope {
            CommitScope::All => {
                self.run(&["addremove"])?;
            }
            CommitScope::Staged => {}
            CommitScope::Paths { paths } => {
                let untracked = self.untracked()?;
                let new: Vec<String> = paths.iter().filter(|p| untracked.contains(p)).cloned().collect();
                if !new.is_empty() {
                    self.stage(&new)?;
                }
                validate_paths(paths)?;
                files = paths.clone();
            }
        }
        if self.changes()?.iter().all(|c| c.kind == ChangeKind::Untracked) {
            return Err(AdapterError::Invalid("nothing to commit".into()));
        }
        let mut a = vec!["commit", "-m", message, "--no-warnings"];
        if !files.is_empty() {
            a.push("--");
            a.extend(files.iter().map(String::as_str));
        }
        self.run(&a)?;
        let prefix = self.checkout_id().ok_or_else(|| AdapterError::Invalid("commit id not found".into()))?;
        Ok(self.log(50)?.into_iter().find(|c| c.id.starts_with(&prefix)).map(|c| c.id).unwrap_or(prefix))
    }

    fn branches(&self) -> Result<Vec<Branch>> {
        Ok(self
            .run(&["branch", "list"])?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let l = l.trim_start();
                Branch { current: l.starts_with('*'), name: l.trim_start_matches('*').trim().to_string(), target: None }
            })
            .collect())
    }

    fn create_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        self.run(&["branch", "new", name, "current"])?;
        Ok(())
    }

    /// Fossil carries local edits across an update (it merges them), unlike
    /// Git's safe checkout, which refuses.
    fn switch_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        self.run(&["update", name])?;
        Ok(())
    }

    fn undo(&self) -> Result<()> {
        self.run(&["undo"])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have() -> bool {
        Command::new("fossil").arg("version").output().is_ok()
    }

    #[test]
    fn full_cycle() {
        crate::adapter::isolate_tool_config();
        if !have() {
            eprintln!("fossil not installed; skipping");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Fossil).unwrap();
        let f = Fossil::open(d.path()).unwrap();
        let initial = f.log(10).unwrap();
        assert_eq!(initial.len(), 1, "fossil starts with an empty check-in");
        assert!(f.changes().unwrap().is_empty(), "repo file is not listed as untracked");
        std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
        std::fs::write(d.path().join("b c.txt"), "b\n").unwrap();
        assert_eq!(f.changes().unwrap().iter().filter(|c| c.kind == ChangeKind::Untracked).count(), 2);
        assert!(f.commit("x", &CommitScope::Staged).is_err(), "nothing tracked yet");
        f.stage(&["a.txt".into()]).unwrap();
        assert!(f.changes().unwrap().iter().any(|c| c.path == "a.txt" && c.kind == ChangeKind::Added));
        let id = f.commit("add a", &CommitScope::Staged).unwrap();
        let log = f.log(10).unwrap();
        assert_eq!(log[0].id, id);
        assert!(log[0].head);
        assert_eq!(log[0].parents, vec![initial[0].id.clone()]);
        assert!(log[0].refs.contains(&"trunk".to_string()));

        std::fs::write(d.path().join("a.txt"), "one\ntwo\n").unwrap();
        let df = f.diff(None, false).unwrap();
        assert_eq!((df[0].path.as_str(), df[0].added), ("a.txt", 1));
        f.commit("all | with ^_ odd chars\nsecond line", &CommitScope::All).unwrap();
        assert_eq!(f.log(1).unwrap()[0].summary, "all | with ^_ odd chars");
        assert!(f.changes().unwrap().is_empty());

        f.create_branch("feat").unwrap();
        f.switch_branch("feat").unwrap();
        assert!(f.branches().unwrap().iter().any(|b| b.name == "feat" && b.current));
        std::fs::write(d.path().join("a.txt"), "feat\n").unwrap();
        f.commit("on feat", &CommitScope::Paths { paths: vec!["a.txt".into()] }).unwrap();
        assert!(f.log(1).unwrap()[0].refs.contains(&"feat".to_string()));
        f.switch_branch("trunk").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).unwrap(), "one\ntwo\n");
        f.undo().unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).unwrap(), "feat\n", "undo reverts the update");
    }

    #[test]
    fn file_at_revisions_and_history() {
        crate::adapter::isolate_tool_config();
        if !have() {
            eprintln!("fossil not installed; skipping");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Fossil).unwrap();
        let f = Fossil::open(d.path()).unwrap();
        std::fs::write(d.path().join("m.stl"), "one\n").unwrap();
        f.stage(&["m.stl".into()]).unwrap();
        let c1 = f.commit("v1", &CommitScope::Staged).unwrap();
        std::fs::write(d.path().join("other.txt"), "x").unwrap();
        f.stage(&["other.txt".into()]).unwrap();
        f.commit("unrelated", &CommitScope::Staged).unwrap();
        std::fs::write(d.path().join("m.stl"), "two two\n").unwrap();
        let c3 = f.commit("v2", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("m.stl"), "dirty").unwrap();
        assert_eq!(f.file_at("m.stl", None).unwrap().unwrap(), b"two two\n");
        assert_eq!(f.file_at("m.stl", Some(&c1)).unwrap().unwrap(), b"one\n");
        assert_eq!(f.file_at("other.txt", Some(&c1)).unwrap(), None);
        assert!(f.file_at("m.stl", Some("-x")).is_err());
        let h = f.file_history("m.stl", 10).unwrap();
        assert_eq!(h.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [c3.as_str(), c1.as_str()]);
    }
}
