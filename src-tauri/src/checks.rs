//! Self-hosting roadmap S4: named project checks and the development tools
//! for the app's own interface. The pure parts are in `mn-checks` (suggestions,
//! parsers, runner) and `mn-mcp` (`checks`, `ui`: the tools); this file binds
//! them to the open project, the webview and the tool gateway.
//!
//! A check runs only when asked for by id, with the command line from the
//! config the app has loaded (project open, or saved from the UI). Nothing
//! here reads `.maker/config.json` at run time, and nothing runs a suggestion.
//!
//! Events: `checks://started` `{id, command, started_ms, origin}`,
//! `checks://line` `{id, line}`, `checks://finished` `{result, origin}`.
//! `origin` is `user` (the Checks column) or `tool` (an MCP caller).
//!
//! UI tools: `ui://request` `{id, kind, args}` goes to the window, which
//! answers with the `ui_reply` command.

use super::{AppState, CmdResult};
use mn_checks::{Check, CheckResult, Event, Runner, RunningInfo};
use mn_mcp::builtin::ProjectAccess;
use mn_mcp::checks::{CheckInfo, ChecksHost};
use mn_mcp::ui::UiHost;
use mn_privacy::Policy;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// How long the window has to answer a `ui://request`.
const UI_TIMEOUT: Duration = Duration::from_secs(8);

type UiAnswer = Result<Value, String>;

#[derive(Default)]
pub struct ChecksState {
    runner: Arc<Runner>,
    /// The project the kept results belong to.
    root: Mutex<Option<PathBuf>>,
    ui_pending: Mutex<HashMap<u64, Sender<UiAnswer>>>,
    ui_next: AtomicU64,
}

impl ChecksState {
    /// Results belong to one project: opening another stops running checks and forgets them.
    fn sync_project(&self, root: &std::path::Path) {
        let mut cur = self.root.lock().unwrap();
        if cur.as_deref() != Some(root) {
            if cur.is_some() {
                self.runner.reset();
            }
            *cur = Some(root.to_path_buf());
        }
    }
}

#[derive(Serialize)]
pub struct ChecksView {
    /// Last result of each check that ran this session.
    results: Vec<CheckResult>,
    running: Vec<RunningInfo>,
}

/// Root, configured checks and the runner, with stale results dropped.
fn context(app: &AppHandle) -> CmdResult<(PathBuf, Vec<Check>, Arc<Runner>)> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let checks = st.config()?.checks;
    let cs = app.state::<ChecksState>();
    cs.sync_project(&root);
    Ok((root, checks, cs.runner.clone()))
}

/// Run the configured check `id` and block until it ends. Never call this on
/// the main thread or an async worker.
pub(crate) fn run_blocking(app: &AppHandle, id: &str, origin: &'static str) -> CmdResult<CheckResult> {
    let (root, checks, runner) = context(app)?;
    let check = checks.into_iter().find(|c| c.id == id).ok_or_else(|| format!("no check with id \"{id}\" in this project's config"))?;
    // Same environment as dock terminals and Claude Code runs: no variables of a parent agent session.
    let env = mn_pty::env::scrubbed_env();
    runner
        .run(&root, &check, &env, &|e| {
            let _ = match e {
                Event::Started { id, command, started_ms } => app.emit("checks://started", json!({ "id": id, "command": command, "started_ms": started_ms, "origin": origin })),
                Event::Line { id, line } => app.emit("checks://line", json!({ "id": id, "line": line })),
                Event::Finished(result) => {
                    crate::assistant::observe_check(app, result);
                    // Flows: `trigger.check` (fields as in the node catalog).
                    crate::flows::signal(app, "check_finished", crate::flows::check_signal(result));
                    app.emit("checks://finished", json!({ "result": result, "origin": origin }))
                }
            };
        })
        .map_err(|e| e.to_string())
}

/// Checks this project probably wants, from its files (`package.json`
/// scripts, `Cargo.toml`, …). Reading only: nothing runs, nothing is saved.
#[tauri::command]
pub async fn checks_suggest(app: AppHandle) -> CmdResult<Vec<Check>> {
    let root = app.state::<AppState>().root()?;
    tauri::async_runtime::spawn_blocking(move || mn_checks::suggest(&root)).await.map_err(|e| e.to_string())
}

/// Last results and what is running.
#[tauri::command]
pub fn checks_state(app: AppHandle) -> CmdResult<ChecksView> {
    let (_, checks, runner) = context(&app)?;
    let ids: Vec<&str> = checks.iter().map(|c| c.id.as_str()).collect();
    runner.retain(&ids);
    Ok(ChecksView { results: runner.results(), running: runner.running() })
}

/// Run one configured check. Resolves when it ends; progress arrives as events.
#[tauri::command]
pub async fn checks_run(id: String, app: AppHandle) -> CmdResult<CheckResult> {
    tauri::async_runtime::spawn_blocking(move || run_blocking(&app, &id, "user")).await.map_err(|e| e.to_string())?
}

/// Stop a running check. False when it was not running.
#[tauri::command]
pub fn checks_cancel(id: String, checks: State<'_, ChecksState>) -> bool {
    checks.runner.cancel(&id)
}

/// The window's answer to a `ui://request`.
#[tauri::command]
pub fn ui_reply(id: u64, ok: bool, value: Value, checks: State<'_, ChecksState>) {
    if let Some(tx) = checks.ui_pending.lock().unwrap().remove(&id) {
        let _ = tx.send(if ok { Ok(value) } else { Err(value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())) });
    }
}

struct Host {
    app: AppHandle,
}

impl ProjectAccess for Host {
    fn project_root(&self) -> Result<PathBuf, String> {
        self.app.state::<AppState>().root()
    }
    fn privacy_policy(&self) -> Result<Policy, String> {
        let st = self.app.state::<AppState>();
        let guard = st.project.lock().unwrap();
        let p = guard.as_ref().ok_or("no project is open")?;
        Policy::from_ai_config(p.config.extra.get("ai")).map_err(|e| e.to_string())
    }
}

impl ChecksHost for Host {
    fn checks(&self) -> Result<Vec<CheckInfo>, String> {
        let (_, checks, _) = context(&self.app)?;
        Ok(checks
            .iter()
            .map(|c| CheckInfo { id: c.id.clone(), label: c.title().to_string(), command: c.command.clone(), cwd: c.dir().to_string(), timeout_secs: c.timeout().as_secs() })
            .collect())
    }
    fn run_check(&self, id: &str) -> Result<Value, String> {
        serde_json::to_value(run_blocking(&self.app, id, "tool")?).map_err(|e| e.to_string())
    }
    fn check_results(&self) -> Result<Vec<Value>, String> {
        let (_, _, runner) = context(&self.app)?;
        runner.results().iter().map(|r| serde_json::to_value(r).map_err(|e| e.to_string())).collect()
    }
    fn checks_running(&self) -> Result<Vec<String>, String> {
        let (_, _, runner) = context(&self.app)?;
        Ok(runner.running().into_iter().map(|r| r.id).collect())
    }
}

impl UiHost for Host {
    fn ui_request(&self, kind: &str, args: Value) -> Result<Value, String> {
        let cs = self.app.state::<ChecksState>();
        let id = cs.ui_next.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = channel();
        cs.ui_pending.lock().unwrap().insert(id, tx);
        if let Err(e) = self.app.emit("ui://request", json!({ "id": id, "kind": kind, "args": args })) {
            cs.ui_pending.lock().unwrap().remove(&id);
            return Err(format!("cannot reach the window: {e}"));
        }
        let answer = rx.recv_timeout(UI_TIMEOUT);
        cs.ui_pending.lock().unwrap().remove(&id);
        answer.unwrap_or_else(|_| Err("the window did not answer (is the app's interface loaded?)".into()))
    }
}

/// True when the app UI tools are offered (on by default so the BLADE
/// harness can inspect and drive the UI across models; set `MN_UI_TOOLS=0`
/// to turn them off).
pub fn ui_tools_enabled() -> bool {
    mn_mcp::ui::enabled(true, std::env::var(mn_mcp::ui::ENV).ok().as_deref())
}

/// Add the check tools (always) and the UI tools (see [`ui_tools_enabled`])
/// to the gateway. Call after `McpState` and `ChecksState` are managed.
pub fn register_tools(app: &AppHandle) {
    let gateway = app.state::<super::mcp::McpState>().gateway.clone();
    let host = Arc::new(Host { app: app.clone() });
    mn_mcp::checks::register(&gateway, host.clone());
    if ui_tools_enabled() {
        mn_mcp::ui::register(&gateway, host);
    }
}

/// Whether the window should answer `ui://request` at all.
#[tauri::command]
pub fn ui_tools_status() -> bool {
    ui_tools_enabled()
}
