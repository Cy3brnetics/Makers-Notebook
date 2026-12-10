//! Keeping secrets out of the app's own copies and out of version control.
//!
//! The model firewall ([`crate::policy`]) decides what may enter a prompt.
//! This module answers two narrower questions for every place the app
//! *copies* project files (run baselines, caches):
//!
//! * [`is_secret_path`]: is this file a credential by name? Same globs as
//!   [`HARD_DENY`], minus nothing.
//! * [`has_private_key`]: does this content hold a private key, whatever the
//!   file is called?
//!
//! A copy of a secret must never be stored: a content-addressed copy has a
//! hash for a name, so the user's `.gitignore` rule (`*.pem`, `.env`) no
//! longer matches it and a `git add -A` would publish it.
//!
//! [`ensure_maker_gitignore`] writes `.maker/.gitignore` so the app's
//! machine-local state (caches, sync state, trash, secrets) is never
//! committed, whatever the project's own `.gitignore` says.

use crate::policy::HARD_DENY;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::Path;
use std::sync::OnceLock;

fn secret_globs() -> &'static GlobSet {
    static SET: OnceLock<GlobSet> = OnceLock::new();
    SET.get_or_init(|| {
        let mut b = GlobSetBuilder::new();
        for g in HARD_DENY {
            b.add(GlobBuilder::new(g).case_insensitive(true).literal_separator(true).build().expect("HARD_DENY globs compile"));
        }
        b.build().expect("HARD_DENY set compiles")
    })
}

/// True when the project-relative path names a credential file.
pub fn is_secret_path(rel: &str) -> bool {
    let rel = rel.trim_start_matches("./").replace('\\', "/");
    secret_globs().is_match(rel.as_str())
}

/// Markers of private-key material. PEM (`-----BEGIN ... PRIVATE KEY-----`,
/// covering RSA, EC, DSA, PKCS#8, encrypted and OpenSSH), OpenSSH's binary
/// magic, PuTTY keys and PGP secret key blocks.
const KEY_MARKERS: [&[u8]; 4] = [b"openssh-key-v1\0", b"PuTTY-User-Key-File-", b"-----BEGIN PGP PRIVATE KEY BLOCK-----", b"-----BEGIN ENCRYPTED PRIVATE KEY-----"];

/// True when `bytes` contain private-key material.
pub fn has_private_key(bytes: &[u8]) -> bool {
    if KEY_MARKERS.iter().any(|m| contains(bytes, m)) {
        return true;
    }
    // `-----BEGIN <ALG >PRIVATE KEY-----`
    let mut rest = bytes;
    while let Some(i) = find(rest, b"-----BEGIN ") {
        let tail = &rest[i + 11..];
        let line_end = tail.iter().position(|&c| c == b'\n' || c == b'\r').unwrap_or(tail.len()).min(64);
        let line = &tail[..line_end];
        if contains(line, b"PRIVATE KEY-----") {
            return true;
        }
        rest = tail;
    }
    false
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    find(hay, needle).is_some()
}

/// Content of `.maker/.gitignore`. Patterns are relative to `.maker/`.
pub const MAKER_GITIGNORE: &str = "\
# Written by Maker's Notebook: machine-local state that must never be committed.
# (Copies of project files, sync state, secrets.) Safe to extend; these lines are kept.
/cache/
/snapshots/
/history/
/sync/
/trash/
/secrets/
/vault/
/config.local.json
/workspace.json
/ai_budget.json
";

/// Make sure `<root>/.maker/.gitignore` ignores every line of
/// [`MAKER_GITIGNORE`]. Lines the user added are kept; missing ones are
/// appended. Creates `.maker/` only when it already exists or `create` is
/// set. Returns true when the file was written.
pub fn ensure_maker_gitignore(root: &Path, create: bool) -> std::io::Result<bool> {
    let dir = root.join(".maker");
    if !dir.is_dir() {
        if !create {
            return Ok(false);
        }
        std::fs::create_dir_all(&dir)?;
    }
    let path = dir.join(".gitignore");
    let existing = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let have: std::collections::HashSet<&str> = existing.lines().map(str::trim).collect();
    let missing: Vec<&str> = MAKER_GITIGNORE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty() && !have.contains(l.trim())).collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let mut text = if existing.is_empty() {
        MAKER_GITIGNORE.to_string()
    } else {
        let mut t = existing;
        if !t.ends_with('\n') {
            t.push('\n');
        }
        for l in missing {
            t.push_str(l);
            t.push('\n');
        }
        t
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let tmp = dir.join(".gitignore.tmp");
    std::fs::write(&tmp, text.as_bytes())?;
    std::fs::rename(&tmp, &path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_paths() {
        for p in [".env", "a/.env.local", "certs/server.PEM", "x/id_ed25519", "deep/id_rsa.pub", "k.key", ".maker/secrets/t", "gcp-credentials.json", "home/.ssh/config", "a.kdbx"] {
            assert!(is_secret_path(p), "{p}");
        }
        for p in ["src/main.rs", "notes/keys.md", "README.md", ".maker/config.json", "keyboard.kicad_pcb"] {
            assert!(!is_secret_path(p), "{p}");
        }
    }

    #[test]
    fn private_key_content() {
        for k in [
            "x\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEA\n",
            "-----BEGIN RSA PRIVATE KEY-----\nMII",
            "-----BEGIN EC PRIVATE KEY-----",
            "-----BEGIN PRIVATE KEY-----",
            "-----BEGIN ENCRYPTED PRIVATE KEY-----",
            "PuTTY-User-Key-File-3: ssh-ed25519\n",
        ] {
            assert!(has_private_key(k.as_bytes()), "{k}");
        }
        let mut bin = b"openssh-key-v1\0".to_vec();
        bin.extend_from_slice(&[0, 1, 2]);
        assert!(has_private_key(&bin));
        for k in ["-----BEGIN PUBLIC KEY-----\nMIIB", "-----BEGIN CERTIFICATE-----", "ssh-ed25519 AAAAC3Nz user@host", "fn main() {}", "-----BEGIN \n PRIVATE KEY----- split over lines"] {
            assert!(!has_private_key(k.as_bytes()), "{k}");
        }
    }

    #[test]
    fn gitignore_is_created_and_merged() {
        let d = tempfile::tempdir().unwrap();
        assert!(!ensure_maker_gitignore(d.path(), false).unwrap(), "no .maker, no create");
        assert!(!d.path().join(".maker").exists());
        assert!(ensure_maker_gitignore(d.path(), true).unwrap());
        let p = d.path().join(".maker/.gitignore");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), MAKER_GITIGNORE);
        assert!(!ensure_maker_gitignore(d.path(), false).unwrap(), "idempotent");
        std::fs::write(&p, "mine.txt\n/cache/").unwrap();
        assert!(ensure_maker_gitignore(d.path(), false).unwrap());
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.starts_with("mine.txt\n/cache/\n") && t.contains("/secrets/\n") && t.matches("/cache/").count() == 1, "{t}");
    }

    #[test]
    fn git_honours_it() {
        if std::process::Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let git = |args: &[&str]| std::process::Command::new("git").args(args).current_dir(r).output().unwrap();
        git(&["init", "-q"]);
        ensure_maker_gitignore(r, true).unwrap();
        std::fs::create_dir_all(r.join(".maker/cache/claude-baselines/objects/ab")).unwrap();
        std::fs::write(r.join(".maker/cache/claude-baselines/objects/ab/abc"), "k").unwrap();
        std::fs::write(r.join(".maker/config.json"), "{}").unwrap();
        git(&["add", "-A"]);
        let staged = String::from_utf8(git(&["diff", "--cached", "--name-only"]).stdout).unwrap();
        assert!(staged.contains(".maker/config.json") && staged.contains(".maker/.gitignore"), "{staged}");
        assert!(!staged.contains("cache"), "{staged}");
    }
}
