//! Built-in local model engine integration (`mn-engine`, ADR 0024 §§ 7, 8, 10).
//!
//! Binds the standalone `mn-engine` supervisor, model store, hardware probe and
//! runtime installer to Tauri state, commands, events (`engine:progress`,
//! `engine:status`), and the AI provider pool (`engine` / `engine-session`).

use super::{AppState, CmdResult};
use mn_engine::{
    bench::BenchResult,
    catalog::{self, CatalogEntry},
    drive::VolumeTable,
    fit::{self, FitEstimate, FitVerdict},
    gguf,
    hw::HardwareInfo,
    library::{self, Library, LibraryModel, LibraryView, ScanReport, TransferMode, TransferRequest},
    runplan::{RunOverrides, RunPlan},
    runtime::{self, LocatedRuntime, RuntimeSource, LLAMA_CPP_TAG},
    server::{self, ServerStatus, ServerSupervisor, StartRequest, LOG_RING_CAPACITY},
    settings::EngineSettings,
    store::{self, ImportCandidate, ModelEntry, ScanRoots, HF_BASE_URL},
    EngineDir,
};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const RUNTIME_LOG_CAP: usize = 400;

/// Progress event payload emitted on `engine:progress` (`{op, id, done, total, line}`).
#[derive(Debug, Clone, Serialize)]
pub struct EngineProgress {
    pub op: String,
    pub id: String,
    pub done: u64,
    pub total: u64,
    pub line: Option<String>,
}

/// Host hardware snapshot plus one-line summary for the Models column.
#[derive(Debug, Clone, Serialize)]
pub struct HardwareView {
    #[serde(flatten)]
    pub info: HardwareInfo,
    pub summary: String,
}

/// Catalog entry enriched with hardware fit estimate/verdict and installed flag.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogModelView {
    #[serde(flatten)]
    pub entry: CatalogEntry,
    pub fit: FitEstimate,
    pub verdict: FitVerdict,
    pub installed: bool,
}

/// Installed model (from any library: `library_id`, `abs_path`, `online`,
/// `on_drive`, ...) enriched with hardware fit estimate/verdict.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledModelView {
    #[serde(flatten)]
    pub model: LibraryModel,
    pub fit: FitEstimate,
    pub verdict: FitVerdict,
    /// This copy is the one currently served.
    pub running: bool,
}

/// Run plan for a model plus what it would be started from.
#[derive(Debug, Clone, Serialize)]
pub struct RunPlanView {
    pub plan: RunPlan,
    pub model: LibraryModel,
    /// A runtime is installed and its `--help` was read (flags verified).
    pub runtime_checked: bool,
    pub overrides: RunOverrides,
}

/// Result of adding a library: the library and its first in-place scan.
#[derive(Debug, Clone, Serialize)]
pub struct LibraryAddResult {
    pub library: LibraryView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan: Option<ScanReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_error: Option<String>,
}

/// Runtime status view for the Models column.
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeStatusView {
    pub installed: bool,
    pub installing: bool,
    pub tag: String,
    pub backend: String,
    pub source: Option<RuntimeSource>,
    pub binary: Option<String>,
    pub located: Option<LocatedRuntime>,
    pub log: Vec<String>,
}

/// Tauri managed state owning the `mn-engine` directory, server supervisor,
/// active pull cancellation tokens, and runtime installation state.
pub struct EngineManager {
    dir: EngineDir,
    supervisor: Arc<ServerSupervisor>,
    pulls: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    runtime_installing: Arc<AtomicBool>,
    runtime_log: Arc<Mutex<VecDeque<String>>>,
    /// Running copy/move jobs keyed `<library id>:<path>`.
    transfers: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    benches: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    /// Second llama-server for the embedding model (semantic search).
    pub embed: Arc<EmbedServer>,
}

impl EngineManager {
    /// Create a new manager rooted at `<app data dir>/engine`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: EngineDir::new(data_dir.join("engine")),
            supervisor: Arc::new(ServerSupervisor::new()),
            pulls: Arc::new(Mutex::new(HashMap::new())),
            runtime_installing: Arc::new(AtomicBool::new(false)),
            runtime_log: Arc::new(Mutex::new(VecDeque::with_capacity(RUNTIME_LOG_CAP))),
            transfers: Arc::new(Mutex::new(HashMap::new())),
            benches: Arc::new(Mutex::new(HashMap::new())),
            embed: Arc::new(EmbedServer::default()),
        }
    }

    pub fn dir(&self) -> &EngineDir {
        &self.dir
    }

    pub fn status(&self) -> ServerStatus {
        self.supervisor.status()
    }

    pub fn models_snapshot(&self) -> CmdResult<Vec<ModelEntry>> {
        store::load_index(&self.dir)
    }

    pub fn model_file_path(&self, rel: &str) -> std::path::PathBuf {
        self.dir.model_path(rel)
    }

    pub fn set_rpc_endpoint(&self, endpoint: &str, enabled: bool) -> CmdResult<()> {
        let mut settings = EngineSettings::load(&self.dir)?;
        settings.rpc_servers.retain(|s| s != endpoint);
        if enabled {
            settings.rpc_servers.push(endpoint.to_string());
        }
        settings.save(&self.dir)
    }

    /// Cancel any in-flight model downloads and stop the supervised `llama-server`.
    pub fn stop(&self) {
        for map in [&self.pulls, &self.transfers, &self.benches] {
            for cancel in map.lock().unwrap().values() {
                cancel.store(true, Ordering::SeqCst);
            }
        }
        self.supervisor.stop();
        self.embed.stop();
    }
}

fn build_runtime_status_view(
    dir: &EngineDir,
    installing: bool,
    log: Vec<String>,
) -> CmdResult<RuntimeStatusView> {
    let settings = EngineSettings::load(dir)?;
    let located = runtime::locate_runtime(dir, &settings);
    let tag = located
        .as_ref()
        .and_then(|l| l.tag.clone())
        .unwrap_or_else(|| LLAMA_CPP_TAG.to_string());
    let backend = match located.as_ref().and_then(|l| l.backend.clone()) {
        Some(b) => b,
        None => {
            let hw = HardwareInfo::probe();
            runtime::select_download_backend(&hw, settings.runtime).to_string()
        }
    };
    Ok(RuntimeStatusView {
        installed: located.is_some(),
        installing,
        tag,
        backend,
        source: located.as_ref().map(|l| l.source),
        binary: located
            .as_ref()
            .map(|l| l.binary.to_string_lossy().into_owned()),
        located,
        log,
    })
}

impl Drop for EngineManager {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Stop the engine when the main window is destroyed.
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if !matches!(event, tauri::WindowEvent::Destroyed) || window.label() != "main" {
        return;
    }
    if let Some(em) = window.try_state::<EngineManager>() {
        em.stop();
    }
}

/// Start `auto_start_model` in the background if configured in `<engine dir>/settings.json`.
pub fn autostart(app: AppHandle) {
    let Some(em) = app.try_state::<EngineManager>() else {
        return;
    };
    let Ok(settings) = EngineSettings::load(&em.dir) else {
        return;
    };
    let Some(model_id) = settings
        .auto_start_model
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let dir = em.dir.clone();
    let sup = em.supervisor.clone();
    std::thread::spawn(move || {
        let _ = app.emit(
            "engine:status",
            ServerStatus::Starting {
                model: model_id.clone(),
            },
        );
        match sup.start(&dir, &model_id, None, None) {
            Ok(status) => {
                if let ServerStatus::Running {
                    ref model,
                    ref base_url,
                    ..
                } = status
                {
                    register_ai_provider(&app, base_url, model);
                }
                let _ = app.emit("engine:status", &status);
            }
            Err(_) => {
                let _ = app.emit("engine:status", sup.status());
            }
        }
    });
}

fn register_ai_provider(app: &AppHandle, base_url: &str, model: &str) {
    if let (Some(st), Some(ai)) = (
        app.try_state::<AppState>(),
        app.try_state::<super::ai::AiManager>(),
    ) {
        let _ = ai.ensure_engine(&st, base_url, model);
    }
}

fn emit_progress(
    app: &AppHandle,
    op: &str,
    id: &str,
    done: u64,
    total: u64,
    line: Option<String>,
) {
    let _ = app.emit(
        "engine:progress",
        EngineProgress {
            op: op.to_string(),
            id: id.to_string(),
            done,
            total,
            line,
        },
    );
}

fn evaluate_installed_view(model: LibraryModel, hw: &HardwareInfo, running: Option<&LibraryModel>) -> InstalledModelView {
    let entry = &model.entry;
    let cat = catalog::find_by_id(&entry.id)
        .or_else(|| catalog::find_by_repo_and_file(&entry.repo, &entry.file));
    // Offline drives are not touched (no metadata read).
    let meta = model.online.then(|| gguf::read_metadata(&model.abs_path).ok()).flatten();
    let fit = fit::evaluate_fit(
        entry.bytes,
        cat.as_ref().map(|c| c.ctx),
        meta.as_ref(),
        hw,
    );
    let running = running.is_some_and(|r| r.library_id == model.library_id && r.entry.path == model.entry.path);
    InstalledModelView {
        model,
        verdict: fit.verdict,
        fit,
        running,
    }
}

fn transfer_key(library_id: &str, path: &str) -> String {
    format!("{library_id}:{path}")
}

// ------------------------------------------------------------------ commands

#[tauri::command]
pub fn engine_status(engine: State<'_, EngineManager>) -> ServerStatus {
    engine.status()
}

#[tauri::command]
pub async fn engine_hardware() -> CmdResult<HardwareView> {
    tauri::async_runtime::spawn_blocking(|| {
        let info = HardwareInfo::probe();
        let summary = info.summary_line();
        HardwareView { info, summary }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn engine_catalog(engine: State<'_, EngineManager>) -> CmdResult<Vec<CatalogModelView>> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let hw = HardwareInfo::probe();
        let installed: BTreeSet<String> = library::list_models(&dir, &VolumeTable::snapshot())?
            .into_iter()
            .map(|m| m.entry.id)
            .collect();
        let out = catalog::catalog()
            .into_iter()
            .map(|entry| {
                let fit = fit::evaluate_catalog_entry(&entry, &hw);
                let is_installed = installed.contains(&entry.id);
                CatalogModelView {
                    entry,
                    verdict: fit.verdict,
                    fit,
                    installed: is_installed,
                }
            })
            .collect();
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_models(engine: State<'_, EngineManager>) -> CmdResult<Vec<InstalledModelView>> {
    let dir = engine.dir.clone();
    let sup = engine.supervisor.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let hw = HardwareInfo::probe();
        let running = sup.current_model();
        let entries = library::list_models(&dir, &VolumeTable::snapshot())?;
        Ok(entries
            .into_iter()
            .map(|e| evaluate_installed_view(e, &hw, running.as_ref()))
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_pull(
    spec: Option<String>,
    id: Option<String>,
    include_mmproj: Option<bool>,
    library: Option<String>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<ModelEntry> {
    let raw_spec = spec
        .or(id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing model spec".to_string())?;
    let pull_spec = store::resolve_pull_spec(&raw_spec)?;
    let pull_id = pull_spec.id.clone();

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut pulls = engine.pulls.lock().unwrap();
        if pulls.contains_key(&pull_id) {
            return Err(format!("model '{pull_id}' is already downloading"));
        }
        pulls.insert(pull_id.clone(), cancel.clone());
    }

    let dir = engine.dir.clone();
    let pulls_ref = engine.pulls.clone();
    let mmproj = include_mmproj.unwrap_or(false);

    emit_progress(
        &app,
        "pull",
        &pull_id,
        0,
        0,
        Some(format!("downloading {}", pull_spec.file)),
    );

    tauri::async_runtime::spawn_blocking(move || {
        let last_emit = Mutex::new(Instant::now() - Duration::from_secs(1));
        let progress_id = pull_id.clone();
        let app_for_cb = app.clone();
        // Destination: the requested library, else the "default for new downloads" one.
        let target = match library.filter(|l| !l.trim().is_empty()) {
            Some(l) => l,
            None => library::load_libraries(&dir)
                .ok()
                .and_then(|libs| libs.into_iter().find(|l| l.preferred_for_new))
                .map(|l| l.id)
                .unwrap_or_else(|| library::DEFAULT_LIBRARY_ID.to_string()),
        };
        let table = VolumeTable::snapshot();
        let res = library::pull_into_library(
            &dir,
            &table,
            &target,
            &raw_spec,
            HF_BASE_URL,
            mmproj,
            &cancel,
            &|done, total| {
                let mut g = last_emit.lock().unwrap();
                let should_emit =
                    done == 0 || (total > 0 && done >= total) || g.elapsed() >= Duration::from_millis(60);
                if should_emit {
                    *g = Instant::now();
                    drop(g);
                    emit_progress(&app_for_cb, "pull", &progress_id, done, total, None);
                }
            },
        )
        .map(|m| m.entry);
        pulls_ref.lock().unwrap().remove(&pull_id);
        match &res {
            Ok(entry) => emit_progress(
                &app,
                "pull",
                &pull_id,
                entry.bytes,
                entry.bytes,
                Some(format!("installed {}", entry.id)),
            ),
            Err(e) => emit_progress(&app, "pull", &pull_id, 0, 0, Some(e.clone())),
        }
        res
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn engine_pull_cancel(
    id: Option<String>,
    spec: Option<String>,
    engine: State<'_, EngineManager>,
) -> bool {
    let target = id.or(spec).unwrap_or_default();
    let pulls = engine.pulls.lock().unwrap();
    if target.trim().is_empty() {
        let mut any = false;
        for c in pulls.values() {
            c.store(true, Ordering::SeqCst);
            any = true;
        }
        return any;
    }
    if let Some(c) = pulls.get(target.trim()) {
        c.store(true, Ordering::SeqCst);
        return true;
    }
    if let Ok(resolved) = store::resolve_pull_spec(target.trim()) {
        if let Some(c) = pulls.get(&resolved.id) {
            c.store(true, Ordering::SeqCst);
            return true;
        }
    }
    false
}

#[tauri::command]
pub async fn engine_import_scan() -> CmdResult<Vec<ImportCandidate>> {
    tauri::async_runtime::spawn_blocking(|| store::scan_imports(&ScanRoots::from_env()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn engine_import(
    candidate: Option<ImportCandidate>,
    id: Option<String>,
    path: Option<String>,
    include_mmproj: Option<bool>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<ModelEntry> {
    let dir = engine.dir.clone();
    let mmproj = include_mmproj.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let cand = match candidate {
            Some(c) => c,
            None => {
                let scanned = store::scan_imports(&ScanRoots::from_env());
                if let Some(p) = path.as_deref().filter(|s| !s.is_empty()) {
                    scanned
                        .into_iter()
                        .find(|c| c.path == Path::new(p))
                        .ok_or_else(|| format!("no import candidate found at '{p}'"))?
                } else if let Some(i) = id.as_deref().filter(|s| !s.is_empty()) {
                    scanned
                        .into_iter()
                        .find(|c| c.id == i)
                        .ok_or_else(|| format!("no import candidate found with id '{i}'"))?
                } else {
                    return Err("missing import candidate".to_string());
                }
            }
        };
        emit_progress(
            &app,
            "import",
            &cand.id,
            0,
            cand.bytes,
            Some(format!("importing {}", cand.file)),
        );
        let entry = store::import_candidate(&dir, &cand, mmproj)?;
        emit_progress(
            &app,
            "import",
            &entry.id,
            entry.bytes,
            entry.bytes,
            Some(format!("imported {}", entry.id)),
        );
        Ok(entry)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_delete(
    id: Option<String>,
    model: Option<String>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<ModelEntry> {
    let model_id = id
        .or(model)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing model id".to_string())?;
    let dir = engine.dir.clone();
    let sup = engine.supervisor.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let active = match sup.status() {
            ServerStatus::Running { ref model, .. } | ServerStatus::Starting { ref model } => {
                model == &model_id
            }
            _ => false,
        };
        if active {
            sup.stop();
            let _ = app.emit("engine:status", sup.status());
        }
        store::delete_model(&dir, &model_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_runtime_status(
    engine: State<'_, EngineManager>,
) -> CmdResult<RuntimeStatusView> {
    let dir = engine.dir.clone();
    let installing = engine.runtime_installing.load(Ordering::SeqCst);
    let log: Vec<String> = engine.runtime_log.lock().unwrap().iter().cloned().collect();
    tauri::async_runtime::spawn_blocking(move || build_runtime_status_view(&dir, installing, log))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_runtime_install(
    method: String,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<RuntimeStatusView> {
    let method = method.trim().to_ascii_lowercase();
    if method != "download" && method != "build" {
        return Err(format!(
            "unknown runtime install method {method:?} (expected \"download\" or \"build\")"
        ));
    }
    if engine.runtime_installing.swap(true, Ordering::SeqCst) {
        return Err("runtime installation is already in progress".to_string());
    }
    engine.runtime_log.lock().unwrap().clear();

    let dir = engine.dir.clone();
    let installing_flag = engine.runtime_installing.clone();
    let log_buf = engine.runtime_log.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let on_line = |line: &str| {
            {
                let mut ring = log_buf.lock().unwrap();
                ring.push_back(line.to_string());
                while ring.len() > RUNTIME_LOG_CAP {
                    ring.pop_front();
                }
            }
            emit_progress(
                &app,
                "runtime_install",
                &method,
                0,
                0,
                Some(line.to_string()),
            );
        };

        let res = (|| -> Result<RuntimeStatusView, String> {
            let hw = HardwareInfo::probe();
            let settings = EngineSettings::load(&dir)?;
            let located = if method == "download" {
                runtime::download_runtime(&dir, &hw, settings.runtime, &on_line)?
            } else {
                runtime::build_runtime_from_source(&dir, &hw, &on_line)?
            };
            let tag = located
                .tag
                .clone()
                .unwrap_or_else(|| LLAMA_CPP_TAG.to_string());
            let backend = located
                .backend
                .clone()
                .unwrap_or_else(|| runtime::select_download_backend(&hw, settings.runtime).to_string());
            let log: Vec<String> = log_buf.lock().unwrap().iter().cloned().collect();
            Ok(RuntimeStatusView {
                installed: true,
                installing: false,
                tag,
                backend,
                source: Some(located.source),
                binary: Some(located.binary.to_string_lossy().into_owned()),
                located: Some(located),
                log,
            })
        })();

        installing_flag.store(false, Ordering::SeqCst);
        res
    })
    .await
    .map_err(|e| {
        engine.runtime_installing.store(false, Ordering::SeqCst);
        e.to_string()
    })?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn engine_start(
    model: Option<String>,
    id: Option<String>,
    port: Option<u16>,
    ctx: Option<u32>,
    library: Option<String>,
    overrides: Option<RunOverrides>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<ServerStatus> {
    let model_id = model
        .or(id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing model id".to_string())?;
    let dir = engine.dir.clone();
    let sup = engine.supervisor.clone();

    let starting = ServerStatus::Starting {
        model: model_id.clone(),
    };
    let _ = app.emit("engine:status", &starting);
    emit_progress(
        &app,
        "start",
        &model_id,
        0,
        0,
        Some(format!("starting {model_id}")),
    );

    let req = StartRequest {
        library: library.filter(|l| !l.trim().is_empty()),
        port,
        ctx,
        overrides,
        ..StartRequest::new(model_id.clone())
    };
    tauri::async_runtime::spawn_blocking(move || {
        match sup.start_request(&dir, &req) {
            Ok(status) => {
                if let ServerStatus::Running {
                    ref model,
                    ref base_url,
                    ..
                } = status
                {
                    register_ai_provider(&app, base_url, model);
                }
                let _ = app.emit("engine:status", &status);
                emit_progress(
                    &app,
                    "start",
                    &model_id,
                    1,
                    1,
                    Some(format!("{model_id} running")),
                );
                Ok(status)
            }
            Err(e) => {
                let status = sup.status();
                let _ = app.emit("engine:status", &status);
                emit_progress(&app, "start", &model_id, 0, 0, Some(e.clone()));
                Err(e)
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_stop(
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<ServerStatus> {
    let sup = engine.supervisor.clone();
    tauri::async_runtime::spawn_blocking(move || {
        sup.stop();
        let status = sup.status();
        let _ = app.emit("engine:status", &status);
        Ok(status)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn engine_log(lines: Option<usize>, engine: State<'_, EngineManager>) -> Vec<String> {
    let limit = lines.unwrap_or(LOG_RING_CAPACITY).clamp(1, LOG_RING_CAPACITY);
    let mem = engine.supervisor.log_tail(limit);
    if !mem.is_empty() {
        return mem;
    }
    let log_path = engine.dir.server_log();
    let Ok(text) = std::fs::read_to_string(log_path) else {
        return Vec::new();
    };
    let all: Vec<&str> = text.lines().collect();
    let skip = all.len().saturating_sub(limit);
    all.into_iter().skip(skip).map(str::to_string).collect()
}

#[tauri::command]
pub async fn engine_libraries(engine: State<'_, EngineManager>) -> CmdResult<Vec<LibraryView>> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || library::library_views(&dir, &VolumeTable::snapshot()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_library_add(
    path: String,
    name: Option<String>,
    read_only: Option<bool>,
    engine: State<'_, EngineManager>,
) -> CmdResult<LibraryAddResult> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let table = VolumeTable::snapshot();
        let lib = library::add_library(&dir, &table, Path::new(path.trim()), name.as_deref(), read_only.unwrap_or(false))?;
        let (scan, scan_error) = match library::scan_library(&dir, &table, &lib.id) {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        let view = library::library_views(&dir, &table)?
            .into_iter()
            .find(|v| v.library.id == lib.id)
            .ok_or_else(|| "library missing after add".to_string())?;
        Ok(LibraryAddResult { library: view, scan, scan_error })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_library_remove(id: String, engine: State<'_, EngineManager>) -> CmdResult<Library> {
    let dir = engine.dir.clone();
    let sup = engine.supervisor.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if sup.current_model().is_some_and(|m| m.library_id == id) {
            return Err("a model from this library is running; stop it first".to_string());
        }
        library::remove_library(&dir, &id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_library_update(
    id: String,
    name: Option<String>,
    read_only: Option<bool>,
    preferred_for_new: Option<bool>,
    engine: State<'_, EngineManager>,
) -> CmdResult<Library> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::update_library(&dir, &id, name.as_deref(), read_only, preferred_for_new)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_library_scan(id: String, engine: State<'_, EngineManager>) -> CmdResult<ScanReport> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || library::scan_library(&dir, &VolumeTable::snapshot(), &id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_library_bench(
    id: String,
    write_test: Option<bool>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<BenchResult> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut b = engine.benches.lock().unwrap();
        if b.contains_key(&id) {
            return Err("a benchmark of this library is already running".into());
        }
        b.insert(id.clone(), cancel.clone());
    }
    let dir = engine.dir.clone();
    let benches = engine.benches.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
        let res = library::bench_library(
            &dir,
            &VolumeTable::snapshot(),
            &id,
            write_test.unwrap_or(false),
            &cancel,
            &|phase, done, total| {
                let mut g = last.lock().unwrap();
                if g.elapsed() >= Duration::from_millis(100) || done >= total {
                    *g = Instant::now();
                    emit_progress(&app, "bench", &id, done, total, Some(phase.to_string()));
                }
            },
        );
        benches.lock().unwrap().remove(&id);
        let line = match &res {
            Ok(r) => format!("{:.0} MB/s sequential, {:.0} MB/s random", r.seq_read_mbps, r.rand_read_mbps),
            Err(e) => e.clone(),
        };
        emit_progress(&app, "bench", &id, 1, 1, Some(line));
        res
    })
    .await
    .map_err(|e| e.to_string())?
}

fn run_transfer(
    app: AppHandle,
    dir: EngineDir,
    sup: Arc<ServerSupervisor>,
    transfers: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    req: TransferRequest,
) -> CmdResult<LibraryModel> {
    let key = transfer_key(&req.from, &req.path);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut t = transfers.lock().unwrap();
        if t.contains_key(&key) {
            return Err("this model is already being copied or moved".into());
        }
        t.insert(key.clone(), cancel.clone());
    }
    let verb = if req.mode == TransferMode::Move { "moving" } else { "copying" };
    emit_progress(&app, "transfer", &key, 0, 0, Some(format!("{verb} {}", req.path)));
    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
    let res = library::transfer_model(
        &dir,
        &VolumeTable::snapshot(),
        &req,
        &sup.busy_paths(),
        &cancel,
        &|phase, done, total| {
            let mut g = last.lock().unwrap();
            if g.elapsed() >= Duration::from_millis(80) || done >= total {
                *g = Instant::now();
                emit_progress(&app, "transfer", &key, done, total, Some(phase.to_string()));
            }
        },
    );
    transfers.lock().unwrap().remove(&key);
    match &res {
        Ok(m) => emit_progress(&app, "transfer", &key, 1, 1, Some(format!("done: {} in {}", m.entry.id, m.library_name))),
        Err(e) => emit_progress(&app, "transfer", &key, 0, 0, Some(e.clone())),
    }
    res
}

#[tauri::command]
pub async fn engine_model_transfer(
    from: String,
    path: String,
    to: String,
    mode: TransferMode,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<LibraryModel> {
    let (dir, sup, transfers) = (engine.dir.clone(), engine.supervisor.clone(), engine.transfers.clone());
    tauri::async_runtime::spawn_blocking(move || {
        run_transfer(app, dir, sup, transfers, TransferRequest { from, path, to, mode })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_model_pin_fast(
    library_id: String,
    path: String,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<LibraryModel> {
    let (dir, sup, transfers) = (engine.dir.clone(), engine.supervisor.clone(), engine.transfers.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let views = library::library_views(&dir, &VolumeTable::snapshot())?;
        let from_speed = views
            .iter()
            .find(|v| v.library.id == library_id)
            .map(|v| library::library_speed(&v.library))
            .unwrap_or(0.0);
        let target = library::pick_fastest_library(&views, &library_id)
            .filter(|v| library::library_speed(&v.library) > from_speed)
            .ok_or_else(|| "no faster writable library is connected (add one, or benchmark your libraries)".to_string())?;
        let req = TransferRequest { from: library_id, path, to: target.library.id.clone(), mode: TransferMode::Copy };
        run_transfer(app, dir, sup, transfers, req)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn engine_model_archive(
    library_id: String,
    path: String,
    to: Option<String>,
    app: AppHandle,
    engine: State<'_, EngineManager>,
) -> CmdResult<LibraryModel> {
    let (dir, sup, transfers) = (engine.dir.clone(), engine.supervisor.clone(), engine.transfers.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let target = match to.filter(|t| !t.is_empty()) {
            Some(t) => t,
            None => {
                let views = library::library_views(&dir, &VolumeTable::snapshot())?;
                library::pick_archive_library(&views, &library_id)
                    .map(|v| v.library.id.clone())
                    .ok_or_else(|| "no writable external or network library is connected".to_string())?
            }
        };
        let req = TransferRequest { from: library_id, path, to: target, mode: TransferMode::Move };
        run_transfer(app, dir, sup, transfers, req)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn engine_model_transfer_cancel(key: Option<String>, engine: State<'_, EngineManager>) -> bool {
    let t = engine.transfers.lock().unwrap();
    match key.filter(|k| !k.is_empty()) {
        Some(k) => t.get(&k).map(|c| c.store(true, Ordering::SeqCst)).is_some(),
        None => {
            t.values().for_each(|c| c.store(true, Ordering::SeqCst));
            !t.is_empty()
        }
    }
}

#[tauri::command]
pub async fn engine_run_plan(
    model: String,
    library: Option<String>,
    overrides: Option<RunOverrides>,
    engine: State<'_, EngineManager>,
) -> CmdResult<RunPlanView> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let m = library::resolve_model(&dir, &VolumeTable::snapshot(), model.trim(), library.as_deref().filter(|l| !l.is_empty()))?;
        let saved = EngineSettings::load(&dir)?.run_overrides.get(&m.entry.id).cloned().unwrap_or_default();
        let ov = overrides.unwrap_or(saved);
        let (plan, located) = server::plan_for_model(&dir, &m, Some(&ov))?;
        Ok(RunPlanView { plan, model: m, runtime_checked: located.is_some(), overrides: ov })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn engine_run_overrides_set(
    model: String,
    overrides: Option<RunOverrides>,
    engine: State<'_, EngineManager>,
) -> CmdResult<EngineSettings> {
    let mut settings = EngineSettings::load(&engine.dir)?;
    match overrides.filter(|o| !o.is_empty()) {
        Some(o) => {
            settings.run_overrides.insert(model, o);
        }
        None => {
            settings.run_overrides.remove(&model);
        }
    }
    settings.save(&engine.dir)?;
    Ok(settings)
}

#[tauri::command]
pub fn engine_settings_get(engine: State<'_, EngineManager>) -> CmdResult<EngineSettings> {
    EngineSettings::load(&engine.dir)
}

#[tauri::command]
pub fn engine_settings_set(
    settings: EngineSettings,
    engine: State<'_, EngineManager>,
) -> CmdResult<EngineSettings> {
    settings.save(&engine.dir)?;
    EngineSettings::load(&engine.dir)
}

// ------------------------------------------------------- embeddings server

/// Idle time after which the embeddings server is stopped.
pub const EMBED_IDLE: Duration = Duration::from_secs(300);
const EMBED_PORT: u16 = 18190;

struct EmbedProc {
    model: String,
    child: std::process::Child,
    base_url: String,
    key: String,
}

/// A second `llama-server --embeddings` for the embedding GGUF set in
/// `local.json` (`embedding_model`). Started lazily by the first request,
/// stopped after [`EMBED_IDLE`] without one. Its API key lives in memory
/// and in a 0600 file next to the main server's (`run/embed-api-key`).
#[derive(Default)]
pub struct EmbedServer {
    proc: Mutex<Option<EmbedProc>>,
    last_used: Mutex<Option<Instant>>,
    watchdog: AtomicBool,
}

/// `llama-server` arguments for an embeddings server (before the run plan's
/// load-mode / GPU flags are applied).
pub fn embed_args(model_path: &Path, port: u16, key_file: &Path) -> Vec<String> {
    vec![
        "-m".into(),
        model_path.to_string_lossy().into_owned(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--embeddings".into(),
        "--pooling".into(),
        "mean".into(),
        "-ub".into(),
        "512".into(),
        "-b".into(),
        "512".into(),
        "-c".into(),
        "2048".into(),
        "--api-key-file".into(),
        key_file.to_string_lossy().into_owned(),
        "--no-webui".into(),
    ]
}

/// Names of GGUF files that are embedding models (`bge`, `e5`, `gte`, `nomic-embed`, …).
pub fn looks_like_embedding(name: &str, arch: Option<&str>) -> bool {
    let n = name.to_ascii_lowercase();
    let by_name = ["embed", "bge-", "bge_", "/bge", "e5-", "gte-", "minilm", "mxbai", "arctic-embed", "jina-embeddings", "snowflake"].iter().any(|k| n.contains(k)) || n.starts_with("bge");
    let by_arch = arch.is_some_and(|a| matches!(a, "bert" | "nomic-bert" | "nomic-bert-moe" | "jina-bert-v2" | "t5encoder" | "modern-bert" | "neo-bert"));
    by_name || by_arch
}

impl EmbedServer {
    fn alive(&self) -> Option<(String, String, String)> {
        let mut g = self.proc.lock().unwrap();
        let p = g.as_mut()?;
        if matches!(p.child.try_wait(), Ok(None)) {
            Some((p.model.clone(), p.base_url.clone(), p.key.clone()))
        } else {
            *g = None;
            None
        }
    }

    /// The server for `model_id`, started (and waited for) if needed.
    /// Returns `(base_url, api_key)`. Blocking; never on an async worker.
    pub fn ensure(self: &Arc<Self>, dir: &EngineDir, model_id: &str) -> CmdResult<(String, String)> {
        *self.last_used.lock().unwrap() = Some(Instant::now());
        if let Some((m, url, key)) = self.alive() {
            if m == model_id {
                return Ok((url, key));
            }
            self.stop();
        }
        let table = VolumeTable::snapshot();
        let model = library::resolve_model(dir, &table, model_id, None)?;
        let settings = EngineSettings::load(dir)?;
        let located = runtime::locate_runtime(dir, &settings).ok_or("llama-server runtime is not installed (Models column)")?;
        let port = server::find_free_port(EMBED_PORT)?;
        let key = {
            let mut raw = [0u8; 24];
            use rand::RngCore;
            rand::thread_rng().fill_bytes(&mut raw);
            raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let key_file = dir.run_dir().join("embed-api-key");
        std::fs::create_dir_all(dir.run_dir()).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&key_file);
        {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            use std::io::Write;
            o.open(&key_file).and_then(|mut f| f.write_all(key.as_bytes())).map_err(|e| format!("{}: {e}", key_file.display()))?;
        }
        // The drive-aware run plan picks the load mode (`--load-mode`; this
        // runtime has no --mmap flags) and GPU offload.
        let (plan, _) = server::plan_for_model(dir, &model, None)?;
        let args = mn_engine::runplan::apply_plan_args(embed_args(&model.abs_path, port, &key_file), &plan);
        let mut cmd = std::process::Command::new(&located.binary);
        cmd.args(&args).env_clear().envs(server::build_server_env(&located)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd.spawn().map_err(|e| format!("cannot start the embeddings server: {e}"))?;
        let base_url = format!("http://127.0.0.1:{port}");
        *self.proc.lock().unwrap() = Some(EmbedProc { model: model_id.to_string(), child, base_url: base_url.clone(), key: key.clone() });
        // Wait for /health.
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(3))).build().into();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if self.alive().is_none() {
                return Err("the embeddings server exited while starting (is this an embedding model?)".into());
            }
            if let Ok(r) = agent.get(format!("{base_url}/health")).header("Authorization", format!("Bearer {key}")).call() {
                if r.status().as_u16() == 200 {
                    break;
                }
            }
            if Instant::now() > deadline {
                self.stop();
                return Err("the embeddings server did not become ready within 120 s".into());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        self.start_watchdog();
        Ok((base_url, key))
    }

    fn start_watchdog(self: &Arc<Self>) {
        if self.watchdog.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(30));
            let idle = me.last_used.lock().unwrap().is_none_or(|t| t.elapsed() >= EMBED_IDLE);
            if me.alive().is_none() {
                me.watchdog.store(false, Ordering::SeqCst);
                return;
            }
            if idle {
                me.stop();
                me.watchdog.store(false, Ordering::SeqCst);
                return;
            }
        });
    }

    pub fn running_model(&self) -> Option<String> {
        self.alive().map(|a| a.0)
    }

    pub fn stop(&self) {
        if let Some(mut p) = self.proc.lock().unwrap().take() {
            #[cfg(unix)]
            {
                // SAFETY: plain libc call on the process group created for this child.
                unsafe {
                    libc::kill(-(p.child.id() as i32), libc::SIGTERM);
                }
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = p.child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
    }
}

/// `mn_index::Embedder` over the embeddings server's `/v1/embeddings`
/// (one request per batch).
pub struct HttpEmbedder {
    pub server: Arc<EmbedServer>,
    pub dir: EngineDir,
    pub model_id: String,
    dims: usize,
}

/// Parse an OpenAI-style embeddings reply into vectors in input order.
pub fn parse_embeddings(v: &serde_json::Value, n: usize) -> CmdResult<Vec<Vec<f32>>> {
    let data = v.get("data").and_then(|d| d.as_array()).ok_or("embeddings reply without data")?;
    let mut out: Vec<(usize, Vec<f32>)> = data
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let idx = d.get("index").and_then(|x| x.as_u64()).map(|x| x as usize).unwrap_or(i);
            let e = d.get("embedding").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect()).unwrap_or_default();
            (idx, e)
        })
        .collect();
    out.sort_by_key(|(i, _)| *i);
    if out.len() != n || out.iter().any(|(_, e)| e.is_empty()) {
        return Err(format!("embeddings reply has {} vectors for {n} inputs", out.len()));
    }
    Ok(out.into_iter().map(|(_, e)| e).collect())
}

impl HttpEmbedder {
    fn post(&self, texts: &[String]) -> CmdResult<Vec<Vec<f32>>> {
        let (base, key) = self.server.ensure(&self.dir, &self.model_id)?;
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into();
        let body = serde_json::json!({ "input": texts, "model": self.model_id, "encoding_format": "float" });
        let mut r = agent
            .post(format!("{base}/v1/embeddings"))
            .header("Authorization", format!("Bearer {key}"))
            .send_json(&body)
            .map_err(|e| format!("embeddings request failed: {e}"))?;
        let v: serde_json::Value = r.body_mut().with_config().limit(64 << 20).read_json().map_err(|e| e.to_string())?;
        parse_embeddings(&v, texts.len())
    }

    /// Start (if needed) and learn the vector size with one probe.
    pub fn connect(server: Arc<EmbedServer>, dir: EngineDir, model_id: &str) -> CmdResult<Self> {
        let mut e = HttpEmbedder { server, dir, model_id: model_id.to_string(), dims: 0 };
        e.dims = e.post(&["probe".to_string()])?.first().map(|v| v.len()).unwrap_or(0);
        if e.dims == 0 {
            return Err("the embedding model returned empty vectors".into());
        }
        Ok(e)
    }
}

impl mn_index::Embedder for HttpEmbedder {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }
    fn dims(&self) -> usize {
        self.dims
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        self.post(texts)
    }
}

/// An embedding model choice for the picker.
#[derive(Debug, Clone, Serialize)]
pub struct EmbeddingModelView {
    pub id: String,
    pub bytes: u64,
    pub architecture: Option<String>,
    pub library: String,
}

/// Installed models whose GGUF looks like an embedding model. Reads GGUF
/// headers only; downloads nothing.
#[tauri::command]
pub async fn engine_embedding_models(engine: State<'_, EngineManager>) -> CmdResult<Vec<EmbeddingModelView>> {
    let dir = engine.dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let all = library::list_models(&dir, &VolumeTable::snapshot())?;
        let mut out: Vec<EmbeddingModelView> = all
            .into_iter()
            .filter_map(|m| {
                let arch = gguf::read_metadata(&m.abs_path).ok().and_then(|g| g.architecture);
                let name = format!("{} {} {}", m.entry.id, m.entry.repo, m.entry.file);
                looks_like_embedding(&name, arch.as_deref()).then(|| EmbeddingModelView { id: m.entry.id.clone(), bytes: m.entry.bytes, architecture: arch, library: m.library_name.clone() })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The embeddings server's state (`None`: stopped).
#[tauri::command]
pub fn engine_embed_status(engine: State<'_, EngineManager>) -> Option<String> {
    engine.embed.running_model()
}

#[tauri::command]
pub fn engine_embed_stop(engine: State<'_, EngineManager>) {
    engine.embed.stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_manager_uses_app_data_engine_dir_and_cancels_pulls_on_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let em = EngineManager::new(tmp.path());
        assert_eq!(em.dir.root(), tmp.path().join("engine"));
        assert_eq!(em.status(), ServerStatus::Stopped);

        let flag = Arc::new(AtomicBool::new(false));
        em.pulls
            .lock()
            .unwrap()
            .insert("Qwen3.5-2B:UD-Q4_K_XL".into(), flag.clone());
        em.stop();
        assert!(flag.load(Ordering::SeqCst));

        let view = build_runtime_status_view(&em.dir, false, Vec::new()).unwrap();
        assert!(!view.installed);
        assert_eq!(view.tag, LLAMA_CPP_TAG);
    }

    #[test]
    fn embed_server_args_and_model_detection() {
        let a = embed_args(Path::new("/m/bge-small.gguf"), 18190, Path::new("/run/k"));
        let joined = a.join(" ");
        assert!(joined.contains("--embeddings --pooling mean -ub 512 -b 512"), "{joined}");
        assert!(!joined.contains("--mmap") && !joined.contains("--api-key "), "{joined}");
        assert!(looks_like_embedding("nomic-embed-text-v1.5.Q8_0.gguf", None));
        assert!(looks_like_embedding("CompendiumLabs/bge-small-en-v1.5-gguf", None));
        assert!(looks_like_embedding("x.gguf", Some("bert")));
        assert!(!looks_like_embedding("Qwen3.5-4B:UD-Q4_K_XL", Some("qwen3")));
    }

    #[test]
    fn embeddings_replies_parse_in_input_order() {
        let v = serde_json::json!({"data": [{"index": 1, "embedding": [0.5, 0.5]}, {"index": 0, "embedding": [1.0, 0.0]}]});
        let e = parse_embeddings(&v, 2).unwrap();
        assert_eq!(e[0], vec![1.0, 0.0]);
        assert!(parse_embeddings(&v, 3).is_err());
        assert!(parse_embeddings(&serde_json::json!({}), 1).is_err());
    }
}
