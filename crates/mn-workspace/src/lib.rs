//! Encrypted project workspaces (roadmap §3.4.3 layer 3, §2.5 R13).
//!
//! A workspace is one encrypted disk image that holds an active project.
//! It is mounted when the project opens and locked when it closes, so the
//! project's files never sit unencrypted on the host disk.
//!
//! **Privilege model.** The app never runs as root and ships no setuid
//! helper. On Linux the privileged steps (loop device, dm-crypt, mount) go
//! through udisks2, whose polkit rules decide: on a typical desktop the
//! active local user may set up their own loop devices, unlock them and
//! mount them without a password; elsewhere polkit asks. Creating the LUKS2
//! header (`cryptsetup luksFormat` on the image *file*) needs no privilege.
//! On macOS `hdiutil` creates and attaches encrypted sparse bundles as the
//! user. Windows BitLocker VHDX needs an administrator and is not built.

use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("{tool} failed: {msg}")]
    Tool { tool: String, msg: String },
    #[error("{0}")]
    Invalid(String),
    #[error("encrypted workspaces are not available on this system: {0}")]
    Unavailable(String),
}
pub type Result<T> = std::result::Result<T, Error>;

/// An unlocked, mounted workspace.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Mounted {
    pub image: PathBuf,
    /// Where the files are (the project root).
    pub mount: PathBuf,
    /// Loop device (Linux) or disk identifier (macOS).
    pub device: String,
    /// dm-crypt cleartext device (Linux).
    pub cleartext: String,
}

/// Options shared by the backends.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Let polkit ask for a password instead of failing.
    pub allow_prompt: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { allow_prompt: true }
    }
}

fn run(tool: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String> {
    let mut cmd = Command::new(tool);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Error::Unavailable(format!("{tool} is not installed")) } else { Error::Io(e) })?;
    if let Some(data) = stdin {
        let mut si = child.stdin.take().expect("piped stdin");
        si.write_all(data)?;
    }
    let out = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(Error::Tool { tool: tool.into(), msg: if err.is_empty() { text.trim().to_string() } else { err } });
    }
    Ok(text)
}

/// Pull a `/dev/...` token that follows `marker` in udisksctl output
/// ("Mapped file x as /dev/loop3.", "Unlocked /dev/loop3 as /dev/dm-1.").
pub fn parse_after(text: &str, marker: &str) -> Option<String> {
    let i = text.find(marker)? + marker.len();
    let rest = text[i..].trim_start();
    let tok: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    Some(tok.trim_end_matches('.').to_string()).filter(|t| !t.is_empty())
}

// ------------------------------------------------------------------ Linux

pub mod linux {
    use super::*;

    fn ni(o: &Opts) -> Vec<&'static str> {
        if o.allow_prompt {
            vec![]
        } else {
            vec!["--no-user-interaction"]
        }
    }

    /// Is the udisks2 + cryptsetup path usable here?
    pub fn available() -> Result<()> {
        run("udisksctl", &["status"], None).map(|_| ())?;
        run("cryptsetup", &["--version"], None).map(|_| ())
    }

    /// Create a new image of `size` bytes (sparse), format it as LUKS2 with
    /// Argon2id, put an ext4 filesystem inside owned by the caller, and
    /// mount it. `label` names the mount point (`/run/media/$USER/<label>`).
    pub fn create(image: &Path, size: u64, passphrase: &str, label: &str, o: &Opts) -> Result<Mounted> {
        if image.exists() {
            return Err(Error::Invalid(format!("{} already exists", image.display())));
        }
        if passphrase.chars().count() < 8 {
            return Err(Error::Invalid("use a passphrase of at least 8 characters".into()));
        }
        if size < 64 << 20 {
            return Err(Error::Invalid("a workspace needs at least 64 MiB".into()));
        }
        if label.is_empty() || label.len() > 16 || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(Error::Invalid("labels are 1–16 letters, digits, - or _".into()));
        }
        available()?;
        std::fs::File::create_new(image)?.set_len(size)?;
        let img = image.to_string_lossy().into_owned();
        let fmt = run(
            "cryptsetup",
            &["luksFormat", "--batch-mode", "--type", "luks2", "--pbkdf", "argon2id", "--label", label, "--key-file", "-", &img],
            Some(passphrase.as_bytes()),
        );
        if let Err(e) = fmt {
            let _ = std::fs::remove_file(image);
            return Err(e);
        }
        let (dev, clear) = match attach_unlock(image, passphrase, o) {
            Ok(v) => v,
            Err(e) => {
                let _ = std::fs::remove_file(image);
                return Err(e);
            }
        };
        let finish = || -> Result<Mounted> {
            let obj = udisks_object(&clear)?;
            let mut args = vec!["--system", "--timeout=120", "call", "org.freedesktop.UDisks2", obj.as_str(), "org.freedesktop.UDisks2.Block", "Format", "sa{sv}", "ext4", "3", "label", "s", label, "take-ownership", "b", "true", "auth.no_user_interaction", "b"];
            args.push(if o.allow_prompt { "false" } else { "true" });
            run("busctl", &args, None)?;
            let mount = mount(&clear, o)?;
            Ok(Mounted { image: image.to_path_buf(), mount, device: dev.clone(), cleartext: clear.clone() })
        };
        finish().inspect_err(|_| {
            let _ = detach(&dev, &clear, o);
            let _ = std::fs::remove_file(image);
        })
    }

    fn attach_unlock(image: &Path, passphrase: &str, o: &Opts) -> Result<(String, String)> {
        let img = image.to_string_lossy().into_owned();
        let mut a = vec!["loop-setup"];
        a.extend(ni(o));
        a.extend(["-f", img.as_str()]);
        let out = run("udisksctl", &a, None)?;
        let dev = parse_after(&out, " as ").ok_or_else(|| Error::Tool { tool: "udisksctl".into(), msg: format!("unexpected output: {out}") })?;
        let mut u = vec!["unlock"];
        u.extend(ni(o));
        u.extend(["-b", dev.as_str(), "--key-file", "/dev/stdin"]);
        match run("udisksctl", &u, Some(passphrase.as_bytes())) {
            Ok(out) => {
                let clear = parse_after(&out, " as ").ok_or_else(|| Error::Tool { tool: "udisksctl".into(), msg: format!("unexpected output: {out}") })?;
                Ok((dev, clear))
            }
            Err(e) => {
                let mut d = vec!["loop-delete"];
                d.extend(ni(o));
                d.extend(["-b", dev.as_str()]);
                let _ = run("udisksctl", &d, None);
                match e {
                    Error::Tool { msg, .. } if msg.contains("passphrase") || msg.contains("No key available") || msg.contains("Failed to activate") => Err(Error::WrongPassphrase),
                    e => Err(e),
                }
            }
        }
    }

    fn udisks_object(dev: &str) -> Result<String> {
        let out = run("busctl", &["--system", "call", "org.freedesktop.UDisks2", "/org/freedesktop/UDisks2/Manager", "org.freedesktop.UDisks2.Manager", "ResolveDevice", "a{sv}a{sv}", "1", "path", "s", dev, "0"], None)?;
        out.split('"').nth(1).map(str::to_string).filter(|s| s.starts_with('/')).ok_or_else(|| Error::Tool { tool: "busctl".into(), msg: format!("no udisks object for {dev}") })
    }

    fn mount(clear: &str, o: &Opts) -> Result<PathBuf> {
        let mut m = vec!["mount"];
        m.extend(ni(o));
        m.extend(["-b", clear]);
        let out = run("udisksctl", &m, None)?;
        parse_after(&out, " at ").map(PathBuf::from).ok_or_else(|| Error::Tool { tool: "udisksctl".into(), msg: format!("unexpected output: {out}") })
    }

    /// Unlock and mount an existing image (or return it if already mounted).
    pub fn open(image: &Path, passphrase: &str, o: &Opts) -> Result<Mounted> {
        if !image.is_file() {
            return Err(Error::Invalid(format!("{} not found", image.display())));
        }
        available()?;
        if let Some(m) = find(image)? {
            return Ok(m);
        }
        let (dev, clear) = attach_unlock(image, passphrase, o)?;
        let mount = mount(&clear, o).inspect_err(|_| {
            let _ = detach(&dev, &clear, o);
        })?;
        Ok(Mounted { image: image.to_path_buf(), mount, device: dev, cleartext: clear })
    }

    fn detach(dev: &str, clear: &str, o: &Opts) -> Result<()> {
        let mut l = vec!["lock"];
        l.extend(ni(o));
        l.extend(["-b", dev]);
        let _ = clear;
        run("udisksctl", &l, None)?;
        let mut d = vec!["loop-delete"];
        d.extend(ni(o));
        d.extend(["-b", dev]);
        run("udisksctl", &d, None).map(|_| ())
    }

    /// Unmount, lock and detach. Fails (and stays mounted) if files are open.
    pub fn close(m: &Mounted, o: &Opts) -> Result<()> {
        let mut u = vec!["unmount"];
        u.extend(ni(o));
        u.extend(["-b", m.cleartext.as_str()]);
        if let Err(e) = run("udisksctl", &u, None) {
            if !matches!(&e, Error::Tool { msg, .. } if msg.contains("not mounted")) {
                return Err(match e {
                    Error::Tool { msg, .. } if msg.contains("busy") => Error::Invalid("files in the workspace are still open (a terminal or another program); close them and lock again".into()),
                    e => e,
                });
            }
        }
        detach(&m.device, &m.cleartext, o)
    }

    /// Find an image that is already attached (after a crash or restart).
    pub fn find(image: &Path) -> Result<Option<Mounted>> {
        let canon = image.canonicalize()?;
        let out = run("losetup", &["-j", &canon.to_string_lossy()], None).unwrap_or_default();
        let Some(dev) = out.split(':').next().map(str::trim).filter(|d| d.starts_with("/dev/loop")).map(str::to_string) else { return Ok(None) };
        let tree = run("lsblk", &["-nrpo", "NAME,TYPE,MOUNTPOINT", &dev], None)?;
        for line in tree.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.get(1) == Some(&"crypt") {
                let mount = f.get(2).map(|m| PathBuf::from(m.replace("\\x20", " ")));
                if let Some(mount) = mount {
                    return Ok(Some(Mounted { image: canon, mount, device: dev, cleartext: f[0].to_string() }));
                }
            }
        }
        Ok(None)
    }
}

// ------------------------------------------------------------------ macOS

/// `hdiutil` command lines for encrypted APFS sparse bundles. Built and
/// unit-tested here; not run (no macOS in this build).
pub mod macos {
    use std::path::Path;

    pub fn create_args(image: &Path, size_gb: u64, label: &str) -> Vec<String> {
        ["create", "-size", &format!("{size_gb}g"), "-type", "SPARSEBUNDLE", "-fs", "APFS", "-encryption", "AES-256", "-stdinpass", "-volname", label, &image.to_string_lossy()].iter().map(|s| s.to_string()).collect()
    }

    pub fn attach_args(image: &Path, mountpoint: &Path) -> Vec<String> {
        ["attach", "-stdinpass", "-nobrowse", "-owners", "on", "-mountpoint", &mountpoint.to_string_lossy(), &image.to_string_lossy()].iter().map(|s| s.to_string()).collect()
    }

    pub fn detach_args(mountpoint: &Path) -> Vec<String> {
        vec!["detach".into(), mountpoint.to_string_lossy().into_owned()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_udisksctl_output() {
        assert_eq!(parse_after("Mapped file /tmp/a.img as /dev/loop3.\n", " as ").as_deref(), Some("/dev/loop3"));
        assert_eq!(parse_after("Unlocked /dev/loop3 as /dev/dm-1.", " as ").as_deref(), Some("/dev/dm-1"));
        assert_eq!(parse_after("Mounted /dev/dm-1 at /run/media/me/proj\n", " at ").as_deref(), Some("/run/media/me/proj"));
        assert_eq!(parse_after("nothing", " as "), None);
    }

    #[test]
    fn hdiutil_lines() {
        let c = macos::create_args(Path::new("/x/p.sparsebundle"), 20, "proj");
        assert!(c.windows(2).any(|w| w == ["-encryption", "AES-256"]) && c.contains(&"-stdinpass".to_string()));
        assert_eq!(macos::detach_args(Path::new("/Volumes/p")), ["detach", "/Volumes/p"]);
        assert!(macos::attach_args(Path::new("/x/p.sparsebundle"), Path::new("/tmp/m")).contains(&"-nobrowse".to_string()));
    }

    #[test]
    fn create_validates_before_touching_anything() {
        let d = tempfile::tempdir().unwrap();
        let o = Opts { allow_prompt: false };
        assert!(linux::create(&d.path().join("a.img"), 1 << 30, "short", "ok", &o).is_err());
        assert!(linux::create(&d.path().join("a.img"), 1 << 30, "long enough pass", "bad label!", &o).is_err());
        assert!(!d.path().join("a.img").exists());
    }

    /// Real LUKS round trip through udisks2. Needs udisks2, cryptsetup and a
    /// polkit policy that lets this user manage their own loop devices:
    /// `MN_TEST_UDISKS=1 cargo test -p mn-workspace -- --ignored`.
    #[test]
    #[ignore]
    fn luks_round_trip_through_udisks() {
        if std::env::var("MN_TEST_UDISKS").is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("ws.img");
        let o = Opts { allow_prompt: false };
        let label = format!("mnt{}", std::process::id() % 100000);
        let m = linux::create(&img, 128 << 20, "correct horse battery", &label, &o).unwrap();
        std::fs::write(m.mount.join("secret.md"), "inside the workspace").unwrap();
        linux::close(&m, &o).unwrap();
        assert!(!m.mount.join("secret.md").exists());
        assert!(!std::fs::read(&img).unwrap().windows(20).any(|w| w == b"inside the workspace"), "plaintext on disk");
        assert!(matches!(linux::open(&img, "wrong passphrase", &o), Err(Error::WrongPassphrase)));
        let m2 = linux::open(&img, "correct horse battery", &o).unwrap();
        assert_eq!(std::fs::read_to_string(m2.mount.join("secret.md")).unwrap(), "inside the workspace");
        assert_eq!(linux::find(&img).unwrap().map(|f| f.mount), Some(m2.mount.clone()));
        linux::close(&m2, &o).unwrap();
        assert_eq!(linux::find(&img).unwrap(), None);
    }
}
