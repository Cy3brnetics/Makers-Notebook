//! Node agent HTTP server and `/v1/*` reverse proxy (ADR 0025 §3).
//!
//! Runs on `std::net::TcpListener` with a thread per connection, requires
//! `Authorization: Bearer <token>` (compared in constant time) on every request,
//! exposes `/node/*` control endpoints, and reverse-proxies `/v1/*` to the node's
//! running `llama-server` with its local API key and streaming body passthrough.

use crate::hw::HardwareInfo;
use crate::rpc::{RpcStatus, RpcSupervisor, DEFAULT_RPC_PORT};
use crate::runtime::{self, LocatedRuntime};
use crate::server::{self, ServerStatus, ServerSupervisor, LOG_RING_CAPACITY};
use crate::settings::EngineSettings;
use crate::store::{self, ModelEntry, ModelSource, HF_BASE_URL};
use crate::{now_ms, sha256_file, EngineDir};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Maximum request header count accepted by the HTTP/1.1 parser.
const MAX_HEADERS: usize = 128;
/// Maximum single header line length in bytes.
const MAX_HEADER_LINE: usize = 16 * 1024;
/// Maximum request body size accepted (`Content-Length`, 64 MiB).
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Node status payload returned by `GET /node` (ADR 0025 §3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeInfo {
    pub version: String,
    pub hardware: HardwareInfo,
    pub runtime: Option<LocatedRuntime>,
    pub models: Vec<ModelEntry>,
    pub server: ServerStatus,
    pub status: ServerStatus,
    pub rpc: RpcStatus,
}

/// Request body for `POST /node/pull`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequest {
    pub spec: String,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub base_url: Option<String>,
}

/// Lifecycle state of an asynchronous model pull on the node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    Idle,
    Running,
    Completed,
    Failed,
}

/// In-memory pull progress returned by `GET /node/progress` and `POST /node/pull`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullProgress {
    pub state: PullState,
    pub spec: Option<String>,
    pub model_id: Option<String>,
    pub done: u64,
    pub total: u64,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
}

impl Default for PullProgress {
    fn default() -> Self {
        Self {
            state: PullState::Idle,
            spec: None,
            model_id: None,
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            error: None,
        }
    }
}

/// Request body for `POST /node/import`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRequest {
    pub path: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
}

/// Request body for `POST /node/start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartRequest {
    pub model: String,
    #[serde(default)]
    pub ctx: Option<u32>,
    #[serde(default)]
    pub port: Option<u16>,
}

fn default_rpc_port() -> u16 {
    DEFAULT_RPC_PORT
}

/// Request body for `POST /node/rpc/start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcStartRequest {
    #[serde(default = "default_rpc_port")]
    pub port: u16,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub cache: bool,
}

/// Response body for `GET /node/log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeLogResponse {
    pub lines: Vec<String>,
}

/// Standard JSON error body (`{"error": "..."}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Constant-time byte slice equality check used for bearer token verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    diff == 0
}

/// Read an agent bearer token from `path`, refusing files that are group- or
/// world-readable (or otherwise accessible to group/others) on Unix.
pub fn read_token_file(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "refusing token file {} with permissions {:04o}: must not be group- or world-readable (expected 0600)",
                path.display(),
                mode & 0o777
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;

    let raw = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let token = raw.trim().to_string();
    if token.is_empty() {
        return Err(format!("token file {} is empty", path.display()));
    }
    Ok(token)
}

struct AgentState {
    dir: EngineDir,
    listen_ip: IpAddr,
    token: String,
    supervisor: ServerSupervisor,
    rpc: RpcSupervisor,
    pull_progress: Mutex<PullProgress>,
    pull_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// Gate worker mode: only `GET /node`, `GET /node/log` and `/v1/*` are served.
    restricted: bool,
}

impl AgentState {
    fn new(dir: EngineDir, listen_ip: IpAddr, token: String) -> Self {
        Self {
            dir,
            listen_ip,
            token,
            supervisor: ServerSupervisor::new(),
            rpc: RpcSupervisor::new(),
            pull_progress: Mutex::new(PullProgress::default()),
            pull_cancel: Mutex::new(None),
            restricted: false,
        }
    }

    fn shutdown(&self) {
        if let Some(cancel) = self.pull_cancel.lock().unwrap().take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.supervisor.stop();
        self.rpc.stop();
    }
}

/// Handle to a background agent HTTP server started via [`spawn`].
pub struct RunningAgent {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl RunningAgent {
    /// Bound local socket address (useful when started on port `0`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Bound local TCP port.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Shared stop flag for the running agent.
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// Signal the agent to stop and wait for its listener thread to finish.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(50));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Bind `listen` (which may use port `0`) and run the agent in a background thread,
/// returning a [`RunningAgent`] with the bound address and port.
pub fn spawn(dir: EngineDir, listen: SocketAddr, token: String) -> Result<RunningAgent, String> {
    if token.trim().is_empty() {
        return Err("agent token must not be empty".into());
    }
    let listener = TcpListener::bind(listen).map_err(|e| format!("bind {listen}: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = stop.clone();
    let handle = std::thread::spawn(move || serve_listener(dir, listener, token, stop_clone));
    Ok(RunningAgent {
        addr,
        stop,
        handle: Some(handle),
    })
}

/// Bind `listen` and serve the node agent HTTP API until `stop` is set to `true`.
pub fn serve(
    dir: EngineDir,
    listen: SocketAddr,
    token: String,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("agent token must not be empty".into());
    }
    let listener = TcpListener::bind(listen).map_err(|e| format!("bind {listen}: {e}"))?;
    serve_listener(dir, listener, token, stop)
}

/// Serve the node agent HTTP API on an already-bound [`TcpListener`] until `stop` is `true`.
pub fn serve_listener(
    dir: EngineDir,
    listener: TcpListener,
    token: String,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("agent token must not be empty".into());
    }
    let listen_ip = listener
        .local_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking: {e}"))?;

    let state = Arc::new(AgentState::new(dir, listen_ip, token));
    serve_state(listener, state, stop)
}

/// Model a gate worker loads by itself right after it starts listening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerAutostart {
    pub model: String,
    pub ctx: u32,
    /// Preferred loopback port for the worker's own `llama-server`.
    pub server_port: Option<u16>,
}

/// Serve a spawn-gate worker on an already-bound listener until `stop` is `true`.
///
/// A worker is a restricted agent: it answers `GET /node`, `GET /node/log` and
/// `/v1/*` only. Pull, import, start, stop and RPC routes return 403, so the
/// worker token cannot write files or start other programs on the node.
/// `autostart` is loaded in the background; a failed load is reported by `GET /node`.
pub fn serve_worker(
    dir: EngineDir,
    listener: TcpListener,
    token: String,
    stop: Arc<AtomicBool>,
    autostart: Option<WorkerAutostart>,
) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("agent token must not be empty".into());
    }
    let listen_ip = listener
        .local_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking: {e}"))?;
    let mut state = AgentState::new(dir, listen_ip, token);
    state.restricted = true;
    let state = Arc::new(state);
    if let Some(auto) = autostart {
        let st = state.clone();
        let stop_for_start = stop.clone();
        std::thread::spawn(move || {
            if stop_for_start.load(Ordering::SeqCst) {
                return;
            }
            let _ = st
                .supervisor
                .start(&st.dir, &auto.model, auto.server_port, Some(auto.ctx));
            // A stop that arrived while the model was loading must still win.
            if stop_for_start.load(Ordering::SeqCst) {
                st.supervisor.stop();
            }
        });
    }
    serve_state(listener, state, stop)
}

fn serve_state(
    listener: TcpListener,
    state: Arc<AgentState>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(300)));
                let st = state.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &st);
                });
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }

    state.shutdown();
    Ok(())
}

struct HttpRequest {
    method: String,
    raw_target: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_line_bounded<R: BufRead>(reader: &mut R, max_len: usize) -> io::Result<String> {
    let mut buf = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total + take > max_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP line too long",
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        } else {
            let take = available.len();
            if total + take > max_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP line too long",
                ));
            }
            buf.extend_from_slice(available);
            reader.consume(take);
            total += take;
        }
    }
    String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn parse_http_request(stream: &TcpStream) -> Result<Option<HttpRequest>, String> {
    let mut reader = BufReader::new(stream);
    let req_line = read_line_bounded(&mut reader, MAX_HEADER_LINE).map_err(|e| e.to_string())?;
    if req_line.is_empty() {
        return Ok(None);
    }
    let req_line_trimmed = req_line.trim_end_matches(['\r', '\n']);
    let mut parts = req_line_trimmed.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_string())?
        .to_ascii_uppercase();
    let raw_target = parts
        .next()
        .ok_or_else(|| "missing request target".to_string())?
        .to_string();
    let version = parts
        .next()
        .ok_or_else(|| "missing HTTP version".to_string())?;
    if !version.starts_with("HTTP/1.") {
        return Err(format!("unsupported HTTP version {version:?}"));
    }

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    for _ in 0..MAX_HEADERS {
        let line = read_line_bounded(&mut reader, MAX_HEADER_LINE).map_err(|e| e.to_string())?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((name, val)) = trimmed.split_once(':') else {
            return Err(format!("malformed header line: {trimmed:?}"));
        };
        let name_str = name.trim().to_string();
        let val_str = val.trim().to_string();
        if name_str.eq_ignore_ascii_case("content-length") {
            content_length = val_str
                .parse::<usize>()
                .map_err(|_| format!("invalid Content-Length {val_str:?}"))?;
            if content_length > MAX_BODY_BYTES {
                return Err(format!("Content-Length {content_length} exceeds limit"));
            }
        }
        headers.push((name_str, val_str));
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| format!("reading request body: {e}"))?;
    }

    let path = match raw_target.split_once('?') {
        Some((p, _)) => p.to_string(),
        None => raw_target.clone(),
    };

    Ok(Some(HttpRequest {
        method,
        raw_target,
        path,
        headers,
        body,
    }))
}

fn extract_bearer_token(headers: &[(String, String)]) -> Option<&str> {
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("authorization") {
            let v = v.trim();
            if v.len() >= 7 && v[..7].eq_ignore_ascii_case("bearer ") {
                return Some(v[7..].trim());
            }
        }
    }
    None
}

fn write_empty_response(stream: &mut TcpStream, code: u16, reason: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    stream.flush()
}

fn write_json_response<T: Serialize>(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    payload: &T,
) -> io::Result<()> {
    let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"{\"error\":\"serialize\"}".to_vec());
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)?;
    stream.flush()
}

fn write_json_error(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    message: impl Into<String>,
) -> io::Result<()> {
    write_json_response(
        stream,
        code,
        reason,
        &ErrorResponse {
            error: message.into(),
        },
    )
}

fn handle_connection(mut stream: TcpStream, state: &Arc<AgentState>) -> io::Result<()> {
    let req = match parse_http_request(&stream) {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(()),
        Err(e) => {
            return write_json_error(&mut stream, 400, "Bad Request", e);
        }
    };

    let authorized = extract_bearer_token(&req.headers)
        .is_some_and(|provided| constant_time_eq(provided.as_bytes(), state.token.as_bytes()));
    if !authorized {
        return write_empty_response(&mut stream, 401, "Unauthorized");
    }

    if req.path == "/v1" || req.path.starts_with("/v1/") {
        return handle_v1_proxy(&mut stream, state, &req);
    }

    if state.restricted
        && !matches!(
            (req.method.as_str(), req.path.as_str()),
            ("GET", "/node") | ("GET", "/node/log")
        )
    {
        return write_json_error(
            &mut stream,
            403,
            "Forbidden",
            "this route is not available on a gate worker",
        );
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/node") => handle_get_node(&mut stream, state),
        ("POST", "/node/pull") => handle_post_pull(&mut stream, state, &req.body),
        ("GET", "/node/progress") => handle_get_progress(&mut stream, state),
        ("POST", "/node/import") => handle_post_import(&mut stream, state, &req.body),
        ("POST", "/node/start") => handle_post_start(&mut stream, state, &req.body),
        ("POST", "/node/stop") => handle_post_stop(&mut stream, state),
        ("GET", "/node/log") => handle_get_log(&mut stream, state),
        ("POST", "/node/rpc/start") => handle_post_rpc_start(&mut stream, state, &req.body),
        ("POST", "/node/rpc/stop") => handle_post_rpc_stop(&mut stream, state),
        _ => write_json_error(&mut stream, 404, "Not Found", format!("unknown route {} {}", req.method, req.path)),
    }
}

fn handle_get_node(stream: &mut TcpStream, state: &AgentState) -> io::Result<()> {
    let settings = EngineSettings::load(&state.dir).unwrap_or_default();
    let hw = HardwareInfo::probe();
    let runtime = runtime::locate_runtime(&state.dir, &settings);
    let models = match store::load_index(&state.dir) {
        Ok(m) => m,
        Err(e) => return write_json_error(stream, 500, "Internal Server Error", e),
    };
    let srv_status = state.supervisor.status();
    let rpc_status = state.rpc.status();
    let info = NodeInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        hardware: hw,
        runtime,
        models,
        server: srv_status.clone(),
        status: srv_status,
        rpc: rpc_status,
    };
    write_json_response(stream, 200, "OK", &info)
}

fn handle_post_pull(
    stream: &mut TcpStream,
    state: &Arc<AgentState>,
    body: &[u8],
) -> io::Result<()> {
    let req: PullRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return write_json_error(stream, 400, "Bad Request", format!("invalid JSON: {e}")),
    };
    let spec_trimmed = req.spec.trim().to_string();
    let resolved = match store::resolve_pull_spec(&spec_trimmed) {
        Ok(s) => s,
        Err(e) => return write_json_error(stream, 400, "Bad Request", e),
    };

    // Cancel any previous pull and initialise fresh progress state.
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut prev = state.pull_cancel.lock().unwrap();
        if let Some(old) = prev.take() {
            old.store(true, Ordering::SeqCst);
        }
        *prev = Some(cancel.clone());
    }

    let initial = PullProgress {
        state: PullState::Running,
        spec: Some(spec_trimmed.clone()),
        model_id: Some(resolved.id.clone()),
        done: 0,
        total: 0,
        done_bytes: 0,
        total_bytes: 0,
        error: None,
    };
    *state.pull_progress.lock().unwrap() = initial.clone();

    let st = state.clone();
    let base_url = req.base_url.unwrap_or_else(|| HF_BASE_URL.to_string());
    let vision = req.vision;
    std::thread::spawn(move || {
        let st_cb = st.clone();
        let res = store::pull_model(
            &st.dir,
            &spec_trimmed,
            &base_url,
            vision,
            &cancel,
            &move |done, total| {
                let mut prog = st_cb.pull_progress.lock().unwrap();
                prog.done = done;
                prog.total = total;
                prog.done_bytes = done;
                prog.total_bytes = total;
            },
        );
        let mut prog = st.pull_progress.lock().unwrap();
        match res {
            Ok(entry) => {
                prog.state = PullState::Completed;
                prog.done = entry.bytes;
                prog.total = entry.bytes;
                prog.done_bytes = entry.bytes;
                prog.total_bytes = entry.bytes;
                prog.error = None;
            }
            Err(e) => {
                prog.state = PullState::Failed;
                prog.error = Some(e);
            }
        }
    });

    write_json_response(stream, 200, "OK", &initial)
}

fn handle_get_progress(stream: &mut TcpStream, state: &AgentState) -> io::Result<()> {
    let prog = state.pull_progress.lock().unwrap().clone();
    write_json_response(stream, 200, "OK", &prog)
}

fn handle_post_import(stream: &mut TcpStream, state: &AgentState, body: &[u8]) -> io::Result<()> {
    let req: ImportRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return write_json_error(stream, 400, "Bad Request", format!("invalid JSON: {e}")),
    };
    match register_or_import_model(&state.dir, &req) {
        Ok(entry) => write_json_response(stream, 200, "OK", &entry),
        Err(e) => write_json_error(stream, 400, "Bad Request", e),
    }
}

fn register_or_import_model(dir: &EngineDir, req: &ImportRequest) -> Result<ModelEntry, String> {
    let raw_path = req.path.trim();
    if raw_path.is_empty() {
        return Err("import path must not be empty".into());
    }
    let input_path = Path::new(raw_path);
    for comp in input_path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!("unsafe import path {raw_path:?}"));
        }
    }

    let models_dir = dir.models_dir();
    let full_path = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else {
        dir.model_path(input_path)
    };
    if !full_path.is_file() {
        return Err(format!("model file not found at {}", full_path.display()));
    }
    let file_name = full_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid file name in {}", full_path.display()))?
        .to_string();
    if !file_name.to_ascii_lowercase().ends_with(".gguf") {
        return Err(format!("expected a .gguf file, got {file_name:?}"));
    }

    // Determine whether the file already sits inside `<engine dir>/models/`.
    let rel_in_store = full_path
        .strip_prefix(&models_dir)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let canon_models = fs::canonicalize(&models_dir).ok()?;
            let canon_full = fs::canonicalize(&full_path).ok()?;
            canon_full
                .strip_prefix(&canon_models)
                .ok()
                .map(Path::to_path_buf)
        });

    if let Some(rel) = rel_in_store {
        let comps: Vec<String> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
            .collect();
        let rel_str = comps.join("/");
        let repo = if let Some(r) = req.repo.as_deref().filter(|s| !s.is_empty()) {
            r.to_string()
        } else if comps.len() >= 3 {
            format!("{}/{}", comps[0], comps[1])
        } else if comps.len() == 2 {
            format!("local/{}", comps[0])
        } else if let Some(cat) = crate::catalog::find_by_repo_and_file("", &file_name) {
            cat.repo
        } else {
            "local/import".to_string()
        };
        let id = req
            .id
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| store::derive_model_id(&repo, &file_name));
        let (bytes, sha256) = sha256_file(&full_path)?;

        // Check for a sibling `mmproj-*.gguf` in the same folder.
        let mmproj = full_path
            .parent()
            .and_then(|parent| {
                fs::read_dir(parent).ok()?.flatten().find_map(|e| {
                    let fname = e.file_name().to_str()?.to_string();
                    let lower = fname.to_ascii_lowercase();
                    if lower.starts_with("mmproj-") && lower.ends_with(".gguf") && e.path().is_file() {
                        Some(fname)
                    } else {
                        None
                    }
                })
            })
            .map(|mm_name| {
                if comps.len() >= 2 {
                    let prefix = comps[..comps.len() - 1].join("/");
                    format!("{prefix}/{mm_name}")
                } else {
                    mm_name
                }
            });

        let entry = ModelEntry {
            id,
            path: rel_str,
            bytes,
            sha256,
            source: ModelSource::Import,
            repo,
            file: file_name,
            mmproj,
            added_ms: now_ms(),
        };
        store::upsert_entry(dir, entry.clone())?;
        Ok(entry)
    } else {
        let repo = req
            .repo
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| crate::catalog::find_by_repo_and_file("", &file_name).map(|c| c.repo))
            .unwrap_or_else(|| "local/import".to_string());
        let id = req
            .id
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| store::derive_model_id(&repo, &file_name));
        let bytes = fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
        let cand = store::ImportCandidate {
            id,
            repo,
            file: file_name,
            path: full_path,
            bytes,
            mmproj_path: None,
            origin: "upload".into(),
        };
        store::import_candidate(dir, &cand, true)
    }
}

fn handle_post_start(stream: &mut TcpStream, state: &AgentState, body: &[u8]) -> io::Result<()> {
    let req: StartRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return write_json_error(stream, 400, "Bad Request", format!("invalid JSON: {e}")),
    };
    let model = req.model.trim();
    if model.is_empty() {
        return write_json_error(stream, 400, "Bad Request", "model id must not be empty");
    }
    match state.supervisor.start(&state.dir, model, req.port, req.ctx) {
        Ok(status) => write_json_response(stream, 200, "OK", &status),
        Err(e) => write_json_error(stream, 400, "Bad Request", e),
    }
}

fn handle_post_stop(stream: &mut TcpStream, state: &AgentState) -> io::Result<()> {
    state.supervisor.stop();
    let status = state.supervisor.status();
    write_json_response(stream, 200, "OK", &status)
}

fn handle_get_log(stream: &mut TcpStream, state: &AgentState) -> io::Result<()> {
    let mem = state.supervisor.log_tail(LOG_RING_CAPACITY);
    let lines = if !mem.is_empty() {
        mem
    } else {
        let log_path = state.dir.server_log();
        match fs::read_to_string(log_path) {
            Ok(text) => {
                let all: Vec<&str> = text.lines().collect();
                let skip = all.len().saturating_sub(LOG_RING_CAPACITY);
                all.into_iter().skip(skip).map(str::to_string).collect()
            }
            Err(_) => Vec::new(),
        }
    };
    write_json_response(stream, 200, "OK", &NodeLogResponse { lines })
}

fn handle_post_rpc_start(
    stream: &mut TcpStream,
    state: &AgentState,
    body: &[u8],
) -> io::Result<()> {
    let req: RpcStartRequest = if body.is_empty() {
        RpcStartRequest {
            port: DEFAULT_RPC_PORT,
            host: None,
            cache: false,
        }
    } else {
        match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(e) => {
                return write_json_error(stream, 400, "Bad Request", format!("invalid JSON: {e}"))
            }
        }
    };
    let host = req
        .host
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| state.listen_ip.to_string());
    match state.rpc.start(&state.dir, &host, req.port, req.cache) {
        Ok(status) => write_json_response(stream, 200, "OK", &status),
        Err(e) => write_json_error(stream, 400, "Bad Request", e),
    }
}

fn handle_post_rpc_stop(stream: &mut TcpStream, state: &AgentState) -> io::Result<()> {
    state.rpc.stop();
    let status = state.rpc.status();
    write_json_response(stream, 200, "OK", &status)
}

fn resolve_upstream_port(state: &AgentState) -> Option<u16> {
    if let ServerStatus::Running { port, .. } = state.supervisor.status() {
        return Some(port);
    }
    if state.restricted {
        // A worker only ever proxies to the server it started itself.
        return None;
    }
    if state.dir.settings_file().is_file() || state.dir.api_key_file().is_file() {
        if let Ok(settings) = EngineSettings::load(&state.dir) {
            return Some(settings.port);
        }
    }
    None
}

fn handle_v1_proxy(
    stream: &mut TcpStream,
    state: &AgentState,
    req: &HttpRequest,
) -> io::Result<()> {
    let Some(port) = resolve_upstream_port(state) else {
        return write_json_error(stream, 503, "Service Unavailable", "no model is running");
    };

    let upstream_url = format!("http://127.0.0.1:{port}{}", req.raw_target);
    let api_key = fs::read_to_string(state.dir.api_key_file())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();

    let mut builder = ureq::http::Request::builder()
        .method(req.method.as_str())
        .uri(&upstream_url);

    for (k, v) in &req.headers {
        if k.eq_ignore_ascii_case("authorization")
            || k.eq_ignore_ascii_case("host")
            || k.eq_ignore_ascii_case("connection")
            || k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        builder = builder.header(k.as_str(), v.as_str());
    }

    if let Some(key) = &api_key {
        builder = builder.header("Authorization", format!("Bearer {key}"));
    }

    let mut resp = if req.body.is_empty()
        && matches!(
            req.method.as_str(),
            "GET" | "HEAD" | "DELETE" | "OPTIONS"
        )
    {
        let http_req = match builder.body(()) {
            Ok(r) => r,
            Err(e) => return write_json_error(stream, 500, "Internal Server Error", e.to_string()),
        };
        match agent.run(http_req) {
            Ok(r) => r,
            Err(_) => {
                return write_json_error(stream, 503, "Service Unavailable", "no model is running");
            }
        }
    } else {
        let http_req = match builder.body(req.body.clone()) {
            Ok(r) => r,
            Err(e) => return write_json_error(stream, 500, "Internal Server Error", e.to_string()),
        };
        match agent.run(http_req) {
            Ok(r) => r,
            Err(_) => {
                return write_json_error(stream, 503, "Service Unavailable", "no model is running");
            }
        }
    };

    let code = resp.status().as_u16();
    let reason = resp.status().canonical_reason().unwrap_or("OK");
    let mut response_head = format!("HTTP/1.1 {code} {reason}\r\n");
    for (k, v) in resp.headers() {
        let name = k.as_str();
        if name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        if let Ok(val_str) = v.to_str() {
            response_head.push_str(&format!("{name}: {val_str}\r\n"));
        }
    }
    response_head.push_str("Connection: close\r\n\r\n");
    stream.write_all(response_head.as_bytes())?;
    stream.flush()?;

    // Stream the upstream body chunk by chunk so SSE (`text/event-stream`) passes through live.
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                stream.write_all(&buf[..n])?;
                stream.flush()?;
            }
            Err(_) => break,
        }
    }
    let _ = server::LOG_RING_CAPACITY;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into()
    }

    #[test]
    fn rejects_missing_or_wrong_token_with_401_and_accepts_valid_token() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let token = "secret-agent-token-0123456789abcdef".to_string();
        let running = spawn(dir, "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
        let base = format!("http://{}", running.addr());
        let client = http_agent();

        // 1. Missing Authorization header -> 401 with empty body.
        let mut r1 = client.get(&format!("{base}/node")).call().unwrap();
        assert_eq!(r1.status().as_u16(), 401);
        let b1 = r1.body_mut().read_to_vec().unwrap();
        assert!(b1.is_empty(), "401 must have no body detail");

        // 2. Wrong bearer token -> 401 with empty body.
        let mut r2 = client
            .get(&format!("{base}/node"))
            .header("Authorization", "Bearer wrong-token")
            .call()
            .unwrap();
        assert_eq!(r2.status().as_u16(), 401);
        let b2 = r2.body_mut().read_to_vec().unwrap();
        assert!(b2.is_empty(), "401 must have no body detail");

        // 3. Correct bearer token -> 200 OK.
        let r3 = client
            .get(&format!("{base}/node"))
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .unwrap();
        assert_eq!(r3.status().as_u16(), 200);
    }

    #[test]
    fn get_node_returns_json_with_hardware_and_models_and_start_missing_returns_json_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        let model_rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf";
        let model_abs = dir.model_path(model_rel);
        fs::create_dir_all(model_abs.parent().unwrap()).unwrap();
        fs::write(&model_abs, b"gguf-bytes").unwrap();
        store::upsert_entry(
            &dir,
            ModelEntry {
                id: "Qwen3.5-2B:UD-Q4_K_XL".into(),
                path: model_rel.into(),
                bytes: 10,
                sha256: "abc".into(),
                source: ModelSource::Hf,
                repo: "unsloth/Qwen3.5-2B-GGUF".into(),
                file: "Qwen3.5-2B-UD-Q4_K_XL.gguf".into(),
                mmproj: None,
                added_ms: 42,
            },
        )
        .unwrap();

        let token = "node-test-token".to_string();
        let running = spawn(dir, "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
        let base = format!("http://{}", running.addr());
        let auth = format!("Bearer {token}");
        let client = http_agent();

        // GET /node returns JSON with hardware and models.
        let mut resp = client
            .get(&format!("{base}/node"))
            .header("Authorization", &auth)
            .call()
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body = resp.body_mut().read_to_vec().unwrap();
        let info: NodeInfo = serde_json::from_slice(&body).unwrap();
        assert!(info.hardware.cpu_logical_cores >= 1);
        assert_eq!(info.models.len(), 1);
        assert_eq!(info.models[0].id, "Qwen3.5-2B:UD-Q4_K_XL");
        assert_eq!(info.server, ServerStatus::Stopped);

        // POST /node/start for a missing model returns a JSON error.
        let start_payload = serde_json::to_vec(&StartRequest {
            model: "nonexistent-model:Q4".into(),
            ctx: None,
            port: None,
        })
        .unwrap();
        let mut start_resp = client
            .post(&format!("{base}/node/start"))
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(&start_payload)
            .unwrap();
        assert_eq!(start_resp.status().as_u16(), 400);
        let err_body = start_resp.body_mut().read_to_vec().unwrap();
        let err_json: ErrorResponse = serde_json::from_slice(&err_body).unwrap();
        assert!(
            err_json.error.contains("nonexistent-model:Q4"),
            "unexpected error JSON: {:?}",
            err_json
        );
    }

    #[test]
    fn v1_models_proxies_to_fake_upstream_and_passes_api_key_header_or_503_when_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let token = "proxy-test-token".to_string();
        let running = spawn(dir.clone(), "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
        let base = format!("http://{}", running.addr());
        let auth = format!("Bearer {token}");
        let client = http_agent();

        // 1. When no model is running, /v1/models returns 503 with JSON error.
        let mut r503 = client
            .get(&format!("{base}/v1/models"))
            .header("Authorization", &auth)
            .call()
            .unwrap();
        assert_eq!(r503.status().as_u16(), 503);
        let err503: ErrorResponse =
            serde_json::from_slice(&r503.body_mut().read_to_vec().unwrap()).unwrap();
        assert!(err503.error.contains("no model is running"));

        // 2. Start a fake upstream TcpListener posing as llama-server on the port in settings.json,
        // and write `<engine dir>/run/api-key`.
        let fake_upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_port = fake_upstream.local_addr().unwrap().port();
        let settings = EngineSettings {
            port: upstream_port,
            ..Default::default()
        };
        settings.save(&dir).unwrap();

        fs::create_dir_all(dir.run_dir()).unwrap();
        let llama_api_key = "llama-server-internal-api-key-998877";
        fs::write(dir.api_key_file(), llama_api_key).unwrap();

        let upstream_handle = std::thread::spawn(move || {
            let (mut stream, _) = fake_upstream.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            let mut seen_auth = None;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let t = h.trim();
                if t.is_empty() {
                    break;
                }
                if let Some((k, v)) = t.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("authorization") {
                        seen_auth = Some(v.trim().to_string());
                    }
                }
            }
            let body = r#"{"object":"list","data":[{"id":"Qwen3.5-4B:UD-Q4_K_XL"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
            (req_line, seen_auth)
        });

        let mut proxied = client
            .get(&format!("{base}/v1/models"))
            .header("Authorization", &auth)
            .call()
            .unwrap();
        assert_eq!(proxied.status().as_u16(), 200);
        let proxied_body = proxied.body_mut().read_to_vec().unwrap();
        let proxied_json: serde_json::Value = serde_json::from_slice(&proxied_body).unwrap();
        assert_eq!(proxied_json["data"][0]["id"], "Qwen3.5-4B:UD-Q4_K_XL");

        let (upstream_req_line, upstream_auth) = upstream_handle.join().unwrap();
        assert!(upstream_req_line.starts_with("GET /v1/models HTTP/1.1"));
        assert_eq!(
            upstream_auth.as_deref(),
            Some("Bearer llama-server-internal-api-key-998877")
        );
    }

    #[test]
    fn token_file_permission_check_refuses_group_or_world_readable() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("agent-token");
        fs::write(&token_path, "0123456789abcdef\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            // World-readable (0644) must be refused.
            fs::set_permissions(&token_path, fs::Permissions::from_mode(0o644)).unwrap();
            let err1 = read_token_file(&token_path).unwrap_err();
            assert!(err1.contains("refusing token file"), "got: {err1}");

            // Group-readable (0640) must be refused.
            fs::set_permissions(&token_path, fs::Permissions::from_mode(0o640)).unwrap();
            let err2 = read_token_file(&token_path).unwrap_err();
            assert!(err2.contains("refusing token file"), "got: {err2}");

            // Owner-only (0600) must be accepted.
            fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
            let tok = read_token_file(&token_path).unwrap();
            assert_eq!(tok, "0123456789abcdef");
        }
    }

    #[test]
    fn import_route_registers_uploaded_gguf_in_node_store() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let rel = "unsloth/Qwen3.5-4B-GGUF/Qwen3.5-4B-UD-Q4_K_XL.gguf";
        let full = dir.model_path(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, b"uploaded-gguf-payload").unwrap();

        let token = "import-token".to_string();
        let running = spawn(dir.clone(), "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
        let base = format!("http://{}", running.addr());
        let client = http_agent();

        let body = serde_json::to_vec(&ImportRequest {
            path: rel.to_string(),
            id: None,
            repo: None,
        })
        .unwrap();
        let mut resp = client
            .post(&format!("{base}/node/import"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(&body)
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let entry: ModelEntry =
            serde_json::from_slice(&resp.body_mut().read_to_vec().unwrap()).unwrap();
        assert_eq!(entry.id, "Qwen3.5-4B:UD-Q4_K_XL");
        assert_eq!(entry.bytes, b"uploaded-gguf-payload".len() as u64);

        let indexed = store::load_index(&dir).unwrap();
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed[0].id, "Qwen3.5-4B:UD-Q4_K_XL");
    }

    #[test]
    fn pull_progress_log_stop_and_rpc_routes_work() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        // Set up a mock HF server for POST /node/pull.
        let payload = b"mock-gguf-contents-for-pull".to_vec();
        let sha = store::sha256_bytes(&payload);
        let hf_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let hf_addr = hf_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in hf_listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let mut s = stream;
                if path == "/api/models/unsloth/Qwen3.5-2B-GGUF/tree/main" {
                    let body = serde_json::json!([{
                        "path": "Qwen3.5-2B-UD-Q4_K_XL.gguf",
                        "lfs": { "oid": sha }
                    }])
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = s.write_all(resp.as_bytes());
                } else if path == "/unsloth/Qwen3.5-2B-GGUF/resolve/main/Qwen3.5-2B-UD-Q4_K_XL.gguf" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = s.write_all(hdr.as_bytes());
                    let _ = s.write_all(&payload);
                } else {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        // Write a server.log file to verify GET /node/log.
        fs::create_dir_all(dir.run_dir()).unwrap();
        fs::write(dir.server_log(), "line 1\nline 2\n").unwrap();

        let token = "routes-token".to_string();
        let running = spawn(dir.clone(), "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
        let base = format!("http://{}", running.addr());
        let auth = format!("Bearer {token}");
        let client = http_agent();

        // POST /node/pull + poll GET /node/progress until completed.
        let pull_body = serde_json::to_vec(&PullRequest {
            spec: "Qwen3.5-2B:UD-Q4_K_XL".into(),
            vision: false,
            base_url: Some(format!("http://{hf_addr}")),
        })
        .unwrap();
        let pull_resp = client
            .post(&format!("{base}/node/pull"))
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(&pull_body)
            .unwrap();
        assert_eq!(pull_resp.status().as_u16(), 200);

        let mut completed = false;
        for _ in 0..50 {
            let mut pr = client
                .get(&format!("{base}/node/progress"))
                .header("Authorization", &auth)
                .call()
                .unwrap();
            let prog: PullProgress =
                serde_json::from_slice(&pr.body_mut().read_to_vec().unwrap()).unwrap();
            if prog.state == PullState::Completed {
                assert_eq!(prog.model_id.as_deref(), Some("Qwen3.5-2B:UD-Q4_K_XL"));
                assert_eq!(prog.done, 27);
                completed = true;
                break;
            }
            assert_ne!(prog.state, PullState::Failed, "pull failed: {:?}", prog.error);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(completed, "background pull did not complete in time");

        // GET /node/log returns log lines.
        let mut log_resp = client
            .get(&format!("{base}/node/log"))
            .header("Authorization", &auth)
            .call()
            .unwrap();
        assert_eq!(log_resp.status().as_u16(), 200);
        let log_json: NodeLogResponse =
            serde_json::from_slice(&log_resp.body_mut().read_to_vec().unwrap()).unwrap();
        assert_eq!(log_json.lines, vec!["line 1", "line 2"]);

        // POST /node/stop returns Stopped status.
        let mut stop_resp = client
            .post(&format!("{base}/node/stop"))
            .header("Authorization", &auth)
            .send(&[])
            .unwrap();
        assert_eq!(stop_resp.status().as_u16(), 200);
        let st: ServerStatus =
            serde_json::from_slice(&stop_resp.body_mut().read_to_vec().unwrap()).unwrap();
        assert_eq!(st, ServerStatus::Stopped);

        // POST /node/rpc/stop returns Stopped status.
        let mut rpc_stop = client
            .post(&format!("{base}/node/rpc/stop"))
            .header("Authorization", &auth)
            .send(&[])
            .unwrap();
        assert_eq!(rpc_stop.status().as_u16(), 200);
        let rst: RpcStatus =
            serde_json::from_slice(&rpc_stop.body_mut().read_to_vec().unwrap()).unwrap();
        assert_eq!(rst, RpcStatus::Stopped);
    }
}
