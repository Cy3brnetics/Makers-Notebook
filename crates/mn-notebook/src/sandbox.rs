//! The bubblewrap sandbox for host interpreters (Python, shell).
//!
//! Inside: a read-only `/usr` (and the merged-usr links), a private `/tmp`
//! and `/proc`, an empty home, no environment from the app, every namespace
//! unshared (so no network unless `net`), and the project mounted at
//! `/work` only with `fs.read` (read-only) or `fs.write` (read-write).
//! Even with `fs.write`, `.maker/` (approvals, local config) and the VCS
//! metadata (`.git`, `.hg`, `.jj`, `.svn`; hooks there run on the host)
//! stay read-only.
//!
//! Linux only. There is no fallback: without `bwrap` these cells don't run.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const WORK: &str = "/work";

/// Directories that stay read-only even with `fs.write`.
pub const PROTECTED: &[&str] = &[".maker", ".git", ".hg", ".jj", ".svn", ".sl"];

pub fn bwrap() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MN_BWRAP") {
        return Some(PathBuf::from(p));
    }
    for d in ["/usr/bin", "/usr/sbin", "/bin", "/usr/local/bin"] {
        let p = Path::new(d).join("bwrap");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct Grants {
    pub fs_read: bool,
    pub fs_write: bool,
    pub net: bool,
}

impl Grants {
    pub fn from_caps(caps: &[String]) -> Grants {
        let has = |c: &str| caps.iter().any(|x| x == c);
        Grants { fs_read: has("fs.read") || has("fs.write"), fs_write: has("fs.write"), net: has("net") }
    }
}

/// `bwrap ... -- <program> <args>` for a project root and grants.
pub fn command(bwrap: &Path, root: &Path, g: &Grants, program: &str, args: &[&str]) -> Command {
    let mut c = Command::new(bwrap);
    c.args(["--die-with-parent", "--new-session", "--unshare-all"]);
    if g.net {
        c.arg("--share-net");
    }
    c.args(["--ro-bind", "/usr", "/usr"]);
    // Merged-usr systems link these; others have real directories.
    for d in ["/bin", "/sbin", "/lib", "/lib64", "/lib32"] {
        let p = Path::new(d);
        match std::fs::read_link(p) {
            Ok(t) => {
                c.args(["--symlink"]).arg(t).arg(d);
            }
            Err(_) if p.is_dir() => {
                c.args(["--ro-bind", d, d]);
            }
            Err(_) => {}
        }
    }
    let mut etc = vec!["/etc/ld.so.cache", "/etc/ld.so.conf", "/etc/ld.so.conf.d", "/etc/alternatives", "/etc/localtime", "/etc/passwd", "/etc/group", "/etc/nsswitch.conf"];
    if g.net {
        etc.extend(["/etc/resolv.conf", "/etc/hosts", "/etc/ssl", "/etc/ca-certificates", "/etc/pki", "/etc/gai.conf"]);
    }
    for e in etc {
        c.args(["--ro-bind-try", e, e]);
    }
    c.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/tmp/home"]);
    if g.fs_write {
        c.arg("--bind").arg(root).arg(WORK);
        for p in PROTECTED {
            let host = root.join(p);
            if host.exists() {
                c.arg("--ro-bind").arg(&host).arg(format!("{WORK}/{p}"));
            }
        }
    } else if g.fs_read {
        c.arg("--ro-bind").arg(root).arg(WORK);
    } else {
        c.args(["--dir", WORK]);
    }
    c.args(["--chdir", WORK, "--clearenv"]);
    c.args(["--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin"]);
    c.args(["--setenv", "HOME", "/tmp/home", "--setenv", "LANG", "C.UTF-8", "--setenv", "PYTHONDONTWRITEBYTECODE", "1"]);
    c.arg("--").arg(program).args(args);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(c: &Command) -> Vec<String> {
        c.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn grants_map_to_mounts_and_network() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        let none = args(&command(Path::new("bwrap"), d.path(), &Grants::default(), "python3", &[]));
        assert!(none.contains(&"--unshare-all".into()) && !none.contains(&"--share-net".into()));
        assert!(!none.iter().any(|a| a == &d.path().display().to_string()), "project hidden without fs caps");
        let rw = args(&command(Path::new("bwrap"), d.path(), &Grants::from_caps(&["fs.write".into(), "net".into()]), "python3", &[]));
        assert!(rw.contains(&"--share-net".into()));
        let i = rw.iter().position(|a| a == "--bind").unwrap();
        assert_eq!(rw[i + 2], WORK);
        assert!(rw.windows(3).any(|w| w[0] == "--ro-bind" && w[2] == "/work/.git"), "{rw:?}");
        assert!(!rw.iter().any(|a| a == "/work/.hg"), "only existing dirs are protected");
    }
}
