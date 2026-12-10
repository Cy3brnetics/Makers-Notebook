//! Spawn-only SSH gate (`mn-engine gate`), the forced command of a dedicated key.
//!
//! sshd runs this instead of whatever the client asked for and puts the
//! client's text in `SSH_ORIGINAL_COMMAND`. The gate treats that text as data:
//! it is parsed by [`mn_gate_proto::parse_wire_bytes`] into a [`GateRequest`]
//! and nothing else is ever done with it. No shell runs, and the caller names
//! no path. The install directory comes from the location of this executable
//! (`<install_dir>/bin/mn-engine`), limits come from `<install_dir>/gate.json`,
//! and the worker is started with a fixed argument list.
//!
//! Files, all under `<install_dir>` and private to the user:
//! - `gate.json`: limits written at install time; the gate only reads it.
//! - `gate-audit.jsonl`: one line per request, accepted or not.
//! - `gate.lock`: serialises gate runs.
//! - `workers/<id>.json`, `<id>.token`, `<id>.log`, `<id>.d/`: one worker each.
//!
//! Exit codes: 0 done, 1 internal error, 2 request refused by the grammar or
//! by the process checks, 3 request valid but denied by the node's limits.

use crate::agent::{self, WorkerAutostart};
use crate::{now_ms, store, EngineDir};
use mn_gate_proto::{parse_wire_bytes, GateRequest, ModelId, WorkerId, LEASE_MAX_S, PORT_MIN};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const CONFIG_FILE: &str = "gate.json";
pub const AUDIT_FILE: &str = "gate-audit.jsonl";
pub const LOCK_FILE: &str = "gate.lock";
pub const WORKERS_DIR: &str = "workers";

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
/// The request text was not a valid request, or the process checks failed.
pub const EXIT_REFUSED: i32 = 2;
/// The request was valid but the node's limits do not allow it.
pub const EXIT_DENIED: i32 = 3;

/// Largest port range a gate may be configured with.
pub const MAX_PORT_SPAN: u32 = 128;
/// Largest `max_workers` a gate may be configured with.
pub const MAX_WORKERS_CAP: u32 = 32;
/// Environment variables the install step may set for workers.
pub const WORKER_ENV_ALLOWED: [&str; 2] = ["LD_LIBRARY_PATH", "VK_ICD_FILENAMES"];
/// Environment variables the gate keeps from sshd. Everything else is removed.
const ENV_KEEP: [&str; 3] = ["HOME", "USER", "LOGNAME"];
const FIXED_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
/// How long `spawn` waits for the worker to listen.
const SPAWN_READY_TIMEOUT: Duration = Duration::from_secs(8);
/// How long `stop` waits after SIGTERM before SIGKILL.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// A worker still alive this long after its lease ended is killed by the next gate run.
const LEASE_OVERRUN_MS: u64 = 30_000;
/// Offset from a worker's port to the preferred port of its own `llama-server`.
const SERVER_PORT_OFFSET: u16 = 1000;

/// Limits of this node's gate, written at install time to `<install_dir>/gate.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateConfig {
    /// Format version, always 1.
    pub v: u32,
    /// Address workers listen on: loopback, or the node's `10.77.0.x` WireGuard address.
    pub bind: String,
    pub port_min: u16,
    pub port_max: u16,
    /// Longest lease a spawn may ask for, in seconds.
    pub max_lease_s: u32,
    /// Most workers alive at once.
    pub max_workers: u32,
    /// Allow the gate to run as root. Off unless the install step says otherwise.
    #[serde(default)]
    pub allow_root: bool,
    /// Workers skip loading a model. For self-tests only.
    #[serde(default)]
    pub selftest: bool,
    /// Extra environment for workers; keys limited to [`WORKER_ENV_ALLOWED`].
    #[serde(default)]
    pub worker_env: BTreeMap<String, String>,
}

impl GateConfig {
    /// The parsed bind address.
    pub fn bind_ip(&self) -> Result<Ipv4Addr, String> {
        let ip: Ipv4Addr = self
            .bind
            .parse()
            .map_err(|_| "gate.json: bind is not an IPv4 address".to_string())?;
        let o = ip.octets();
        if ip.is_loopback() || (o[0] == 10 && o[1] == 77 && o[2] == 0 && o[3] >= 2) {
            Ok(ip)
        } else {
            Err("gate.json: bind must be loopback or a 10.77.0.x WireGuard address".into())
        }
    }

    /// Check every field. A config that fails here stops the gate.
    pub fn validate(&self) -> Result<(), String> {
        if self.v != 1 {
            return Err("gate.json: unsupported version".into());
        }
        self.bind_ip()?;
        if self.port_min < PORT_MIN || self.port_min > self.port_max {
            return Err("gate.json: invalid port range".into());
        }
        if u32::from(self.port_max - self.port_min) + 1 > MAX_PORT_SPAN {
            return Err(format!(
                "gate.json: port range larger than {MAX_PORT_SPAN} ports"
            ));
        }
        if self.max_lease_s == 0 || self.max_lease_s > LEASE_MAX_S {
            return Err("gate.json: max_lease_s out of range".into());
        }
        if self.max_workers == 0 || self.max_workers > MAX_WORKERS_CAP {
            return Err("gate.json: max_workers out of range".into());
        }
        for (k, v) in &self.worker_env {
            if !WORKER_ENV_ALLOWED.contains(&k.as_str()) {
                return Err(format!("gate.json: worker_env key {k:?} is not allowed"));
            }
            let chars_ok = v.bytes().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b':' | b'+' | b'-')
            });
            let parts_ok = v.split(':').all(|part| {
                part.starts_with('/') && !part.split('/').any(|seg| seg == ".." || seg == ".")
            });
            if v.is_empty() || v.len() > 1024 || !chars_ok || !parts_ok {
                return Err(format!(
                    "gate.json: worker_env {k} must be absolute paths separated by ':'"
                ));
            }
        }
        Ok(())
    }

    /// Read `<install_dir>/gate.json`. The file must be a regular file owned by
    /// this user that group and others cannot write.
    pub fn load(install_dir: &Path) -> Result<Self, String> {
        let path = install_dir.join(CONFIG_FILE);
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("gate.json: {e}"))?;
        if !meta.file_type().is_file() {
            return Err("gate.json: not a regular file".into());
        }
        if meta.uid() != euid() {
            return Err("gate.json: not owned by this user".into());
        }
        if meta.mode() & 0o022 != 0 {
            return Err("gate.json: writable by group or others".into());
        }
        if meta.len() > 16 * 1024 {
            return Err("gate.json: too large".into());
        }
        let bytes = fs::read(&path).map_err(|e| format!("gate.json: {e}"))?;
        let cfg: Self = serde_json::from_slice(&bytes).map_err(|e| format!("gate.json: {e}"))?;
        cfg.validate()?;
        Ok(cfg)
    }
}

/// One worker's record in `<install_dir>/workers/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerState {
    pub v: u32,
    pub worker: String,
    pub model: String,
    pub ctx: u32,
    pub bind: String,
    pub port: u16,
    pub lease_s: u32,
    pub started_ms: u64,
    pub expires_ms: u64,
    /// 0 until the worker process exists.
    pub pid: u32,
    /// Start time of `pid` from `/proc/<pid>/stat`, in clock ticks since boot.
    /// Together with the pid it names one process, even after pid reuse.
    pub start_ticks: u64,
    #[serde(default)]
    pub selftest: bool,
}

fn euid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// `<install_dir>` from the location of this executable, `<install_dir>/bin/mn-engine`.
///
/// The directory must belong to this user and must not be writable by group or
/// others, because everything the gate trusts lives in it.
pub fn install_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate executable: {e}"))?;
    let bin = exe
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "bin"))
        .ok_or("executable is not installed as <install_dir>/bin/mn-engine")?;
    let dir = bin
        .parent()
        .filter(|p| p.is_absolute() && p.parent().is_some())
        .ok_or("executable is not installed as <install_dir>/bin/mn-engine")?;
    for d in [dir, bin] {
        let meta = fs::metadata(d).map_err(|e| format!("install directory: {e}"))?;
        if meta.uid() != euid() {
            return Err("install directory is not owned by this user".into());
        }
        if meta.mode() & 0o022 != 0 {
            return Err("install directory is writable by group or others".into());
        }
    }
    Ok(dir.to_path_buf())
}

/// Lock the process down before it looks at the request.
///
/// - the environment is reduced to `HOME`, `USER`, `LOGNAME` plus a fixed `PATH`;
/// - umask 077;
/// - `PR_SET_NO_NEW_PRIVS`, inherited by every worker;
/// - every inherited file descriptor above 2 is closed.
fn harden_process() -> Result<(), String> {
    let keys: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for k in keys {
        if !ENV_KEEP.iter().any(|keep| k == *keep) {
            std::env::remove_var(&k);
        }
    }
    std::env::set_var("PATH", FIXED_PATH);
    std::env::set_var("LC_ALL", "C");
    // SAFETY: plain syscalls on this process with constant arguments.
    unsafe {
        libc::umask(0o077);
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err("cannot set no_new_privs".into());
        }
    }
    close_inherited_fds();
    Ok(())
}

fn close_inherited_fds() {
    // Collect first: closing while iterating would close the directory handle in use.
    let mut fds: Vec<i32> = Vec::new();
    match fs::read_dir("/proc/self/fd") {
        Ok(rd) => {
            for entry in rd.flatten() {
                if let Some(fd) = entry.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) {
                    if fd > 2 {
                        fds.push(fd);
                    }
                }
            }
        }
        Err(_) => fds.extend(3..1024),
    }
    for fd in fds {
        // SAFETY: closing a descriptor this process owns; an already closed one returns EBADF.
        unsafe {
            libc::close(fd);
        }
    }
}

/// Client address from `SSH_CONNECTION` (`<client ip> <client port> <server ip> <server port>`).
fn client_addr(raw: Option<OsString>) -> String {
    raw.as_deref()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split(' ').next())
        .and_then(|ip| ip.parse::<IpAddr>().ok())
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

struct Audit {
    path: Option<PathBuf>,
    client: String,
    /// The request as received, shortened and made printable.
    request: String,
    request_len: usize,
}

impl Audit {
    fn new(client: String, raw: Option<&[u8]>) -> Self {
        let bytes = raw.unwrap_or_default();
        let shown = &bytes[..bytes.len().min(mn_gate_proto::MAX_WIRE_LEN)];
        Self {
            path: None,
            client,
            request: String::from_utf8_lossy(shown).into_owned(),
            request_len: bytes.len(),
        }
    }

    /// Append one line. serde_json escapes control characters, so one request is one line.
    fn log(&self, verdict: &str, detail: &str) {
        let Some(path) = &self.path else { return };
        let line = serde_json::json!({
            "ts_ms": now_ms(),
            "client": self.client,
            "request": self.request,
            "len": self.request_len,
            "verdict": verdict,
            "detail": detail,
        });
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
        {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }

    fn finish(&self, verdict: &str, detail: &str, code: i32) -> i32 {
        self.log(verdict, detail);
        if code != EXIT_OK {
            // One line, built from fixed text and validated values only.
            let clean: String = detail
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            eprintln!("mn-gate: {verdict}: {clean}");
        }
        code
    }
}

/// A valid request the node's limits do not allow.
struct Denied(String);

enum GateError {
    Denied(String),
    Internal(String),
}

impl From<Denied> for GateError {
    fn from(d: Denied) -> Self {
        Self::Denied(d.0)
    }
}

fn internal(e: impl std::fmt::Display) -> GateError {
    GateError::Internal(e.to_string())
}

struct Gate {
    dir: PathBuf,
    cfg: GateConfig,
    exe: PathBuf,
}

/// Entry point of `mn-engine gate`. Returns the process exit code.
pub fn run_gate(extra_args: &[String]) -> i32 {
    let original = std::env::var_os("SSH_ORIGINAL_COMMAND");
    let connection = std::env::var_os("SSH_CONNECTION");
    let raw: Option<Vec<u8>> = original.as_ref().map(|s| s.as_bytes().to_vec());
    let mut audit = Audit::new(client_addr(connection), raw.as_deref());

    if let Err(e) = harden_process() {
        return audit.finish("error", &e, EXIT_ERROR);
    }
    let dir = match install_dir() {
        Ok(d) => d,
        Err(e) => return audit.finish("error", &e, EXIT_ERROR),
    };
    if std::env::set_current_dir(&dir).is_err() {
        return audit.finish("error", "cannot enter the install directory", EXIT_ERROR);
    }
    audit.path = Some(dir.join(AUDIT_FILE));

    if !extra_args.is_empty() {
        return audit.finish("refused", "the gate takes no arguments", EXIT_REFUSED);
    }
    let cfg = match GateConfig::load(&dir) {
        Ok(c) => c,
        Err(e) => return audit.finish("error", &e, EXIT_ERROR),
    };
    if euid() == 0 && !cfg.allow_root {
        return audit.finish("refused", "the gate does not run as root", EXIT_REFUSED);
    }
    let Some(raw) = raw else {
        return audit.finish(
            "refused",
            "no request: interactive sessions are not available",
            EXIT_REFUSED,
        );
    };
    let request = match parse_wire_bytes(&raw) {
        Ok(r) => r,
        Err(refusal) => return audit.finish("refused", &refusal.to_string(), EXIT_REFUSED),
    };
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return audit.finish("error", &e.to_string(), EXIT_ERROR),
    };
    let gate = Gate { dir, cfg, exe };
    // From here the audit line shows the canonical request, not the raw bytes.
    audit.request = request.wire();

    match gate.handle(&request) {
        Ok(reply) => {
            println!("{reply}");
            audit.finish("ok", request.verb(), EXIT_OK)
        }
        Err(GateError::Denied(why)) => audit.finish("denied", &why, EXIT_DENIED),
        Err(GateError::Internal(why)) => audit.finish("error", &why, EXIT_ERROR),
    }
}

/// Entry point of `mn-engine gate-admin <check|stop-all>`, run by the owner of
/// the node over a normal session. It is not reachable through the forced command.
pub fn run_admin(args: &[String]) -> i32 {
    // SAFETY: plain syscall with a constant argument.
    unsafe {
        libc::umask(0o077);
    }
    let result = (|| -> Result<String, String> {
        let dir = install_dir()?;
        let cfg = GateConfig::load(&dir)?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let gate = Gate { dir, cfg, exe };
        match args {
            [verb] if verb == "check" => {
                serde_json::to_string(&gate.cfg).map_err(|e| e.to_string())
            }
            [verb] if verb == "stop-all" => {
                let _lock = gate.lock().map_err(|e| e.to_string())?;
                let mut stopped = Vec::new();
                for state in gate.load_states() {
                    if gate.is_our_worker(&state) {
                        gate.terminate(&state);
                        stopped.push(state.worker.clone());
                    }
                    gate.remove_worker_files(&state.worker);
                }
                Ok(serde_json::json!({ "v": 1, "stopped": stopped }).to_string())
            }
            _ => Err("usage: mn-engine gate-admin check|stop-all".into()),
        }
    })();
    match result {
        Ok(line) => {
            println!("{line}");
            EXIT_OK
        }
        Err(e) => {
            eprintln!("mn-gate: error: {e}");
            EXIT_ERROR
        }
    }
}

impl Gate {
    fn workers_dir(&self) -> PathBuf {
        self.dir.join(WORKERS_DIR)
    }
    fn state_path(&self, id: &str) -> PathBuf {
        self.workers_dir().join(format!("{id}.json"))
    }
    fn token_path(&self, id: &str) -> PathBuf {
        self.workers_dir().join(format!("{id}.token"))
    }
    fn log_path(&self, id: &str) -> PathBuf {
        self.workers_dir().join(format!("{id}.log"))
    }
    fn worker_engine_dir(&self, id: &str) -> PathBuf {
        self.workers_dir().join(format!("{id}.d"))
    }
    fn engine_dir(&self) -> EngineDir {
        EngineDir::new(self.dir.join("engine"))
    }

    /// Exclusive lock held for the whole request, so two gate runs cannot
    /// both pass the worker count or port checks.
    fn lock(&self) -> std::io::Result<File> {
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join(LOCK_FILE))?;
        // SAFETY: `flock` on a descriptor this function just opened.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(f)
    }

    fn handle(&self, req: &GateRequest) -> Result<String, GateError> {
        if matches!(req, GateRequest::Ping) {
            return Ok(serde_json::json!({
                "v": 1,
                "pong": true,
                "engine": env!("CARGO_PKG_VERSION"),
            })
            .to_string());
        }
        fs::create_dir_all(self.workers_dir()).map_err(internal)?;
        let _lock = self.lock().map_err(internal)?;
        self.reap();
        match req {
            GateRequest::Spawn {
                worker,
                model,
                ctx,
                port,
                lease_s,
            } => self.spawn(worker, model, *ctx, *port, *lease_s),
            GateRequest::Stop { worker } => Ok(self.stop(worker)),
            GateRequest::Status { worker } => Ok(self.status(worker.as_ref())),
            GateRequest::Ping => unreachable!("handled above"),
        }
    }

    /// Every readable worker record whose file name matches its content.
    fn load_states(&self) -> Vec<WorkerState> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(self.workers_dir()) else {
            return out;
        };
        for entry in rd.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if WorkerId::new(id).is_err() {
                continue;
            }
            let Ok(bytes) = fs::read(entry.path()) else {
                continue;
            };
            match serde_json::from_slice::<WorkerState>(&bytes) {
                Ok(state) if state.worker == id => out.push(state),
                // A record that cannot be trusted is dropped; it names no process we would signal.
                _ => self.remove_worker_files(id),
            }
        }
        out.sort_by(|a, b| a.worker.cmp(&b.worker));
        out
    }

    /// True when `state.pid` is still the worker this gate started: same start
    /// time as recorded and running this same executable.
    fn is_our_worker(&self, state: &WorkerState) -> bool {
        if state.pid == 0 {
            return false;
        }
        let Some(stat) = read_proc_stat(state.pid) else {
            return false;
        };
        if stat.state == 'Z' || stat.start_ticks != state.start_ticks {
            return false;
        }
        self.exe_matches(state.pid)
    }

    /// `/proc/<pid>/exe` is this executable: the same file, or the same path
    /// when the binary was replaced while the worker kept running.
    fn exe_matches(&self, pid: u32) -> bool {
        let link = PathBuf::from(format!("/proc/{pid}/exe"));
        if let (Ok(theirs), Ok(ours)) = (fs::metadata(&link), fs::metadata(&self.exe)) {
            if theirs.dev() == ours.dev() && theirs.ino() == ours.ino() {
                return true;
            }
        }
        match fs::read_link(&link) {
            Ok(target) => {
                let t = target.as_os_str().as_bytes();
                let ours = self.exe.as_os_str().as_bytes();
                t == ours || t.strip_suffix(b" (deleted)") == Some(ours)
            }
            Err(_) => false,
        }
    }

    /// Drop records of workers that are gone, and kill workers that outlived their lease.
    fn reap(&self) {
        let now = now_ms();
        for state in self.load_states() {
            if !self.is_our_worker(&state) {
                self.remove_worker_files(&state.worker);
            } else if now > state.expires_ms.saturating_add(LEASE_OVERRUN_MS) {
                self.terminate(&state);
                self.remove_worker_files(&state.worker);
            }
        }
    }

    fn remove_worker_files(&self, id: &str) {
        let _ = fs::remove_file(self.state_path(id));
        let _ = fs::remove_file(self.token_path(id));
        let _ = fs::remove_file(self.log_path(id));
        let _ = fs::remove_dir_all(self.worker_engine_dir(id));
    }

    /// Stop a verified worker: SIGTERM, a grace period, then SIGKILL for every
    /// process left in its session. Callers must have checked [`Self::is_our_worker`].
    fn terminate(&self, state: &WorkerState) {
        let pid = state.pid as libc::pid_t;
        // SAFETY: `pid` was verified to be the worker this gate started.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if !self.is_our_worker(state) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // The worker is a session leader, so its `llama-server` shares the session id.
        for member in session_members(state.pid) {
            // SAFETY: only processes in the verified worker's own session are signalled.
            unsafe {
                libc::kill(member as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    fn spawn(
        &self,
        worker: &WorkerId,
        model: &ModelId,
        ctx: u32,
        port: u16,
        lease_s: u32,
    ) -> Result<String, GateError> {
        let cfg = &self.cfg;
        if port < cfg.port_min || port > cfg.port_max {
            return Err(Denied(format!(
                "port must be within {}-{}",
                cfg.port_min, cfg.port_max
            ))
            .into());
        }
        if lease_s > cfg.max_lease_s {
            return Err(Denied(format!("lease must be at most {} seconds", cfg.max_lease_s)).into());
        }
        // The model must be one this node already has; the id is compared, never used as a path.
        let installed = store::load_index(&self.engine_dir()).map_err(internal)?;
        if !installed.iter().any(|m| m.id == model.as_str()) {
            return Err(Denied("model is not installed on this node".into()).into());
        }
        let alive = self.load_states();
        if alive.iter().any(|s| s.worker == worker.as_str()) {
            return Err(Denied("worker id is in use".into()).into());
        }
        if alive.len() as u64 >= u64::from(cfg.max_workers) {
            return Err(Denied(format!("worker limit of {} reached", cfg.max_workers)).into());
        }
        if alive.iter().any(|s| s.port == port) {
            return Err(Denied("port is in use by another worker".into()).into());
        }
        let bind = cfg.bind_ip().map_err(internal)?;
        let addr = SocketAddr::from((bind, port));
        if TcpListener::bind(addr).is_err() {
            return Err(Denied("port is not free".into()).into());
        }

        let id = worker.as_str();
        self.remove_worker_files(id);
        let token = random_token().map_err(internal)?;
        let prepared = (|| -> Result<(), String> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.token_path(id))
                .map_err(|e| format!("token file: {e}"))?;
            f.write_all(token.as_bytes())
                .map_err(|e| format!("token file: {e}"))?;
            self.prepare_worker_engine_dir(id)
        })();
        if let Err(e) = prepared {
            self.remove_worker_files(id);
            return Err(GateError::Internal(e));
        }

        let started_ms = now_ms();
        let mut state = WorkerState {
            v: 1,
            worker: id.to_string(),
            model: model.as_str().to_string(),
            ctx,
            bind: cfg.bind.clone(),
            port,
            lease_s,
            started_ms,
            expires_ms: started_ms + u64::from(lease_s) * 1000,
            pid: 0,
            start_ticks: 0,
            selftest: cfg.selftest,
        };
        let fail = |e: String| {
            self.remove_worker_files(id);
            GateError::Internal(e)
        };
        self.write_state(&state).map_err(&fail)?;

        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(self.log_path(id))
            .map_err(|e| fail(format!("worker log: {e}")))?;
        let log_err = log.try_clone().map_err(|e| fail(e.to_string()))?;

        // Fixed argument list built from validated values. No shell is involved.
        let mut cmd = Command::new(&self.exe);
        cmd.arg("gate-worker")
            .arg(id)
            .env_clear()
            .env("PATH", FIXED_PATH)
            .env("LC_ALL", "C")
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_err);
        for key in ENV_KEEP {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        for (k, v) in &cfg.worker_env {
            cmd.env(k, v);
        }
        // SAFETY: `setsid` is async-signal-safe; it detaches the worker from the SSH session.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| fail(format!("cannot start worker: {e}")))?;

        state.pid = child.id();
        state.start_ticks = read_proc_stat(state.pid).map(|s| s.start_ticks).unwrap_or(0);
        if let Err(e) = self.write_state(&state) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(fail(e));
        }

        // The reply is sent only once the worker listens, so the caller can connect at once.
        let deadline = Instant::now() + SPAWN_READY_TIMEOUT;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(fail(format!("worker exited at startup ({status})")));
            }
            if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail("worker did not start listening".into()));
            }
            std::thread::sleep(Duration::from_millis(40));
        }

        Ok(serde_json::json!({
            "v": 1,
            "worker": id,
            "port": port,
            "token": token,
            "expires": state.expires_ms,
        })
        .to_string())
    }

    /// Give the worker its own engine directory, so two workers do not share
    /// `run/api-key` and `run/server.log`. Models and runtime are links to the node's.
    fn prepare_worker_engine_dir(&self, id: &str) -> Result<(), String> {
        let wdir = self.worker_engine_dir(id);
        fs::create_dir_all(&wdir).map_err(|e| format!("worker dir: {e}"))?;
        let engine = self.engine_dir();
        for name in ["models", "runtime"] {
            std::os::unix::fs::symlink(engine.root().join(name), wdir.join(name))
                .map_err(|e| format!("worker dir: {e}"))?;
        }
        let settings = engine.settings_file();
        if settings.is_file() {
            fs::copy(&settings, wdir.join("settings.json"))
                .map_err(|e| format!("worker settings: {e}"))?;
        }
        Ok(())
    }

    fn write_state(&self, state: &WorkerState) -> Result<(), String> {
        let path = self.state_path(&state.worker);
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("worker state: {e}"))?;
        f.write_all(&json)
            .map_err(|e| format!("worker state: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("worker state: {e}"))
    }

    fn stop(&self, worker: &WorkerId) -> String {
        let id = worker.as_str();
        // `reap` already dropped records of dead workers, so a record here is a live worker.
        let state = self.load_states().into_iter().find(|s| s.worker == id);
        let stopped = match state {
            Some(state) if self.is_our_worker(&state) => {
                self.terminate(&state);
                true
            }
            _ => false,
        };
        self.remove_worker_files(id);
        serde_json::json!({ "v": 1, "worker": id, "stopped": stopped }).to_string()
    }

    fn status(&self, only: Option<&WorkerId>) -> String {
        let workers: Vec<serde_json::Value> = self
            .load_states()
            .into_iter()
            .filter(|s| only.is_none_or(|w| w.as_str() == s.worker))
            .map(|s| {
                serde_json::json!({
                    "worker": s.worker,
                    "model": s.model,
                    "ctx": s.ctx,
                    "port": s.port,
                    "started": s.started_ms,
                    "expires": s.expires_ms,
                })
            })
            .collect();
        serde_json::json!({
            "v": 1,
            "workers": workers,
            "max_workers": self.cfg.max_workers,
            "port_min": self.cfg.port_min,
            "port_max": self.cfg.port_max,
            "max_lease_s": self.cfg.max_lease_s,
            "now": now_ms(),
        })
        .to_string()
    }
}

/// 32 bytes from the kernel, as 64 lowercase hex characters. There is no fallback.
fn random_token() -> Result<String, String> {
    let mut raw = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .map_err(|e| format!("cannot read /dev/urandom: {e}"))?;
    Ok(crate::hex_encode(&raw))
}

struct ProcStat {
    state: char,
    session: u32,
    start_ticks: u64,
}

/// Parse `/proc/<pid>/stat`. The command name may contain spaces and brackets,
/// so fields are counted after the last `)`.
fn read_proc_stat(pid: u32) -> Option<ProcStat> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat(&text)
}

fn parse_proc_stat(text: &str) -> Option<ProcStat> {
    let rest = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    // After the name: state(0) ppid(1) pgrp(2) session(3) ... starttime(19).
    Some(ProcStat {
        state: fields.first()?.chars().next()?,
        session: fields.get(3)?.parse().ok()?,
        start_ticks: fields.get(19)?.parse().ok()?,
    })
}

/// Pids of every process whose session id is `sid`.
fn session_members(sid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/proc") {
        for entry in rd.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if read_proc_stat(pid).is_some_and(|s| s.session == sid) {
                out.push(pid);
            }
        }
    }
    out
}

static WORKER_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn worker_signal(_sig: libc::c_int) {
    WORKER_STOP.store(true, Ordering::SeqCst);
}

/// Entry point of the hidden `mn-engine gate-worker <id>` verb, started only by the gate.
///
/// Everything the worker does comes from `<install_dir>/workers/<id>.json`,
/// which the gate wrote from a validated request. The worker serves the
/// restricted agent API until it is signalled or its lease ends, then removes
/// its own files.
pub fn run_worker(args: &[String]) -> i32 {
    // SAFETY: plain syscall with a constant argument.
    unsafe {
        libc::umask(0o077);
    }
    match worker_main(args) {
        Ok(()) => EXIT_OK,
        Err(e) => {
            eprintln!("mn-gate worker: {e}");
            EXIT_ERROR
        }
    }
}

fn worker_main(args: &[String]) -> Result<(), String> {
    let [id] = args else {
        return Err("usage: mn-engine gate-worker <id>".into());
    };
    let id = WorkerId::new(id).map_err(|e| e.to_string())?;
    let dir = install_dir()?;
    let workers = dir.join(WORKERS_DIR);
    let state_path = workers.join(format!("{id}.json"));
    let token_path = workers.join(format!("{id}.token"));
    let engine_dir = workers.join(format!("{id}.d"));

    let bytes = fs::read(&state_path).map_err(|e| format!("worker state: {e}"))?;
    let state: WorkerState =
        serde_json::from_slice(&bytes).map_err(|e| format!("worker state: {e}"))?;
    if state.worker != id.as_str() {
        return Err("worker state does not match its id".into());
    }
    if now_ms() >= state.expires_ms {
        return Err("lease already ended".into());
    }
    let token = agent::read_token_file(&token_path)?;
    let bind: Ipv4Addr = state
        .bind
        .parse()
        .map_err(|_| "worker state: invalid bind address".to_string())?;
    let listener = TcpListener::bind(SocketAddr::from((bind, state.port)))
        .map_err(|e| format!("bind {bind}:{}: {e}", state.port))?;

    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGTERM, worker_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, worker_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }

    let autostart = (!state.selftest).then(|| WorkerAutostart {
        model: state.model.clone(),
        ctx: state.ctx,
        server_port: state.port.checked_add(SERVER_PORT_OFFSET),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let serve_stop = stop.clone();
    let serve = std::thread::spawn(move || {
        agent::serve_worker(
            EngineDir::new(engine_dir),
            listener,
            token,
            serve_stop,
            autostart,
        )
    });

    // The lease is enforced here, inside the worker, with no help from the app.
    while !WORKER_STOP.load(Ordering::SeqCst) && now_ms() < state.expires_ms && !serve.is_finished()
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    stop.store(true, Ordering::SeqCst);
    let served = serve.join().unwrap_or_else(|_| Err("worker thread panicked".into()));

    // Remove our own files, unless the gate already replaced them for a new worker with this id.
    let still_ours = fs::read(&state_path)
        .ok()
        .and_then(|b| serde_json::from_slice::<WorkerState>(&b).ok())
        .is_some_and(|s| s.started_ms == state.started_ms);
    if still_ours {
        let _ = fs::remove_file(&state_path);
        let _ = fs::remove_file(&token_path);
        let _ = fs::remove_file(workers.join(format!("{id}.log")));
        let _ = fs::remove_dir_all(workers.join(format!("{id}.d")));
    }
    served
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> GateConfig {
        GateConfig {
            v: 1,
            bind: "127.0.0.1".into(),
            port_min: 18100,
            port_max: 18163,
            max_lease_s: 14400,
            max_workers: 2,
            allow_root: false,
            selftest: false,
            worker_env: BTreeMap::new(),
        }
    }

    #[test]
    fn config_validation_accepts_defaults_and_refuses_bad_values() {
        assert!(cfg().validate().is_ok());
        let mut wg = cfg();
        wg.bind = "10.77.0.2".into();
        assert!(wg.validate().is_ok());

        type Mutation = Box<dyn Fn(&mut GateConfig)>;
        let bad: Vec<Mutation> = vec![
            Box::new(|c| c.v = 2),
            Box::new(|c| c.bind = "0.0.0.0".into()),
            Box::new(|c| c.bind = "192.168.1.5".into()),
            Box::new(|c| c.bind = "10.77.0.1".into()),
            Box::new(|c| c.bind = "localhost".into()),
            Box::new(|c| c.bind = "::".into()),
            Box::new(|c| c.port_min = 80),
            Box::new(|c| c.port_max = 18000),
            Box::new(|c| c.port_max = 19000),
            Box::new(|c| c.max_lease_s = 0),
            Box::new(|c| c.max_lease_s = LEASE_MAX_S + 1),
            Box::new(|c| c.max_workers = 0),
            Box::new(|c| c.max_workers = 1000),
            Box::new(|c| {
                c.worker_env.insert("LD_PRELOAD".into(), "/tmp/x.so".into());
            }),
            Box::new(|c| {
                c.worker_env.insert("PATH".into(), "/tmp".into());
            }),
            Box::new(|c| {
                c.worker_env.insert("LD_LIBRARY_PATH".into(), "relative/lib".into());
            }),
            Box::new(|c| {
                c.worker_env.insert("LD_LIBRARY_PATH".into(), "/a/../b".into());
            }),
            Box::new(|c| {
                c.worker_env.insert("LD_LIBRARY_PATH".into(), "/a b".into());
            }),
            Box::new(|c| {
                c.worker_env.insert("VK_ICD_FILENAMES".into(), "".into());
            }),
        ];
        for (i, mutate) in bad.iter().enumerate() {
            let mut c = cfg();
            mutate(&mut c);
            assert!(c.validate().is_err(), "case {i} should be refused");
        }
    }

    #[test]
    fn config_refuses_unknown_fields() {
        let json = r#"{"v":1,"bind":"127.0.0.1","port_min":18100,"port_max":18163,"max_lease_s":60,"max_workers":1,"worker_program":"/bin/sh"}"#;
        assert!(serde_json::from_str::<GateConfig>(json).is_err());
    }

    #[test]
    fn proc_stat_parser_handles_names_with_spaces_and_brackets() {
        let line = "4242 (evil) name) x) S 1 4242 777 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 123456 1000 10 18446744073709551615";
        let s = parse_proc_stat(line).unwrap();
        assert_eq!(s.state, 'S');
        assert_eq!(s.session, 777);
        assert_eq!(s.start_ticks, 123456);
        assert!(parse_proc_stat("garbage").is_none());
        let me = read_proc_stat(std::process::id()).unwrap();
        assert!(me.start_ticks > 0);
    }

    #[test]
    fn client_address_is_parsed_or_unknown() {
        assert_eq!(
            client_addr(Some("192.0.2.7 51000 192.0.2.1 22".into())),
            "192.0.2.7"
        );
        assert_eq!(client_addr(Some("fe80::1 1 ::1 22".into())), "fe80::1");
        assert_eq!(client_addr(Some("$(id) 1 2 3".into())), "unknown");
        assert_eq!(client_addr(None), "unknown");
    }

    #[test]
    fn tokens_are_64_hex_and_differ() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
