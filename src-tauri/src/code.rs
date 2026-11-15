//! Phase 5: Board and Library Managers, build backends other than Arduino
//! (PlatformIO, CMake, Make, Cargo, custom scripts), the binary inspector and
//! the clangd language server bridge.

use super::{AppState, CmdResult};
use mn_build::{Action, Plan};
use mn_events::Topic;
use mn_lsp::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

// ------------------------------------------------------------------- clangd

pub struct LspState {
    client: Mutex<Option<Arc<Client>>>,
    app: AppHandle,
}

impl LspState {
    pub fn new(app: AppHandle) -> Self {
        Self { client: Mutex::new(None), app }
    }
}

fn compdb_dir(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("compdb")
}

fn language_of(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_lowercase();
    Some(match ext.as_str() {
        "c" => "c",
        "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "ino" | "pde" => "cpp",
        _ => return None,
    })
}

fn client(state: &AppState, lsp: &LspState) -> CmdResult<Arc<Client>> {
    let root = state.root()?;
    let mut g = lsp.client.lock().unwrap();
    if let Some(c) = g.as_ref().filter(|c| c.root == root && c.alive()) {
        return Ok(c.clone());
    }
    if let Some(old) = g.take() {
        std::thread::spawn(move || old.shutdown());
    }
    let mut args = vec!["--background-index".to_string(), "--header-insertion=never".into(), "--log=error".into()];
    let cdb = compdb_dir(&root);
    if cdb.join("compile_commands.json").is_file() {
        args.push(format!("--compile-commands-dir={}", cdb.display()));
    }
    let app = lsp.app.clone();
    let root2 = root.clone();
    let sink: mn_lsp::DiagSink = Arc::new(move |p: PathBuf, d: Vec<mn_lsp::Diagnostic>| {
        let rel = p.strip_prefix(&root2).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.display().to_string());
        let _ = app.emit("lsp://diagnostics", json!({ "path": rel, "diagnostics": d }));
    });
    let c = Client::start("clangd", &args, &root, sink).map_err(err)?;
    *g = Some(c.clone());
    Ok(c)
}

#[derive(Serialize)]
pub struct LspStatus {
    available: bool,
    running: bool,
    compile_db: Option<String>,
}

#[tauri::command]
pub fn lsp_status(state: State<'_, AppState>, lsp: State<'_, LspState>) -> LspStatus {
    let root = state.root().ok();
    let db = root.as_ref().and_then(|r| {
        [compdb_dir(r).join("compile_commands.json"), r.join("compile_commands.json"), r.join("build").join("compile_commands.json")].into_iter().find(|p| p.is_file()).map(|p| p.strip_prefix(r).unwrap_or(&p).display().to_string())
    });
    LspStatus { available: mn_build::which("clangd").is_some(), running: lsp.client.lock().unwrap().as_ref().is_some_and(|c| c.alive()), compile_db: db }
}

/// Send the editor's text (open or change). Diagnostics arrive as `lsp://diagnostics`.
#[tauri::command]
pub async fn lsp_sync(path: String, text: String, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<()> {
    let lang = language_of(&path).ok_or("not a C/C++ file")?;
    let full = super::resolve(&state.root()?, &path)?;
    let c = client(&state, &lsp)?;
    blocking(move || c.sync(&full, lang, &text).map_err(err)).await
}

#[tauri::command]
pub async fn lsp_close(path: String, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<()> {
    let full = super::resolve(&state.root()?, &path)?;
    let c = lsp.client.lock().unwrap().clone();
    if let Some(c) = c {
        blocking(move || c.close(&full).map_err(err)).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn lsp_completion(path: String, line: u32, character: u32, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Vec<mn_lsp::CompletionItem>> {
    let full = super::resolve(&state.root()?, &path)?;
    let c = client(&state, &lsp)?;
    blocking(move || c.completion(&full, line, character).map_err(err)).await
}

#[tauri::command]
pub async fn lsp_hover(path: String, line: u32, character: u32, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Option<String>> {
    let full = super::resolve(&state.root()?, &path)?;
    let c = client(&state, &lsp)?;
    blocking(move || c.hover(&full, line, character).map_err(err)).await
}

/// Definition locations; paths inside the project come back project-relative.
#[tauri::command]
pub async fn lsp_definition(path: String, line: u32, character: u32, state: State<'_, AppState>, lsp: State<'_, LspState>) -> CmdResult<Vec<mn_lsp::Location>> {
    let root = state.root()?;
    let full = super::resolve(&root, &path)?;
    let c = client(&state, &lsp)?;
    let mut locs = blocking(move || c.definition(&full, line, character).map_err(err)).await?;
    for l in &mut locs {
        if let Ok(r) = Path::new(&l.path).strip_prefix(root.canonicalize().unwrap_or(root.clone())).or_else(|_| Path::new(&l.path).strip_prefix(&root)) {
            l.path = r.to_string_lossy().replace('\\', "/");
        }
    }
    Ok(locs)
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
    if let Some(old) = lsp.client.lock().unwrap().take() {
        std::thread::spawn(move || old.shutdown());
    }
    Ok(db.strip_prefix(&root).unwrap_or(&db).display().to_string())
}

/// Stop clangd (project switch or the user turning code intelligence off).
#[tauri::command]
pub fn lsp_stop(lsp: State<'_, LspState>) {
    if let Some(old) = lsp.client.lock().unwrap().take() {
        std::thread::spawn(move || old.shutdown());
    }
}

#[allow(dead_code)]
const _TIMEOUT: Duration = Duration::from_secs(5);
