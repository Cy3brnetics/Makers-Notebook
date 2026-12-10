//! Phase 5: Board and Library Managers, build backends other than Arduino
//! (PlatformIO, CMake, Make, Cargo, custom scripts), the binary inspector and
//! the language server bridge (clangd, rust-analyzer, TypeScript, Svelte).

use super::{AppState, CmdResult};
use mn_build::{Action, Plan};
use mn_events::Topic;
use mn_lsp::servers::{self, Pool, Server};
use mn_lsp::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

// ------------------------------------------------ board / library manager

#[tauri::command]
pub async fn arduino_update_index() -> CmdResult<()> {
    blocking(|| super::arduino()?.update_index().map_err(err)).await
}

#[tauri::command]
pub async fn arduino_core_search(query: String) -> CmdResult<Vec<mn_arduino::manage::Platform>> {
    blocking(move || super::arduino()?.core_search(&query).map_err(err)).await
}

#[tauri::command]
pub async fn arduino_core_list() -> CmdResult<Vec<mn_arduino::manage::Platform>> {
    blocking(|| super::arduino()?.core_list().map_err(err)).await
}

#[tauri::command]
pub async fn arduino_core_install(id: String, remove: bool) -> CmdResult<()> {
    blocking(move || {
        let cli = super::arduino()?;
        if remove { cli.core_uninstall(&id) } else { cli.core_install(&id) }.map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn arduino_lib_search(query: String) -> CmdResult<Vec<mn_arduino::manage::Library>> {
    blocking(move || super::arduino()?.lib_search(&query).map_err(err)).await
}

#[tauri::command]
pub async fn arduino_lib_list() -> CmdResult<Vec<mn_arduino::manage::Library>> {
    blocking(|| super::arduino()?.lib_list().map_err(err)).await
}

#[tauri::command]
pub async fn arduino_lib_install(name: String, remove: bool) -> CmdResult<()> {
    blocking(move || {
        let cli = super::arduino()?;
        if remove { cli.lib_uninstall(&name) } else { cli.lib_install(&name) }.map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn arduino_boards_all() -> CmdResult<Vec<mn_arduino::manage::Board>> {
    blocking(|| super::arduino()?.board_listall().map_err(err)).await
}

#[tauri::command]
pub async fn arduino_board_options(fqbn: String) -> CmdResult<Vec<mn_arduino::manage::BoardOption>> {
    blocking(move || super::arduino()?.board_options(&fqbn).map_err(err)).await
}

// --------------------------------------------------------- build backends

/// Before an upload: release the serial monitor if it holds the port and
/// `serial.auto_handoff` is on, or refuse when it is off. Returns what to
/// pass to `resume_after_upload`.
pub(crate) fn upload_handoff(state: &AppState, port: Option<&str>) -> CmdResult<Option<mn_serial::SessionParams>> {
    let auto = state.config().map(|c| c.serial.auto_handoff).unwrap_or(true);
    let resume = state.serial.prepare_upload(port, auto).map_err(err)?;
    if let Some(p) = &resume {
        state.publish(Topic::SerialDisconnect, "serial", json!({ "port": p.port, "parsed_json": { "reason": "upload handoff" } }));
    }
    Ok(resume)
}

/// After an upload: reopen the monitor once the board re-enumerates.
pub(crate) fn resume_after_upload(app: &AppHandle, resume: Option<mn_serial::SessionParams>) {
    let Some(params) = resume else { return };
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

fn toolchain_id(state: &AppState) -> CmdResult<(PathBuf, String, std::collections::BTreeMap<String, Value>)> {
    let root = state.root()?;
    let cfg = state.config()?;
    if !cfg.build_actions_visible() {
        return Err("build is disabled for this project (Settings, Ctrl+K S)".into());
    }
    let id = serde_json::to_value(cfg.build.toolchain).map_err(err)?.as_str().unwrap_or("").to_string();
    Ok((root, id, cfg.build.extra.clone()))
}

/// What Verify/Upload would run (shown in Settings and the build column).
#[tauri::command]
pub fn build_plan(action: Action, port: Option<String>, state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let (_, id, extra) = toolchain_id(&state)?;
    if id == "arduino-cli" {
        return Ok(vec![format!("arduino-cli compile{} …", if action == Action::Upload { " --upload" } else { "" })]);
    }
    Ok(mn_build::plan(&id, &extra, action, port.as_deref()).map_err(err)?.steps.iter().map(|s| s.display()).collect())
}

/// Verify or upload with a non-Arduino toolchain. Output lines stream as
/// `build://line`; the result has the same shape as an Arduino build.
#[tauri::command]
pub async fn build_run(action: Action, port: Option<String>, app: AppHandle) -> CmdResult<mn_arduino::BuildResult> {
    let state = app.state::<AppState>();
    let (root, id, extra) = toolchain_id(&state)?;
    let plan: Plan = mn_build::plan(&id, &extra, action, port.as_deref()).map_err(err)?;
    let resume = if action == Action::Upload { upload_handoff(&state, port.as_deref())? } else { None };
    let (start, ok, fail) = match action {
        Action::Verify => (Topic::CompileStart, Topic::CompileSuccess, Topic::CompileError),
        Action::Upload => (Topic::CompileStart, Topic::FlashSuccess, Topic::FlashFail),
    };
    state.publish(start, &id, json!({ "toolchain": id }));
    let app2 = app.clone();
    let out = blocking(move || mn_build::run(&root, &plan, &move |l| {
        let _ = app2.emit("build://line", l);
    }).map_err(err))
    .await;
    resume_after_upload(&app, resume);
    let res = match out {
        Ok(o) => mn_arduino::BuildResult {
            success: o.success,
            error: o.failed_step.map(|s| format!("failed: {s}")),
            stdout: o.output,
            stderr: String::new(),
            build_path: None,
            sizes: vec![],
            diagnostics: o.diagnostics.into_iter().map(|d| mn_arduino::Diagnostic {
                severity: match d.severity {
                    mn_build::Severity::Error => mn_arduino::Severity::Error,
                    mn_build::Severity::Warning => mn_arduino::Severity::Warning,
                    mn_build::Severity::Note => mn_arduino::Severity::Note,
                },
                message: d.message,
                file: d.file,
                line: d.line,
                column: d.column,
            }).collect(),
        },
        Err(e) => {
            state.publish(fail, &id, json!({ "error": e }));
            return Err(e);
        }
    };
    state.publish(if res.success { ok } else { fail }, &id, json!({ "parsed_json": { "diagnostics": res.diagnostics.len() } }));
    Ok(res)
}

#[tauri::command]
pub fn pio_project(state: State<'_, AppState>) -> CmdResult<Option<mn_build::pio::PioProject>> {
    let root = state.root()?;
    let custom = state.config().ok().and_then(|c| c.build.extra.get("custom_ini_path").and_then(|v| v.as_str().map(str::to_string)));
    Ok(mn_build::pio::detect(&root, custom.as_deref()))
}

// -------------------------------------------------------- binary inspector

#[derive(Serialize)]
pub struct BinaryView {
    path: String,
    bytes: u64,
    /// elf | hex | bin
    kind: &'static str,
    elf: Option<mn_binary::Elf>,
    hex: Option<mn_binary::HexInfo>,
    objdump: Option<String>,
}

/// Project-relative path, or empty for the last compiled firmware's ELF.
fn binary_path(state: &AppState, path: &str) -> CmdResult<PathBuf> {
    if path.trim().is_empty() {
        let bin = super::transfer::transfer_last_build().ok_or("no compiled firmware yet: run Verify first, or open a .elf/.hex/.bin file")?;
        let elf = Path::new(&bin).with_extension("elf");
        return Ok(if elf.is_file() { elf } else { PathBuf::from(bin) });
    }
    super::resolve(&state.root()?, path.trim())
}

#[tauri::command]
pub async fn binary_inspect(path: String, state: State<'_, AppState>) -> CmdResult<BinaryView> {
    let full = binary_path(&state, &path)?;
    blocking(move || {
        let meta = std::fs::metadata(&full).map_err(err)?;
        if meta.len() > 256 * 1024 * 1024 {
            return Err("file is larger than 256 MiB".into());
        }
        let b = std::fs::read(&full).map_err(err)?;
        let shown = full.display().to_string();
        if mn_binary::is_elf(&b) {
            let e = mn_binary::parse_elf(&b).map_err(err)?;
            let od = mn_binary::find_objdump(e.machine_id, None).map(|p| p.display().to_string());
            return Ok(BinaryView { path: shown, bytes: meta.len(), kind: "elf", elf: Some(e), hex: None, objdump: od });
        }
        if full.extension().is_some_and(|x| x.eq_ignore_ascii_case("hex") || x.eq_ignore_ascii_case("ihex")) {
            let h = mn_binary::parse_ihex(&String::from_utf8_lossy(&b)).map_err(err)?;
            return Ok(BinaryView { path: shown, bytes: meta.len(), kind: "hex", elf: None, hex: Some(h), objdump: None });
        }
        Ok(BinaryView { path: shown, bytes: meta.len(), kind: "bin", elf: None, hex: None, objdump: None })
    })
    .await
}

/// Disassemble an ELF, optionally one symbol (by name, from the symbol table).
#[tauri::command]
pub async fn binary_disassemble(path: String, symbol: Option<String>, state: State<'_, AppState>) -> CmdResult<String> {
    let full = binary_path(&state, &path)?;
    blocking(move || {
        let b = std::fs::read(&full).map_err(err)?;
        let e = mn_binary::parse_elf(&b).map_err(err)?;
        let od = mn_binary::find_objdump(e.machine_id, None).ok_or(format!("no objdump for {} found (install the toolchain, e.g. via the Board Manager)", e.machine))?;
        let range = match symbol.as_deref().filter(|s| !s.is_empty()) {
            Some(name) => {
                let s = e.symbols.iter().find(|s| s.name == name).ok_or(format!("no symbol '{name}'"))?;
                Some((s.addr, s.addr + s.size))
            }
            None => None,
        };
        mn_binary::disassemble(&od, &full, range, 2 * 1024 * 1024).map_err(err)
    })
    .await
}

// --------------------------------------------------------- language servers
//
// Which server handles a file, where its executable is looked for and what it
// is started with all come from the table in `mn_lsp::servers`. One process
// runs per (server, workspace root); a server that is not installed is not an
// error: its files simply get no diagnostics, completion or hover.

pub struct LspState {
    pool: Arc<Pool>,
    app: AppHandle,
}

impl LspState {
    pub fn new(app: AppHandle) -> Self {
        Self { pool: Arc::new(Pool::new()), app }
    }
}

/// The project closed: stop its language servers now rather than at the
/// next LSP request (which may never come).
pub fn lsp_stop_all(app: &AppHandle) {
    if let Some(lsp) = app.try_state::<LspState>() {
        lsp.pool.stop_all();
    }
}

fn compdb_dir(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("compdb")
}

fn rel_to(root: &Path, p: &Path) -> Option<String> {
    let canon = root.canonicalize().ok();
    p.strip_prefix(root).ok().or_else(|| canon.as_ref().and_then(|c| p.strip_prefix(c).ok())).map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// A file a language server can handle, and where that server runs.
struct Target {
    server: &'static Server,
    language: &'static str,
    /// Absolute path of the file.
    full: PathBuf,
    project: PathBuf,
    /// The server's root (`rootUri`): the project, or a directory inside it.
    workspace: PathBuf,
}

/// `None` for a file type no server is known for. Servers left over from
/// another project are stopped here, so they end with their project.
fn target(state: &AppState, lsp: &LspState, path: &str) -> CmdResult<Option<Target>> {
    let project = state.root()?;
    lsp.pool.retain(|_, root| root.starts_with(&project));
    let Some((server, language)) = servers::for_path(path) else { return Ok(None) };
    let full = super::resolve(&project, path)?;
    let workspace = servers::workspace_root(server, &full, &project);
    Ok(Some(Target { server, language, full, project, workspace }))
}

impl Target {
    fn found(&self) -> Option<servers::Found> {
        servers::find(self.server, &[&self.workspace, &self.project])
    }

    /// The running server for this file, started if needed. `Ok(None)` when
    /// its executable is not installed. Blocks while a server starts.
    fn client(&self, pool: &Pool, app: &AppHandle) -> CmdResult<Option<Arc<Client>>> {
        if let Some(c) = pool.get(self.server, &self.workspace) {
            return Ok(Some(c));
        }
        let Some(found) = self.found() else { return Ok(None) };
        let mut extra = Vec::new();
        if self.server.id == "clangd" {
            let cdb = compdb_dir(&self.project);
            if cdb.join("compile_commands.json").is_file() {
                extra.push(format!("--compile-commands-dir={}", cdb.display()));
            }
        }
        let (app, project, id) = (app.clone(), self.project.clone(), self.server.id);
        let sink: mn_lsp::DiagSink = Arc::new(move |p: PathBuf, d: Vec<mn_lsp::Diagnostic>| {
            let rel = rel_to(&project, &p).unwrap_or_else(|| p.display().to_string());
            let _ = app.emit("lsp://diagnostics", json!({ "path": rel, "server": id, "diagnostics": d }));
        });
        pool.get_or_start(self.server, &self.workspace, &found, &extra, sink).map(Some).map_err(err)
    }
}

/// Run `f` with the file's server on a blocking thread; `empty` when the file
/// has no server or the server is not installed.
async fn with_client<T: Send + 'static>(path: &str, state: &AppState, lsp: &LspState, empty: T, f: impl FnOnce(&Client, &Target) -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    let Some(t) = target(state, lsp, path)? else { return Ok(empty) };
    let (pool, app) = (lsp.pool.clone(), lsp.app.clone());
    blocking(move || match t.client(&pool, &app)? {
        Some(c) => f(&c, &t),
        None => Ok(empty),
    })
    .await
}

#[derive(Serialize)]
pub struct LspServerStatus {
    /// `clangd`, `rust-analyzer`, ...
    id: &'static str,
    /// What it is for ("Rust").
    label: &'static str,
    extensions: Vec<&'static str>,
    /// An executable was found (PATH, or the project's `node_modules/.bin`).
    available: bool,
    /// The executable that would be started.
    program: Option<String>,
    running: bool,
    /// Workspace roots with a running process, relative to the project ("." for the project itself).
    roots: Vec<String>,
    /// Why the last start failed, if it did.
    error: Option<String>,
    /// How to get the server.
    install: &'static str,
}

#[derive(Serialize)]
pub struct LspStatus {
    /// clangd (the fields below are about it, as before the other servers existed).
    available: bool,
    running: bool,
    compile_db: Option<String>,
    /// Every known server, clangd included.
    servers: Vec<LspServerStatus>,
}

#[tauri::command]
pub fn lsp_status(state: State<'_, AppState>, lsp: State<'_, LspState>) -> LspStatus {
    let root = state.root().ok();
    let db = root.as_ref().and_then(|r| {
        [compdb_dir(r).join("compile_commands.json"), r.join("compile_commands.json"), r.join("build").join("compile_commands.json")].into_iter().find(|p| p.is_file()).map(|p| p.strip_prefix(r).unwrap_or(&p).display().to_string())
    });
    let servers: Vec<LspServerStatus> = servers::SERVERS
        .iter()
        .map(|s| {
            let roots: Vec<&Path> = root.iter().map(PathBuf::as_path).collect();
            let found = servers::find(s, &roots);
            let running = lsp.pool.running(s);
            LspServerStatus {
                id: s.id,
                label: s.label,
                extensions: s.languages.iter().map(|l| l.0).collect(),
                available: found.is_some(),
                program: found.map(|f| f.program.display().to_string()),
                running: !running.is_empty(),
                roots: running.iter().map(|p| root.as_ref().and_then(|r| rel_to(r, p)).map(|r| if r.is_empty() { ".".into() } else { r }).unwrap_or_else(|| p.display().to_string())).collect(),
                error: lsp.pool.last_error(s),
                install: s.install,
            }
        })
        .collect();
    let clangd = servers.iter().find(|s| s.id == "clangd");
    LspStatus { available: clangd.is_some_and(|s| s.available), running: clangd.is_some_and(|s| s.running), compile_db: db, servers }
}

/// Send the editor's text (open or change). Diagnostics arrive as
/// `lsp://diagnostics`. `saved` says the text was just written to disk
/// (rust-analyzer runs `cargo check` then).
#[tauri::command]
pub async fn lsp_sync(path: String, text: String, saved: Option<bool>, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<()> {
    if servers::for_path(&path).is_none() {
        return Err("no language server for this file type".into());
    }
    let saved = saved.unwrap_or(false);
    with_client(&path, &state, &lsp, (), move |c, t| {
        c.sync(&t.full, t.language, &text).map_err(err)?;
        if saved {
            c.saved(&t.full).map_err(err)?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn lsp_close(path: String, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<()> {
    let Some(t) = target(&state, &lsp, &path)? else { return Ok(()) };
    // Never starts a server: only one that is running can have the file open.
    if let Some(c) = lsp.pool.get(t.server, &t.workspace) {
        blocking(move || c.close(&t.full).map_err(err)).await?;
    }
    Ok(())
}

/// `prefix` is the word typed so far: servers that do not filter (rust-analyzer,
/// tsserver) send everything in scope, so the list is narrowed here.
#[tauri::command]
pub async fn lsp_completion(path: String, line: u32, character: u32, prefix: Option<String>, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Vec<mn_lsp::CompletionItem>> {
    with_client(&path, &state, &lsp, vec![], move |c, t| c.completion_for(&t.full, line, character, prefix.as_deref().unwrap_or("")).map_err(err)).await
}

#[tauri::command]
pub async fn lsp_hover(path: String, line: u32, character: u32, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Option<String>> {
    with_client(&path, &state, &lsp, None, move |c, t| c.hover(&t.full, line, character).map_err(err)).await
}

/// Definition locations; paths inside the project come back project-relative.
#[tauri::command]
pub async fn lsp_definition(path: String, line: u32, character: u32, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Vec<mn_lsp::Location>> {
    with_client(&path, &state, &lsp, vec![], move |c, t| {
        let mut locs = c.definition(&t.full, line, character).map_err(err)?;
        for l in &mut locs {
            if let Some(r) = rel_to(&t.project, Path::new(&l.path)) {
                l.path = r;
            }
        }
        Ok(locs)
    })
    .await
}

/// Generate `.maker/cache/compdb/compile_commands.json` for the project's
/// Arduino sketch (no build), then restart clangd so it picks it up.
#[tauri::command]
pub async fn lsp_prepare_arduino(state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<String> {
    let root = state.root()?;
    let cfg = state.config()?;
    let fqbn = cfg.build.fqbn.clone().ok_or("set the board (build.fqbn) first")?;
    let sketch = super::resolve(&root, &cfg.build.sketch)?;
    let out = compdb_dir(&root);
    let build = out.join("arduino-build");
    let sk = sketch.clone();
    let db = blocking(move || {
        let cli = super::arduino()?;
        let path = cli.compile_database(&sk, &fqbn, &build).map_err(err)?;
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).map_err(err)?).map_err(err)?;
        let fixed = mn_lsp::compdb::rewrite_arduino(&raw, &sk, &build);
        let dest = out.join("compile_commands.json");
        std::fs::write(&dest, serde_json::to_vec_pretty(&fixed).map_err(err)?).map_err(err)?;
        Ok(dest)
    })
    .await?;
    lsp.pool.retain(|id, _| id != "clangd");
    Ok(db.strip_prefix(&root).unwrap_or(&db).display().to_string())
}

/// Stop every language server (project switch or the user turning code intelligence off).
#[tauri::command]
pub fn lsp_stop(lsp: State<'_, LspState>) {
    lsp.pool.stop_all();
}

