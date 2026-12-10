//! Exclusive file locks for Subversion and Perforce (roadmap Phase 13),
//! the way CAD and binary assets are shared on those systems: lock before
//! editing, others see who holds the lock, unlock when committed.
//!
//! - **Subversion:** `svn status --xml --show-updates --verbose` reports your
//!   locks (in `wc-status`) and other people's (in `repos-status`), and
//!   `svn propget svn:needs-lock` tells which files must be locked first.
//!   Lock and unlock use `svn lock` / `svn unlock`.
//! - **Perforce:** `p4 -ztag fstat` reports `ourLock` / `otherLock*`, and the
//!   `+l` file-type modifier marks exclusive-open files. Locking opens the file
//!   for edit and locks it; unlocking releases the lock without reverting.
//!
//! The CLIs are `svn` and `p4`, or `MN_SVN` / `MN_P4`.

use crate::adapter::{AdapterError, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LockSystem {
    Svn,
    Perforce,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lock {
    /// Project-relative, `/`-separated.
    pub path: String,
    pub owner: String,
    pub mine: bool,
    pub comment: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LockState {
    pub locks: Vec<Lock>,
    /// Files that must be locked before editing (`svn:needs-lock`, Perforce `+l`).
    pub needs_lock: Vec<String>,
    /// Subversion: locks this working copy held that were broken or stolen
    /// at the server (`svn unlock` / `svn cleanup` clears the stale token).
    pub broken: Vec<String>,
}

pub struct Locks {
    pub system: LockSystem,
    root: PathBuf,
    tool: PathBuf,
}

fn ancestors_have(root: &Path, name: &str) -> bool {
    root.ancestors().any(|d| d.join(name).exists())
}

impl Locks {
    /// The lock system that owns `root`, if any: a `.svn` working copy, or a
    /// Perforce workspace (a `P4CONFIG` file such as `.p4config` above it).
    pub fn detect(root: &Path) -> Option<Locks> {
        if ancestors_have(root, ".svn") {
            return Some(Locks { system: LockSystem::Svn, root: root.to_path_buf(), tool: std::env::var_os("MN_SVN").map(PathBuf::from).unwrap_or_else(|| "svn".into()) });
        }
        let cfg = std::env::var("P4CONFIG").unwrap_or_else(|_| ".p4config".into());
        if !cfg.contains('/') && ancestors_have(root, &cfg) {
            return Some(Locks { system: LockSystem::Perforce, root: root.to_path_buf(), tool: std::env::var_os("MN_P4").map(PathBuf::from).unwrap_or_else(|| "p4".into()) });
        }
        None
    }

    fn name(&self) -> &'static str {
        match self.system {
            LockSystem::Svn => "svn",
            LockSystem::Perforce => "p4",
        }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let mut cmd = Command::new(&self.tool);
        cmd.args(args).current_dir(&self.root).stdin(Stdio::null()).env("LC_ALL", "C");
        if self.system == LockSystem::Perforce {
            cmd.env("P4CONFIG", std::env::var("P4CONFIG").unwrap_or_else(|_| ".p4config".into()));
        }
        let out = cmd.output().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { AdapterError::Missing(self.name()) } else { AdapterError::Io(e) })?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(AdapterError::Tool { tool: self.name(), msg: if err.is_empty() { text.trim().to_string() } else { err } });
        }
        Ok(text)
    }

    fn rel(&self, p: &str) -> String {
        let pb = Path::new(p);
        let r = if pb.is_absolute() { pb.strip_prefix(&self.root).map(Path::to_path_buf).unwrap_or_else(|_| pb.to_path_buf()) } else { pb.to_path_buf() };
        r.to_string_lossy().replace('\\', "/").trim_start_matches("./").to_string()
    }

    fn check(paths: &[String]) -> Result<()> {
        for p in paths {
            if p.is_empty() || p.starts_with('-') || p.contains("..") || Path::new(p).is_absolute() || p.contains(['\n', '\0']) {
                return Err(AdapterError::Invalid(format!("'{p}' is not a project path")));
            }
        }
        Ok(())
    }

    pub fn state(&self) -> Result<LockState> {
        match self.system {
            LockSystem::Svn => self.svn_state(),
            LockSystem::Perforce => self.p4_state(),
        }
    }

    pub fn lock(&self, paths: &[String], comment: &str) -> Result<()> {
        Self::check(paths)?;
        match self.system {
            LockSystem::Svn => {
                let mut a = vec!["lock", "-m", comment, "--"];
                a.extend(paths.iter().map(String::as_str));
                self.run(&a).map(drop)
            }
            LockSystem::Perforce => {
                let mut a = vec!["edit"];
                a.extend(paths.iter().map(String::as_str));
                self.run(&a)?;
                let mut a = vec!["lock"];
                a.extend(paths.iter().map(String::as_str));
                self.run(&a).map(drop)
            }
        }
    }

    /// Release your locks. `force` breaks someone else's (Subversion, needs the right permission).
    pub fn unlock(&self, paths: &[String], force: bool) -> Result<()> {
        Self::check(paths)?;
        match self.system {
            LockSystem::Svn => {
                let mut a = vec!["unlock"];
                if force {
                    a.push("--force");
                }
                a.push("--");
                a.extend(paths.iter().map(String::as_str));
                self.run(&a).map(drop)
            }
            LockSystem::Perforce => {
                let mut a = vec!["unlock"];
                if force {
                    a.push("-f");
                }
                a.extend(paths.iter().map(String::as_str));
                self.run(&a).map(drop)
            }
        }
    }

    fn svn_state(&self) -> Result<LockState> {
        let xml = self.run(&["status", "--xml", "--show-updates", "--verbose"])?;
        let doc = roxmltree::Document::parse(&xml).map_err(|e| AdapterError::Invalid(format!("svn status: {e}")))?;
        let mut st = LockState::default();
        for entry in doc.descendants().filter(|n| n.has_tag_name("entry")) {
            let path = self.rel(entry.attribute("path").unwrap_or(""));
            let lock_in = |tag: &str| entry.children().find(|c| c.has_tag_name(tag)).and_then(|s| s.children().find(|c| c.has_tag_name("lock")));
            let text = |n: roxmltree::Node, t: &str| n.children().find(|c| c.has_tag_name(t)).and_then(|c| c.text()).unwrap_or("").to_string();
            // `--show-updates` asks the server, which is authoritative: my
            // lock is real only while the server holds the same token. A
            // working-copy token the server no longer has was broken; a
            // different server token means it was stolen (checked against
            // a real svnserve 1.14 in tests/it_svn_locks.rs).
            let wc = lock_in("wc-status");
            match (lock_in("repos-status"), wc) {
                (Some(r), w) => {
                    let mine = w.is_some_and(|w| text(w, "token") == text(r, "token"));
                    if w.is_some() && !mine {
                        st.broken.push(path.clone());
                    }
                    st.locks.push(Lock { path: path.clone(), owner: text(r, "owner"), mine, comment: text(r, "comment") });
                }
                (None, Some(_)) => st.broken.push(path.clone()),
                (None, None) => {}
            }
        }
        if let Ok(props) = self.run(&["propget", "svn:needs-lock", "--xml", "-R", "."]) {
            if let Ok(d) = roxmltree::Document::parse(&props) {
                st.needs_lock = d.descendants().filter(|n| n.has_tag_name("target")).filter_map(|n| n.attribute("path")).map(|p| self.rel(p)).collect();
            }
        }
        Ok(st)
    }

    fn p4_state(&self) -> Result<LockState> {
        let out = self.run(&["-ztag", "fstat", "-Olp", "./..."])?;
        let mut st = LockState::default();
        for rec in out.split("\n\n").filter(|r| !r.trim().is_empty()) {
            let field = |k: &str| rec.lines().find_map(|l| l.strip_prefix("... ").and_then(|r| r.strip_prefix(k)).and_then(|r| r.strip_prefix(' ')).map(str::trim)).map(str::to_string);
            let Some(local) = field("clientFile") else { continue };
            let path = self.rel(&local);
            if rec.lines().any(|l| l.trim() == "... ourLock" || l.starts_with("... ourLock ")) {
                st.locks.push(Lock { path: path.clone(), owner: "you".into(), mine: true, comment: String::new() });
            } else if let Some(who) = field("otherLock0") {
                st.locks.push(Lock { path: path.clone(), owner: who, mine: false, comment: String::new() });
            }
            if field("headType").is_some_and(|t| t.contains("+l") || t.contains('l') && t.contains('+')) {
                st.needs_lock.push(path);
            }
        }
        Ok(st)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-in `svn` with the XML shapes Subversion 1.14 prints; state in locks.json.
    const FAKE_SVN: &str = r#"#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
st_path = os.path.join(os.getcwd(), ".svn", "locks.json")
st = json.load(open(st_path)) if os.path.exists(st_path) else {"locks": {}}
def save(): json.dump(st, open(st_path, "w"))
if a[0] == "status":
    out = ['<?xml version="1.0" encoding="UTF-8"?><status><target path=".">']
    for p in ["cad/case.step", "cad/lid.step", "notes.md"]:
        l = st["locks"].get(p)
        wc = '<lock><token>opaquelocktoken:1</token><owner>me</owner><comment>%s</comment></lock>' % l["comment"] if l and l["owner"] == "me" else ""
        # Real svn -u repeats a held lock in repos-status with the same token.
        rs = '<lock><token>opaquelocktoken:%d</token><owner>%s</owner><comment>%s</comment></lock>' % (1 if l["owner"] == "me" else 2, l["owner"], l["comment"]) if l else ""
        out.append('<entry path="%s"><wc-status item="normal" revision="3">%s</wc-status><repos-status item="none">%s</repos-status></entry>' % (p, wc, rs))
    out.append("</target></status>")
    print("".join(out))
elif a[0] == "propget":
    print('<?xml version="1.0"?><properties><target path="cad/case.step"><property name="svn:needs-lock">*</property></target><target path="cad/lid.step"><property name="svn:needs-lock">*</property></target></properties>')
elif a[0] == "lock":
    msg = a[a.index("-m") + 1]
    for p in a[a.index("--") + 1:]:
        if p in st["locks"] and st["locks"][p]["owner"] != "me":
            sys.stderr.write("svn: warning: W160035: Path '/%s' is already locked by user '%s'\n" % (p, st["locks"][p]["owner"])); sys.exit(1)
        st["locks"][p] = {"owner": "me", "comment": msg}
    save()
elif a[0] == "unlock":
    force = "--force" in a
    for p in a[a.index("--") + 1:]:
        l = st["locks"].get(p)
        if l and (l["owner"] == "me" or force): del st["locks"][p]
        elif l: sys.stderr.write("svn: E195013: '%s' is not locked in this working copy\n" % p); sys.exit(1)
    save()
"#;

    const FAKE_P4: &str = r#"#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
st_path = os.path.join(os.getcwd(), "p4state.json")
st = json.load(open(st_path)) if os.path.exists(st_path) else {"open": [], "ours": [], "other": {"art/logo.psd": "bob@bob-ws"}}
def save(): json.dump(st, open(st_path, "w"))
if a[:2] == ["-ztag", "fstat"]:
    recs = []
    for p, t in [("art/logo.psd", "binary+l"), ("art/icon.png", "binary+l"), ("src/main.c", "text")]:
        r = ["... depotFile //depot/proj/%s" % p, "... clientFile %s/%s" % (os.getcwd(), p), "... headType %s" % t]
        if p in st["ours"]: r.append("... ourLock")
        if p in st["other"]: r += ["... otherLock", "... otherLock0 %s" % st["other"][p]]
        recs.append("\n".join(r))
    print("\n\n".join(recs))
elif a[0] == "edit":
    for p in a[1:]:
        if p in st["other"]: sys.stderr.write("%s - can't edit exclusive file already opened\n" % p); sys.exit(1)
        st["open"].append(p)
    save()
elif a[0] == "lock":
    st["ours"] += [p for p in a[1:] if p in st["open"]]; save()
elif a[0] == "unlock":
    st["ours"] = [p for p in st["ours"] if p not in a[1:]]; save()
"#;

    fn fake(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn subversion_locks() {
        let d = tempfile::tempdir().unwrap();
        let wc = d.path().join("wc");
        std::fs::create_dir_all(wc.join(".svn")).unwrap();
        std::fs::write(wc.join(".svn/locks.json"), r#"{"locks": {"cad/lid.step": {"owner": "alice", "comment": "fixing hinge"}}}"#).unwrap();
        let mut l = Locks::detect(&wc).expect("svn working copy");
        l.tool = fake(d.path(), "svn", FAKE_SVN);
        let s = l.state().unwrap();
        assert_eq!(s.needs_lock, ["cad/case.step", "cad/lid.step"]);
        assert_eq!(s.locks, vec![Lock { path: "cad/lid.step".into(), owner: "alice".into(), mine: false, comment: "fixing hinge".into() }]);
        l.lock(&["cad/case.step".into()], "editing the boss").unwrap();
        let s = l.state().unwrap();
        assert!(s.locks.iter().any(|x| x.path == "cad/case.step" && x.mine && x.comment == "editing the boss"));
        let err = l.lock(&["cad/lid.step".into()], "mine now").unwrap_err().to_string();
        assert!(err.contains("already locked by user 'alice'"), "{err}");
        assert!(l.unlock(&["cad/lid.step".into()], false).is_err());
        l.unlock(&["cad/case.step".into()], false).unwrap();
        assert_eq!(l.state().unwrap().locks.len(), 1);
        assert!(l.lock(&["--force".into()], "x").is_err(), "options can't be smuggled in as paths");
    }

    #[test]
    fn perforce_locks() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(".p4config"), "P4CLIENT=me-ws\n").unwrap();
        let mut l = Locks::detect(&ws).expect("perforce workspace");
        assert_eq!(l.system, LockSystem::Perforce);
        l.tool = fake(d.path(), "p4", FAKE_P4);
        let s = l.state().unwrap();
        assert_eq!(s.needs_lock, ["art/logo.psd", "art/icon.png"]);
        assert_eq!(s.locks, vec![Lock { path: "art/logo.psd".into(), owner: "bob@bob-ws".into(), mine: false, comment: String::new() }]);
        l.lock(&["art/icon.png".into()], "").unwrap();
        assert!(l.state().unwrap().locks.iter().any(|x| x.path == "art/icon.png" && x.mine));
        assert!(l.lock(&["art/logo.psd".into()], "").is_err(), "exclusive file held by bob");
        l.unlock(&["art/icon.png".into()], false).unwrap();
        assert!(!l.state().unwrap().locks.iter().any(|x| x.mine));
    }

    #[test]
    fn plain_folder_has_no_lock_system() {
        let d = tempfile::tempdir().unwrap();
        assert!(Locks::detect(d.path()).is_none());
    }
}
