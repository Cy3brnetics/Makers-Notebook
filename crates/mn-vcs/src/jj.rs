//! Jujutsu adapter through the `jj` CLI (roadmap §2.5 R7: `jj-lib` is not
//! API-stable, so the CLI with machine-readable templates is the contract).
//!
//! jj has no index: every edit is already part of the working-copy commit
//! `@`. "Commit" describes `@` and starts a new empty `@` on top.

use crate::adapter::*;
use crate::diff::{self, FileDiff};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Jj {
    root: PathBuf,
    /// Extra `--config` overrides (used by tests to set an identity).
    config: Vec<String>,
}

const SEP: char = '\u{1f}';
const REC: char = '\u{1e}';

fn fileset(path: &str) -> String {
    format!("root-file:\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Jj {
    pub fn open(dir: &Path) -> Result<Self> {
        if !dir.join(".jj").is_dir() {
            return Err(AdapterError::Invalid(format!("no jj repository at {}", dir.display())));
        }
        Ok(Jj { root: dir.to_path_buf(), config: vec![] })
    }

    pub fn with_config(mut self, kv: &str) -> Self {
        self.config.push(kv.to_string());
        self
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run_bytes(args)?).into_owned())
    }

    fn run_bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = Command::new("jj");
        cmd.args(["--no-pager", "--color=never"]);
        for c in &self.config {
            cmd.args(["--config", c]);
        }
        let out = cmd.args(args).current_dir(&self.root).output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AdapterError::Missing("jj")
            } else {
                AdapterError::Io(e)
            }
        })?;
        if !out.status.success() {
            return Err(AdapterError::Tool { tool: "jj", msg: String::from_utf8_lossy(&out.stderr).trim().to_string() });
        }
        Ok(out.stdout)
    }

    fn log_query(&self, revset: &str, fileset: Option<&str>, limit: usize) -> Result<Vec<Commit>> {
        let tmpl = format!(
            "commit_id ++ \"{s}\" ++ parents.map(|p| p.commit_id()).join(\",\") ++ \"{s}\" ++ author.name() ++ \"{s}\" ++ author.timestamp().utc().format(\"%s\") ++ \"{s}\" ++ description.first_line() ++ \"{s}\" ++ bookmarks.join(\",\") ++ \"{s}\" ++ change_id.short() ++ \"{s}\" ++ if(current_working_copy, \"1\", \"0\") ++ \"{s}\" ++ if(empty, \"1\", \"0\") ++ \"{r}\"",
            s = "\\x1f",
            r = "\\x1e"
        );
        let n = limit.to_string();
        let mut args = vec!["log", "--no-graph", "-r", revset, "-n", &n, "-T", &tmpl];
        if let Some(f) = fileset {
            args.push(f);
        }
        let text = self.run(&args)?;
        let root = "0".repeat(40);
        Ok(text
            .split(REC)
            .filter(|r| !r.trim().is_empty())
            .filter_map(|r| {
                let f: Vec<&str> = r.trim_start_matches('\n').split(SEP).collect();
                if f.len() < 9 {
                    return None;
                }
                let mut refs: Vec<String> = f[5].split(',').filter(|s| !s.is_empty()).map(String::from).collect();
                refs.insert(0, format!("change: {}", f[6]));
                let summary = if f[4].is_empty() {
                    if f[8] == "1" { "(empty, no description)".into() } else { "(no description)".into() }
                } else {
                    f[4].to_string()
                };
                Some(Commit {
                    short: short(f[0]),
                    id: f[0].to_string(),
                    parents: f[1].split(',').filter(|p| !p.is_empty() && *p != root).map(String::from).collect(),
                    author: f[2].to_string(),
                    time: f[3].parse().unwrap_or(0),
                    summary,
                    refs,
                    head: f[7] == "1",
                })
            })
            .collect())
    }

    fn commit_id(&self, rev: &str) -> Result<String> {
        Ok(self.run(&["log", "--no-graph", "-r", rev, "-T", "commit_id"])?.trim().to_string())
    }

    fn wc_is_empty(&self) -> Result<bool> {
        Ok(self.run(&["log", "--no-graph", "-r", "@", "-T", "if(empty, \"1\", \"0\")"])?.trim() == "1")
    }
}

impl Vcs for Jj {
    fn engine(&self) -> Engine {
        Engine::Jj
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn changes(&self) -> Result<Vec<FileChange>> {
        let text = self.run(&["diff", "--summary", "-r", "@"])?;
        let mut out = Vec::new();
        for line in text.lines() {
            let Some((code, rest)) = line.split_once(' ') else { continue };
            let kind = match code {
                "A" | "C" => ChangeKind::Added,
                "M" => ChangeKind::Modified,
                "D" => ChangeKind::Deleted,
                "R" => ChangeKind::Renamed,
                _ => continue,
            };
            // Renames print as "dir/{old => new}" or "old => new".
            let path = if kind == ChangeKind::Renamed {
                match (rest.find('{'), rest.find(" => "), rest.find('}')) {
                    (Some(a), Some(m), Some(b)) => format!("{}{}{}", &rest[..a], &rest[m + 4..b], &rest[b + 1..]),
                    (_, Some(m), _) => rest[m + 4..].to_string(),
                    _ => rest.to_string(),
                }
            } else {
                rest.to_string()
            };
            out.push(FileChange { path, kind, staged: false });
        }
        Ok(out)
    }

    fn log(&self, limit: usize) -> Result<Vec<Commit>> {
        self.log_query("::visible_heads() ~ root()", None, limit)
    }

    fn file_at(&self, path: &str, rev: Option<&str>) -> Result<Option<Vec<u8>>> {
        validate_paths(&[path.to_string()])?;
        let rev = rev.unwrap_or("@-");
        validate_rev(rev)?;
        let fs = fileset(path);
        match self.run_bytes(&["file", "show", "-r", rev, &fs]) {
            Ok(b) => Ok(Some(b)),
            // jj reports a missing path as an error; tell it apart from a bad revision.
            Err(AdapterError::Tool { msg, .. }) if msg.contains("No such path") || msg.contains("not found") => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn file_history(&self, path: &str, limit: usize) -> Result<Vec<Commit>> {
        validate_paths(&[path.to_string()])?;
        // Commits (excluding the working copy) that touched the file.
        self.log_query("::@ ~ root()", Some(&fileset(path)), limit + 1).map(|v| v.into_iter().filter(|c| !c.head).take(limit).collect())
    }

    fn diff(&self, path: Option<&str>, _staged: bool) -> Result<Vec<FileDiff>> {
        let fs = path.map(fileset);
        let mut args = vec!["diff", "--git", "-r", "@"];
        if let Some(f) = &fs {
            args.push("--");
            args.push(f);
        }
        Ok(diff::parse(&self.run(&args)?))
    }

    fn commit(&self, message: &str, scope: &CommitScope) -> Result<String> {
        if message.trim().is_empty() {
            return Err(AdapterError::Invalid("empty commit message".into()));
        }
        if self.wc_is_empty()? {
            return Err(AdapterError::Invalid("nothing to commit".into()));
        }
        match scope {
            CommitScope::Paths { paths } => {
                validate_paths(paths)?;
                let sets: Vec<String> = paths.iter().map(|p| fileset(p)).collect();
                let mut args = vec!["commit", "-m", message, "--"];
                args.extend(sets.iter().map(String::as_str));
                self.run(&args)?;
            }
            CommitScope::Staged | CommitScope::All => {
                self.run(&["commit", "-m", message])?;
            }
        }
        self.commit_id("@-")
    }

    fn branches(&self) -> Result<Vec<Branch>> {
        let text = self.run(&["bookmark", "list", "-T", "name ++ \"\\x1f\" ++ normal_target.commit_id() ++ \"\\x1e\""])?;
        let wc = self.commit_id("@")?;
        let parent = self.commit_id("@-").unwrap_or_default();
        let mut out: Vec<Branch> = text
            .split(REC)
            .filter_map(|r| {
                let (name, target) = r.trim().split_once(SEP)?;
                Some(Branch {
                    name: name.to_string(),
                    current: target == wc || target == parent,
                    target: Some(target.to_string()).filter(|t| !t.is_empty()),
                })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn create_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        let rev = if self.wc_is_empty()? { "@-" } else { "@" };
        self.run(&["bookmark", "create", name, "-r", rev])?;
        Ok(())
    }

    /// Starts a new working-copy commit on top of the bookmark. Edits in the
    /// old `@` stay in that commit, so nothing is lost.
    fn switch_branch(&self, name: &str) -> Result<()> {
        validate_ref_name(name)?;
        self.run(&["new", &format!("bookmarks(exact:\"{name}\")")])?;
        Ok(())
    }

    fn operations(&self, limit: usize) -> Result<Vec<Operation>> {
        let n = limit.to_string();
        let text = self.run(&["op", "log", "--no-graph", "-n", &n, "-T", "id.short() ++ \"\\x1f\" ++ description ++ \"\\x1e\""])?;
        Ok(text
            .split(REC)
            .filter_map(|r| {
                let (id, d) = r.trim().split_once(SEP)?;
                Some(Operation { id: id.into(), description: d.into() })
            })
            .collect())
    }

    fn redo(&self) -> Result<()> {
        self.run(&["redo"])?;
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

    fn have_jj() -> bool {
        Command::new("jj").arg("--version").output().is_ok()
    }

    fn repo() -> (tempfile::TempDir, Jj) {
        let d = tempfile::tempdir().unwrap();
        init(d.path(), Engine::Jj).unwrap();
        let j = Jj::open(d.path()).unwrap().with_config("user.name=Test").with_config("user.email=t@example.com");
        (d, j)
    }

    #[test]
    fn full_cycle() {
        crate::adapter::isolate_tool_config();
        if !have_jj() {
            eprintln!("jj not installed; skipping");
            return;
        }
        let (d, j) = repo();
        assert!(j.changes().unwrap().is_empty());
        assert!(j.commit("x", &CommitScope::All).is_err(), "nothing to commit");
        std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("sub/b c.txt"), "b\n").unwrap();
        let ch = j.changes().unwrap();
        assert_eq!(ch.len(), 2);
        assert!(ch.iter().all(|c| c.kind == ChangeKind::Added));
        assert!(j.stage(&["a.txt".into()]).is_err(), "jj has no index");
        let df = j.diff(Some("sub/b c.txt"), false).unwrap();
        assert_eq!(df.len(), 1);
        assert_eq!(df[0].path, "sub/b c.txt");

        // Commit only one path; the other stays in the new @.
        let id = j.commit("add a", &CommitScope::Paths { paths: vec!["a.txt".into()] }).unwrap();
        let ch = j.changes().unwrap();
        assert_eq!(ch.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["sub/b c.txt"]);
        let id2 = j.commit("add b", &CommitScope::All).unwrap();
        let log = j.log(20).unwrap();
        assert!(log[0].head, "working copy first");
        assert_eq!(log[1].id, id2);
        assert_eq!(log[1].parents, vec![id.clone()]);
        assert_eq!(log[2].summary, "add a");
        assert!(log[2].parents.is_empty(), "root commit hidden");

        j.create_branch("main").unwrap();
        assert!(j.branches().unwrap().iter().any(|b| b.name == "main" && b.current));
        std::fs::write(d.path().join("a.txt"), "edited\n").unwrap();
        assert_eq!(j.changes().unwrap()[0].kind, ChangeKind::Modified);

        let ops_before = j.operations(50).unwrap().len();
        j.undo().unwrap();
        assert!(j.operations(50).unwrap().len() > ops_before, "undo is itself an operation");

        j.redo().unwrap();
        assert_eq!(j.changes().unwrap()[0].kind, ChangeKind::Modified);

        j.switch_branch("main").unwrap();
        assert!(j.log(5).unwrap()[0].parents.contains(&id2));
    }

    #[test]
    fn file_at_revisions_and_history() {
        crate::adapter::isolate_tool_config();
        if !have_jj() {
            eprintln!("jj not installed; skipping");
            return;
        }
        let (d, j) = repo();
        std::fs::write(d.path().join("m.stl"), [0u8, 1, 2, 255]).unwrap();
        let c1 = j.commit("v1", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("other.txt"), "x").unwrap();
        j.commit("unrelated", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("m.stl"), [9u8, 9]).unwrap();
        let c3 = j.commit("v2", &CommitScope::All).unwrap();
        std::fs::write(d.path().join("m.stl"), "dirty").unwrap();
        assert_eq!(j.file_at("m.stl", None).unwrap().unwrap(), vec![9u8, 9], "@-, not the working copy");
        assert_eq!(j.file_at("m.stl", Some(&c1)).unwrap().unwrap(), vec![0u8, 1, 2, 255]);
        assert_eq!(j.file_at("other.txt", Some(&c1)).unwrap(), None);
        assert!(j.file_at("m.stl", Some("nonexistent_rev_zz")).is_err());
        assert!(j.file_at("m.stl", Some("-r")).is_err());
        let h = j.file_history("m.stl", 10).unwrap();
        assert_eq!(h.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [c3.as_str(), c1.as_str()]);
    }
}
