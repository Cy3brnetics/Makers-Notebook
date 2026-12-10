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
mod aitools;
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
mod checks;
mod claude;
mod cluster;
mod engine;
mod format;
mod plugins;
mod plugin_evolve;
mod pty;
mod remote;
mod secure;
mod sim;
mod notebook;
mod projvault;
mod workspace;
mod sync;
mod tools;
mod transfer;
mod upgrade;
mod vcs;
mod web;
mod tooldest;
mod plans;
mod symindex;
mod wiki;
mod imgtools;
mod uib;
mod keys;
mod library;
mod watch;
mod airuns;
mod assistant;
mod voice;
mod voice_conv;
mod voice_bus;
mod circuit;
mod squirrel;
mod agents;
mod delegate;
mod provenance;
mod containers;
mod flows;
mod daemon;
mod channels;
mod eval;
mod manager;

pub use keys::ssh_keygen_shim;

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
    /// The running engine model and the open project's AI providers and
    /// default model (`ai::info_line`).
    ai: String,
}

#[tauri::command]
async fn app_info(app: AppHandle) -> AppInfo {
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
        ai: ai::info_line(&app),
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
async fn open_project(path: String, app: tauri::AppHandle, state: State<'_, AppState>, mcp: State<'_, mcp::McpState>) -> CmdResult<ProjectView> {
    let root = PathBuf::from(&path).canonicalize().map_err(err)?;
    if !root.is_dir() {
        return Err(format!("{path} is not a directory"));
    }
    let loaded = mn_config::load(&root).map_err(err)?;
    // The app keeps copies of project files under .maker/cache (search
    // index, run baselines): make sure no `git add -A` ever stages them.
    // In a workspace, snapshots and file history live in the workspace's
    // .maker (full copies of project files): cover that one too.
    for dir in std::iter::once(root.clone()).chain(workspace::inside(&root)) {
        if let Err(e) = mn_privacy::ensure_maker_gitignore(&dir, true) {
            eprintln!("cannot write {}/.maker/.gitignore: {e}", dir.display());
        }
    }
    // Kernels belong to the project they started in.
    notebook::stop_all();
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
    keys::refresh_git_program(&app);
    // Changes made outside the app reach open editors and the tree.
    watch::watch_project(&app, &root);
    // Symbol index for the AI tools: incremental, in the background.
    symindex::start(&app);
    // Provenance: open the ledger (a damaged one is announced with a quarantine action).
    let (app2, root2) = (app.clone(), root.clone());
    tauri::async_runtime::spawn_blocking(move || provenance::on_project_open(&app2, &root2));
    Ok(project_view(&root, loaded))
}

/// Close the open project: the window goes back to the start screen with no
/// project. Kernels and language servers stop, the watcher, search index and
/// symbol index are dropped, and the AI gateway forgets the project root (so
/// no tool can reach its files).
#[tauri::command]
fn close_project(app: tauri::AppHandle, state: State<'_, AppState>, mcp: State<'_, mcp::McpState>) {
    notebook::stop_all();
    watch::unwatch(&app);
    code::lsp_stop_all(&app);
    symindex::stop(&app);
    *state.search.lock().unwrap() = None;
    *state.project.lock().unwrap() = None;
    mcp.on_project_close();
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
            "{path} is {} MiB; files over 16 MiB are not opened as text: use the hex view (Inspect)",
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
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let before = read_for_record(&state, &path);
    write_file_impl(&state, &path, &text, &encoding, &line_ending)?;
    // Provenance: an editor save is the human's edit (so human tweaks inside
    // agent work verify against the commit).
    let after = read_for_record(&state, &path);
    provenance::sign_human_edit(&app, "editor", &path, before.as_deref(), after.as_deref());
    Ok(())
}

/// A project file's bytes for a provenance record (`None`: missing or over 16 MiB).
pub(crate) fn read_for_record(state: &AppState, rel: &str) -> Option<Vec<u8>> {
    let full = resolve(&state.root().ok()?, rel).ok()?;
    let md = fs::metadata(&full).ok()?;
    (md.is_file() && md.len() <= mn_project::MAX_EDIT_BYTES).then(|| fs::read(&full).ok()).flatten()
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

/// UI-originated events (column focus, file close, desktop switch, a CAD
/// render finished in the WASM worker). Only these topics are accepted from
/// the webview, so it cannot spoof hardware or build events.
#[tauri::command]
fn emit_ui_event(topic: String, payload: Value, state: State<'_, AppState>) -> CmdResult<()> {
    let t = Topic::from_name(&topic).ok_or_else(|| format!("unknown topic {topic}"))?;
    if !matches!(t, Topic::ColumnFocus | Topic::FileClose | Topic::FileEdit | Topic::DesktopSwitch | Topic::CadRecompile) {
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
/// the upload port (or refuse when `serial.auto_handoff` is off), upload,
/// then reconnect once the board re-enumerates.
#[tauri::command]
async fn arduino_upload(port: String, app: AppHandle) -> CmdResult<mn_arduino::BuildResult> {
    let state = app.state::<AppState>();
    let (sketch, fqbn) = sketch_and_fqbn(&state)?;
    let resume = code::upload_handoff(&state, Some(&port))?;
    state.publish(Topic::CompileStart, "arduino", json!({ "file": sketch.to_string_lossy(), "port": port }));
    let up_port = port.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        arduino()?.upload(&sketch, &fqbn, &up_port).map_err(err)
    })
    .await
    .map_err(err)?;
    code::resume_after_upload(&app, resume);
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
    // First: remembers the executable and why this instance was started (self-test, handoff, live).
    upgrade::boot_init();
    graphics::remember(graphics::apply_at_startup());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Plugin UIs (ADR 0026 §5): only approved plugins' own files, plus the bridge shim.
        .register_uri_scheme_protocol("mnplugin", |ctx, request| plugins::serve(ctx.app_handle(), request.uri().path()))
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
                    let _ = sink_bus.publish(Topic::SerialData, "serial", flows::serial_data_payload(text));
                }
                let _ = sink_handle.emit("serial://event", &ev);
            });

            // Forward bus events to the UI (status bar, activity log).
            let mut rx = bus.subscribe();
            let fwd = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            flows::observe_bus(&fwd, ev.topic, &ev.payload);
                            match flows::route(ev.topic) {
                                // Serial lines: only to flows that listen (cheap when none do).
                                flows::Route::SerialLine => flows::on_serial_line(&fwd, &ev.payload),
                                r => {
                                    if r == flows::Route::UiAndFlows {
                                        let _ = fwd.emit("bus://event", ev.to_json());
                                    }
                                    // Flow triggers (file, build, event topics).
                                    let (fa, topic, payload) = (fwd.clone(), ev.topic.name().to_string(), ev.payload.clone());
                                    tauri::async_runtime::spawn_blocking(move || flows::on_event(&fa, &topic, &payload));
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    }
                }
            });

            app.manage(remote::RemoteState::new(&handle));
            app.manage(squirrel::SquirrelState::new(&handle));
            app.manage(pty::PtyState::default());
            app.manage(circuit::CircuitState::default());
            app.manage(claude::ClaudeState::default());
            app.manage(ai::AiManager::new(handle.clone()));
            app.manage(inventory::InventoryState::new(handle.clone()));
            let data_dir = handle.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook"));
            app.manage(engine::EngineManager::new(&data_dir));
            app.manage(cluster::ClusterState::new(&data_dir));
            app.manage(web::WebState::new(&data_dir));
            app.manage(keys::KeysState::new(&data_dir));
            app.manage(library::LibraryState::default());
            app.manage(watch::WatchState::default());
            app.manage(symindex::IndexState::default());
            app.manage(plans::PlansState::default());
            app.manage(airuns::RunsState::default());
            app.manage(assistant::AssistantState::open(&data_dir));
            app.manage(voice::VoiceState::new(&data_dir));
            app.manage(voice_conv::VoiceConvState::new(&data_dir));
            app.manage(voice_bus::VoiceBusState::new(&data_dir));
            app.manage(agents::AgentsState::default());
            app.manage(delegate::DelegateState::default());
            app.manage(provenance::ProvenanceState::new(&data_dir, Arc::new(provenance::KeychainSecret)));
            app.manage(containers::ContainersState::default());
            app.manage(flows::FlowsState::new(&data_dir));
            app.manage(eval::EvalState::default());
            app.manage(manager::ManagerState::default());
            manager::spawn_ticker(handle.clone());
            flows::spawn_scheduler(handle.clone());
            // blade-daemon: attach when it runs (docs/integration.md §33).
            app.manage(daemon::DaemonState::default());
            daemon::spawn(handle.clone());
            // Sandbox containers a crash left behind (past their deadline).
            containers::cleanup_at_start(&handle);
            // The assistant sees enabled sources only; the bus feeds it.
            {
                let mut arx = bus.subscribe();
                let ah = handle.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        match arx.recv().await {
                            // Only events the assistant maps (and only enabled sources keep them).
                            Ok(ev) if mn_assistant::ambient::from_event(&ev).is_some() => {
                                let ah = ah.clone();
                                let _ = tauri::async_runtime::spawn_blocking(move || assistant::ingest_event(&ah, &ev)).await;
                            }
                            Ok(_) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(_) => break,
                        }
                    }
                });
            }
            assistant::spawn_scheduler(handle.clone());
            app.manage(Arc::new(mn_wiki::service::WikiService::new(&data_dir)));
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
            app.manage(plugins::PluginManager::new(&data_dir));
            app.manage(mcp::McpState::new(&handle, tap, data_dir));
            // Project checks and (debug builds, or MN_UI_TOOLS=1) the UI tools; needs McpState.
            app.manage(checks::ChecksState::default());
            // Self-upgrade (source checkouts only). Never registered as a tool.
            app.manage(upgrade::UpgradeState::default());
            checks::register_tools(&handle);
            // Web search tools (ADR 0027 §7), only when the user turned them on.
            web::register_tools(&handle);
            // Project tools for AI models (files, notes, CAD, inventory, VCS); handlers read AppState when called.
            aitools::register(&handle, &handle.state::<mcp::McpState>().gateway);
            {
                let gw = handle.state::<mcp::McpState>().gateway.clone();
                // Symbol index, plans, images and wikis for AI models; handlers read state when called.
                symindex::register_tools(&handle, &gw);
                plans::register_tools(&handle, &gw);
                imgtools::register_tools(&handle, &gw);
                wiki::register_tools(&handle, &gw);
                // The hardened container sandbox for AI-written code (group `code`).
                containers::register_tools(&handle, &gw);
            }
            web::WebState::autostart(&handle);
            // Commit signing for git (ADR 0028 §3): the shim talks to this socket.
            #[cfg(unix)]
            keys::start_sign_socket(&handle);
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
            invio::start_refresh(handle.clone());
            planner::spawn_scheduler(handle.clone());
            // Plugins (ADR 0026): hot reload, event forwarding and the agent tools; needs AppState and McpState.
            plugins::start(&handle);
            // The API's fixed port is free only once an old instance handing over has exited.
            upgrade::after_handoff(handle.clone(), invapi::autostart);
            upgrade::after_handoff(handle.clone(), engine::autostart);
            sync::spawn_loop(handle.clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            upgrade::on_window_event(window, event);
            engine::on_window_event(window, event);
            cluster::on_window_event(window, event);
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
            radio::bf17pro_read,
            sim::sim_info,
            notebook::nb_info,
            notebook::nb_run,
            notebook::nb_approve,
            notebook::nb_revoke,
            notebook::nb_restart,
            notebook::nb_clear,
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
            ai::ai_guard_settings_get,
            ai::ai_guard_settings_set,
            ai::ai_guard_log,
            ai::ai_local_settings_get,
            airuns::ai_run_start,
            airuns::ai_run_get,
            airuns::ai_run_list,
            airuns::ai_run_stop,
            airuns::ai_run_resume,
            airuns::ai_run_answer,
            airuns::ai_run_transcript,
            airuns::ai_run_recipes,
            delegate::ai_delegate_policy_get,
            delegate::ai_delegate_policy_set,
            delegate::ai_delegate_ledger,
            engine::engine_embedding_models,
            engine::engine_embed_status,
            engine::engine_embed_stop,
            assistant::assistant_constitution,
            assistant::assistant_settings_get,
            assistant::assistant_settings_set,
            assistant::assistant_prefs_set,
            assistant::assistant_sources_get,
            assistant::assistant_sources_set,
            assistant::assistant_activity,
            assistant::assistant_feedback,
            assistant::assistant_inbox,
            assistant::assistant_action,
            assistant::assistant_command,
            assistant::assistant_stand_down,
            assistant::assistant_memory_list,
            assistant::assistant_memory_pending,
            assistant::assistant_memory_add,
            assistant::assistant_memory_edit,
            assistant::assistant_memory_pin,
            assistant::assistant_memory_delete,
            assistant::assistant_memory_forget_about,
            assistant::assistant_memory_forget_session,
            assistant::assistant_memory_export,
            assistant::assistant_memory_confirm,
            assistant::assistant_memory_reject,
            assistant::assistant_briefing,
            assistant::assistant_audit,
            assistant::assistant_audit_verify,
            assistant::assistant_persona_get,
            assistant::assistant_persona_set,
            assistant::assistant_status,
            voice::voice_status,
            voice::voice_voices,
            voice::voice_speak,
            voice::voice_download_plan,
            voice::voice_download,
            voice::voice_cache_clear,
            voice::voice_ptt_start,
            voice::voice_ptt_level,
            voice::voice_ptt_stop,
            voice::voice_ptt_cancel,
            voice_conv::voice_turn_begin,
            voice_conv::voice_turn_end,
            voice_conv::voice_turn_parse,
            voice_conv::voice_transcript_append,
            voice_conv::voice_spoken_reply,
            voice_conv::voice_conv_start,
            voice_conv::voice_conv_stop,
            voice_conv::voice_conv_speaking,
            voice_conv::voice_conv_active,
            voice_conv::voice_whisper_models,
            voice_conv::voice_whisper_select,
            voice_conv::voice_whisper_bench,
            voice_conv::voice_whisper_build_info,
            voice_conv::voice_whisper_build,
            voice_bus::voice_catalog,
            voice_bus::voice_catalog_plan,
            voice_bus::voice_catalog_install,
            voice_bus::voice_catalog_remove,
            voice_bus::voice_engines,
            voice_bus::voice_kitten_plan,
            voice_bus::voice_kitten_install,
            voice_bus::voice_cloud_quote,
            voice_bus::voice_cloud_get,
            voice_bus::voice_cloud_set,
            voice_bus::voice_cloud_forget_key,
            agents::agents_roster,
            agents::agents_detect,
            agents::agents_picker,
            agents::agents_catalog,
            agents::agents_presets,
            agents::agents_preset,
            agents::agents_roles_get,
            agents::agents_roles_set,
            agents::agents_roles_clear_project,
            agents::agents_resolve,
            agents::agents_mentions,
            agents::agents_start,
            agents::agents_cancel,
            agents::agents_runs,
            agents::agents_fallback,
            agents::agents_antigravity_add_bridge,
            agents::providers_config_get,
            agents::providers_config_set,
            agents::providers_config_reset,
            provenance::provenance_status,
            provenance::provenance_quarantine,
            provenance::provenance_agents,
            provenance::provenance_who_changed,
            provenance::provenance_context,
            provenance::provenance_verify_commit,
            provenance::provenance_store_blobs_get,
            provenance::provenance_store_blobs_set,
            provenance::provenance_export_signed,
            provenance::provenance_verify_range,
            provenance::engine_integrity,
            provenance::engine_integrity_verify,
            provenance::engine_integrity_reapprove,
            provenance::provenance_origins,
            provenance::provenance_summary,
            containers::containers_runtime_status,
            containers::containers_detect,
            containers::containers_templates,
            containers::containers_template_defaults,
            containers::containers_render,
            containers::containers_render_declarative,
            containers::containers_lint,
            containers::containers_lint_rules,
            containers::containers_lint_project,
            containers::containers_pin,
            containers::containers_pin_text,
            containers::containers_build,
            containers::containers_add_plan,
            containers::containers_add_apply,
            containers::sandbox_profiles,
            containers::sandbox_prepare,
            containers::sandbox_run,
            containers::sandbox_cleanup,
            containers::sandbox_reset_caches,
            containers::sandbox_remove_images,
            flows::flow_list,
            daemon::daemon_status,
            daemon::daemon_pending,
            daemon::daemon_decide,
            daemon::daemon_workers_set,
            daemon::daemon_settings,
            channels::channels_status,
            channels::channels_set_token,
            channels::channels_start,
            channels::channels_stop,
            channels::channels_forget_token,
            channels::channels_pair_code,
            channels::channels_unpair,
            channels::channels_test,
            channels::channels_settings_set,
            channels::channels_matrix_set,
            channels::channels_signal_set,
            channels::channels_email_set,
            channels::channels_email_send_now,
            channels::channels_channel_off,
            eval::eval_info,
            eval::eval_run,
            eval::eval_cancel,
            manager::manager_get,
            manager::manager_set_enabled,
            manager::manager_set_rules,
            manager::manager_tick,
            manager::manager_approve,
            manager::manager_release,
            manager::manager_standup,
            flows::flow_load,
            flows::flow_save,
            flows::flow_create,
            flows::flow_delete,
            flows::flow_import,
            flows::flow_export,
            flows::flow_validate,
            flows::flow_grant,
            flows::flow_revoke,
            flows::flow_webhook_token,
            flows::flow_run,
            flows::flow_stop,
            flows::flow_pause,
            flows::flow_step,
            flows::flow_continue,
            flows::flow_breakpoints,
            flows::flow_answer,
            flows::flow_waiting,
            flows::flow_runs,
            flows::flow_run_record,
            flows::flow_replay,
            flows::flow_rerun,
            flows::flow_apply_ops,
            flows::flow_ai_nodes,
            flows::flow_ops_schema,
            flows::flow_summary,
            flows::flow_activity,
            ai::ai_local_settings_set,
            ai::ai_context_preview,
            symindex::index_status,
            symindex::index_rebuild,
            plans::plans_list,
            plans::plans_create,
            plans::plans_get,
            plans::plans_apply,
            plans::plans_undo,
            plans::plans_history,
            plans::plans_kanban,
            plans::plans_kanban_move,
            plans::plans_mindmap,
            plans::plans_mindmap_edit,
            plans::plans_whiteboard,
            plans::plans_canvas_edit,
            plans::plans_handoff,
            plans::plans_export_md,
            plans::plans_import_md,
            plans::plans_delete,
            plans::plans_mirror_status,
            plans::plans_mirror_set,
            plans::plans_mirror_import,
            wiki::wiki_sources,
            wiki::wiki_discover,
            wiki::wiki_add_source,
            wiki::wiki_remove_source,
            wiki::wiki_update_source,
            wiki::wiki_refresh,
            wiki::wiki_include,
            wiki::wiki_exclude,
            wiki::wiki_includes,
            wiki::wiki_tree,
            wiki::wiki_page,
            wiki::wiki_resolve_link,
            wiki::wiki_search,
            wiki::wiki_related,
            wiki::wiki_context_preview,
            wiki::wiki_checks,
            wiki::wiki_graph,
            wiki::wiki_templates,
            wiki::wiki_create_page,
            wiki::wiki_rename_preview,
            wiki::wiki_rename_apply,
            wiki::wiki_promote_preview,
            wiki::wiki_promote_apply,
            wiki::wiki_index_page,
            wiki::wiki_insert_toc,
            wiki::wiki_export_site,
            wiki::wiki_git_status,
            wiki::wiki_git_connect,
            wiki::wiki_git_pull,
            wiki::wiki_git_push,
            wiki::zim_info,
            wiki::zim_search,
            wiki::zim_article,
            wiki::zim_markdown,
            uib::uib_catalog,
            uib::uib_starters,
            uib::uib_new_design,
            uib::uib_load,
            uib::uib_save,
            uib::uib_apply,
            uib::uib_validate,
            uib::uib_preview,
            uib::uib_generate,
            uib::uib_write,
            uib::uib_ops_schema,
            uib::uib_summary,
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
            close_project,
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
            invio::inventory_erp_preview,
            invio::inventory_erp_import,
            invio::inventory_inventree_pull,
            invio::inventory_inventree_push,
            invio::inventory_purchase_list,
            invio::inventory_purchase_generate,
            invio::inventory_purchase_submit,
            invio::inventory_purchase_discard,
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
            aitools::ai_tools_list,
            aitools::ai_tools_set_mode,
            aitools::ai_tools_controls_get,
            aitools::ai_tools_controls_set,
            aitools::ai_tools_audit,
            checks::checks_suggest,
            checks::checks_state,
            checks::checks_run,
            checks::checks_cancel,
            checks::ui_reply,
            checks::ui_tools_status,
            engine::engine_status,
            engine::engine_hardware,
            engine::engine_catalog,
            engine::engine_models,
            engine::engine_pull,
            engine::engine_pull_cancel,
            engine::engine_import_scan,
            engine::engine_import,
            engine::engine_delete,
            engine::engine_runtime_status,
            engine::engine_runtime_install,
            engine::engine_start,
            engine::engine_stop,
            engine::engine_log,
            engine::engine_settings_get,
            engine::engine_settings_set,
            engine::engine_libraries,
            engine::engine_library_add,
            engine::engine_library_remove,
            engine::engine_library_update,
            engine::engine_library_scan,
            engine::engine_library_bench,
            engine::engine_model_transfer,
            engine::engine_model_pin_fast,
            engine::engine_model_archive,
            engine::engine_model_transfer_cancel,
            engine::engine_run_plan,
            engine::engine_run_overrides_set,
            cluster::cluster_nodes,
            cluster::cluster_add,
            cluster::cluster_probe,
            cluster::cluster_plan,
            cluster::cluster_install,
            cluster::cluster_start_model,
            cluster::cluster_stop,
            cluster::cluster_sync_model,
            cluster::cluster_vpn_enable,
            cluster::cluster_lease_set,
            cluster::cluster_rpc_set,
            cluster::cluster_uninstall,
            cluster::cluster_remove,
            cluster::cluster_reconnect,
            cluster::fleet_glue::cluster_gate_plan,
            cluster::fleet_glue::cluster_gate_install,
            cluster::fleet_glue::cluster_gate_remove,
            cluster::fleet_glue::cluster_spawn,
            cluster::fleet_glue::cluster_spawn_stop,
            cluster::fleet_glue::cluster_spawn_policy_get,
            cluster::fleet_glue::cluster_spawn_policy_set,
            cluster::fleet_glue::fleet_view,
            cluster::fleet_glue::fleet_cmd,
            cluster::fleet_glue::fleet_cancel,
            cluster::fleet_glue::fleet_presets,
            cluster::fleet_glue::fleet_apply_preset,
            library::library_scad_parts,
            circuit::circuit_catalog,
            circuit::circuit_create,
            circuit::circuit_load,
            circuit::circuit_apply,
            circuit::circuit_restore,
            circuit::circuit_autoroute,
            circuit::circuit_cancel_route,
            circuit::circuit_export,
            circuit::circuit_import_netlist,
            circuit::circuit_ops_schema,
            circuit::circuit_summary,
            squirrel::squirrel_call,
            library::library_scad_featured,
            library::library_scad_preview,
            library::library_new_scad,
            library::library_missing_includes,
            library::library_snippets,
            library::library_pio_search,
            library::library_pio_envs,
            library::library_pio_add,
            library::project_templates,
            library::notes_templates,
            library::notes_template_preview,
            library::notes_create,
            library::notes_daily,
            library::notes_frameworks,
            library::notes_framework_apply,
            library::notes_tags,
            keys::keys_overview,
            keys::keys_project_set,
            keys::keys_signing_unlock,
            keys::keys_signing_lock,
            keys::keys_sign_release,
            keys::keys_verify,
            keys::keys_snapshot_sign,
            keys::keys_snapshot_verify,
            keys::keys_git_log,
            keys::contacts_add,
            keys::contacts_remove,
            keys::contacts_verify,
            keys::keys_trust,
            keys::keys_encrypt,
            keys::keys_decrypt,
            keys::keys_status,
            keys::share_send,
            keys::share_receive,
            keys::share_answer,
            keys::share_cancel,
            keys::keys_audit,
            web::web_settings_get,
            web::web_settings_set,
            web::web_status,
            web::web_search,
            web::web_fetch,
            web::web_save_page,
            web::web_leak_check,
            web::web_tor_install,
            web::web_tor_start,
            web::web_tor_stop,
            web::web_rqbit_install,
            web::web_searx_local_start,
            web::web_searx_local_stop,
            web::web_jobs,
            web::web_job_cancel,
            web::web_jobs_clear,
            web::web_download,
            web::web_magnet_info,
            web::web_torrent_start,
            web::web_open_external,
            format::format_tools,
            format::format_external,
            plugins::plugins_list,
            plugins::plugin_get,
            plugins::plugin_approve,
            plugins::plugin_dev_mode,
            plugins::plugin_reject,
            plugins::plugin_call,
            plugins::plugin_logs,
            plugins::plugin_ui_request,
            plugins::plugins_kill_switch,
            plugins::plugin_skill_install,
            plugin_evolve::plugin_evolve_info,
            plugin_evolve::plugin_run_tests,
            plugin_evolve::plugin_proposal_apply,
            plugin_evolve::plugin_proposal_reject,
            plugin_evolve::plugin_rollback,
            plugin_evolve::plugin_feedback,
            plugin_evolve::plugin_suggest_now,
            plugin_evolve::plugin_schedule,
            upgrade::upgrade_status,
            upgrade::upgrade_start,
            upgrade::upgrade_switch,
            upgrade::upgrade_cancel,
            upgrade::upgrade_rollback,
            upgrade::upgrade_boot,
            upgrade::upgrade_boot_report,
            upgrade::upgrade_live_start,
            upgrade::upgrade_live_stop,
            upgrade::upgrade_live_restore,
            claude::claude_status,
            claude::claude_settings,
            claude::claude_set_settings,
            claude::claude_runs,
            claude::claude_start,
            claude::claude_cancel,
            claude::claude_run_diff,
            claude::claude_run_file,
            claude::claude_run_reject,
            claude::claude_run_reject_all,
            claude::claude_run_accept,
            claude::claude_firewall,
            claude::claude_audit,
            claude::claude_verification,
            claude::claude_checks_begin,
            claude::claude_checks_record,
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
            remote::vault_export_private,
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
        .build(tauri::generate_context!())
        .expect("error while running Maker's Notebook")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(em) = app.try_state::<engine::EngineManager>() {
                    em.stop();
                }
                if let Some(cs) = app.try_state::<cluster::ClusterState>() {
                    cs.on_app_exit(app);
                }
                airuns::stop_all(app);
                if let Some(ws) = app.try_state::<web::WebState>() {
                    ws.on_exit();
                }
                keys::on_exit(app);
                daemon::detach(app);
            }
        });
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
