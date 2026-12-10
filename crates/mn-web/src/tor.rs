//! The app's own Tor (ADR 0027 §3): the official Tor Expert Bundle, checked
//! against the release's published SHA-256, run as a child process with its
//! own torrc. No root, no system service.

use crate::route::{proxy_up, TorProvider, WebSettings};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

pub const TOR_VERSION: &str = "16.0.1";
pub const MANAGED_SOCKS: &str = "127.0.0.1:19050";
const BASE: &str = "https://dist.torproject.org/torbrowser";

/// (platform suffix, SHA-256) of the pinned bundles, from sha256sums-signed-build.txt.
const PINNED: &[(&str, &str)] = &[("linux-x86_64", "7039cb16060ab22e669852e55774d894b55f25ea8bd0ab7194d3478429a58725")];

pub fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("linux", "x86") => Some("linux-i686"),
        ("macos", "aarch64") => Some("macos-aarch64"),
        ("macos", "x86_64") => Some("macos-x86_64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        _ => None,
    }
}

pub fn bundle_dir(web_dir: &Path) -> PathBuf {
    web_dir.join("tor").join(TOR_VERSION)
}

pub fn tor_binary(web_dir: &Path) -> PathBuf {
    bundle_dir(web_dir).join("tor").join(if cfg!(windows) { "tor.exe" } else { "tor" })
}

pub fn installed(web_dir: &Path) -> bool {
    tor_binary(web_dir).is_file()
}

/// The torrc for the managed instance: client only, SOCKS on loopback, no control port.
pub fn torrc(web_dir: &Path) -> String {
    let b = bundle_dir(web_dir);
    let data = web_dir.join("tor").join("data");
    format!(
        "SocksPort {MANAGED_SOCKS}\nDataDirectory {}\nClientOnly 1\nAvoidDiskWrites 1\nGeoIPFile {}\nGeoIPv6File {}\nLog notice stdout\n",
        data.display(),
        b.join("data").join("geoip").display(),
        b.join("data").join("geoip6").display()
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Download, verify and unpack the bundle. `on_line` gets human-readable progress.
pub async fn install(web_dir: &Path, on_line: &(dyn Fn(String) + Send + Sync)) -> Result<PathBuf, String> {
    let plat = platform().ok_or("the Tor Expert Bundle is not published for this platform")?;
    let asset = format!("tor-expert-bundle-{plat}-{TOR_VERSION}.tar.gz");
    let client = crate::route::client(&crate::route::Resolved::Direct, std::time::Duration::from_secs(600))?;
    let expected = match PINNED.iter().find(|(p, _)| *p == plat) {
        Some((_, h)) => h.to_string(),
        None => {
            let sums = client.get(format!("{BASE}/{TOR_VERSION}/sha256sums-signed-build.txt")).send().await.map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
            sums.lines().find(|l| l.ends_with(&asset)).and_then(|l| l.split_whitespace().next()).map(str::to_string).ok_or(format!("{asset} is not in the release checksums"))?
        }
    };
    on_line(format!("downloading {asset} from dist.torproject.org"));
    let resp = client.get(format!("{BASE}/{TOR_VERSION}/{asset}")).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("{asset}: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    let got = sha256_hex(&bytes);
    if got != expected {
        return Err(format!("checksum mismatch for {asset}: expected {expected}, got {got}"));
    }
    on_line(format!("verified SHA-256 {got}"));
    let dest = bundle_dir(web_dir);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]));
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!("unsafe path in archive: {}", path.display()));
        }
        let out = dest.join(&path);
        if entry.header().entry_type().is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        if entry.header().entry_type().is_symlink() {
            continue;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        std::fs::write(&out, &buf).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o755));
        }
    }
    if !installed(web_dir) {
        return Err("the bundle did not contain tor/tor".into());
    }
    on_line(format!("installed Tor {TOR_VERSION} in {}", dest.display()));
    Ok(dest)
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct TorStatus {
    pub installed: bool,
    pub running: bool,
    pub bootstrap: u8,
    pub last_line: String,
    /// The SOCKS address in use, whichever provider supplies it.
    pub socks: Option<String>,
    pub provider: String,
}

/// The managed Tor process.
#[derive(Default)]
pub struct ManagedTor {
    child: Mutex<Option<Child>>,
    state: Arc<Mutex<(u8, String)>>,
}

impl ManagedTor {
    pub fn running(&self) -> bool {
        self.child.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    pub fn bootstrap(&self) -> (u8, String) {
        self.state.lock().unwrap().clone()
    }

    pub fn start(&self, web_dir: &Path) -> Result<(), String> {
        if self.running() {
            return Ok(());
        }
        if !installed(web_dir) {
            return Err("install Tor first".into());
        }
        let data = web_dir.join("tor").join("data");
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700));
        }
        let rc = web_dir.join("tor").join("torrc");
        std::fs::write(&rc, torrc(web_dir)).map_err(|e| e.to_string())?;
        let bin = tor_binary(web_dir);
        let libdir = bin.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut cmd = Command::new(&bin);
        cmd.arg("-f").arg(&rc).env("LD_LIBRARY_PATH", &libdir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("cannot start Tor: {e}"))?;
        *self.state.lock().unwrap() = (0, "starting".into());
        let out = child.stdout.take();
        let st = self.state.clone();
        std::thread::spawn(move || {
            let Some(out) = out else { return };
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let mut g = st.lock().unwrap();
                if let Some(i) = line.find("Bootstrapped ") {
                    if let Some(p) = line[i + 13..].split('%').next().and_then(|n| n.trim().parse::<u8>().ok()) {
                        g.0 = p;
                    }
                }
                g.1 = line.split("] ").last().unwrap_or(&line).chars().take(200).collect();
            }
        });
        *self.child.lock().unwrap() = Some(child);
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        *self.state.lock().unwrap() = (0, "stopped".into());
    }
}

impl Drop for ManagedTor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Which Tor SOCKS address to use right now (None: no Tor available).
pub fn socks_for(s: &WebSettings, managed: &ManagedTor) -> (Option<String>, String) {
    let managed_ok = managed.running() && managed.bootstrap().0 >= 100;
    let pick = |addr: &str| proxy_up(addr).then(|| addr.to_string());
    match s.tor_provider {
        TorProvider::Managed => (managed_ok.then(|| MANAGED_SOCKS.to_string()), "app".into()),
        TorProvider::System => (pick("127.0.0.1:9050"), "system tor".into()),
        TorProvider::Browser => (pick("127.0.0.1:9150"), "Tor Browser".into()),
        TorProvider::Custom => (pick(s.tor_custom.trim()), "custom".into()),
        TorProvider::Auto => {
            if managed_ok {
                (Some(MANAGED_SOCKS.into()), "app".into())
            } else if let Some(a) = pick("127.0.0.1:9050") {
                (Some(a), "system tor".into())
            } else if let Some(a) = pick("127.0.0.1:9150") {
                (Some(a), "Tor Browser".into())
            } else {
                (None, "none".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torrc_is_client_only_on_loopback() {
        let rc = torrc(Path::new("/data/web"));
        assert!(rc.contains("SocksPort 127.0.0.1:19050"));
        assert!(rc.contains("ClientOnly 1"));
        assert!(!rc.contains("ControlPort"));
        assert!(rc.contains("/data/web/tor/data"));
    }

    #[test]
    fn provider_choice_without_tor() {
        let s = WebSettings::default();
        let m = ManagedTor::default();
        // Nothing listens on 9050/9150 in the test environment (or something does; then it is picked).
        let (addr, who) = socks_for(&s, &m);
        assert!(addr.is_none() || who == "system tor" || who == "Tor Browser");
        let s2 = WebSettings { tor_provider: TorProvider::Managed, ..Default::default() };
        assert_eq!(socks_for(&s2, &m).0, None);
    }
}
