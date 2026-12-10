//! Self-hosting roadmap S5: self-upgrade for a source checkout, and the
//! live-reload session. The logic is in `mn-upgrade` (detection, state
//! machine, saved builds, engine); this file binds it to the open project,
//! the window and the process.
//!
//! Offered only when the open project is the app's own source and this
//! executable was built from it (`mn_upgrade::detect`). Every command that
//! changes something checks that again.
//!
//! **Explicit approval only.** The commands here are called by the
//! Self-upgrade panel after the user confirmed. There is no MCP tool, no
//! keymap action and no event that starts an upgrade, a rollback or a live
//! session, and none may be added (see the tests at the end of this file).
//!
//! Flow of "Rebuild and restart":
//! 1. `upgrade_start`: save the running build → build → self-test the new
//!    binary as a child. Resolves `staged` (passed) or `finished` (why not;
//!    the saved build is back on disk).
//! 2. The interface saves unsaved work (as on window close) and calls
//!    `upgrade_switch`: the new binary starts detached, this process hides
//!    its window and waits for the health marker. Healthy: this process
//!    exits. Otherwise the new one is stopped, the saved build restored, and
//!    the window comes back with the log.
//!
//! Events: `upgrade://state` (`mn_upgrade::State`), `upgrade://line`
//! `{source, line}`, `upgrade://live` `{running, line?, exit?}`.

use super::{AppState, CmdResult};
use mn_checks::Runner;
use mn_config::UpgradeConfig;
use mn_upgrade::boot::{self, Boot, BootMode, BootResult, FrontendReport};
use mn_upgrade::detect::{self, Checkout, APP_BIN};
use mn_upgrade::live::{self, LIVE_ID};
use mn_upgrade::store::{self, PREVIOUS, STORE_DIR};
use mn_upgrade::{Engine, Notice, Outcome, Phase, Setup, State as RunState};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

/// Log lines sent with a status.
const LOG_LINES: usize = 800;
const LIVE_LOG_LINES: usize = 600;

/// What this process knew when it started. After a rebuild the executable's
/// path names a different file (and `/proc/self/exe` says "(deleted)"), so
/// this is captured once, first thing.
struct Started {
    exe: PathBuf,
    /// Size and modification time of the executable at start.
    stamp: Option<(u64, SystemTime)>,
    started_ms: u64,
    boot: Boot,
}

static STARTED: OnceLock<Started> = OnceLock::new();

fn ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

fn started() -> &'static Started {
    STARTED.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        // Linux appends this when the file was replaced before we asked.
        let exe = match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
            Some(s) => PathBuf::from(s),
            None => exe,
        };
        let boot = boot::parse(|k| std::env::var_os(k));
        Started { stamp: stamp(&exe), exe, started_ms: mn_upgrade::now_ms(), boot }
    })
}

/// Hash of the image this process runs (not of whatever is at its path now).
fn running_hash() -> Option<&'static str> {
    static HASH: OnceLock<Option<String>> = OnceLock::new();
    HASH.get_or_init(|| {
        let proc_exe = Path::new("/proc/self/exe");
        store::hash_file(if cfg!(target_os = "linux") && proc_exe.is_file() { proc_exe } else { &started().exe }).ok()
    })
    .as_deref()
}

/// Call first thing in `run()`, before any thread exists: remembers the
/// executable, reads why this instance was started, and removes those
/// variables so nothing started later inherits them.
pub fn boot_init() {
    let s = started();
    for k in boot::BOOT_VARS {
        std::env::remove_var(k);
    }
    if s.boot.mode == BootMode::SelfTest {
        // Never stay around as a stray window: if the interface does not
        // report, say so and leave.
        let (file, give_up) = (s.boot.report_file.clone(), s.boot.give_up);
        std::thread::spawn(move || {
            std::thread::sleep(give_up);
            if let Some(f) = file.filter(|f| !f.exists()) {
                let _ = boot::write_result(&f, &BootResult { ok: false, pid: std::process::id(), error: Some(format!("the interface did not report within {} s", give_up.as_secs())), warnings: vec![] });
            }
            std::process::exit(3);
        });
    }
}

/// Run `f` now, or, in an instance that is taking over from an old one, once
/// the old one is gone. For things only one instance can hold (a fixed port).
pub fn after_handoff(app: AppHandle, f: fn(AppHandle)) {
    let old = started().boot.from_pid.map(|pid| PathBuf::from(format!("/proc/{pid}")));
    match old {
        Some(proc_dir) if started().boot.mode == BootMode::Handoff && proc_dir.exists() => {
            std::thread::spawn(move || {
                let until = std::time::Instant::now() + Duration::from_secs(120);
                while proc_dir.exists() && std::time::Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(250));
                }
                f(app);
            });
        }
        _ => f(app),
    }
}

struct Live {
    runner: Runner,
    running: AtomicBool,
    started_ms: AtomicU64,
    log: Mutex<VecDeque<String>>,
    /// How the last session ended.
    exit: Mutex<Option<String>>,
}

impl Default for Live {
    fn default() -> Self {
        Live { runner: Runner::new(), running: AtomicBool::new(false), started_ms: AtomicU64::new(0), log: Mutex::default(), exit: Mutex::default() }
    }
}

#[derive(Default)]
pub struct UpgradeState {
    engine: Arc<Engine>,
    live: Arc<Live>,
    /// Hash of the app binary on disk, by path, size and modification time.
    disk_hash: Mutex<Option<(PathBuf, u64, SystemTime, String)>>,
}

impl UpgradeState {
    fn disk_hash(&self, exe: &Path) -> Option<String> {
        let (len, modified) = stamp(exe)?;
        if let Some((p, l, m, h)) = self.disk_hash.lock().unwrap().as_ref() {
            if p == exe && *l == len && *m == modified {
                return Some(h.clone());
            }
        }
        let hash = store::hash_file(exe).ok()?;
        *self.disk_hash.lock().unwrap() = Some((exe.to_path_buf(), len, modified, hash.clone()));
        Some(hash)
    }
}

/// The checkout this process was built from, when the open project is it.
fn checkout(app: &AppHandle) -> CmdResult<(Checkout, UpgradeConfig)> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let s = started();
    let c = detect::detect(&root, &s.exe, s.boot.guest()).map_err(|e| e.to_string())?;
    Ok((c, st.config()?.upgrade))
}

fn commands(c: &Checkout, cfg: &UpgradeConfig) -> Vec<String> {
    if cfg.commands.is_empty() {
        detect::default_commands(c)
    } else {
        cfg.commands.clone()
    }
}

fn live_command(cfg: &UpgradeConfig) -> String {
    cfg.live_command.clone().unwrap_or_else(|| detect::DEFAULT_LIVE_COMMAND.to_string())
}

fn setup(c: &Checkout, cfg: &UpgradeConfig) -> Setup {
    // The image this process runs, even when the file on disk was rebuilt since.
    let proc_exe = PathBuf::from("/proc/self/exe");
    Setup {
        root: c.root.clone(),
        exe: c.exe.clone(),
        bridge: c.bridge.clone(),
        running_image: if cfg!(target_os = "linux") && proc_exe.is_file() { proc_exe } else { c.exe.clone() },
        commands: commands(c, cfg),
        build_timeout: cfg.build_timeout(),
        self_test_timeout: cfg.self_test_timeout(),
        health_timeout: cfg.health_timeout(),
        // Same environment as dock terminals and checks: no variables of a parent agent session.
        env: mn_pty::env::scrubbed_env(),
        args: std::env::args_os().skip(1).collect(),
        cwd: std::env::current_dir().unwrap_or_else(|_| c.root.clone()),
        seed: profile_seed(),
    }
}

/// Settings a start depends on, copied into the data folder of a self-test
/// or live instance: the rendering mode (a machine that needs safe rendering
/// needs it there too). `(source, path relative to the data home)`.
fn profile_seed() -> Vec<(PathBuf, PathBuf)> {
    super::graphics::early_data_dir().map(|d| vec![(super::graphics::file(&d), Path::new(detect::APP_IDENTIFIER).join("graphics.json"))]).unwrap_or_default()
}

fn notify(app: &AppHandle) -> impl Fn(Notice<'_>) + Sync + '_ {
    move |n| {
        let _ = match n {
            Notice::State(s) => app.emit("upgrade://state", s),
            Notice::Line { source, line } => app.emit("upgrade://line", json!({ "source": source, "line": line })),
        };
    }
}

#[derive(Serialize)]
pub struct PreviousView {
    saved_ms: u64,
    /// False when the saved build is the one on disk (nothing to roll back to).
    differs: bool,
}

#[derive(Serialize)]
pub struct LiveView {
    running: bool,
    started_ms: u64,
    command: String,
    /// How the last session ended, when one ran.
    exit: Option<String>,
    /// A session ended without putting the binaries back (the app was closed or crashed).
    unrestored: bool,
    log: Vec<String>,
}

#[derive(Serialize, Default)]
pub struct UpgradeStatus {
    /// Whether self-upgrade is offered at all. When false, only `reason` and `mode` mean anything.
    available: bool,
    reason: Option<String>,
    /// How this instance was started: `normal`, `self_test`, `handoff` or `live`.
    mode: Option<BootMode>,
    root: Option<String>,
    exe: Option<String>,
    bridge: Option<String>,
    bridge_exists: bool,
    profile: Option<String>,
    /// Modification time of the executable when this process started (unix ms).
    built_ms: Option<u64>,
    started_ms: u64,
    /// The binary on disk is no longer the one this process started from.
    disk_changed: bool,
    commands: Vec<String>,
    /// True when the commands come from `.maker/config.json`, false for the built-in default.
    commands_configured: bool,
    build_timeout_secs: u64,
    self_test_timeout_secs: u64,
    health_timeout_secs: u64,
    state: Option<RunState>,
    previous: Option<PreviousView>,
    /// How the last run ended (`{state, finished_ms}`), also from an earlier process.
    last: Option<Value>,
    /// Most recently modified source file (unix ms, project-relative path).
    source_changed_ms: Option<u64>,
    source_changed_file: Option<String>,
    live: Option<LiveView>,
    log: Vec<String>,
}

fn status_blocking(app: &AppHandle) -> UpgradeStatus {
    let s = started();
    let base = UpgradeStatus { mode: Some(s.boot.mode), started_ms: s.started_ms, ..Default::default() };
    let (c, cfg) = match checkout(app) {
        Ok(x) => x,
        Err(reason) => return UpgradeStatus { reason: Some(reason), ..base },
    };
    let us = app.state::<UpgradeState>();
    let store_dir = c.root.join(STORE_DIR);
    let state = us.engine.state();
    let previous = store::load(&store_dir.join(PREVIOUS)).map(|saved| PreviousView {
        saved_ms: saved.saved_ms,
        // While a run is under way the files change under us: do not hash, do not offer.
        differs: !state.busy() && us.disk_hash(&c.exe).is_some_and(|h| saved.hash_of(APP_BIN).is_some_and(|p| p != h)),
    });
    // Same size and time as at start: unchanged. Otherwise compare contents, so
    // a binary that was replaced and then restored does not count as changed.
    let disk_changed = !state.busy() && stamp(&c.exe) != s.stamp && us.disk_hash(&c.exe).as_deref() != running_hash();
    let mut log = us.engine.log_tail(LOG_LINES);
    if log.is_empty() {
        log = mn_upgrade::engine::read_log(&c.root, LOG_LINES);
    }
    let source = detect::latest_source_change(&c.root);
    let running = us.live.running.load(Ordering::SeqCst);
    let live = LiveView {
        running,
        started_ms: us.live.started_ms.load(Ordering::SeqCst),
        command: live_command(&cfg),
        exit: us.live.exit.lock().unwrap().clone(),
        unrestored: !running && live::unrestored(&c.root),
        log: us.live.log.lock().unwrap().iter().cloned().collect(),
    };
    UpgradeStatus {
        available: true,
        root: Some(c.root.to_string_lossy().into_owned()),
        exe: Some(c.exe.to_string_lossy().into_owned()),
        bridge: Some(c.bridge.to_string_lossy().into_owned()),
        bridge_exists: c.bridge.is_file(),
        profile: Some(c.profile.clone()),
        built_ms: s.stamp.map(|(_, t)| ms(t)),
        disk_changed,
        commands: commands(&c, &cfg),
        commands_configured: !cfg.commands.is_empty(),
        build_timeout_secs: cfg.build_timeout().as_secs(),
        self_test_timeout_secs: cfg.self_test_timeout().as_secs(),
        health_timeout_secs: cfg.health_timeout().as_secs(),
        state: Some(state),
        previous,
        last: mn_upgrade::engine::read_last(&c.root),
        source_changed_ms: source.as_ref().map(|(t, _)| *t),
        source_changed_file: source.map(|(_, f)| f),
        live: Some(live),
        log,
        ..base
    }
}

/// Whether self-upgrade is offered, what it would run, and where a run stands.
#[tauri::command]
pub async fn upgrade_status(app: AppHandle) -> CmdResult<UpgradeStatus> {
    tauri::async_runtime::spawn_blocking(move || status_blocking(&app)).await.map_err(|e| e.to_string())
}

fn refuse_during_live(app: &AppHandle) -> CmdResult<()> {
    if app.state::<UpgradeState>().live.running.load(Ordering::SeqCst) {
        return Err("stop the live-reload session first: it builds into the same target folder".into());
    }
    Ok(())
}

/// Rebuild and self-test (steps a to c). Called by the Self-upgrade panel
/// after the user confirmed. Resolves when the new build is staged or the run ended.
#[tauri::command]
pub async fn upgrade_start(app: AppHandle) -> CmdResult<RunState> {
    tauri::async_runtime::spawn_blocking(move || {
        let (c, cfg) = checkout(&app)?;
        refuse_during_live(&app)?;
        let engine = app.state::<UpgradeState>().engine.clone();
        engine.start(setup(&c, &cfg), &notify(&app)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn set_window_visible(app: &AppHandle, visible: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = if visible { w.show().and_then(|_| w.set_focus()) } else { w.hide() };
    }
}

/// This process is done: the new instance took over.
fn leave(app: &AppHandle) {
    // Should a clean exit hang on something, leave anyway.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        std::process::exit(0);
    });
    app.exit(0);
}

/// After a run that started a new instance: exit when it took over, come back otherwise.
fn settle(app: &AppHandle, state: &RunState) {
    if state.outcome == Some(Outcome::Switched) {
        leave(app);
    } else {
        set_window_visible(app, true);
    }
}

/// Start the staged build and watch it (step d). The interface saves
/// unsaved work before calling this. Does not resolve when the switch
/// succeeds: this process exits.
#[tauri::command]
pub async fn upgrade_switch(app: AppHandle) -> CmdResult<RunState> {
    tauri::async_runtime::spawn_blocking(move || {
        // No look at the open project here: the staged run was validated when
        // it started, and it must be finishable (or cancellable) whatever is open now.
        let engine = app.state::<UpgradeState>().engine.clone();
        if engine.state().phase != Phase::Staged {
            return Err("there is no tested build waiting to be switched to".to_string());
        }
        // Nothing more can be edited here: the new window replaces this one.
        set_window_visible(&app, false);
        let result = engine.switch(&notify(&app));
        match &result {
            Ok(state) => settle(&app, state),
            Err(_) => set_window_visible(&app, true),
        }
        result.map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stop a run. While a build is staged this restores the saved build before it resolves.
#[tauri::command]
pub async fn upgrade_cancel(app: AppHandle) -> CmdResult<bool> {
    tauri::async_runtime::spawn_blocking(move || app.state::<UpgradeState>().engine.clone().cancel(&notify(&app))).await.map_err(|e| e.to_string())
}

/// Put the saved previous build in place (keeping the current one as the new
/// "previous") and switch to it, watched like an upgrade. Called by the
/// panel after the user confirmed and unsaved work was saved.
#[tauri::command]
pub async fn upgrade_rollback(app: AppHandle) -> CmdResult<RunState> {
    tauri::async_runtime::spawn_blocking(move || {
        let (c, cfg) = checkout(&app)?;
        refuse_during_live(&app)?;
        let engine = app.state::<UpgradeState>().engine.clone();
        if engine.state().busy() {
            return Err("an upgrade is already in progress".to_string());
        }
        set_window_visible(&app, false);
        let result = engine.rollback(setup(&c, &cfg), &notify(&app));
        match &result {
            Ok(state) => settle(&app, state),
            Err(_) => set_window_visible(&app, true),
        }
        result.map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

// ------------------------------------------------------------ boot report

#[derive(Serialize)]
pub struct BootView {
    mode: BootMode,
    /// Project to open instead of the last one.
    project: Option<String>,
    /// False in a self-test or live instance: it must not rewrite the project's saved layout.
    persist_layout: bool,
}

/// Why this instance was started. The interface asks once, at mount.
#[tauri::command]
pub fn upgrade_boot() -> BootView {
    let b = &started().boot;
    BootView { mode: b.mode, project: b.project.as_ref().map(|p| p.to_string_lossy().into_owned()), persist_layout: !b.guest() }
}

/// The interface is up. In a self-test instance this writes the result and
/// exits; in an instance taking over from an old one it writes the health
/// marker the old one waits for. A no-op otherwise.
#[tauri::command]
pub fn upgrade_boot_report(report: FrontendReport, app: AppHandle) -> Option<BootResult> {
    let b = &started().boot;
    let file = b.report_file.as_ref()?;
    let backend_project = app.state::<AppState>().root().ok();
    let expected = b.project.as_ref().map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()));
    let result = boot::judge(&report, expected.as_deref(), backend_project.as_deref(), std::process::id());
    if let Err(e) = boot::write_result(file, &result) {
        eprintln!("upgrade: cannot write {}: {e}", file.display());
    }
    if b.mode == BootMode::SelfTest {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            // The parent stops us anyway; do not depend on a clean shutdown.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(2));
                std::process::exit(0);
            });
            app.exit(0);
        });
    }
    Some(result)
}

// ----------------------------------------------------------- live session

fn live_line(app: &AppHandle, live: &Live, line: &str) {
    {
        let mut log = live.log.lock().unwrap();
        log.push_back(line.to_string());
        if log.len() > LIVE_LOG_LINES {
            log.pop_front();
        }
    }
    let _ = app.emit("upgrade://live", json!({ "running": true, "line": line }));
}

fn disk_targets(c: &Checkout) -> Vec<store::Target> {
    vec![store::Target { name: APP_BIN.to_string(), path: c.exe.clone() }, store::Target { name: detect::BRIDGE_BIN.to_string(), path: c.bridge.clone() }]
}

fn live_run(app: AppHandle, live: Arc<Live>, c: Checkout, command: String) {
    // First session: start the development window with this window's rendering mode.
    let profile = c.root.join(STORE_DIR).join(live::LIVE_PROFILE);
    for (from, to) in profile_seed() {
        let to = profile.join(to);
        if from.is_file() && !to.exists() {
            let _ = to.parent().map(std::fs::create_dir_all);
            let _ = std::fs::copy(&from, &to);
        }
    }
    let exit = live::run(&live.runner, &c.root, &disk_targets(&c), &command, &mn_pty::env::scrubbed_env(), &|line| live_line(&app, &live, line));
    *live.exit.lock().unwrap() = Some(exit.clone());
    live.running.store(false, Ordering::SeqCst);
    let _ = app.emit("upgrade://live", json!({ "running": false, "exit": exit }));
}

/// Start a live-reload session: the configured command (`npx tauri dev`)
/// runs as its own process group, with its own data folder, and its output
/// is streamed as `upgrade://live`. Called by the panel on a click.
#[tauri::command]
pub async fn upgrade_live_start(app: AppHandle) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let (c, cfg) = checkout(&app)?;
        let us = app.state::<UpgradeState>();
        if us.engine.state().busy() {
            return Err("an upgrade is in progress".to_string());
        }
        let live = us.live.clone();
        if live.running.swap(true, Ordering::SeqCst) {
            return Err("a live-reload session is running already".to_string());
        }
        live.log.lock().unwrap().clear();
        *live.exit.lock().unwrap() = None;
        live.started_ms.store(mn_upgrade::now_ms(), Ordering::SeqCst);
        let _ = app.emit("upgrade://live", json!({ "running": true }));
        let command = live_command(&cfg);
        std::thread::spawn(move || live_run(app, live, c, command));
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stop the live-reload session (the whole process group). False when none runs.
#[tauri::command]
pub fn upgrade_live_stop(state: tauri::State<'_, UpgradeState>) -> bool {
    state.live.runner.cancel(LIVE_ID)
}

/// Put back the binaries of a live session that did not end cleanly.
#[tauri::command]
pub async fn upgrade_live_restore(app: AppHandle) -> CmdResult<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let (c, _) = checkout(&app)?;
        let us = app.state::<UpgradeState>();
        if us.live.running.load(Ordering::SeqCst) || us.engine.state().busy() {
            return Err("not while a live-reload session or an upgrade is running".to_string());
        }
        live::restore(&c.root, &disk_targets(&c))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The main window is going away: end a live session with it, and wait a
/// moment for the binaries to be put back.
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if !matches!(event, tauri::WindowEvent::Destroyed) || window.label() != "main" {
        return;
    }
    let Some(us) = window.try_state::<UpgradeState>() else { return };
    if us.live.runner.cancel(LIVE_ID) {
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while us.live.running.load(Ordering::SeqCst) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    /// Tauri commands of this module that change something.
    const COMMANDS: [&str; 7] = ["upgrade_start", "upgrade_switch", "upgrade_rollback", "upgrade_cancel", "upgrade_live_start", "upgrade_live_stop", "upgrade_live_restore"];

    /// Self-upgrade always needs the user's click (roadmap S6). Everything an
    /// agent can reach goes through the MCP gateway; none of those files may
    /// mention this module, its commands or its engine.
    #[test]
    fn no_tool_can_reach_self_upgrade() {
        let agent_reachable = [
            ("src-tauri/src/mcp.rs", include_str!("mcp.rs")),
            ("src-tauri/src/checks.rs", include_str!("checks.rs")),
            ("crates/mn-mcp/src/builtin.rs", include_str!("../../crates/mn-mcp/src/builtin.rs")),
            ("crates/mn-mcp/src/checks.rs", include_str!("../../crates/mn-mcp/src/checks.rs")),
            ("crates/mn-mcp/src/gateway.rs", include_str!("../../crates/mn-mcp/src/gateway.rs")),
            ("crates/mn-mcp/src/server.rs", include_str!("../../crates/mn-mcp/src/server.rs")),
            ("crates/mn-mcp/src/external.rs", include_str!("../../crates/mn-mcp/src/external.rs")),
            ("crates/mn-mcp/src/bin/mn-mcp-server.rs", include_str!("../../crates/mn-mcp/src/bin/mn-mcp-server.rs")),
        ];
        for (file, text) in agent_reachable {
            for needle in COMMANDS.iter().copied().chain(["mn_upgrade", "upgrade::", "UpgradeState"]) {
                assert!(!text.contains(needle), "{file} mentions {needle}: self-upgrade must not be reachable from a tool");
            }
        }
        // The UI tools may name it only to refuse it.
        let ui = include_str!("../../crates/mn-mcp/src/ui.rs");
        for needle in COMMANDS.iter().copied().chain(["mn_upgrade", "UpgradeState"]) {
            assert!(!ui.contains(needle), "crates/mn-mcp/src/ui.rs mentions {needle}");
        }
        assert!(mn_mcp::ui::action_blocked("upgrade.start"));
    }

    /// The frontend's keymap has no action for it either.
    #[test]
    fn no_keymap_action_starts_an_upgrade() {
        let keymap = include_str!("../../src/lib/keymap.ts");
        for needle in ["upgrade", "restart", "rollback", "selfupgrade"] {
            assert!(!keymap.to_lowercase().contains(needle), "src/lib/keymap.ts mentions {needle}: self-upgrade has no key binding");
        }
    }

    #[test]
    fn the_commands_are_registered_under_these_names() {
        let lib = include_str!("lib.rs");
        for c in COMMANDS.iter().copied().chain(["upgrade_status", "upgrade_boot", "upgrade_boot_report"]) {
            assert!(lib.contains(&format!("upgrade::{c},")), "{c} is not in the invoke handler");
        }
    }
}
