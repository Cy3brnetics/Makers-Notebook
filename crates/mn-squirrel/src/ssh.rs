//! SSH access to a remote engine, on `russh` with the app's known-hosts
//! file from `mn-remote` (an unknown host is refused until the user accepts
//! its fingerprint; a changed key is always refused).
//!
//! Transports, in order of preference:
//! 1. `direct-streamlocal@openssh.com` channel to the remote engine socket
//!    (`/var/run/docker.sock` by default) — the HTTP API rides the channel.
//! 2. `docker system dial-stdio` over an exec channel (fixed argv; it is how
//!    the docker CLI's own `ssh://` hosts work) when the server forbids
//!    stream-local forwarding.
//!
//! Compose and other CLI work runs as an exec channel with a fixed argv,
//! every element validated and POSIX-quoted (SSH exec always passes through
//! the remote login shell; there is no way around that, so nothing
//! unvalidated is ever put in the line).

use crate::error::{Result, SquirrelError};
use crate::http::BoxIo;
use crate::transport::{DialFuture, Dialer};
use crate::validate::sh_join;
use mn_remote::{fingerprint, Auth, HostProfile, KnownHosts};
use russh::client::{self, Handle};
use russh::keys::{PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::ChannelMsg;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostCheck {
    Known,
    Added,
    Unknown(String),
    Changed { expected: String, got: String },
}

struct Handler {
    known: Option<PublicKey>,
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
        *self.seen.lock().unwrap() = Some((key, check));
        Ok(ok)
    }
}

/// Why a connection did not happen, in a form the UI can act on.
#[derive(Debug)]
pub enum ConnectError {
    UnknownHost { fingerprint: String },
    HostKeyChanged { expected: String, got: String },
    Other(SquirrelError),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::UnknownHost { fingerprint } => write!(f, "unknown host key {fingerprint}; confirm the fingerprint to connect"),
            ConnectError::HostKeyChanged { expected, got } => write!(f, "HOST KEY CHANGED: expected {expected}, got {got}. Refusing to connect."),
            ConnectError::Other(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ExecOutput {
    pub code: Option<u32>,
    pub stdout: String,
    pub stderr: String,
}

pub struct SshLink {
    handle: Handle<Handler>,
    pub profile: HostProfile,
}

const EXEC_CAP: usize = 16 << 20;

impl SshLink {
    pub async fn connect(profile: &HostProfile, auth: Auth, known: &KnownHosts, accept_fingerprint: Option<&str>) -> std::result::Result<SshLink, ConnectError> {
        let other = |e: String| ConnectError::Other(SquirrelError::Ssh(e));
        if profile.host.trim().is_empty() || profile.user.trim().is_empty() {
            return Err(other("host and user are required".into()));
        }
        let config = Arc::new(client::Config { inactivity_timeout: Some(Duration::from_secs(3600)), keepalive_interval: Some(Duration::from_secs(30)), ..Default::default() });
        let seen = Arc::new(Mutex::new(None));
        let handler = Handler { known: known.lookup(&profile.host, profile.port), accept: accept_fingerprint.map(String::from), seen: seen.clone() };
        let res = tokio::time::timeout(Duration::from_secs(15), client::connect(config, (profile.host.as_str(), profile.port), handler))
            .await
            .map_err(|_| ConnectError::Other(SquirrelError::Timeout(format!("connecting to {}:{}", profile.host, profile.port))))?;
        let mut handle = match res {
            Ok(h) => h,
            Err(e) => {
                return Err(match seen.lock().unwrap().take() {
                    Some((_, HostCheck::Unknown(fingerprint))) => ConnectError::UnknownHost { fingerprint },
                    Some((_, HostCheck::Changed { expected, got })) => ConnectError::HostKeyChanged { expected, got },
                    _ => other(e.to_string()),
                })
            }
        };
        if let Some((key, HostCheck::Added)) = seen.lock().unwrap().take() {
            known.add(&profile.host, profile.port, &key).map_err(|e| other(e.to_string()))?;
        }
        let ok = match auth {
            Auth::Key(k) => {
                let hash = handle.best_supported_rsa_hash().await.map_err(|e| other(e.to_string()))?.flatten();
                handle.authenticate_publickey(&profile.user, PrivateKeyWithHashAlg::new(Arc::new(*k), hash)).await.map_err(|e| other(e.to_string()))?.success()
            }
            Auth::Password(p) => handle.authenticate_password(&profile.user, p).await.map_err(|e| other(e.to_string()))?.success(),
        };
        if !ok {
            return Err(other(format!("authentication failed for {}@{}:{}", profile.user, profile.host, profile.port)));
        }
        Ok(SshLink { handle, profile: profile.clone() })
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.profile.user, self.profile.host, self.profile.port)
    }

    /// A `direct-streamlocal@openssh.com` channel to a unix socket on the server.
    pub async fn open_streamlocal(&self, socket: &str) -> Result<BoxIo> {
        let ch = tokio::time::timeout(Duration::from_secs(10), self.handle.channel_open_direct_streamlocal(socket))
            .await
            .map_err(|_| SquirrelError::Timeout("opening an ssh stream-local channel".into()))?
            .map_err(|e| SquirrelError::Ssh(format!("stream-local channel to {socket}: {e}")))?;
        Ok(Box::new(ch.into_stream()))
    }

    /// An exec channel whose stdin/stdout are the byte stream (stderr dropped).
    pub async fn open_exec_stream(&self, argv: &[String]) -> Result<BoxIo> {
        let line = sh_join(argv)?;
        let ch = self.handle.channel_open_session().await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
        ch.exec(true, line).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
        Ok(Box::new(ch.into_stream()))
    }

    /// Run a fixed argv and collect its output (capped) with a deadline.
    pub async fn exec(&self, argv: &[String], timeout: Duration) -> Result<ExecOutput> {
        self.exec_lines(argv, timeout, |_, _| {}).await
    }

    /// Run a fixed argv; `on_line(is_stderr, line)` for each output line.
    pub async fn exec_lines(&self, argv: &[String], timeout: Duration, on_line: impl Fn(bool, &str) + Send) -> Result<ExecOutput> {
        let line = sh_join(argv)?;
        let fut = async {
            let mut ch = self.handle.channel_open_session().await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
            ch.exec(true, line).await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
            let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
            let (mut po, mut pe) = (Vec::new(), Vec::new());
            while let Some(msg) = ch.wait().await {
                let (is_err, data) = match msg {
                    ChannelMsg::Data { data } => (false, data.to_vec()),
                    ChannelMsg::ExtendedData { data, ext: 1 } => (true, data.to_vec()),
                    ChannelMsg::ExitStatus { exit_status } => {
                        code = Some(exit_status);
                        continue;
                    }
                    _ => continue,
                };
                let (all, part) = if is_err { (&mut err, &mut pe) } else { (&mut out, &mut po) };
                if all.len() + data.len() <= EXEC_CAP {
                    all.extend_from_slice(&data);
                }
                part.extend_from_slice(&data);
                while let Some(p) = part.iter().position(|b| *b == b'\n') {
                    let l: Vec<u8> = part.drain(..=p).collect();
                    on_line(is_err, String::from_utf8_lossy(&l).trim_end());
                }
            }
            for (is_err, part) in [(false, po), (true, pe)] {
                if !part.is_empty() {
                    on_line(is_err, String::from_utf8_lossy(&part).trim_end());
                }
            }
            Ok(ExecOutput { code, stdout: String::from_utf8_lossy(&out).into_owned(), stderr: String::from_utf8_lossy(&err).into_owned() })
        };
        tokio::time::timeout(timeout, fut).await.map_err(|_| SquirrelError::Timeout(format!("remote command {}", argv.join(" "))))?
    }

    pub async fn sftp(&self) -> Result<russh_sftp::client::SftpSession> {
        let ch = self.handle.channel_open_session().await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
        ch.request_subsystem(true, "sftp").await.map_err(|e| SquirrelError::Ssh(e.to_string()))?;
        russh_sftp::client::SftpSession::new(ch.into_stream()).await.map_err(|e| SquirrelError::Ssh(e.to_string()))
    }

    pub async fn disconnect(&self) {
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "bye", "en").await;
    }
}

/// HTTP over a stream-local channel to the remote engine socket.
pub struct StreamlocalDialer {
    pub link: Arc<SshLink>,
    pub socket: String,
}

impl Dialer for StreamlocalDialer {
    fn dial(&self) -> DialFuture<'_> {
        Box::pin(self.link.open_streamlocal(&self.socket))
    }
    fn describe(&self) -> String {
        format!("ssh+streamlocal://{}{}", self.link.label(), self.socket)
    }
    fn transport(&self) -> &'static str {
        "ssh-streamlocal"
    }
}

/// HTTP over `docker system dial-stdio` (fallback).
pub struct DialStdioDialer {
    pub link: Arc<SshLink>,
    /// `docker` or `podman` on the remote PATH.
    pub program: String,
}

impl Dialer for DialStdioDialer {
    fn dial(&self) -> DialFuture<'_> {
        Box::pin(async move { self.link.open_exec_stream(&[self.program.clone(), "system".into(), "dial-stdio".into()]).await })
    }
    fn describe(&self) -> String {
        format!("ssh+dial-stdio://{} ({} system dial-stdio)", self.link.label(), self.program)
    }
    fn transport(&self) -> &'static str {
        "ssh-dial-stdio"
    }
}
