//! Tauri shell for Maker's Notebook (v0.1 "Bench Alpha" plus v0.2 work).
//!
//! This layer only wires L1 crates (config, events, file engine, search,
//! VCS, serial, Arduino) to the UI. It contains no domain logic of its own.
//! Every path from the UI is resolved inside the open project root.

use mn_config::{LoadedConfig, ProjectConfig};
use mn_events::{EventBus, Topic};
use mn_file_engine as fe;
use mn_project::{encoding_id, eol_id, HIDDEN};
use mn_search::SearchIndex;
use mn_serial::{CsvLogger, EventSink, SerialEvent, SerialManager, SessionParams};
use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

mod ai;
mod backups;
mod ble;
mod scpi;
mod logic;
mod obd;
mod bus;
mod rf;
mod ham;
mod dsp;
mod fsops;
mod cnc;
mod ml;
mod thermal;
mod debugprobe;
mod sdr;
mod mesh;
mod radio;
mod cad;
mod keychain;
mod planner;
mod graphics;
mod hub;
mod invapi;
mod invio;
mod code;
mod inventory;
mod mcp;
mod pty;
mod remote;
mod secure;
mod sim;
mod projvault;
mod workspace;
mod sync;
mod tools;
mod transfer;
mod vcs;

type CmdResult<T> = Result<T, String>;
type SharedCsv = Arc<Mutex<Option<CsvLogger<BufWriter<fs::File>>>>>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

struct Project {
    root: PathBuf,
    config: ProjectConfig,
}

struct AppState {
    bus: EventBus,
    project: Mutex<Option<Project>>,
    search: Arc<Mutex<Option<SearchIndex>>>,
    serial: SerialManager,
    csv: SharedCsv,
    /// App data dir: local file history, snapshots, vault, host profiles.
    data_dir: PathBuf,
    /// Vault and encrypted-note keys (memory only; idle auto-lock).
    secure: secure::SecureState,
}

impl AppState {
    /// Local history store for the open project.
    fn history(&self) -> CmdResult<mn_history::history::History> {
        let root = self.root()?;
        // Projects in an encrypted workspace keep their history inside it.
        if let Some(m) = workspace::inside(&root) {
            return Ok(mn_history::history::History::new(m.join(".maker").join("history")));
        }
        Ok(mn_history::history::History::new(self.data_dir.join("history").join(mn_history::key(&root.to_string_lossy()))))
    }

    /// Snapshot folder for the open project.
    fn snapshot_dir(&self) -> CmdResult<PathBuf> {
        let root = self.root()?;
        if let Some(m) = workspace::inside(&root) {
            return Ok(m.join(".maker").join("snapshots"));
        }
        let name: String = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
        Ok(self.data_dir.join("snapshots").join(format!("{name}-{}", mn_history::key(&root.to_string_lossy()))))
    }

    fn root(&self) -> CmdResult<PathBuf> {
        self.project
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.root.clone())
            .ok_or_else(|| "no project is open".into())
    }

    fn config(&self) -> CmdResult<ProjectConfig> {
        self.project
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.config.clone())
            .ok_or_else(|| "no project is open".into())
    }

    fn publish(&self, topic: Topic, source: &str, payload: Value) {
        // Topics are gated by milestone; a gated topic here is a bug, not a
        // user error, so log and continue.
        if let Err(e) = self.bus.publish(topic, source, payload) {
            eprintln!("event bus: {e}");
        }
    }
}

/// Resolve a project-relative path, refusing anything that escapes the root.
fn resolve(root: &Path, rel: &str) -> CmdResult<PathBuf> {
    mn_project::resolve(root, rel)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write via temp file + fsync + rename so a crash never leaves a torn file.
fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    mn_project::atomic_write(path, bytes)
}

// ---------------------------------------------------------------- app & project

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    milestone: &'static str,
    arduino_cli: Option<String>,
    /// L3 stub: the `AiProvider` trait arrives in Phase 3 and is filled in Phase 8.
    ai: &'static str,
}

#[tauri::command]
async fn app_info() -> AppInfo {
    let arduino_cli = tauri::async_runtime::spawn_blocking(|| {
        arduino().ok().and_then(|c| c.version().ok())
    })
    .await
    .ok()
    .flatten();
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        milestone: "v0.3 Assistant (in progress)",
        arduino_cli,
        ai: "no provider configured",
    }
}

#[derive(Serialize)]
struct ProjectView {
    root: String,
    name: String,
    loaded: LoadedConfig,
    build_actions: bool,
}

fn project_view(root: &Path, loaded: LoadedConfig) -> ProjectView {
    ProjectView {
        root: root.to_string_lossy().into_owned(),
        name: loaded.config.project_name.clone(),
        build_actions: loaded.config.build_actions_visible(),
        loaded,
    }
}

#[tauri::command]
async fn open_project(path: String, state: State<'_, AppState>, mcp: State<'_, mcp::McpState>) -> CmdResult<ProjectView> {
    let root = PathBuf::from(&path).canonicalize().map_err(err)?;
    if !root.is_dir() {
        return Err(format!("{path} is not a directory"));
    }
    let loaded = mn_config::load(&root).map_err(err)?;
    *state.project.lock().unwrap() = Some(Project {
        root: root.clone(),
        config: loaded.config.clone(),
    });
    mcp.on_project_open(root.clone(), loaded.config.extra.get("ai"));
    *state.search.lock().unwrap() = None;
    // Build the search index in the background; queries before it is ready
    // return "indexing".
    let search = state.search.clone();
    let idx_root = root.clone();
    tauri::async_runtime::spawn_blocking(move || {
        match SearchIndex::open(&mn_search::default_index_path(&idx_root)) {
            Ok(mut idx) => {
                if let Err(e) = idx.index_dir(&idx_root) {
                    eprintln!("indexing failed: {e}");
                }
                *search.lock().unwrap() = Some(idx);
            }
            Err(e) => eprintln!("cannot open search index: {e}"),
        }
    });
    Ok(project_view(&root, loaded))
}

#[tauri::command]
fn save_config(config: ProjectConfig, state: State<'_, AppState>) -> CmdResult<ProjectView> {
    let root = state.root()?;
    mn_config::save(&root, &config).map_err(err)?;
    let loaded = mn_config::load(&root).map_err(err)?;
    if let Some(p) = state.project.lock().unwrap().as_mut() {
        p.config = loaded.config.clone();
    }
    Ok(project_view(&root, loaded))
}

/// Store a machine-specific value (e.g. the serial port) in config.local.json.
#[tauri::command]
fn save_local_config(patch: Value, state: State<'_, AppState>) -> CmdResult<ProjectView> {
    let root = state.root()?;
    mn_config::save_local(&root, patch).map_err(err)?;
    let loaded = mn_config::load(&root).map_err(err)?;
    if let Some(p) = state.project.lock().unwrap().as_mut() {
        p.config = loaded.config.clone();
    }
    Ok(project_view(&root, loaded))
}

// ------------------------------------------------------------------- files

#[tauri::command]
fn list_dir(path: String, state: State<'_, AppState>) -> CmdResult<Vec<mn_project::DirEntry>> {
    let root = state.root()?;
    mn_project::list_dir(&resolve(&root, &path)?, &path)
}

#[tauri::command]
fn read_file(path: String, encoding: Option<String>, state: State<'_, AppState>) -> CmdResult<mn_project::FileView> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    let size = fs::metadata(&full).map_err(err)?.len();
    if size > mn_project::MAX_EDIT_BYTES {
        return Err(format!(
            "{path} is {} MiB; files over 16 MiB open in the hex viewer, which ships later",
            size / (1024 * 1024)
        ));
    }
    let bytes = fs::read(&full).map_err(err)?;
    let view = mn_project::file_view(path.clone(), &bytes, encoding)?;
    if view.kind != "EncryptedNote" {
        state.publish(Topic::FileOpen, "file_engine", json!({ "file": path }));
    }
    Ok(view)
}

use mn_project::READ_BYTES_MAX;

/// Raw bytes of a project file, as an ArrayBuffer (no base64, no JSON).
#[tauri::command]
async fn read_bytes(path: String, state: State<'_, AppState>) -> CmdResult<tauri::ipc::Response> {
    let full = resolve(&state.root()?, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let len = fs::metadata(&full).map_err(err)?.len();
        if len > READ_BYTES_MAX {
            return Err(format!("file is {} MiB; the limit here is {} MiB", len >> 20, READ_BYTES_MAX >> 20));
        }
        Ok(tauri::ipc::Response::new(fs::read(&full).map_err(err)?))
    })
    .await
    .map_err(err)?
}

/// Write raw bytes (base64) into the project, atomically. For exports such as PNG and PDF.
#[tauri::command]
fn write_bytes(path: String, data: String, state: State<'_, AppState>) -> CmdResult<()> {
    use base64::Engine as _;
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(err)?;
    if let Some(d) = full.parent() {
        fs::create_dir_all(d).map_err(err)?;
    }
    atomic_write(&full, &bytes).map_err(err)?;
    state.publish(Topic::FileSave, "export", json!({ "file": path }));
    Ok(())
}

/// Save editor text. The editor works in LF; `line_ending` restores the
/// file's original style and `encoding` its original encoding and BOM.
#[tauri::command]
fn write_file(
    path: String,
    text: String,
    encoding: String,
    line_ending: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    write_file_impl(&state, &path, &text, &encoding, &line_ending)
}

fn write_file_impl(state: &AppState, path: &str, text: &str, encoding: &str, line_ending: &str) -> CmdResult<()> {
    let (path, text, encoding, line_ending) = (path.to_string(), text.to_string(), encoding.to_string(), line_ending.to_string());
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    // Encrypted notes are saved only through `note_save` (no plaintext, history or index).
    secure::guard_not_encrypted(&full)?;
    let (text, bytes) = mn_project::encode_text(&text, &encoding, &line_ending)?;
    atomic_write(&full, &bytes).map_err(err)?;
    // Local history: every save is a version (bursts within 30 s merge).
    if let Ok(h) = state.history() {
        if let Err(e) = h.record(&path, &text) {
            eprintln!("history: {e}");
        }
    }
    if let Some(idx) = state.search.lock().unwrap().as_mut() {
        let meta = fs::metadata(&full).ok();
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        let _ = idx.put(&path, &text, mtime, bytes.len() as i64);
    }
    state.publish(Topic::FileSave, "editor", json!({ "file": path }));
    sync::poke();
    Ok(())
}

#[tauri::command]
fn create_file(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    if full.exists() {
        return Err(format!("{path} already exists"));
    }
    if let Some(dir) = full.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    fs::write(&full, b"").map_err(err)?;
    state.publish(Topic::FileCreate, "file_engine", json!({ "file": path }));
    Ok(())
}

/// UI-originated events (column focus, file close). Only these topics are
/// accepted from the webview, so it cannot spoof hardware or build events.
#[tauri::command]
fn emit_ui_event(topic: String, payload: Value, state: State<'_, AppState>) -> CmdResult<()> {
    let t = Topic::from_name(&topic).ok_or_else(|| format!("unknown topic {topic}"))?;
    if !matches!(t, Topic::ColumnFocus | Topic::FileClose | Topic::FileEdit) {
        return Err(format!("{topic} cannot be emitted from the UI"));
    }
    state.bus.publish(t, "ui", payload).map(|_| ()).map_err(err)
}

// ------------------------------------------------------------ search & vcs

/// Returns `{status:"indexing"}` until the first index pass finishes,
/// then `{status:"ready", hits:[...]}`.
#[tauri::command]
fn search(query: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let guard = state.search.lock().unwrap();
    let Some(idx) = guard.as_ref() else {
        return Ok(json!({ "status": "indexing" }));
    };
    let hits: Vec<Value> = idx
        .search(&query, 50)
        .map_err(err)?
        .into_iter()
        .map(|h| json!({ "path": h.path, "snippet": h.snippet, "rank": h.rank }))
        .collect();
    Ok(json!({ "status": "ready", "hits": hits }))
}

#[tauri::command]
async fn reindex(state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let search = state.search.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut idx = SearchIndex::open(&mn_search::default_index_path(&root)).map_err(err)?;
        let s = idx.rebuild(&root).map_err(err)?;
        *search.lock().unwrap() = Some(idx);
        Ok(json!({ "indexed": s.indexed, "skipped": s.skipped }))
    })
    .await
    .map_err(err)?
}

#[tauri::command]
async fn git_status(state: State<'_, AppState>) -> CmdResult<Option<mn_vcs::RepoStatus>> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || mn_vcs::status(&root).map_err(err))
        .await
        .map_err(err)?
}

// ------------------------------------------------------------------ serial

#[tauri::command]
fn serial_ports() -> CmdResult<Vec<mn_serial::PortInfo>> {
    mn_serial::list_ports().map_err(err)
}

#[tauri::command]
fn serial_open(port: String, baud: u32, state: State<'_, AppState>) -> CmdResult<()> {
    state
        .serial
        .open(SessionParams { port: port.clone(), baud })
        .map_err(err)?;
    state.publish(Topic::SerialConnect, "serial", json!({ "port": port, "baud": baud }));
    Ok(())
}

#[tauri::command]
fn serial_close(state: State<'_, AppState>) {
    if let Some(p) = state.serial.close() {
        state.publish(Topic::SerialDisconnect, "serial", json!({ "port": p.port }));
    }
}

#[tauri::command]
fn serial_write(data: String, state: State<'_, AppState>) -> CmdResult<()> {
    state.serial.write(data.as_bytes()).map_err(err)
}

#[tauri::command]
fn serial_reset(state: State<'_, AppState>) -> CmdResult<()> {
    state.serial.reset_board().map_err(err)
}

#[tauri::command]
fn serial_lines(dtr: Option<bool>, rts: Option<bool>, state: State<'_, AppState>) -> CmdResult<()> {
    state.serial.set_lines(dtr, rts).map_err(err)
}

/// Try common baud rates on a closed port and report the best. Refuses while
/// the monitor holds the port.
#[tauri::command]
async fn serial_auto_baud(port: String, state: State<'_, AppState>) -> CmdResult<serde_json::Value> {
    if state.serial.current().is_some_and(|p| p.port == port) {
        return Err("close the monitor on this port first".into());
    }
    let (best, tries) = tauri::async_runtime::spawn_blocking(move || mn_serial::auto_baud(&port, &mn_serial::AUTO_BAUDS, Duration::from_millis(700)))
        .await
        .map_err(err)?
        .map_err(err)?;
    Ok(json!({ "baud": best, "tries": tries }))
}

#[tauri::command]
fn serial_status(state: State<'_, AppState>) -> Option<SessionParams> {
    state.serial.current()
}

#[tauri::command]
fn serial_log_start(state: State<'_, AppState>) -> CmdResult<String> {
    let root = state.root()?;
    let dir = root.join("logs");
    fs::create_dir_all(&dir).map_err(err)?;
    let rel = format!("logs/serial-{}.csv", now_secs());
    let f = fs::File::create(root.join(&rel)).map_err(err)?;
    *state.csv.lock().unwrap() = Some(CsvLogger::new(BufWriter::new(f)));
    Ok(rel)
}

#[tauri::command]
fn serial_log_stop(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(log) = state.csv.lock().unwrap().take() {
        log.into_inner().flush().map_err(err)?;
    }
    Ok(())
}

// ----------------------------------------------------------------- arduino

fn arduino() -> CmdResult<mn_arduino::ArduinoCli> {
    mn_arduino::ArduinoCli::discover(None).or_else(|e| match transfer::local_arduino_cli() {
        Some(p) => mn_arduino::ArduinoCli::discover(Some(&p)),
        None => Err(e),
    }).map_err(err)
}

#[tauri::command]
async fn arduino_boards() -> CmdResult<Vec<mn_arduino::DetectedPort>> {
    tauri::async_runtime::spawn_blocking(|| arduino()?.board_list().map_err(err))
        .await
        .map_err(err)?
}

fn sketch_and_fqbn(state: &AppState) -> CmdResult<(PathBuf, String)> {
    let root = state.root()?;
    let cfg = state.config()?;
    if !cfg.build_actions_visible() {
        return Err("build is disabled for this project (set build.enabled and toolchain \"arduino-cli\" in .maker/config.json)".into());
    }
    let fqbn = cfg.build.fqbn.clone().ok_or("build.fqbn is not set")?;
    Ok((resolve(&root, &cfg.build.sketch)?, fqbn))
}

#[tauri::command]
async fn arduino_compile(state: State<'_, AppState>) -> CmdResult<mn_arduino::BuildResult> {
    let (sketch, fqbn) = sketch_and_fqbn(&state)?;
    state.publish(Topic::CompileStart, "arduino", json!({ "file": sketch.to_string_lossy() }));
    let sk = sketch.clone();
    let res = tauri::async_runtime::spawn_blocking(move || arduino()?.compile(&sketch, &fqbn).map_err(err))
        .await
        .map_err(err)??;
    if res.success {
        transfer::set_last_build(&sk, res.build_path.as_deref());
    }
    state.publish(
        if res.success { Topic::CompileSuccess } else { Topic::CompileError },
        "arduino",
        json!({ "parsed_json": { "diagnostics": res.diagnostics.len() } }),
    );
    Ok(res)
}

/// Upload with the smart serial handoff: release the monitor if it holds
/// the upload port, upload, then reconnect once the board re-enumerates.
#[tauri::command]
async fn arduino_upload(port: String, app: AppHandle) -> CmdResult<mn_arduino::BuildResult> {
    let state = app.state::<AppState>();
    let (sketch, fqbn) = sketch_and_fqbn(&state)?;
    let resume = state.serial.release_for_upload(&port);
    if resume.is_some() {
        state.publish(Topic::SerialDisconnect, "serial", json!({ "port": port, "parsed_json": { "reason": "upload handoff" } }));
    }
    state.publish(Topic::CompileStart, "arduino", json!({ "file": sketch.to_string_lossy(), "port": port }));
    let up_port = port.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        arduino()?.upload(&sketch, &fqbn, &up_port).map_err(err)
    })
    .await
    .map_err(err)?;
    if let Some(params) = resume {
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let st = app2.state::<AppState>();
            match st.serial.resume(params.clone(), Duration::from_secs(8)) {
                Ok(()) => st.publish(Topic::SerialConnect, "serial", json!({ "port": params.port, "baud": params.baud })),
                Err(e) => {
                    let _ = app2.emit("serial://event", json!({ "type": "disconnected", "reason": e.to_string() }));
                }
            }
        });
    }
    let res = res?;
    state.publish(
        if res.success { Topic::FlashSuccess } else { Topic::FlashFail },
        "arduino",
        json!({ "port": port }),
    );
    Ok(res)
}

// ------------------------------------------------- markdown workspaces (Phase 2)
//
// These commands are pure text transforms: the UI reads a file with
// `read_file`, applies an edit here, and saves with `write_file`, so
// encoding, BOM and line-ending preservation stay in one place.

use mn_markdown::ops::{KanbanOp, OutlineOp};

#[tauri::command]
fn md_kanban(text: String) -> mn_markdown::Board {
    mn_markdown::kanban::parse(&text)
}

#[tauri::command]
fn md_kanban_edit(text: String, op: KanbanOp) -> CmdResult<String> {
    mn_markdown::ops::kanban_edit(&text, op)
}

#[tauri::command]
fn md_outline(text: String) -> mn_markdown::Node {
    mn_markdown::outline::parse(&text)
}

#[tauri::command]
fn md_outline_edit(text: String, op: OutlineOp) -> CmdResult<String> {
    mn_markdown::ops::outline_edit(&text, op)
}

/// Every checkbox task in every Markdown file of the open project.
#[tauri::command]
async fn project_tasks(state: State<'_, AppState>) -> CmdResult<Vec<mn_markdown::Task>> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    if !HIDDEN.contains(&name.as_str()) && name != ".maker" {
                        stack.push(e.path());
                    }
                } else if ft.is_file() && name.to_lowercase().ends_with(".md") {
                    let Ok(bytes) = fs::read(e.path()) else { continue };
                    let (p, text) = fe::profile(&bytes);
                    // Encrypted notes are never aggregated (prompt.md §2.2).
                    let Some(text) = text.filter(|t| !t.contains("#encrypted") && p.kind == fe::FileKind::Text) else { continue };
                    let rel = e.path().strip_prefix(&root).unwrap_or(&e.path()).to_string_lossy().replace('\\', "/");
                    for mut t in mn_markdown::tasks::extract(&text) {
                        t.file = rel.clone();
                        out.push(t);
                    }
                }
            }
        }
        out.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
        Ok(out)
    })
    .await
    .map_err(err)?
}

/// Export dated tasks as an `.ics` file in the project; returns its path.
#[tauri::command]
async fn export_ics(state: State<'_, AppState>) -> CmdResult<String> {
    let tasks = project_tasks(state.clone()).await?;
    let root = state.root()?;
    let entries = mn_planner::entries_from_tasks(&tasks);
    let stamp = {
        let secs = now_secs();
        let days = (secs / 86400) as i64;
        let (y, m, d) = civil_from_days(days);
        format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
    };
    let text = mn_planner::ics::export(&entries, &stamp);
    let rel = "calendar.ics".to_owned();
    atomic_write(&root.join(&rel), text.as_bytes()).map_err(err)?;
    Ok(rel)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Drop the open project (and its search index) if it lives under `dir`, so
/// an encrypted workspace can be unmounted.
pub(crate) fn release_project_under(app: &AppHandle, dir: &Path) {
    let st = app.state::<AppState>();
    let inside = st.project.lock().unwrap().as_ref().is_some_and(|p| p.root.starts_with(dir));
    if inside {
        *st.project.lock().unwrap() = None;
        *st.search.lock().unwrap() = None;
        st.serial.close();
    }
}

// -------------------------------------------------------------------- run

pub fn run() {
    graphics::remember(graphics::apply_at_startup());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let bus = EventBus::default();
            let csv: SharedCsv = Arc::new(Mutex::new(None));

            let sink_handle = handle.clone();
            let sink_csv = csv.clone();
            let sink_bus = bus.clone();
            let tap = Arc::new(mn_mcp::builtin::SerialTap::default());
            let sink_tap = tap.clone();
            let sink: EventSink = Arc::new(move |ev: SerialEvent| {
                if let SerialEvent::Line { plot, text, t } = &ev {
                    ai::serial_tail_push(text);
                    ml::capture_push(plot, *t);
                    if let Some(log) = sink_csv.lock().unwrap().as_mut() {
                        let _ = log.log(plot);
                    }
                    sink_tap.publish(text);
                    let _ = sink_bus.publish(Topic::SerialData, "serial", json!({ "parsed_json": { "line": text } }));
                }
                let _ = sink_handle.emit("serial://event", &ev);
            });

            // Forward bus events to the UI (status bar, activity log).
            let mut rx = bus.subscribe();
            let fwd = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) if ev.topic != Topic::SerialData => {
                            let _ = fwd.emit("bus://event", ev.to_json());
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    }
                }
            });

            app.manage(remote::RemoteState::new(&handle));
            app.manage(pty::PtyState::default());
            app.manage(ai::AiManager::new(handle.clone()));
            app.manage(inventory::InventoryState::new(handle.clone()));
            let data_dir = handle.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook"));
            ai::sandbox_cleanup(&data_dir);
            transfer::init(&data_dir);
            cad::install_box_library(&handle);
            app.manage(transfer::TransferState::new());
            app.manage(hub::HubState::default());
            app.manage(ble::BleState::default());
            app.manage(scpi::ScpiState::default());
            app.manage(logic::LogicState::default());
            app.manage(obd::ObdState::default());
            app.manage(bus::BusState::default());
            app.manage(rf::RfState::default());
            app.manage(ham::HamState::default());
            app.manage(dsp::DspState::default());
            app.manage(cnc::CncState::default());
            app.manage(thermal::ThermalState::default());
            app.manage(debugprobe::ProbeState::default());
            app.manage(sdr::SdrState::default());
            app.manage(mesh::MeshState::default());
            app.manage(code::LspState::new(handle.clone()));
            transfer::spawn_poller(handle.clone());
            app.manage(mcp::McpState::new(&handle, tap, data_dir));
            app.manage(AppState {
                bus,
                project: Mutex::new(None),
                search: Arc::new(Mutex::new(None)),
                serial: SerialManager::new(sink),
                csv,
                secure: secure::SecureState::new({
                    let h = handle.clone();
                    Arc::new(move |reason: &str| {
                        let _ = h.emit("secure://locked", json!({ "reason": reason }));
                    })
                }),
                data_dir: handle.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook")),
            });
            // Needs AppState (above).
            planner::spawn_scheduler(handle.clone());
            invapi::autostart(handle.clone());
            sync::spawn_loop(handle.clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(focused) = event {
                let st = window.state::<AppState>();
                st.publish(
                    if *focused { Topic::WindowFocus } else { Topic::WindowBlur },
                    "shell",
                    json!({}),
                );
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            sync::sync_status,
            sim::sim_info,
            sim::sim_set_token,
            sim::sim_start,
            sim::sim_stop,
            sim::sim_running,
            vcs::vcs_smartlog,
            vcs::vcs_locks,
            vcs::vcs_lock,
            vcs::vcs_unlock,
            projvault::pvault_create,
            projvault::pvault_open,
            projvault::pvault_unlock,
            projvault::pvault_lock,
            projvault::pvault_close,
            projvault::pvault_info,
            projvault::pvault_projects,
            projvault::pvault_list,
            projvault::pvault_read,
            projvault::pvault_search,
            projvault::pvault_stats,
            projvault::pvault_archive,
            projvault::pvault_extract,
            projvault::pvault_remove,
            projvault::pvault_verify,
            projvault::pvault_mirror,
            projvault::enclave_status,
            projvault::enclave_stop,
            workspace::workspace_available,
            workspace::workspace_create,
            workspace::workspace_open,
            workspace::workspace_close,
            workspace::workspace_list,
            workspace::workspace_forget,
            sync::sync_now,
            sync::sync_has_token,
            sync::sync_set_token,
            sync::sync_test,
            sync::sync_hold,
            sync::sync_dismiss_conflicts,
            sync::sync_device_default,
            ai::privacy_preview,
            ai::privacy_check_path,
            ai::ai_status,
            ai::ai_presets,
            ai::ai_provider_add,
            ai::ai_provider_remove,
            ai::ai_credential_add,
            ai::ai_credential_set_key,
            ai::ai_credential_remove,
            ai::ai_credential_update,
            ai::ai_credential_test,
            ai::ai_models_refresh,
            ai::ai_fallback_set,
            ai::ai_budget_set,
            ai::ai_privacy_set,
            ai::ai_preview,
            ai::ai_chat_send,
            ai::ai_chat_cancel,
            ai::ai_threads_list,
            ai::ai_thread_get,
            ai::ai_thread_delete,
            ai::ai_apply_write,
            ai::ai_serial_tail,
            ai::ai_cocreation_get,
            ai::ai_cocreation_set,
            ai::ai_complete,
            ai::ai_complete_cancel,
            ai::ai_commit_message,
            ai::ai_hard_logic,
            ai::ai_meta_get,
            ai::ai_summarize,
            ai::ai_sandbox_list,
            ai::ai_sandbox_stage,
            ai::ai_sandbox_read,
            ai::ai_sandbox_drop,
            ai::ai_sandbox_discard,
            open_project,
            remote::vault_open_keychain,
            planner::task_edit,
            planner::caldav_status,
            planner::caldav_configure,
            planner::caldav_sync,
            planner::triggers_get,
            planner::triggers_save,
            planner::trigger_run,
            keychain::keychain_has,
            keychain::keychain_set,
            write_bytes,
            read_bytes,
            fsops::create_dir,
            fsops::rename_path,
            fsops::duplicate_path,
            fsops::trash_path,
            fsops::restore_trash,
            fsops::reveal_path,
            fsops::absolute_path,
            graphics::graphics_status,
            graphics::graphics_set,
            cad::box_save,
            cad::box_load,
            vcs::vcs_remotes,
            vcs::vcs_remote_set,
            vcs::vcs_sync,
            vcs::vcs_tags,
            vcs::vcs_tag,
            vcs::vcs_conflicts,
            vcs::vcs_merge,
            vcs::vcs_resolve,
            code::arduino_update_index,
            code::arduino_core_search,
            code::arduino_core_list,
            code::arduino_core_install,
            code::arduino_lib_search,
            code::arduino_lib_list,
            code::arduino_lib_install,
            code::arduino_boards_all,
            code::arduino_board_options,
            code::build_plan,
            code::build_run,
            code::pio_project,
            code::binary_inspect,
            code::binary_disassemble,
            code::lsp_status,
            code::lsp_sync,
            code::lsp_close,
            code::lsp_completion,
            code::lsp_hover,
            code::lsp_definition,
            code::lsp_prepare_arduino,
            code::lsp_stop,
            transfer::transfer_last_build,
            transfer::transfer_list,
            transfer::transfer_cancel,
            transfer::transfer_retry,
            transfer::transfer_clear,
            transfer::transfer_download,
            transfer::transfer_install_arduino_cli,
            transfer::ota_discover,
            transfer::ota_upload,
            transfer::slicer_detect,
            transfer::slicer_open,
            transfer::slicer_recent,
            transfer::gcode_summary,
            transfer::printer_list,
            transfer::printer_save,
            transfer::printer_remove,
            transfer::printer_status,
            transfer::printer_start_job,
            invio::inventory_integrations,
            invio::inventory_integrations_set,
            invio::inventory_decode_image,
            invio::inventory_sourcing,
            invio::inventory_sourcing_apply,
            invio::inventory_spoolman_import,
            invio::inventory_inventree_pull,
            invio::inventory_inventree_push,
            invio::inventory_partkeepr_import,
            invio::inventory_light,
            invio::inventory_light_clear,
            invio::inventory_scale_read,
            invio::inventory_nfc_read,
            invio::inventory_spool_tag,
            invio::inventory_label_3d,
            invapi::inventory_api_set,
            ble::ble_drivers,
            ble::ble_scan,
            ble::ble_connect,
            ble::ble_read,
            ble::ble_stream,
            ble::ble_log,
            ble::ble_stop,
            ble::ble_disconnect,
            hub::endpoint_list,
            hub::endpoint_save,
            hub::endpoint_remove,
            hub::endpoint_browse,
            hub::endpoint_get,
            hub::endpoint_put,
            hub::rsync_available,
            hub::tftp_status,
            hub::tftp_start,
            hub::tftp_stop,
            hub::mqtt_publish,
            hub::mqtt_subscribe,
            hub::mqtt_unsubscribe,
            hub::landrop_status,
            hub::landrop_set_name,
            hub::landrop_receive,
            hub::landrop_answer,
            hub::landrop_peers,
            hub::landrop_send,
            inventory::inventory_info,
            inventory::inventory_search,
            inventory::inventory_part_upsert,
            inventory::inventory_part_get,
            inventory::inventory_part_delete,
            inventory::inventory_alternatives,
            inventory::inventory_refs,
            inventory::inventory_receive,
            inventory::inventory_consume,
            inventory::inventory_lot_set,
            inventory::inventory_lot_move,
            inventory::inventory_locations,
            inventory::inventory_location_upsert,
            inventory::inventory_location_delete,
            inventory::inventory_bom_plan,
            inventory::inventory_build_create,
            inventory::inventory_builds,
            inventory::inventory_build_plan,
            inventory::inventory_build_reserve,
            inventory::inventory_build_release,
            inventory::inventory_build_complete,
            inventory::inventory_build_cancel,
            inventory::inventory_scrap,
            inventory::inventory_scrap_stats,
            inventory::inventory_alerts,
            inventory::inventory_msl,
            inventory::inventory_audit_start,
            inventory::inventory_audit_count,
            inventory::inventory_audit_finish,
            inventory::inventory_ingest_parse,
            inventory::inventory_ingest_commit,
            inventory::inventory_scan_lookup,
            inventory::inventory_calc_tape,
            inventory::inventory_calc_scale,
            inventory::inventory_spools,
            inventory::inventory_spool_add,
            inventory::inventory_spool_update,
            inventory::inventory_label,
            inventory::inventory_webhooks,
            inventory::inventory_webhook_add,
            inventory::inventory_webhook_set,
            inventory::inventory_webhook_test,
            inventory::inventory_export,
            mcp::mcp_tools,
            mcp::mcp_approvals,
            mcp::mcp_answer_approval,
            mcp::mcp_grant,
            mcp::mcp_revoke,
            mcp::mcp_audit,
            mcp::mcp_servers,
            mcp::mcp_server_connect,
            mcp::mcp_server_disconnect,
            mcp::mcp_connection_info,
            save_config,
            save_local_config,
            list_dir,
            read_file,
            write_file,
            create_file,
            secure::secure_status,
            secure::secure_setup,
            secure::secure_unlock,
            secure::secure_lock,
            secure::secure_panic,
            secure::secure_touch,
            secure::secure_set_idle,
            secure::secure_change_passphrase,
            secure::vault_purge,
            secure::note_encrypt,
            secure::note_open,
            secure::note_save,
            secure::note_decrypt,
            emit_ui_event,
            md_kanban,
            md_kanban_edit,
            md_outline,
            md_outline_edit,
            project_tasks,
            export_ics,
            search,
            reindex,
            git_status,
            serial_ports,
            serial_open,
            serial_close,
            serial_write,
            serial_reset,
            serial_lines,
            scpi::scpi_profiles,
            logic::logic_open,
            obd::obd_pids,
            bus::can_open,
            rf::rf_open,
            ham::ham_station,
            dsp::signal_open,
            cnc::cnc_connect,
            ml::ml_datasets,
            thermal::thermal_open,
            debugprobe::svd_load,
            sdr::sdr_start,
            mesh::mesh_connect,
            radio::radio_profiles,
            radio::codeplug_load,
            radio::codeplug_save,
            radio::codeplug_check,
            radio::uvk5_read,
            mesh::mesh_send,
            mesh::mesh_traceroute,
            mesh::mesh_nodes,
            mesh::mesh_disconnect,
            mesh::rns_status,
            sdr::sdr_tune,
            sdr::sdr_record,
            sdr::sdr_stop,
            sdr::adsb_start,
            sdr::adsb_stop,
            sdr::r433_start,
            sdr::r433_stop,
            debugprobe::probe_list,
            debugprobe::probe_read,
            debugprobe::probe_reset,
            debugprobe::probe_flash,
            debugprobe::rtt_start,
            debugprobe::rtt_stop,
            thermal::thermal_demo,
            thermal::thermal_close,
            thermal::thermal_alarm,
            thermal::thermal_load,
            ml::ml_dataset,
            ml::ml_sample,
            ml::ml_record,
            ml::ml_relabel,
            ml::ml_delete,
            ml::ml_import,
            ml::ml_train,
            ml::ml_export,
            cnc::cnc_disconnect,
            cnc::cnc_realtime,
            cnc::cnc_send,
            cnc::cnc_jog,
            cnc::cnc_run,
            cnc::cnc_stop,
            cnc::svg_layers,
            cnc::cnc_laser,
            cnc::cnc_drill,
            cnc::cnc_probe,
            cnc::cnc_level,
            dsp::signal_decode,
            dsp::signal_demo,
            ham::rig_connect,
            ham::rig_status,
            ham::rig_tune,
            ham::rig_ptt,
            ham::rig_ptt_beat,
            ham::rig_disconnect,
            ham::rot_connect,
            ham::rot_move,
            ham::rot_stop,
            ham::sat_list,
            ham::tle_update,
            ham::sat_passes,
            ham::sat_track,
            ham::sat_track_stop,
            ham::log_qso,
            ham::log_list,
            ham::space_weather,
            rf::rf_close,
            rf::rf_sweep,
            rf::rf_spectrum,
            rf::rf_match,
            rf::rf_save,
            rf::rf_load,
            bus::can_close,
            bus::can_dbc,
            bus::can_log,
            bus::can_send,
            bus::can_cyclic,
            bus::can_cyclic_stop,
            bus::modbus_connect,
            bus::modbus_close,
            bus::modbus_read,
            bus::modbus_write,
            obd::obd_connect,
            obd::obd_disconnect,
            obd::obd_read,
            obd::obd_log,
            obd::obd_codes,
            obd::obd_clear,
            logic::logic_demo,
            logic::logic_decode,
            logic::logic_export,
            logic::logic_scan,
            logic::logic_capture,
            scpi::scpi_connect,
            scpi::scpi_set_profile,
            scpi::scpi_disconnect,
            scpi::scpi_console,
            scpi::scpi_measure,
            scpi::scpi_set,
            scpi::scpi_sweep,
            scpi::scpi_sweep_stop,
            scpi::scpi_list,
            scpi::scpi_wave,
            scpi::scpi_battery,
            serial_auto_baud,
            serial_status,
            serial_log_start,
            serial_log_stop,
            arduino_boards,
            arduino_compile,
            arduino_upload,
            tools::wb_apply,
            tools::wb_hashes,
            tools::wb_radix,
            tools::wb_regex,
            tools::wb_regex_replace,
            tools::wb_format,
            tools::wb_formatters,
            tools::ft_archive_list,
            tools::ft_archive_preview,
            tools::ft_hex,
            tools::ft_inspect,
            tools::ft_entropy,
            tools::ft_diff,
            tools::ft_grid,
            tools::calendar_month,
            tools::maintenance_done,
            tools::tpl_list,
            tools::tpl_source,
            tools::tpl_render,
            tools::md_backlinks,
            tools::md_resolve,
            tools::project_create,
            tools::workspace_load,
            tools::workspace_save,
            vcs::vcs_routes,
            vcs::vcs_set_routes,
            vcs::vcs_changes,
            vcs::vcs_log,
            vcs::vcs_diff,
            vcs::vcs_stage,
            vcs::vcs_commit,
            vcs::vcs_commit_all,
            vcs::vcs_branches,
            vcs::vcs_op,
            vcs::vcs_init,
            vcs::vcs_file_history,
            vcs::vcs_file_at,
            vcs::mesh_diff_rev,
            vcs::mesh_diff_positions,
            vcs::kicad_render,
            vcs::kicad_diff_rev,
            vcs::kicad_bom,
            remote::vault_status,
            remote::vault_open,
            remote::vault_lock,
            remote::vault_keys,
            remote::vault_generate,
            remote::vault_import,
            remote::vault_remove,
            remote::vault_associate,
            remote::hosts_list,
            remote::hosts_save,
            remote::hosts_remove,
            remote::remote_connect,
            remote::remote_disconnect,
            remote::remote_exec,
            remote::shell_open,
            remote::shell_write,
            remote::shell_resize,
            remote::shell_close,
            remote::sftp_list,
            remote::sftp_read,
            remote::sftp_write,
            remote::sftp_op,
            remote::transfer_run,
            remote::forward_start,
            remote::forward_stop,
            remote::remote_copy_id,
            pty::pty_open,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_close,
            cad::cad_info,
            cad::cad_library_install,
            cad::cad_library_vendor,
            cad::cad_library_export,
            cad::cad_library_import,
            cad::cad_params,
            cad::cad_defines,
            cad::cad_bundle,
            cad::cad_symbols,
            cad::cad_mesh,
            cad::mesh_file,
            cad::step_read,
            cad::mesh_from_positions,
            cad::cad_export,
            cad::cad_render_native,
            cad::gcode_load,
            backups::history_versions,
            backups::history_get,
            backups::history_diff,
            backups::snapshot_create,
            backups::snapshot_list,
            backups::snapshot_files,
            backups::snapshot_restore_all,
            backups::snapshot_restore_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Maker's Notebook");
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_file_engine::Encoding;
    use mn_project::encoding_from_id;

    #[test]
    fn resolve_refuses_escapes() {
        let root = std::env::temp_dir().join(format!("mn-app-resolve-{}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        assert!(resolve(&root, "src/main.ino").is_ok());
        assert!(resolve(&root, "new/dir/file.md").is_ok());
        assert!(resolve(&root, "../etc/passwd").is_err());
        assert!(resolve(&root, "/etc/passwd").is_err());
        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink("/etc", root.join("escape"));
            assert!(resolve(&root, "escape/passwd").is_err());
        }
    }

    #[test]
    fn civil_dates_are_correct() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_453), (2025, 12, 31));
        assert_eq!(civil_from_days(20_568), (2026, 4, 25));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(20_763), (2026, 11, 6));
    }

    #[test]
    fn encoding_ids_round_trip() {
        for e in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Utf32Le,
            Encoding::Utf32Be,
            Encoding::Legacy,
        ] {
            assert_eq!(encoding_from_id(encoding_id(e)).unwrap(), e);
        }
        assert!(encoding_from_id("binary").is_err());
    }
}
