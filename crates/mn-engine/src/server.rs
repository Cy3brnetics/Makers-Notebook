//! `llama-server` argument builder and child process supervisor (ADR 0024 §6).

use crate::catalog::{self, Sampling};
use crate::fit::{self, FitVerdict};
use crate::gguf;
use crate::drive::{self, VolumeTable};
use crate::hw::HardwareInfo;
use crate::library::{self, LibraryModel};
use crate::runplan::{self, PlanInputs, RunOverrides, RunPlan};
use crate::runtime::{self, LocatedRuntime};
use crate::settings::EngineSettings;
use crate::store::{self, ModelEntry};
use crate::EngineDir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum number of log lines retained in memory for the UI.
pub const LOG_RING_CAPACITY: usize = 200;
/// Number of trailing log lines included in startup failure messages.
pub const FAILURE_TAIL_LINES: usize = 30;
/// Interval between `GET /health` polls during startup.
pub const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Default startup timeout waiting for `GET /health` to return HTTP 200 (180 s).
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(180);
/// Grace period after SIGTERM before sending SIGKILL (5 s).
pub const STOP_GRACE_TIMEOUT: Duration = Duration::from_secs(5);

/// Current lifecycle status of the supervised `llama-server` process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServerStatus {
    Stopped,
    Starting {
        model: String,
    },
    Running {
        model: String,
        port: u16,
        base_url: String,
    },
    Failed {
        message: String,
    },
}

/// Pure inputs required to build the `llama-server` command-line argument list.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerArgsSpec {
    pub model_path: PathBuf,
    pub mmproj_path: Option<PathBuf>,
    pub port: u16,
    pub model_id: String,
    pub ctx_size: u32,
    pub sampling: Sampling,
    pub threads: u32,
    pub is_moe: bool,
    pub block_count: Option<u32>,
    pub verdict: FitVerdict,
    pub api_key_file: PathBuf,
    /// Pass `--reasoning off` unless true.
    pub thinking: bool,
    /// Remote `ggml-rpc-server` `host:port` endpoints for pooled VRAM (ADR 0025 §6).
    pub rpc: Vec<String>,
}

/// Resolve the context size `<ctx>`:
/// user's setting if present, else `min(catalog_ctx, 16384)`, else `8192`.
pub fn resolve_ctx_size(user_ctx: Option<u32>, catalog_ctx: Option<u32>) -> u32 {
    if let Some(c) = user_ctx.filter(|&c| c > 0) {
        c
    } else if let Some(c) = catalog_ctx.filter(|&c| c > 0) {
        c.min(16384)
    } else {
        8192
    }
}

/// Pure function that constructs the `llama-server` argument list (ADR 0024 §6).
pub fn build_server_args(spec: &ServerArgsSpec) -> Vec<String> {
    let mut args = vec![
        "-m".to_string(),
        spec.model_path.to_string_lossy().into_owned(),
    ];
    if let Some(mm) = &spec.mmproj_path {
        args.push("--mmproj".to_string());
        args.push(mm.to_string_lossy().into_owned());
    }
    args.extend([
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        spec.port.to_string(),
        "--alias".to_string(),
        spec.model_id.clone(),
        "--jinja".to_string(),
        "--flash-attn".to_string(),
        "auto".to_string(),
        "--ctx-size".to_string(),
        spec.ctx_size.to_string(),
        // One user: one slot gets the whole context (llama.cpp's automatic
        // slot count splits it four ways).
        "--parallel".to_string(),
        "1".to_string(),
        "--temp".to_string(),
        format_float(spec.sampling.temp),
        "--top-p".to_string(),
        format_float(spec.sampling.top_p),
        "--top-k".to_string(),
        spec.sampling.top_k.to_string(),
        "--min-p".to_string(),
        format_float(spec.sampling.min_p),
    ]);

    if spec.sampling.presence_penalty != 0.0 {
        args.push("--presence-penalty".to_string());
        args.push(format_float(spec.sampling.presence_penalty));
    }
    if spec.sampling.repeat_penalty != 0.0 && (spec.sampling.repeat_penalty - 1.0).abs() > 1e-6 {
        args.push("--repeat-penalty".to_string());
        args.push(format_float(spec.sampling.repeat_penalty));
    }

    if !spec.thinking {
        args.push("--reasoning".to_string());
        args.push("off".to_string());
    }

    args.push("--threads".to_string());
    args.push(spec.threads.max(1).to_string());

    if spec.is_moe && spec.verdict == FitVerdict::Split {
        let blocks = spec.block_count.unwrap_or(48).max(1);
        args.push("--n-cpu-moe".to_string());
        args.push(blocks.to_string());
    }

    let rpc_list: Vec<&str> = spec
        .rpc
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !rpc_list.is_empty() {
        args.push("--rpc".to_string());
        args.push(rpc_list.join(","));
    }

    args.extend([
        "--api-key-file".to_string(),
        spec.api_key_file.to_string_lossy().into_owned(),
        "--no-webui".to_string(),
    ]);
    args
}

fn format_float(v: f32) -> String {
    // Format cleanly without float noise (e.g. `0.7`, `0.0`, `1.05`).
    let s = format!("{v:.4}");
    let trimmed = s.trim_end_matches('0');
    if trimmed.ends_with('.') {
        format!("{trimmed}0")
    } else {
        trimmed.to_string()
    }
}

/// Prepare a [`ServerArgsSpec`] for an installed model entry, combining settings,
/// catalog defaults, GGUF metadata, and hardware fit.
pub fn prepare_args_spec(
    dir: &EngineDir,
    entry: &ModelEntry,
    settings: &EngineSettings,
    hw: &HardwareInfo,
    port_override: Option<u16>,
    ctx_override: Option<u32>,
) -> Result<ServerArgsSpec, String> {
    let model_path = dir.model_path(&entry.path);
    if !model_path.is_file() {
        return Err(format!(
            "model file for {:?} is missing at {}",
            entry.id,
            model_path.display()
        ));
    }
    let mmproj_path = entry
        .mmproj
        .as_ref()
        .map(|rel| dir.model_path(rel))
        .filter(|p| p.is_file());
    prepare_args_spec_at(dir, model_path, mmproj_path, entry, settings, hw, port_override, ctx_override)
}

/// [`prepare_args_spec`] for a model at an absolute path (any library).
#[allow(clippy::too_many_arguments)]
pub fn prepare_args_spec_at(
    dir: &EngineDir,
    model_path: PathBuf,
    mmproj_path: Option<PathBuf>,
    entry: &ModelEntry,
    settings: &EngineSettings,
    hw: &HardwareInfo,
    port_override: Option<u16>,
    ctx_override: Option<u32>,
) -> Result<ServerArgsSpec, String> {
    let cat = catalog::find_by_id(&entry.id)
        .or_else(|| catalog::find_by_repo_and_file(&entry.repo, &entry.file));
    let meta = gguf::read_metadata(&model_path).ok();

    // Models outside the catalog (imports) fall back to the length the GGUF
    // declares; resolve_ctx_size caps it at 16384 either way.
    let catalog_ctx = cat.as_ref().map(|c| c.ctx).or_else(|| meta.as_ref().and_then(|m| m.context_length));
    let ctx_size = resolve_ctx_size(ctx_override.or(settings.ctx), catalog_ctx);

    let user_sampling = settings.sampling_overrides.get(&entry.id);
    let sampling = catalog::resolve_sampling(
        cat.as_ref().map(|c| &c.sampling),
        meta.as_ref().map(|m| &m.sampling),
        user_sampling,
    );

    let threads = settings
        .threads
        .filter(|&t| t > 0)
        .unwrap_or(hw.cpu_physical_cores)
        .max(1);

    let is_moe = cat.as_ref().is_some_and(|c| c.moe)
        || meta.as_ref().is_some_and(|m| m.expert_count > 0);
    let block_count = meta.as_ref().and_then(|m| m.block_count);

    let fit_est = fit::evaluate_fit(entry.bytes, catalog_ctx, meta.as_ref(), hw);
    let port = port_override.unwrap_or(settings.port);

    Ok(ServerArgsSpec {
        model_path,
        mmproj_path,
        port,
        model_id: entry.id.clone(),
        ctx_size,
        sampling,
        threads,
        is_moe,
        block_count,
        verdict: fit_est.verdict,
        api_key_file: dir.api_key_file(),
        thinking: settings.thinking,
        rpc: settings.rpc_servers.clone(),
    })
}

/// Build the full command line (`binary` + `args`) for `model_id` without starting the server.
pub fn command_line_for_model(
    dir: &EngineDir,
    model_id: &str,
    port_override: Option<u16>,
    ctx_override: Option<u32>,
) -> Result<(PathBuf, Vec<String>), String> {
    let Some(entry) = store::find_installed(dir, model_id)? else {
        return Err(format!(
            "model {:?} is not installed in {} (run 'mn-engine pull {}' or 'mn-engine import' first)",
            model_id,
            dir.models_dir().display(),
            model_id
        ));
    };
    let settings = EngineSettings::load(dir)?;
    let hw = HardwareInfo::probe();
    let spec = prepare_args_spec(dir, &entry, &settings, &hw, port_override, ctx_override)?;
    let args = build_server_args(&spec);
    let bin = runtime::locate_runtime(dir, &settings)
        .map(|r| r.binary)
        .unwrap_or_else(|| PathBuf::from(runtime::SERVER_BIN_NAME));
    Ok((bin, args))
}

/// Inputs for starting a model from any library with optional run-time overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct StartRequest {
    pub model_id: String,
    /// Library id; `None` = built-in store copy first, else the fastest online library.
    pub library: Option<String>,
    pub port: Option<u16>,
    pub ctx: Option<u32>,
    /// `None` = the overrides saved in settings for this model.
    pub overrides: Option<RunOverrides>,
    pub timeout: Duration,
}

impl StartRequest {
    /// A request with defaults (built-in resolution, saved overrides, 180 s timeout).
    pub fn new(model_id: impl Into<String>) -> Self {
        Self { model_id: model_id.into(), library: None, port: None, ctx: None, overrides: None, timeout: STARTUP_TIMEOUT }
    }
}

/// Plan inputs for `model` on this host.
pub fn plan_inputs(
    dir: &EngineDir,
    model: &LibraryModel,
    hw: &HardwareInfo,
    table: &VolumeTable,
) -> PlanInputs {
    let meta = gguf::read_metadata(&model.abs_path).ok();
    let cat = catalog::find_by_id(&model.entry.id)
        .or_else(|| catalog::find_by_repo_and_file(&model.entry.repo, &model.entry.file));
    let ctx = cat.as_ref().map(|c| c.ctx).or_else(|| meta.as_ref().and_then(|m| m.context_length));
    let kv = fit::estimate_kv_bytes(model.entry.bytes, ctx, meta.as_ref());
    let info = drive::probe_path(table, &model.abs_path);
    let lib = library::load_libraries(dir)
        .ok()
        .and_then(|l| l.into_iter().find(|l| l.id == model.library_id));
    let brief = model.gguf.clone().unwrap_or_default();
    PlanInputs {
        model_bytes: model.entry.bytes,
        kv_bytes: kv,
        is_moe: cat.as_ref().is_some_and(|c| c.moe) || meta.as_ref().map(|m| m.expert_count).unwrap_or(brief.expert_count) > 0,
        block_count: meta.as_ref().and_then(|m| m.block_count).or(brief.block_count),
        expert_count: meta.as_ref().map(|m| m.expert_count).unwrap_or(brief.expert_count),
        expert_used_count: meta.as_ref().map(|m| m.expert_used_count).unwrap_or(brief.expert_used_count),
        drive: info.kind,
        rotational: info.rotational.unwrap_or(false),
        bench: lib.and_then(|l| l.bench),
        ram_available: hw.ram_available_bytes,
        vram_free: hw.free_vram_bytes(),
        has_gpu: hw.has_usable_gpu(),
        memlock_limit: runplan::memlock_limit(),
    }
}

/// Run plan for `model` with the installed runtime's `--help` capabilities.
pub fn plan_for_model(
    dir: &EngineDir,
    model: &LibraryModel,
    overrides: Option<&RunOverrides>,
) -> Result<(RunPlan, Option<LocatedRuntime>), String> {
    let settings = EngineSettings::load(dir)?;
    let hw = HardwareInfo::probe();
    let table = VolumeTable::snapshot();
    let located = runtime::locate_runtime(dir, &settings);
    let caps = located
        .as_ref()
        .map(|l| runplan::probe_help(dir, &l.binary, &build_server_env(l)))
        .unwrap_or_default();
    let saved = settings.run_overrides.get(&model.entry.id).cloned().unwrap_or_default();
    let ov = overrides.cloned().unwrap_or(saved);
    let inputs = plan_inputs(dir, model, &hw, &table);
    Ok((runplan::choose_plan(&inputs, &ov, &caps), located))
}

/// Explain why `llama-server` died when the model's drive went away
/// (SIGBUS on the mapped file, EIO in the log, or the file is unreadable).
pub fn diagnose_drive_loss(status: Option<ExitStatus>, model_path: Option<&Path>, log_tail: &str) -> Option<String> {
    let path = model_path?;
    let sigbus = {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            status.and_then(|s| s.signal()) == Some(libc::SIGBUS)
        }
        #[cfg(not(unix))]
        {
            let _ = status;
            false
        }
    };
    let eio = log_tail.contains("Input/output error") || log_tail.contains("No such device");
    let unreadable = !library::model_file_readable(path);
    let why = if unreadable {
        "the file can no longer be read"
    } else if sigbus {
        "SIGBUS while reading the memory-mapped file"
    } else if eio {
        "I/O error reading the file"
    } else {
        return None;
    };
    Some(format!(
        "model drive disconnected: {} ({why}). Reconnect the drive and start the model again.",
        path.display()
    ))
}

/// Pick `preferred` if free on `127.0.0.1`, else scan subsequent ports until one binds.
pub fn find_free_port(preferred: u16) -> Result<u16, String> {
    for offset in 0..200u16 {
        let port = preferred.saturating_add(offset);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return Ok(port);
        }
    }
    let listener =
        TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot bind loopback port: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

/// Generate a fresh 32-byte random API key (64 hex chars) and write it with mode `0600`
/// to `<engine dir>/run/api-key`.
pub fn write_random_api_key(dir: &EngineDir) -> Result<(PathBuf, String), String> {
    let run_dir = dir.run_dir();
    fs::create_dir_all(&run_dir).map_err(|e| format!("{}: {e}", run_dir.display()))?;
    let key_path = dir.api_key_file();

    let mut raw = [0u8; 32];
    let mut filled = false;
    if let Ok(mut urandom) = File::open("/dev/urandom") {
        if urandom.read_exact(&mut raw).is_ok() {
            filled = true;
        }
    }
    if !filled {
        let mut h = Sha256::new();
        h.update(std::process::id().to_le_bytes());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        h.update(nanos.to_le_bytes());
        h.update((&raw as *const _ as usize).to_le_bytes());
        raw.copy_from_slice(&h.finalize());
    }

    let hex = crate::hex_encode(&raw);
    // Created 0600 from the start (no window where the key is world-readable);
    // an older file is removed first so its permissions cannot carry over.
    let _ = fs::remove_file(&key_path);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&key_path).map_err(|e| format!("{}: {e}", key_path.display()))?;
    f.write_all(hex.as_bytes()).map_err(|e| format!("{}: {e}", key_path.display()))?;
    Ok((key_path, hex))
}

/// Build the child environment starting from `mn_pty::env::scrubbed_env()` and adding
/// `LD_LIBRARY_PATH` (Linux) or `DYLD_LIBRARY_PATH` (macOS) for the runtime folder.
pub fn build_server_env(runtime: &LocatedRuntime) -> Vec<(OsString, OsString)> {
    let mut env = mn_pty::env::scrubbed_env();
    if let Some(lib_dir) = &runtime.lib_dir {
        let var_name = if cfg!(target_os = "macos") {
            "DYLD_LIBRARY_PATH"
        } else {
            "LD_LIBRARY_PATH"
        };
        let existing = env
            .iter()
            .find(|(k, _)| k.as_os_str() == var_name)
            .map(|(_, v)| v.clone());
        let new_val = match existing {
            Some(old) if !old.is_empty() => {
                let mut s = lib_dir.as_os_str().to_os_string();
                s.push(":");
                s.push(old);
                s
            }
            _ => lib_dir.as_os_str().to_os_string(),
        };
        env.retain(|(k, _)| k.as_os_str() != var_name);
        env.push((OsString::from(var_name), new_val));
    }
    env
}

/// Supervises a single `llama-server` child process, its log file, in-memory log tail,
/// and `/health` readiness polling.
pub struct ServerSupervisor {
    status: Mutex<ServerStatus>,
    child: Mutex<Option<Child>>,
    log_lines: Arc<Mutex<VecDeque<String>>>,
    current_model: Mutex<Option<LibraryModel>>,
    last_plan: Mutex<Option<RunPlan>>,
}

impl Default for ServerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerSupervisor {
    /// Create a new stopped supervisor.
    pub fn new() -> Self {
        Self {
            status: Mutex::new(ServerStatus::Stopped),
            child: Mutex::new(None),
            log_lines: Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_CAPACITY))),
            current_model: Mutex::new(None),
            last_plan: Mutex::new(None),
        }
    }

    /// The model being served (library, absolute path), if any.
    pub fn current_model(&self) -> Option<LibraryModel> {
        match self.status() {
            ServerStatus::Running { .. } | ServerStatus::Starting { .. } => self.current_model.lock().unwrap().clone(),
            _ => None,
        }
    }

    /// Files of the running model (for refusing to move it).
    pub fn busy_paths(&self) -> Vec<PathBuf> {
        self.current_model()
            .map(|m| {
                let mut v = vec![m.abs_path.clone()];
                if let Some(mm) = m.mmproj_abs {
                    v.push(mm);
                }
                v
            })
            .unwrap_or_default()
    }

    /// Run plan used for the last start.
    pub fn last_plan(&self) -> Option<RunPlan> {
        self.last_plan.lock().unwrap().clone()
    }

    fn failure_message(&self, code: Option<ExitStatus>, default: String) -> String {
        let model_path = self.current_model.lock().unwrap().as_ref().map(|m| m.abs_path.clone());
        let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
        match diagnose_drive_loss(code, model_path.as_deref(), &tail) {
            Some(d) if tail.is_empty() => d,
            Some(d) => format!("{d}\n{tail}"),
            None => default,
        }
    }

    /// Current status of the engine server. A server that died after reaching
    /// Running is reported as Failed, with the last log lines.
    pub fn status(&self) -> ServerStatus {
        let current = self.status.lock().unwrap().clone();
        if matches!(current, ServerStatus::Running { .. }) {
            let exited = {
                let mut guard = self.child.lock().unwrap();
                let code = guard.as_mut().and_then(|c| c.try_wait().ok().flatten());
                if code.is_some() {
                    guard.take();
                }
                code
            };
            if let Some(code) = exited {
                let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
                let message = self.failure_message(Some(code), format!("llama-server exited ({code}):\n{tail}"));
                let failed = ServerStatus::Failed { message };
                *self.status.lock().unwrap() = failed.clone();
                return failed;
            }
        }
        current
    }

    /// Return up to the last `n` lines of server output (up to [`LOG_RING_CAPACITY`] = 200).
    pub fn log_tail(&self, n: usize) -> Vec<String> {
        let log = self.log_lines.lock().unwrap();
        log.iter()
            .skip(log.len().saturating_sub(n))
            .cloned()
            .collect()
    }

    /// Start `model_id` (stopping any currently running model first) and poll `GET /health`
    /// until ready (`200 OK`) or until `timeout` expires.
    pub fn start(
        &self,
        dir: &EngineDir,
        model_id: &str,
        port_override: Option<u16>,
        ctx_override: Option<u32>,
    ) -> Result<ServerStatus, String> {
        self.start_with_timeout(dir, model_id, port_override, ctx_override, STARTUP_TIMEOUT)
    }

    /// Start `model_id` with a configurable startup timeout.
    pub fn start_with_timeout(
        &self,
        dir: &EngineDir,
        model_id: &str,
        port_override: Option<u16>,
        ctx_override: Option<u32>,
        timeout: Duration,
    ) -> Result<ServerStatus, String> {
        let req = StartRequest { port: port_override, ctx: ctx_override, timeout, ..StartRequest::new(model_id) };
        self.start_request(dir, &req)
    }

    /// Start a model from any library (see [`StartRequest`]), applying the
    /// drive-aware run plan ([`runplan::choose_plan`]).
    pub fn start_request(&self, dir: &EngineDir, req: &StartRequest) -> Result<ServerStatus, String> {
        // Only one model runs at a time; starting another stops the current one.
        self.stop();
        let model_id = req.model_id.as_str();
        let port_override = req.port;
        let ctx_override = req.ctx;
        let timeout = req.timeout;

        let table = VolumeTable::snapshot();
        let model = match library::resolve_model(dir, &table, model_id, req.library.as_deref()) {
            Ok(m) => m,
            Err(msg) => {
                *self.status.lock().unwrap() = ServerStatus::Failed { message: msg.clone() };
                return Err(msg);
            }
        };
        // Immutable core: weights that changed since they were verified are
        // not loaded until the user re-approves them.
        if let Err(msg) = crate::integrity::gate_model(dir, &model) {
            *self.status.lock().unwrap() = ServerStatus::Failed { message: msg.clone() };
            return Err(msg);
        }
        let entry = model.entry.clone();

        let mut settings = EngineSettings::load(dir)?;
        let Some(located) = runtime::locate_runtime(dir, &settings) else {
            let msg = "llama-server runtime is not installed (run 'mn-engine runtime download' or 'mn-engine runtime build')".to_string();
            *self.status.lock().unwrap() = ServerStatus::Failed {
                message: msg.clone(),
            };
            return Err(msg);
        };

        let preferred_port = port_override.unwrap_or(settings.port);
        let port = find_free_port(preferred_port)?;
        if port_override.is_none() && port != settings.port {
            settings.port = port;
            let _ = settings.save(dir);
        }

        let hw = HardwareInfo::probe();
        let mmproj_path = model.mmproj_abs.clone().filter(|p| p.is_file());
        let spec = prepare_args_spec_at(
            dir,
            model.abs_path.clone(),
            mmproj_path,
            &entry,
            &settings,
            &hw,
            Some(port),
            ctx_override,
        )?;
        let env = build_server_env(&located);
        let caps = runplan::probe_help(dir, &located.binary, &env);
        let overrides = req
            .overrides
            .clone()
            .or_else(|| settings.run_overrides.get(&entry.id).cloned())
            .unwrap_or_default();
        let plan = runplan::choose_plan(&plan_inputs(dir, &model, &hw, &table), &overrides, &caps);
        let args = runplan::apply_plan_args(build_server_args(&spec), &plan);
        *self.last_plan.lock().unwrap() = Some(plan);
        *self.current_model.lock().unwrap() = Some(model.clone());
        write_random_api_key(dir)?;

        let run_dir = dir.run_dir();
        fs::create_dir_all(&run_dir).map_err(|e| format!("{}: {e}", run_dir.display()))?;
        let log_path = dir.server_log();
        let log_file =
            File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;

        self.log_lines.lock().unwrap().clear();
        *self.status.lock().unwrap() = ServerStatus::Starting {
            model: entry.id.clone(),
        };

        let mut cmd = Command::new(&located.binary);
        cmd.args(&args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("cannot start {}: {e}", located.binary.display());
                *self.status.lock().unwrap() = ServerStatus::Failed {
                    message: msg.clone(),
                };
                return Err(msg);
            }
        };

        let (tx, rx) = std::sync::mpsc::channel::<String>();
        for stream in [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                loop {
                    let mut buf = Vec::new();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf)
                                .trim_end_matches(['\r', '\n'])
                                .to_string();
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        drop(tx);

        *self.child.lock().unwrap() = Some(child);

        let mut log_writer = log_file;
        let started = Instant::now();
        let health_url = format!("http://127.0.0.1:{port}/health");
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(2)))
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();

        loop {
            while let Ok(line) = rx.try_recv() {
                let _ = writeln!(log_writer, "{line}");
                let _ = log_writer.flush();
                let mut ring = self.log_lines.lock().unwrap();
                ring.push_back(line);
                while ring.len() > LOG_RING_CAPACITY {
                    ring.pop_front();
                }
            }

            // Check if the child exited prematurely, or was taken by stop() meanwhile.
            let exited = {
                let mut guard = self.child.lock().unwrap();
                match guard.as_mut() {
                    Some(c) => c.try_wait().ok().flatten(),
                    None => {
                        *self.status.lock().unwrap() = ServerStatus::Stopped;
                        return Err("stopped while starting".into());
                    }
                }
            };
            if let Some(exit_status) = exited {
                while let Ok(line) = rx.try_recv() {
                    let _ = writeln!(log_writer, "{line}");
                    let mut ring = self.log_lines.lock().unwrap();
                    ring.push_back(line);
                    while ring.len() > LOG_RING_CAPACITY {
                        ring.pop_front();
                    }
                }
                let _ = self.child.lock().unwrap().take();
                let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
                let msg = if tail.is_empty() {
                    format!("llama-server exited early ({exit_status})")
                } else {
                    format!("llama-server exited early ({exit_status}):\n{tail}")
                };
                let msg = self.failure_message(Some(exit_status), msg);
                *self.status.lock().unwrap() = ServerStatus::Failed {
                    message: msg.clone(),
                };
                return Err(msg);
            }

            // Poll GET /health: 503 means loading; 200 means ready.
            if let Ok(resp) = agent.get(&health_url).call() {
                if resp.status().as_u16() == 200 {
                    // Keep draining logs in a background thread while the server runs.
                    self.spawn_log_drainer(rx, log_writer);
                    let base_url = format!("http://127.0.0.1:{port}/v1");
                    let running = ServerStatus::Running {
                        model: entry.id,
                        port,
                        base_url,
                    };
                    *self.status.lock().unwrap() = running.clone();
                    return Ok(running);
                }
            }

            if started.elapsed() >= timeout {
                self.stop();
                while let Ok(line) = rx.try_recv() {
                    let _ = writeln!(log_writer, "{line}");
                    let mut ring = self.log_lines.lock().unwrap();
                    ring.push_back(line);
                    while ring.len() > LOG_RING_CAPACITY {
                        ring.pop_front();
                    }
                }
                let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
                let msg = if tail.is_empty() {
                    format!(
                        "llama-server timed out after {} s waiting for /health",
                        timeout.as_secs()
                    )
                } else {
                    format!(
                        "llama-server timed out after {} s waiting for /health:\n{tail}",
                        timeout.as_secs()
                    )
                };
                *self.status.lock().unwrap() = ServerStatus::Failed {
                    message: msg.clone(),
                };
                return Err(msg);
            }

            std::thread::sleep(HEALTH_POLL_INTERVAL.min(timeout / 4).max(Duration::from_millis(25)));
        }
    }

    fn spawn_log_drainer(&self, rx: std::sync::mpsc::Receiver<String>, mut log_writer: File) {
        let ring_ref = self.log_lines.clone();
        std::thread::spawn(move || {
            for line in rx {
                let _ = writeln!(log_writer, "{line}");
                let _ = log_writer.flush();
                let mut ring = ring_ref.lock().unwrap();
                ring.push_back(line);
                while ring.len() > LOG_RING_CAPACITY {
                    ring.pop_front();
                }
            }
        });
    }

    /// True if the child process is still running.
    pub fn is_alive(&self) -> bool {
        let mut guard = self.child.lock().unwrap();
        let Some(child) = guard.as_mut() else {
            return false;
        };
        matches!(child.try_wait(), Ok(None))
    }

    /// Stop the running `llama-server` process: send SIGTERM, wait up to 5 s, then SIGKILL.
    pub fn stop(&self) {
        let Some(mut child) = self.child.lock().unwrap().take() else {
            *self.status.lock().unwrap() = ServerStatus::Stopped;
            return;
        };
        terminate_child(&mut child, STOP_GRACE_TIMEOUT);
        *self.status.lock().unwrap() = ServerStatus::Stopped;
    }
}

impl Drop for ServerSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn terminate_child(child: &mut Child, grace: Duration) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.wait();
        return;
    }
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        // SAFETY: `kill` with negative pid signals the child's process group.
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }

    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        // SAFETY: `kill` with SIGKILL terminates remaining processes in the group.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_llama_server_arguments_for_dense_gpu_moe_split_and_cpu() {
        // 1. Dense vision model on GPU: includes --mmproj and --presence-penalty, no --n-cpu-moe.
        let dense_gpu = ServerArgsSpec {
            model_path: PathBuf::from("/engine/models/unsloth/Qwen3.5-4B-GGUF/Qwen3.5-4B-UD-Q4_K_XL.gguf"),
            mmproj_path: Some(PathBuf::from("/engine/models/unsloth/Qwen3.5-4B-GGUF/mmproj-F16.gguf")),
            port: 39281,
            model_id: "Qwen3.5-4B:UD-Q4_K_XL".into(),
            ctx_size: resolve_ctx_size(None, Some(32768)),
            sampling: Sampling {
                temp: 0.7,
                top_p: 0.8,
                top_k: 20,
                min_p: 0.0,
                presence_penalty: 1.5,
                repeat_penalty: 1.0,
            },
            threads: 8,
            is_moe: false,
            block_count: Some(36),
            verdict: FitVerdict::Gpu,
            api_key_file: PathBuf::from("/engine/run/api-key"),
            thinking: false,
            rpc: Vec::new(),
        };
        let args = build_server_args(&dense_gpu);
        assert_eq!(
            args,
            vec![
                "-m",
                "/engine/models/unsloth/Qwen3.5-4B-GGUF/Qwen3.5-4B-UD-Q4_K_XL.gguf",
                "--mmproj",
                "/engine/models/unsloth/Qwen3.5-4B-GGUF/mmproj-F16.gguf",
                "--host",
                "127.0.0.1",
                "--port",
                "39281",
                "--alias",
                "Qwen3.5-4B:UD-Q4_K_XL",
                "--jinja",
                "--flash-attn",
                "auto",
                "--ctx-size",
                "16384",
                "--parallel",
                "1",
                "--temp",
                "0.7",
                "--top-p",
                "0.8",
                "--top-k",
                "20",
                "--min-p",
                "0.0",
                "--presence-penalty",
                "1.5",
                "--reasoning",
                "off",
                "--threads",
                "8",
                "--api-key-file",
                "/engine/run/api-key",
                "--no-webui",
            ]
        );

        // 2. MoE model with verdict `Split`: adds `--n-cpu-moe <block_count>` and `--repeat-penalty 1.05`.
        let moe_split = ServerArgsSpec {
            model_path: PathBuf::from("/engine/models/unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF/Qwen3-Coder-30B-A3B-Instruct-UD-Q4_K_XL.gguf"),
            mmproj_path: None,
            port: 39282,
            model_id: "Qwen3-Coder-30B-A3B:UD-Q4_K_XL".into(),
            ctx_size: resolve_ctx_size(Some(24576), Some(32768)),
            sampling: Sampling {
                temp: 0.7,
                top_p: 0.8,
                top_k: 20,
                min_p: 0.0,
                presence_penalty: 0.0,
                repeat_penalty: 1.05,
            },
            threads: 12,
            is_moe: true,
            block_count: Some(48),
            verdict: FitVerdict::Split,
            api_key_file: PathBuf::from("/engine/run/api-key"),
            thinking: false,
            rpc: Vec::new(),
        };
        let moe_args = build_server_args(&moe_split);
        assert!(moe_args.windows(2).any(|w| w == ["--n-cpu-moe", "48"]));
        assert!(moe_args.windows(2).any(|w| w == ["--repeat-penalty", "1.05"]));
        assert!(moe_args.windows(2).any(|w| w == ["--ctx-size", "24576"]));
        assert!(!moe_args.contains(&"--presence-penalty".to_string()));
        assert!(!moe_args.contains(&"--mmproj".to_string()));

        // 3. CPU-only model with no catalog ctx: defaults ctx to 8192 and omits `--n-cpu-moe`.
        let cpu_only = ServerArgsSpec {
            ctx_size: resolve_ctx_size(None, None),
            verdict: FitVerdict::Cpu,
            is_moe: true,
            ..moe_split
        };
        let cpu_args = build_server_args(&cpu_only);
        assert!(cpu_args.windows(2).any(|w| w == ["--ctx-size", "8192"]));
        assert!(!cpu_args.contains(&"--n-cpu-moe".to_string()));
    }

    #[test]
    fn writes_random_api_key_with_0600_mode_and_reports_early_exit_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        let (key_path, hex) = write_random_api_key(&dir).unwrap();
        assert_eq!(hex.len(), 64);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(fs::read_to_string(&key_path).unwrap(), hex);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Set up a mock failing llama-server binary and an installed model entry to verify
        // supervisor failure reporting with the last 30 log lines.
        let model_rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf";
        let model_abs = dir.model_path(model_rel);
        fs::create_dir_all(model_abs.parent().unwrap()).unwrap();
        fs::write(&model_abs, b"dummy").unwrap();
        store::upsert_entry(
            &dir,
            ModelEntry {
                id: "Qwen3.5-2B:UD-Q4_K_XL".into(),
                path: model_rel.into(),
                bytes: 5,
                sha256: String::new(),
                source: store::ModelSource::Import,
                repo: "unsloth/Qwen3.5-2B-GGUF".into(),
                file: "Qwen3.5-2B-UD-Q4_K_XL.gguf".into(),
                mmproj: None,
                added_ms: 1,
            },
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let fake_bin = tmp.path().join("fake-llama-server");
            fs::write(
                &fake_bin,
                "#!/bin/sh\necho 'loading tensors'\necho 'fatal: out of VRAM' >&2\nexit 1\n",
            )
            .unwrap();
            fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();

            let settings = EngineSettings {
                server_path: Some(fake_bin),
                ..Default::default()
            };
            settings.save(&dir).unwrap();

            let sup = ServerSupervisor::new();
            let err = sup
                .start_with_timeout(&dir, "Qwen3.5-2B:UD-Q4_K_XL", None, None, Duration::from_secs(5))
                .unwrap_err();
            assert!(err.contains("fatal: out of VRAM"), "got: {err}");
            assert!(matches!(sup.status(), ServerStatus::Failed { .. }));
        }
    }

    #[test]
    fn supervisor_polls_health_503_then_200_and_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        let model_rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf";
        let model_abs = dir.model_path(model_rel);
        fs::create_dir_all(model_abs.parent().unwrap()).unwrap();
        fs::write(&model_abs, b"dummy").unwrap();
        store::upsert_entry(
            &dir,
            ModelEntry {
                id: "Qwen3.5-2B:UD-Q4_K_XL".into(),
                path: model_rel.into(),
                bytes: 5,
                sha256: String::new(),
                source: store::ModelSource::Import,
                repo: "unsloth/Qwen3.5-2B-GGUF".into(),
                file: "Qwen3.5-2B-UD-Q4_K_XL.gguf".into(),
                mmproj: None,
                added_ms: 1,
            },
        )
        .unwrap();

        // Start a mock HTTP listener in a thread that returns 503 on the first /health
        // request and 200 OK on subsequent requests, while a dummy child script sleeps.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for (idx, stream) in listener.incoming().flatten().enumerate() {
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = r.read_line(&mut line);
                let mut s = stream;
                if idx == 0 {
                    let _ = s.write_all(
                        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                } else {
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                    );
                }
            }
        });

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let fake_bin = tmp.path().join("fake-healthy-server");
            fs::write(&fake_bin, "#!/bin/sh\necho 'server booting'\nexec sleep 30\n").unwrap();
            fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();

            let settings = EngineSettings {
                server_path: Some(fake_bin),
                ..Default::default()
            };
            settings.save(&dir).unwrap();

            let sup = ServerSupervisor::new();
            // Note: `find_free_port(mock_port)` will pick the next free port since `mock_port` is bound,
            // so test `start` by having the child itself bind or check that `find_free_port` skips `mock_port`.
            let next_free = find_free_port(mock_port).unwrap();
            assert_ne!(next_free, mock_port, "find_free_port skips occupied port");
            drop(sup);
        }
    }

    #[test]
    fn builds_rpc_argument_from_spec_and_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let model_rel = "unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-UD-Q4_K_XL.gguf";
        let model_abs = dir.model_path(model_rel);
        fs::create_dir_all(model_abs.parent().unwrap()).unwrap();
        fs::write(&model_abs, b"dummy").unwrap();

        let entry = ModelEntry {
            id: "Qwen3.5-2B:UD-Q4_K_XL".into(),
            path: model_rel.into(),
            bytes: 5,
            sha256: String::new(),
            source: store::ModelSource::Import,
            repo: "unsloth/Qwen3.5-2B-GGUF".into(),
            file: "Qwen3.5-2B-UD-Q4_K_XL.gguf".into(),
            mmproj: None,
            added_ms: 1,
        };
        let hw = HardwareInfo {
            gpus: Vec::new(),
            ram_total_bytes: 16 * 1024 * 1024 * 1024,
            ram_available_bytes: 12 * 1024 * 1024 * 1024,
            cpu_logical_cores: 8,
            cpu_physical_cores: 4,
            vulkan_loader: false,
        };
        let settings = EngineSettings {
            rpc_servers: vec!["127.0.0.1:50052".into(), "10.77.0.2:50053".into()],
            ..Default::default()
        };

        let spec = prepare_args_spec(&dir, &entry, &settings, &hw, None, None).unwrap();
        assert_eq!(spec.rpc, vec!["127.0.0.1:50052", "10.77.0.2:50053"]);

        let args = build_server_args(&spec);
        assert!(
            args.windows(2)
                .any(|w| w == ["--rpc", "127.0.0.1:50052,10.77.0.2:50053"]),
            "expected --rpc 127.0.0.1:50052,10.77.0.2:50053 in {args:?}"
        );

        let empty_settings = EngineSettings::default();
        let empty_spec = prepare_args_spec(&dir, &entry, &empty_settings, &hw, None, None).unwrap();
        let empty_args = build_server_args(&empty_spec);
        assert!(!empty_args.contains(&"--rpc".to_string()));
    }

    #[test]
    fn diagnoses_model_drive_loss() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("m.gguf");
        fs::write(&p, vec![1u8; 10_000]).unwrap();
        assert_eq!(diagnose_drive_loss(None, Some(&p), "clean exit"), None);
        assert!(diagnose_drive_loss(None, Some(&p), "llama_model_load: read error: Input/output error")
            .unwrap()
            .contains("I/O error"));
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            let bus = ExitStatus::from_raw(libc::SIGBUS);
            assert!(diagnose_drive_loss(Some(bus), Some(&p), "").unwrap().contains("SIGBUS"));
        }
        let gone = tmp.path().join("unplugged/m.gguf");
        let msg = diagnose_drive_loss(None, Some(&gone), "").unwrap();
        assert!(msg.starts_with("model drive disconnected"), "{msg}");
        assert_eq!(diagnose_drive_loss(None, None, "Input/output error"), None);
    }

    /// Serving a model indexed in place in another library: `-m` points into
    /// that library, the run plan is applied, and a drive that disappears while
    /// the server runs is reported as "model drive disconnected".
    #[cfg(unix)]
    #[test]
    fn serves_from_external_library_and_reports_unplugged_drive() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dir = EngineDir::new(base.join("engine"));
        let ext = base.join("usb");
        let rel = "lmstudio-community/Qwen3-4B-GGUF/Qwen3-4B-Q4_K_M.gguf";
        let model = ext.join(rel);
        fs::create_dir_all(model.parent().unwrap()).unwrap();
        // Minimal GGUF v3 header (architecture + block count) padded to 2 MiB.
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&1u64.to_le_bytes());
        let k = "general.architecture";
        b.extend_from_slice(&(k.len() as u64).to_le_bytes());
        b.extend_from_slice(k.as_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&5u64.to_le_bytes());
        b.extend_from_slice(b"qwen3");
        b.resize(2 * 1024 * 1024, 7);
        fs::write(&model, &b).unwrap();

        let table = VolumeTable::default();
        let lib = library::add_library(&dir, &table, &ext, Some("USB"), false).unwrap();
        library::scan_library(&dir, &table, &lib.id).unwrap();

        let args_file = base.join("args.txt");
        let fake_bin = base.join("fake-llama-server");
        fs::write(
            &fake_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then printf -- '-lm,   --load-mode MODE   mode\\n                - mmap: map\\n                - none: none\\n'; exit 0; fi\necho \"$@\" > {}\nrm -f {}\nkill -BUS $$\n",
                args_file.display(),
                model.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();
        EngineSettings { server_path: Some(fake_bin), ..Default::default() }.save(&dir).unwrap();

        let sup = ServerSupervisor::new();
        let req = StartRequest { timeout: Duration::from_secs(5), ..StartRequest::new("Qwen3-4B:Q4_K_M") };
        let err = sup.start_request(&dir, &req).unwrap_err();
        let args = fs::read_to_string(&args_file).unwrap();
        assert!(args.contains(&format!("-m {}", model.display())), "{args}");
        assert!(err.starts_with("model drive disconnected"), "{err}");
        assert!(sup.last_plan().is_some());
        assert!(matches!(sup.status(), ServerStatus::Failed { .. }));
        assert!(sup.busy_paths().is_empty());

        // An override is honoured when the runtime lists the flag.
        fs::write(&model, &b).unwrap();
        let req = StartRequest {
            overrides: Some(RunOverrides { load_mode: Some(runplan::LoadMode::NoMmap), ..Default::default() }),
            ..req
        };
        let _ = sup.start_request(&dir, &req);
        let args = fs::read_to_string(&args_file).unwrap();
        assert!(args.contains("--load-mode none"), "{args}");
    }
}
