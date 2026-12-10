//! Integration tier: Subversion file locks against a real `svnserve` 1.14
//! with two users, `me` and `alice` (tests/integration/compose.yaml).
//!
//! Run with `MN_IT=1 cargo test -p mn-vcs --test it_svn_locks -- --ignored`.
//! The svn client is the docker wrapper `tests/integration/bin/svn` unless
//! `MN_IT_SVN` names a local one.

use mn_vcs::locks::Locks;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const URL: &str = "svn://127.0.0.1:13690/proj";

fn svn_bin() -> PathBuf {
    std::env::var_os("MN_IT_SVN").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/integration/bin/svn"))
}

/// A per-user `svn` (own config dir, credentials on the command line, never
/// cached), the way a real user has their own ~/.subversion.
fn user_svn(dir: &Path, user: &str, pass: &str) -> PathBuf {
    let cfg = dir.join(format!("cfg-{user}"));
    std::fs::create_dir_all(&cfg).unwrap();
    let p = dir.join(format!("svn-{user}"));
    std::fs::write(&p, format!("#!/bin/sh\nexec '{}' --config-dir '{}' --username {user} --password {pass} --no-auth-cache --non-interactive \"$@\"\n", svn_bin().display(), cfg.display())).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn sh(svn: &Path, cwd: &Path, args: &[&str]) {
    let out = Command::new(svn).args(args).current_dir(cwd).output().unwrap();
    assert!(out.status.success(), "svn {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn locks_for(svn: &Path, wc: &Path) -> Locks {
    // `detect` reads MN_SVN once; this test is the only one in its binary
    // and runs sequentially, so setting it per user is safe.
    std::env::set_var("MN_SVN", svn);
    Locks::detect(wc).expect("a .svn working copy")
}

#[test]
#[ignore = "needs svnserve (tests/integration)"]
fn two_users_lock_steal_and_needs_lock() {
    if std::env::var("MN_IT").as_deref() != Ok("1") {
        return;
    }
    // The wrapper bind-mounts /tmp, so working copies live there.
    let d = tempfile::Builder::new().prefix("mn-it-svn").tempdir_in("/tmp").unwrap();
    let me = user_svn(d.path(), "me", "mepass");
    let alice = user_svn(d.path(), "alice", "alicepass");
    // A fresh directory per run: the repository outlives the test.
    let run = format!("{URL}/run-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
    sh(&me, d.path(), &["mkdir", "-m", "test run", &run]);

    let wc_me = d.path().join("me");
    sh(&me, d.path(), &["checkout", &run, wc_me.to_str().unwrap()]);
    std::fs::create_dir(wc_me.join("cad")).unwrap();
    std::fs::write(wc_me.join("cad/case.step"), "ISO-10303-21;\n").unwrap();
    std::fs::write(wc_me.join("notes.md"), "# notes\n").unwrap();
    sh(&me, &wc_me, &["add", "cad", "notes.md"]);
    sh(&me, &wc_me, &["propset", "svn:needs-lock", "*", "cad/case.step"]);
    sh(&me, &wc_me, &["commit", "-m", "add case"]);

    let wc_alice = d.path().join("alice");
    sh(&alice, d.path(), &["checkout", &run, wc_alice.to_str().unwrap()]);

    let lm = locks_for(&me, &wc_me);
    let st = lm.state().expect("svn status as me");
    assert_eq!(st.needs_lock, ["cad/case.step"], "{st:?}");
    assert!(st.locks.is_empty(), "{st:?}");

    lm.lock(&["cad/case.step".into()], "reworking the lid snap").expect("me locks");
    let st = lm.state().unwrap();
    assert_eq!(st.locks.len(), 1, "{st:?}");
    let l = &st.locks[0];
    assert_eq!((l.path.as_str(), l.owner.as_str(), l.mine, l.comment.as_str()), ("cad/case.step", "me", true, "reworking the lid snap"));

    // Alice sees it as someone else's lock, cannot take it, cannot release it.
    let la = locks_for(&alice, &wc_alice);
    let st = la.state().expect("svn status as alice");
    assert_eq!(st.locks.len(), 1, "{st:?}");
    assert_eq!((st.locks[0].owner.as_str(), st.locks[0].mine), ("me", false));
    let e = la.lock(&["cad/case.step".into()], "mine now").expect_err("lock held by me");
    assert!(e.to_string().contains("locked"), "{e}");
    assert!(la.unlock(&["cad/case.step".into()], false).is_err(), "unlock without --force");

    // Breaking it (svnserve without a pre-unlock hook allows this).
    la.unlock(&["cad/case.step".into()], true).expect("force unlock");
    let st = la.state().unwrap();
    assert!(st.locks.is_empty(), "alice after break: {st:?}");
    // My working copy still holds the now-defunct token; Subversion only
    // notices at the server. Our state must not claim I still hold it.
    let st = lm.state().unwrap();
    assert!(!st.locks.iter().any(|l| l.mine), "me after the break: {st:?}");
    assert_eq!(st.broken, ["cad/case.step"], "{st:?}");

    // Now Alice can take it, and I see her as the owner.
    la.lock(&["cad/case.step".into()], "alice's turn").expect("alice locks");
    let st = lm.state().unwrap();
    assert!(st.locks.iter().any(|l| l.owner == "alice" && !l.mine && l.comment == "alice's turn"), "{st:?}");
    assert_eq!(st.broken, ["cad/case.step"], "stolen: {st:?}");
    la.unlock(&["cad/case.step".into()], false).expect("alice releases");
}
