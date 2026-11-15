//! Micro-VM key daemon (roadmap §3.13.3 mode 3, Phase 13).
//!
//! The vault's master key lives in a separate minimal VM. The host asks it
//! to seal, open and hash records over an authenticated channel and never
//! holds the key itself.
//!
//! - **VM:** QEMU with KVM (`microvm` machine with PCIe, falling back to
//!   `q35`), 160 MiB of RAM, one vCPU, no network, no disks.
//! - **Guest software:** the host's own kernel plus an initramfs this crate
//!   builds, holding only `mn-enclaved` as `/init`. The daemon is a static
//!   binary embedded in the app at build time.
//! - **Channel:** a virtio-serial port, exposed by QEMU as a Unix socket in
//!   a private (0700) runtime directory. Frames are authenticated with a
//!   per-boot session key and sequence numbers (`mn-enclave-proto`).
//! - **Hardening:** QEMU's seccomp sandbox when available.
//! - **Memory locking:** `-overcommit mem-lock=on` keeps guest memory out of
//!   swap when the memory-lock limit allows; [`Status::memory_locked`] says
//!   whether it did.
//!
//! **What this protects:** the master key is never in the app's memory, so
//! a crash dump, swap file or memory-reading bug in the app can't leak it.
//! Locking or stopping the VM destroys it.
//!
//! **What it doesn't protect:**
//! - The passphrase is still typed into the app and sent to the VM to
//!   unwrap the key.
//! - Software running as the same user while the vault is unlocked can ask
//!   the daemon to decrypt, or read the QEMU process's memory.
//! - TPM 2.0, Secure Enclave and StrongBox backends are not built.

use mn_enclave_proto::{read_frame, write_frame, Aead, Reply, Request};
use rand::RngCore;
use serde::Serialize;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The static guest daemon, built by `build.rs`.
pub static ENCLAVED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mn-enclaved"));

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("micro VM unavailable: {0}")]
    Unavailable(String),
    #[error("key daemon: {0}")]
    Daemon(String),
    #[error("wrong passphrase")]
    WrongPassphrase,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Config {
    pub qemu: PathBuf,
    pub kernel: PathBuf,
    pub memory_mib: u32,
    /// Parent of the private per-VM directory.
    pub runtime_dir: PathBuf,
}

impl Config {
    /// Find QEMU, a kernel and KVM. `MN_ENCLAVE_QEMU` and
    /// `MN_ENCLAVE_KERNEL` override the search.
    pub fn detect() -> Result<Config> {
        if ENCLAVED.is_empty() {
            return Err(Error::Unavailable("the key VM runs on Linux x86-64 hosts only".into()));
        }
        let qemu = std::env::var_os("MN_ENCLAVE_QEMU").map(PathBuf::from).or_else(|| which("qemu-system-x86_64")).ok_or_else(|| Error::Unavailable("qemu-system-x86_64 is not installed".into()))?;
        let kernel = match std::env::var_os("MN_ENCLAVE_KERNEL") {
            Some(k) => PathBuf::from(k),
            None => default_kernel().ok_or_else(|| Error::Unavailable("no readable kernel image: set MN_ENCLAVE_KERNEL to a bzImage with virtio-pci and virtio-console built in".into()))?,
        };
        if std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_err() {
            return Err(Error::Unavailable("/dev/kvm is not accessible (add yourself to the kvm group)".into()));
        }
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        Ok(Config { qemu, kernel, memory_mib: 160, runtime_dir })
    }
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
}

fn default_kernel() -> Option<PathBuf> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?.trim().to_string();
    [format!("/usr/lib/modules/{release}/vmlinuz"), format!("/lib/modules/{release}/vmlinuz"), format!("/boot/vmlinuz-{release}"), "/boot/vmlinuz".into()]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| std::fs::File::open(p).is_ok())
}

/// A cpio "newc" archive (the initramfs format).
pub fn cpio_newc(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ino = 1u32;
    let mut put = |name: &str, mode: u32, data: &[u8], out: &mut Vec<u8>| {
        let namez = format!("{name}\0");
        let hdr = format!(
            "070701{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}",
            ino, mode, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, namez.len(), 0
        );
        ino += 1;
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(namez.as_bytes());
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    };
    for (name, mode, data) in entries {
        put(name, *mode, data, &mut out);
    }
    put("TRAILER!!!", 0, &[], &mut out);
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub running: bool,
    pub unlocked: bool,
    pub requests: u64,
    pub uptime_ms: u64,
    pub boot_ms: u64,
    pub machine: String,
    pub memory_locked: bool,
    pub sandboxed: bool,
}

/// A running key VM.
pub struct Enclave {
    child: Child,
    stream: UnixStream,
    session: Zeroizing<Vec<u8>>,
    seq: u64,
    dir: PathBuf,
    boot_ms: u64,
    machine: String,
    memory_locked: bool,
    sandboxed: bool,
}

impl std::fmt::Debug for Enclave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enclave").field("machine", &self.machine).field("boot_ms", &self.boot_ms).finish()
    }
}

struct Attempt {
    machine: &'static str,
    mem_lock: bool,
}

impl Enclave {
    /// Boot the VM and bind the session (typically 1–3 s).
    pub fn start(cfg: &Config) -> Result<Enclave> {
        let mut tag = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut tag);
        let dir = cfg.runtime_dir.join(format!("mn-enclave-{}", tag.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let initrd = dir.join("initrd.cpio");
        std::fs::write(&initrd, cpio_newc(&[("dev", 0o040755, &[]), ("sys", 0o040755, &[]), ("proc", 0o040755, &[]), ("init", 0o100755, ENCLAVED)]))?;
        let sandbox = Command::new(&cfg.qemu).arg("-help").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with("-sandbox"))).unwrap_or(false);
        let attempts = [
            Attempt { machine: "microvm,pcie=on,rtc=on", mem_lock: true },
            Attempt { machine: "microvm,pcie=on,rtc=on", mem_lock: false },
            Attempt { machine: "q35", mem_lock: false },
        ];
        let mut last_err = String::new();
        for a in attempts {
            match Self::boot(cfg, &dir, &initrd, &a, sandbox) {
                Ok(e) => {
                    let _ = std::fs::remove_file(&initrd);
                    return Ok(e);
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        Err(Error::Unavailable(format!("the key VM did not start: {last_err}")))
    }

    fn boot(cfg: &Config, dir: &Path, initrd: &Path, a: &Attempt, sandbox: bool) -> Result<Enclave> {
        let sock = dir.join("key.sock");
        let log = dir.join("console.log");
        let _ = std::fs::remove_file(&sock);
        let t0 = Instant::now();
        let mut cmd = Command::new(&cfg.qemu);
        cmd.args(["-M", a.machine, "-enable-kvm", "-cpu", "host", "-smp", "1", "-m"])
            .arg(format!("{}M", cfg.memory_mib))
            .args(["-nodefaults", "-no-user-config", "-display", "none", "-no-reboot", "-nic", "none"])
            .arg("-kernel")
            .arg(&cfg.kernel)
            .arg("-initrd")
            .arg(initrd)
            .args(["-append", "console=ttyS0 quiet loglevel=3 panic=-1 rdinit=/init random.trust_cpu=on"])
            .arg("-serial")
            .arg(format!("file:{}", log.display()))
            .args(["-device", "virtio-serial-pci,id=vs"])
            .arg("-chardev")
            .arg(format!("socket,id=key,path={},server=on,wait=off", sock.display()))
            .args(["-device", "virtserialport,bus=vs.0,chardev=key,name=mn.key"]);
        if a.mem_lock {
            cmd.args(["-overcommit", "mem-lock=on"]);
        }
        if sandbox {
            cmd.args(["-sandbox", "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"]);
        }
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| Error::Unavailable(format!("{}: {e}", cfg.qemu.display())))?;
        let fail = |child: &mut Child, msg: String| -> Error {
            let _ = child.kill();
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut e, &mut err);
            }
            let _ = child.wait();
            let console = std::fs::read_to_string(dir.join("console.log")).unwrap_or_default();
            Error::Unavailable(format!("{msg} {} {}", err.trim(), console.lines().rev().take(3).collect::<Vec<_>>().join(" | ")).trim().to_string())
        };
        // Wait for QEMU's socket, then for the guest's Hello.
        let mut stream = None;
        while t0.elapsed() < Duration::from_secs(5) {
            if let Ok(Some(_)) = child.try_wait() {
                return Err(fail(&mut child, "QEMU exited:".into()));
            }
            if let Ok(s) = UnixStream::connect(&sock) {
                stream = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let Some(mut stream) = stream else { return Err(fail(&mut child, "no socket from QEMU".into())) };
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        match read_frame::<_, Reply>(&mut stream, None, 0) {
            Ok(Reply::Hello { version }) if version == mn_enclave_proto::VERSION => {}
            Ok(other) => return Err(fail(&mut child, format!("unexpected greeting {other:?}"))),
            Err(e) => return Err(fail(&mut child, format!("guest did not answer: {e}"))),
        }
        let mut session = Zeroizing::new(vec![0u8; 32]);
        rand::rngs::OsRng.fill_bytes(&mut session);
        write_frame(&mut stream, None, 0, &Request::Bind { session: session.to_vec() })?;
        match read_frame::<_, Reply>(&mut stream, Some(&session), 0) {
            Ok(Reply::Ok) => {}
            other => return Err(fail(&mut child, format!("bind failed: {other:?}"))),
        }
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        Ok(Enclave {
            child,
            stream,
            session,
            seq: 1,
            dir: dir.to_path_buf(),
            boot_ms: t0.elapsed().as_millis() as u64,
            machine: a.machine.split(',').next().unwrap_or("").to_string(),
            memory_locked: a.mem_lock,
            sandboxed: sandbox,
        })
    }

    fn call(&mut self, req: &Request) -> Result<Reply> {
        let seq = self.seq;
        write_frame(&mut self.stream, Some(&self.session), seq, req).map_err(|e| Error::Daemon(format!("send: {e}")))?;
        let r: Reply = read_frame(&mut self.stream, Some(&self.session), seq).map_err(|e| Error::Daemon(format!("receive: {e}")))?;
        self.seq += 1;
        if let Reply::Error { message } = &r {
            return Err(if message == "wrong passphrase" { Error::WrongPassphrase } else { Error::Daemon(message.clone()) });
        }
        Ok(r)
    }

    /// Generate a master key in the VM; returns it wrapped by `passphrase`.
    pub fn create_key(&mut self, aead: Aead, passphrase: &str, kdf_kib: u32, kdf_t: u32) -> Result<Vec<u8>> {
        match self.call(&Request::Create { aead, passphrase: passphrase.to_string(), kdf_kib, kdf_t })? {
            Reply::Wrapped { wrapped } => Ok(wrapped),
            r => Err(Error::Daemon(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn unlock(&mut self, wrapped: &[u8], passphrase: &str) -> Result<()> {
        self.call(&Request::Unlock { wrapped: wrapped.to_vec(), passphrase: passphrase.to_string() }).map(|_| ())
    }

    pub fn lock(&mut self) -> Result<()> {
        self.call(&Request::Lock).map(|_| ())
    }

    fn data(&mut self, req: Request) -> Result<Vec<u8>> {
        match self.call(&req)? {
            Reply::Data { data } => Ok(data),
            r => Err(Error::Daemon(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn seal(&mut self, aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        self.data(Request::Seal { aad: aad.to_vec(), data: data.to_vec() })
    }
    pub fn open(&mut self, aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        self.data(Request::Open { aad: aad.to_vec(), data: data.to_vec() })
    }
    pub fn chunk_id(&mut self, data: &[u8]) -> Result<[u8; 32]> {
        self.data(Request::ChunkId { data: data.to_vec() })?.try_into().map_err(|_| Error::Daemon("bad chunk id".into()))
    }

    pub fn status(&mut self) -> Result<Status> {
        match self.call(&Request::Status)? {
            Reply::Status { unlocked, requests, uptime_ms } => Ok(Status { running: true, unlocked, requests, uptime_ms, boot_ms: self.boot_ms, machine: self.machine.clone(), memory_locked: self.memory_locked, sandboxed: self.sandboxed }),
            r => Err(Error::Daemon(format!("unexpected reply {r:?}"))),
        }
    }

    /// Wipe the key and power the VM off.
    pub fn shutdown(mut self) {
        self.power_off();
    }

    /// Like [`shutdown`](Self::shutdown) for a shared handle.
    pub fn power_off(&mut self) {
        let _ = self.call(&Request::Shutdown);
        self.stop();
    }

    fn stop(&mut self) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// The guest console (boot messages), for diagnostics.
    pub fn console(&self) -> String {
        std::fs::read_to_string(self.dir.join("console.log")).unwrap_or_default()
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Enclave {
    fn drop(&mut self) {
        let _ = self.stream.flush();
        self.stop();
    }
}

/// [`mn_projvault::crypto::KeyService`] backed by the key VM.
pub struct EnclaveKeys(pub std::sync::Arc<std::sync::Mutex<Enclave>>);

fn pv(e: Error) -> mn_projvault::Error {
    match e {
        Error::WrongPassphrase => mn_projvault::Error::WrongPassphrase,
        e => mn_projvault::Error::Corrupt(e.to_string()),
    }
}

impl mn_projvault::crypto::KeyService for EnclaveKeys {
    fn seal(&mut self, aad: &[u8], pt: &[u8]) -> mn_projvault::Result<Vec<u8>> {
        self.0.lock().unwrap().seal(aad, pt).map_err(pv)
    }
    fn open(&mut self, aad: &[u8], sealed: &[u8]) -> mn_projvault::Result<Vec<u8>> {
        self.0.lock().unwrap().open(aad, sealed).map_err(pv)
    }
    fn chunk_id(&mut self, data: &[u8]) -> mn_projvault::Result<[u8; 32]> {
        self.0.lock().unwrap().chunk_id(data).map_err(pv)
    }
}

pub fn aead_of(k: mn_projvault::crypto::AeadKind) -> Aead {
    match k {
        mn_projvault::crypto::AeadKind::ChaCha20Poly1305 => Aead::ChaCha20Poly1305,
        mn_projvault::crypto::AeadKind::Aes256Gcm => Aead::Aes256Gcm,
    }
}

#[cfg(test)]
mod tests;
