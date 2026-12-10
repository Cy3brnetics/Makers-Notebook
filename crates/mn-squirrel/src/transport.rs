//! Byte-stream transports to an engine: the local unix socket (Docker,
//! rootless Docker, Docker Desktop, Podman's compatible socket), a Windows
//! named pipe, and SSH channels (see [`crate::ssh`]).

use crate::error::{Result, SquirrelError};
use crate::http::BoxIo;
use serde::Serialize;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

pub type DialFuture<'a> = Pin<Box<dyn Future<Output = Result<BoxIo>> + Send + 'a>>;

/// Opens a fresh connection to an engine for each request.
pub trait Dialer: Send + Sync {
    fn dial(&self) -> DialFuture<'_>;
    /// e.g. `unix:///var/run/docker.sock`, `ssh+streamlocal://rocks@10.42.0.3/var/run/docker.sock`
    fn describe(&self) -> String;
    /// `unix`, `npipe`, `ssh-streamlocal`, `ssh-dial-stdio`
    fn transport(&self) -> &'static str;
}

#[cfg(unix)]
pub struct UnixDialer {
    path: PathBuf,
    timeout: Duration,
}

#[cfg(unix)]
impl UnixDialer {
    pub fn new(path: &Path) -> Self {
        UnixDialer { path: path.to_path_buf(), timeout: Duration::from_secs(5) }
    }
}

#[cfg(unix)]
impl Dialer for UnixDialer {
    fn dial(&self) -> DialFuture<'_> {
        Box::pin(async move {
            let s = tokio::time::timeout(self.timeout, tokio::net::UnixStream::connect(&self.path))
                .await
                .map_err(|_| SquirrelError::Timeout(format!("connecting to {}", self.path.display())))?
                .map_err(|e| SquirrelError::Connect(format!("{}: {e}", self.path.display())))?;
            Ok(Box::new(s) as BoxIo)
        })
    }
    fn describe(&self) -> String {
        format!("unix://{}", self.path.display())
    }
    fn transport(&self) -> &'static str {
        "unix"
    }
}

#[cfg(windows)]
pub struct NpipeDialer {
    path: String,
}

#[cfg(windows)]
impl NpipeDialer {
    pub fn new(path: &str) -> Self {
        NpipeDialer { path: path.to_string() }
    }
}

#[cfg(windows)]
impl Dialer for NpipeDialer {
    fn dial(&self) -> DialFuture<'_> {
        Box::pin(async move {
            let p = tokio::net::windows::named_pipe::ClientOptions::new().open(&self.path).map_err(|e| SquirrelError::Connect(format!("{}: {e}", self.path)))?;
            Ok(Box::new(p) as BoxIo)
        })
    }
    fn describe(&self) -> String {
        format!("npipe://{}", self.path)
    }
    fn transport(&self) -> &'static str {
        "npipe"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SocketKind {
    Docker,
    Podman,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalSocket {
    pub path: PathBuf,
    pub kind: SocketKind,
    /// `DOCKER_HOST`, `system`, `rootless`, `desktop`, `podman`
    pub source: &'static str,
    /// Why something was skipped (e.g. a tcp:// DOCKER_HOST).
    pub note: Option<String>,
}

fn kind_of(p: &Path) -> SocketKind {
    if p.to_string_lossy().contains("podman") {
        SocketKind::Podman
    } else {
        SocketKind::Docker
    }
}

/// The system sockets tried after `DOCKER_HOST`.
pub fn system_sockets() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![PathBuf::from(r"\\.\pipe\docker_engine")]
    } else {
        vec![PathBuf::from("/var/run/docker.sock"), PathBuf::from("/run/docker.sock")]
    }
}

/// Find the local engine socket using the real environment.
pub fn detect_local_socket() -> Option<LocalSocket> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let exists = |p: &Path| if cfg!(windows) { true } else { p.exists() };
    detect_local_socket_in(&env, &exists, &system_sockets())
}

/// Order: `DOCKER_HOST=unix://…`, the system sockets, rootless Docker
/// (`$XDG_RUNTIME_DIR/docker.sock`), Docker Desktop (`~/.docker/run/docker.sock`),
/// Podman (`$XDG_RUNTIME_DIR/podman/podman.sock`, `/run/podman/podman.sock`).
/// A `tcp://` or `ssh://` DOCKER_HOST is not used: plain TCP to an engine is
/// unauthenticated root, and remote hosts are added as SSH hosts instead.
pub fn detect_local_socket_in(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool, system: &[PathBuf]) -> Option<LocalSocket> {
    let mut note = None;
    if let Some(h) = env("DOCKER_HOST") {
        if let Some(p) = h.strip_prefix("unix://") {
            let path = PathBuf::from(p);
            return Some(LocalSocket { kind: kind_of(&path), path, source: "DOCKER_HOST", note: None });
        } else if let Some(p) = h.strip_prefix("npipe://") {
            let path = PathBuf::from(p.replace('/', "\\"));
            return Some(LocalSocket { kind: SocketKind::Docker, path, source: "DOCKER_HOST", note: None });
        } else {
            let scheme = h.split("://").next().unwrap_or("?");
            note = Some(format!("DOCKER_HOST={scheme}://… is not used: Squirrel talks to local sockets only (plain tcp to an engine is unauthenticated); add remote engines as SSH hosts"));
        }
    }
    let mut cands: Vec<(PathBuf, &'static str)> = system.iter().map(|p| (p.clone(), "system")).collect();
    if let Some(run) = env("XDG_RUNTIME_DIR") {
        cands.push((Path::new(&run).join("docker.sock"), "rootless"));
    }
    if let Some(home) = env("HOME") {
        cands.push((Path::new(&home).join(".docker/run/docker.sock"), "desktop"));
    }
    if let Some(run) = env("XDG_RUNTIME_DIR") {
        cands.push((Path::new(&run).join("podman/podman.sock"), "podman"));
    }
    cands.push((PathBuf::from("/run/podman/podman.sock"), "podman"));
    cands.into_iter().find(|(p, _)| exists(p)).map(|(path, source)| LocalSocket { kind: kind_of(&path), path, source, note })
}

/// A dialer for a detected local socket.
pub fn local_dialer(sock: &LocalSocket) -> std::sync::Arc<dyn Dialer> {
    #[cfg(unix)]
    {
        std::sync::Arc::new(UnixDialer::new(&sock.path))
    }
    #[cfg(windows)]
    {
        std::sync::Arc::new(NpipeDialer::new(&sock.path.to_string_lossy()))
    }
}
