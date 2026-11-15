//! Remote Lab: SSH terminal, SFTP browser, batch transfers and port
//! forwarding (roadmap §3.11, Phase 6), on `russh`.
//!
//! Host keys are verified against the app's own known-hosts file. A new
//! host is refused until the caller accepts its fingerprint; a changed key
//! is always refused.

use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("ssh: {0}")]
    Ssh(#[from] russh::Error),
    #[error("sftp: {0}")]
    Sftp(#[from] russh_sftp::client::error::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown host {host}; fingerprint {fingerprint}")]
    UnknownHost { host: String, fingerprint: String },
    #[error("HOST KEY CHANGED for {host}: expected {expected}, got {got}. Refusing to connect.")]
    HostKeyChanged { host: String, expected: String, got: String },
    #[error("authentication failed for {0}")]
    AuthFailed(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, RemoteError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
}

fn default_port() -> u16 {
    22
}

pub enum Auth {
    Key(Box<PrivateKey>),
    Password(String),
}

// ---------------------------------------------------------------- known hosts

/// `host:port algorithm base64` per line, in the app's data directory.
pub struct KnownHosts {
    path: PathBuf,
}

impl KnownHosts {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        KnownHosts { path: path.into() }
    }

    fn entry(host: &str, port: u16) -> String {
        format!("{host}:{port}")
    }

    pub fn lookup(&self, host: &str, port: u16) -> Option<PublicKey> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let want = Self::entry(host, port);
        text.lines().find_map(|l| {
            let (h, key) = l.split_once(' ')?;
            if h == want { PublicKey::from_openssh(key.trim()).ok() } else { None }
        })
    }

    pub fn add(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        let want = Self::entry(host, port);
        let mut lines: Vec<String> = std::fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter(|l| l.split_once(' ').is_none_or(|(h, _)| h != want))
            .map(String::from)
            .collect();
        lines.push(format!("{want} {}", key.to_openssh().map_err(|e| RemoteError::Invalid(e.to_string()))?));
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&self.path, lines.join("\n") + "\n")?;
        Ok(())
    }

    pub fn remove(&self, host: &str, port: u16) -> Result<()> {
        let want = Self::entry(host, port);
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let kept: Vec<&str> = text.lines().filter(|l| l.split_once(' ').is_none_or(|(h, _)| h != want)).collect();
        std::fs::write(&self.path, if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" })?;
        Ok(())
    }
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostCheck {
    Known,
    /// Accepted on first use (only when the caller allowed it).
    Added,
    Unknown(String),
    Changed { expected: String, got: String },
}

struct Handler {
    host: String,
    port: u16,
    known: Option<PublicKey>,
    /// Fingerprint the caller already accepted for an unknown host.
    accept: Option<String>,
    seen: Arc<Mutex<Option<(PublicKey, HostCheck)>>>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let key = match server {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        let fp = fingerprint(&key);
        let check = match &self.known {
            Some(k) if k.key_data() == key.key_data() => HostCheck::Known,
            Some(k) => HostCheck::Changed { expected: fingerprint(k), got: fp },
            None if self.accept.as_deref() == Some(fp.as_str()) => HostCheck::Added,
            None => HostCheck::Unknown(fp),
        };
        let ok = matches!(check, HostCheck::Known | HostCheck::Added);
        let _ = (&self.host, self.port);
        *self.seen.lock().unwrap() = Some((key, check));
        Ok(ok)
    }
}

// ---------------------------------------------------------------- client

pub struct Client {
    handle: Handle<Handler>,
    pub profile: HostProfile,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<u32>,
}

impl Client {
    /// Connect and authenticate. `accept_fingerprint` lets a first-time host
    /// through when it matches what the user was shown.
    pub async fn connect(profile: &HostProfile, auth: Auth, known: &KnownHosts, accept_fingerprint: Option<&str>) -> Result<Self> {
        if profile.host.trim().is_empty() || profile.user.trim().is_empty() {
            return Err(RemoteError::Invalid("host and user are required".into()));
        }
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(3600)),
            keepalive_interval: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let seen = Arc::new(Mutex::new(None));
        let handler = Handler {
            host: profile.host.clone(),
            port: profile.port,
            known: known.lookup(&profile.host, profile.port),
            accept: accept_fingerprint.map(String::from),
            seen: seen.clone(),
        };
        let res = tokio::time::timeout(
            Duration::from_secs(15),
            client::connect(config, (profile.host.as_str(), profile.port), handler),
        )
        .await
        .map_err(|_| RemoteError::Invalid(format!("timed out connecting to {}:{}", profile.host, profile.port)))?;
        let host = format!("{}:{}", profile.host, profile.port);
        let mut handle = match res {
            Ok(h) => h,
            Err(e) => {
                return Err(match seen.lock().unwrap().take() {
                    Some((_, HostCheck::Unknown(fp))) => RemoteError::UnknownHost { host, fingerprint: fp },
                    Some((_, HostCheck::Changed { expected, got })) => RemoteError::HostKeyChanged { host, expected, got },
                    _ => e.into(),
                })
            }
        };
        if let Some((key, HostCheck::Added)) = seen.lock().unwrap().take() {
            known.add(&profile.host, profile.port, &key)?;
        }
        let ok = match auth {
            Auth::Key(k) => {
                let hash = handle.best_supported_rsa_hash().await?.flatten();
                handle.authenticate_publickey(&profile.user, PrivateKeyWithHashAlg::new(Arc::new(*k), hash)).await?.success()
            }
            Auth::Password(p) => handle.authenticate_password(&profile.user, p).await?.success(),
        };
        if !ok {
            return Err(RemoteError::AuthFailed(format!("{}@{host}", profile.user)));
        }
        Ok(Client { handle, profile: profile.clone() })
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub async fn exec(&self, command: &str) -> Result<ExecOutput> {
        let mut ch = self.handle.channel_open_session().await?;
        ch.exec(true, command).await?;
        let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                _ => {}
            }
        }
        Ok(ExecOutput { stdout: String::from_utf8_lossy(&out).into(), stderr: String::from_utf8_lossy(&err).into(), code })
    }

    /// Interactive shell with a PTY. Output is delivered to `on_output`;
    /// `None` signals the shell ended.
    pub async fn shell(&self, cols: u32, rows: u32, on_output: impl Fn(Option<Vec<u8>>) + Send + 'static) -> Result<Shell> {
        let ch = self.handle.channel_open_session().await?;
        ch.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[]).await?;
        ch.request_shell(false).await?;
        let (mut read, write) = ch.split();
        let reader = tokio::spawn(async move {
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => on_output(Some(data.to_vec())),
                    ChannelMsg::ExtendedData { data, .. } => on_output(Some(data.to_vec())),
                    ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => {}
                }
            }
            on_output(None);
        });
        Ok(Shell { write: tokio::sync::Mutex::new(write), reader })
    }

    pub async fn sftp(&self) -> Result<Sftp> {
        let ch = self.handle.channel_open_session().await?;
        ch.request_subsystem(true, "sftp").await?;
        Ok(Sftp { s: SftpSession::new(ch.into_stream()).await? })
    }

    /// Listen on 127.0.0.1:`local_port` (0 picks a free port) and forward
    /// each connection to `remote_host:remote_port` from the server side.
    pub async fn forward_local(self: &Arc<Self>, local_port: u16, remote_host: &str, remote_port: u16) -> Result<Forward> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", local_port)).await?;
        let port = listener.local_addr()?.port();
        let me = self.clone();
        let rh = remote_host.to_string();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, peer)) = listener.accept().await else { break };
                let me = me.clone();
                let rh = rh.clone();
                tokio::spawn(async move {
                    if let Ok(ch) = me
                        .handle
                        .channel_open_direct_tcpip(rh, remote_port as u32, peer.ip().to_string(), peer.port() as u32)
                        .await
                    {
                        let mut stream = ch.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                    }
                });
            }
        });
        Ok(Forward { local_port: port, task })
    }

    pub async fn disconnect(&self) {
        let _ = self.handle.disconnect(Disconnect::ByApplication, "bye", "en").await;
    }
}

pub struct Shell {
    write: tokio::sync::Mutex<russh::ChannelWriteHalf<client::Msg>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Shell {
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        self.write.lock().await.data(data).await?;
        Ok(())
    }

    pub async fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.write.lock().await.window_change(cols, rows, 0, 0).await?;
        Ok(())
    }

    pub async fn close(&self) {
        let w = self.write.lock().await;
        let _ = w.eof().await;
        let _ = w.close().await;
        self.reader.abort();
    }
}

pub struct Forward {
    pub local_port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Forward {
    pub fn stop(&self) {
        self.task.abort();
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ---------------------------------------------------------------- sftp

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub mtime: Option<u32>,
    pub mode: Option<u32>,
}

pub struct Sftp {
    s: SftpSession,
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

const CHUNK: usize = 32 * 1024;

impl Sftp {
    pub async fn home(&self) -> Result<String> {
        Ok(self.s.canonicalize(".").await?)
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let mut out: Vec<RemoteEntry> = self
            .s
            .read_dir(dir)
            .await?
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| {
                let m = e.metadata();
                RemoteEntry {
                    path: join(dir, &e.file_name()),
                    name: e.file_name(),
                    is_dir: m.is_dir(),
                    is_symlink: m.is_symlink(),
                    size: m.size.unwrap_or(0),
                    mtime: m.mtime,
                    mode: m.permissions,
                }
            })
            .collect();
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    pub async fn read(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        let size = self.s.metadata(path).await?.size.unwrap_or(0);
        if size > max {
            return Err(RemoteError::Invalid(format!("{path} is {size} bytes, over the {max}-byte limit")));
        }
        Ok(self.s.read(path).await?)
    }

    /// Write to a temp name, then rename over the target, so a dropped
    /// connection never leaves a half-written config file.
    pub async fn write_atomic(&self, path: &str, data: &[u8]) -> Result<()> {
        let tmp = format!("{path}.mn-tmp");
        let mut f = self.s.create(&tmp).await?;
        f.write_all(data).await?;
        f.shutdown().await?;
        if self.s.try_exists(path).await? {
            // SFTP v3 rename fails if the target exists.
            let mode = self.s.metadata(path).await.ok().and_then(|m| m.permissions);
            self.s.remove_file(path).await?;
            self.s.rename(&tmp, path).await?;
            if let Some(mode) = mode {
                let mut m = self.s.metadata(path).await?;
                m.permissions = Some(mode);
                let _ = self.s.set_metadata(path, m).await;
            }
        } else {
            self.s.rename(&tmp, path).await?;
        }
        Ok(())
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        Ok(self.s.create_dir(path).await?)
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        if self.s.metadata(path).await?.is_dir() {
            Ok(self.s.remove_dir(path).await?)
        } else {
            Ok(self.s.remove_file(path).await?)
        }
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        Ok(self.s.rename(from, to).await?)
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        Ok(self.s.try_exists(path).await?)
    }

    pub async fn size(&self, path: &str) -> Result<Option<u64>> {
        if !self.s.try_exists(path).await? {
            return Ok(None);
        }
        Ok(self.s.metadata(path).await?.size)
    }

    async fn set_mode(&self, path: &str, mode: u32) -> Result<()> {
        let mut m = self.s.metadata(path).await?;
        m.permissions = Some(mode);
        self.s.set_metadata(path, m).await?;
        Ok(())
    }

    /// Install a public key in `authorized_keys` (like `ssh-copy-id`), via
    /// SFTP so no remote shell command is built from user input. Returns
    /// false if the key was already present.
    pub async fn copy_id(&self, public_line: &str, authorized_keys: Option<&str>) -> Result<bool> {
        let line = public_line.trim();
        let mut parts = line.split_whitespace();
        let (Some(alg), Some(b64)) = (parts.next(), parts.next()) else {
            return Err(RemoteError::Invalid("not an OpenSSH public key line".into()));
        };
        if line.contains('\n') || !alg.starts_with("ssh-") && !alg.starts_with("ecdsa-") {
            return Err(RemoteError::Invalid("not an OpenSSH public key line".into()));
        }
        let path = match authorized_keys {
            Some(p) => p.to_string(),
            None => {
                let home = self.home().await?;
                let dir = join(&home, ".ssh");
                if !self.s.try_exists(&dir).await? {
                    self.s.create_dir(&dir).await?;
                    self.set_mode(&dir, 0o700).await?;
                }
                join(&dir, "authorized_keys")
            }
        };
        let existing = if self.s.try_exists(&path).await? { String::from_utf8_lossy(&self.s.read(&path).await?).into_owned() } else { String::new() };
        if existing.lines().any(|l| l.split_whitespace().nth(1) == Some(b64)) {
            return Ok(false);
        }
        let mut text = existing;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
        self.write_atomic(&path, text.as_bytes()).await?;
        self.set_mode(&path, 0o600).await?;
        Ok(true)
    }

    async fn upload(&self, local: &Path, remote: &str, offset: u64, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<u64> {
        let mut src = tokio::fs::File::open(local).await?;
        let total = src.metadata().await?.len();
        let mut dst = if offset > 0 {
            let mut f = self.s.open_with_flags(remote, OpenFlags::WRITE).await?;
            f.seek(std::io::SeekFrom::Start(offset)).await?;
            src.seek(std::io::SeekFrom::Start(offset)).await?;
            f
        } else {
            self.s.create(remote).await?
        };
        let mut done = offset;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(done, total);
        }
        dst.shutdown().await?;
        Ok(done)
    }

    async fn download(&self, remote: &str, local: &Path, offset: u64, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<u64> {
        let mut src = self.s.open(remote).await?;
        let total = src.metadata().await?.size.unwrap_or(0);
        if let Some(d) = local.parent() {
            tokio::fs::create_dir_all(d).await?;
        }
        let mut dst = if offset > 0 {
            src.seek(std::io::SeekFrom::Start(offset)).await?;
            tokio::fs::OpenOptions::new().append(true).open(local).await?
        } else {
            tokio::fs::File::create(local).await?
        };
        let mut done = offset;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(done, total);
        }
        dst.flush().await?;
        Ok(done)
    }
}

// ---------------------------------------------------------------- transfers

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "dir", rename_all = "snake_case")]
pub enum TransferJob {
    Upload { local: PathBuf, remote: String },
    Download { remote: String, local: PathBuf },
}

/// What to do when the destination already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conflict {
    Overwrite,
    Skip,
    /// Continue a partial transfer when the destination is a shorter prefix.
    Resume,
    /// Keep both: write to `name (1).ext`.
    Rename,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TransferEvent {
    Progress { index: usize, done: u64, total: u64 },
    Done { index: usize, bytes: u64, resumed_from: u64, dest: String },
    Skipped { index: usize, reason: String },
    Failed { index: usize, error: String },
}

fn renamed(path: &str, n: usize) -> String {
    let (stem, ext) = match path.rsplit_once('.') {
        Some((s, e)) if !s.ends_with('/') && !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (path.to_string(), String::new()),
    };
    format!("{stem} ({n}){ext}")
}

impl Sftp {
    /// Run jobs in order. A failed job is reported and the queue continues.
    pub async fn run_queue(&self, jobs: &[TransferJob], conflict: Conflict, on: impl Fn(TransferEvent) + Sync) {
        for (index, job) in jobs.iter().enumerate() {
            let r = self.run_job(index, job, conflict, &on).await;
            if let Err(e) = r {
                on(TransferEvent::Failed { index, error: e.to_string() });
            }
        }
    }

    async fn run_job(&self, index: usize, job: &TransferJob, conflict: Conflict, on: &(impl Fn(TransferEvent) + Sync)) -> Result<()> {
        let progress = |done, total| on(TransferEvent::Progress { index, done, total });
        match job {
            TransferJob::Upload { local, remote } => {
                let src_len = tokio::fs::metadata(local).await?.len();
                let mut dest = remote.clone();
                let mut offset = 0;
                if let Some(existing) = self.size(remote).await? {
                    match conflict {
                        Conflict::Skip => {
                            on(TransferEvent::Skipped { index, reason: "exists".into() });
                            return Ok(());
                        }
                        Conflict::Overwrite => {}
                        Conflict::Resume if existing < src_len => offset = existing,
                        Conflict::Resume => {
                            on(TransferEvent::Skipped { index, reason: "already complete".into() });
                            return Ok(());
                        }
                        Conflict::Rename => {
                            let mut n = 1;
                            while self.exists(&renamed(remote, n)).await? {
                                n += 1;
                            }
                            dest = renamed(remote, n);
                        }
                    }
                }
                let bytes = self.upload(local, &dest, offset, &progress).await?;
                on(TransferEvent::Done { index, bytes, resumed_from: offset, dest });
            }
            TransferJob::Download { remote, local } => {
                let src_len = self.size(remote).await?.ok_or_else(|| RemoteError::Invalid(format!("{remote} not found")))?;
                let mut dest = local.clone();
                let mut offset = 0;
                if let Ok(m) = tokio::fs::metadata(local).await {
                    let existing = m.len();
                    match conflict {
                        Conflict::Skip => {
                            on(TransferEvent::Skipped { index, reason: "exists".into() });
                            return Ok(());
                        }
                        Conflict::Overwrite => {}
                        Conflict::Resume if existing < src_len => offset = existing,
                        Conflict::Resume => {
                            on(TransferEvent::Skipped { index, reason: "already complete".into() });
                            return Ok(());
                        }
                        Conflict::Rename => {
                            let s = local.to_string_lossy().into_owned();
                            let mut n = 1;
                            while Path::new(&renamed(&s, n)).exists() {
                                n += 1;
                            }
                            dest = PathBuf::from(renamed(&s, n));
                        }
                    }
                }
                let bytes = self.download(remote, &dest, offset, &progress).await?;
                on(TransferEvent::Done { index, bytes, resumed_from: offset, dest: dest.to_string_lossy().into() });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_paths() {
        assert_eq!(renamed("/a/b.txt", 1), "/a/b (1).txt");
        assert_eq!(renamed("/a/b", 2), "/a/b (2)");
        assert_eq!(renamed("/a/.bashrc", 1), "/a/.bashrc (1)");
    }

    #[test]
    fn known_hosts_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(d.path().join("known_hosts"));
        let k = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        assert!(kh.lookup("h", 22).is_none());
        kh.add("h", 22, k.public_key()).unwrap();
        kh.add("h", 2222, k.public_key()).unwrap();
        assert_eq!(kh.lookup("h", 22).unwrap().key_data(), k.public_key().key_data());
        kh.remove("h", 22).unwrap();
        assert!(kh.lookup("h", 22).is_none());
        assert!(kh.lookup("h", 2222).is_some());
    }
}
