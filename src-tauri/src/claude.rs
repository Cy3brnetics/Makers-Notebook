//! Self-hosting roadmap S2: Claude Code as an agent the app runs itself.
//!
//! One headless `claude -p --output-format stream-json --verbose` process per
//! run, started in the open project's root with the scrubbed environment
//! (`mn_pty::env`). The command line, the event parser, the run record and
//! the permission tool live in `mn-claude`; this file spawns the process,
//! forwards its events to the UI and keeps the per-project history.
//!
//! Events: `claude://event` `{ run, event }` for every parsed event and
//! `claude://done` `{ run: RunRecord }` once when the process has exited.
//!
//! S3, review per run: the project's state is recorded before the process
//! starts and compared when it has exited (`mn_claude::baseline`), so one
//! run's changes can be listed, shown and rejected on their own
//! (`claude_run_diff`, `claude_run_file`, `claude_run_reject`,
//! `claude_run_reject_all`, `claude_run_accept`). None of this runs a
//! version-control command or writes outside `.maker/cache/` and the files
//! being put back.
//!
//! S6, guardrails: every run starts with the project's privacy policy as
//! Claude Code deny rules (`mn_claude::firewall`, handed over in a settings
//! file), with `--strict-mcp-config` unless the user turned it off, and
//! with the turn and cost limits left by the caps (`mn_claude::budget`).
//! When it ends, its cost goes into the per-project ledger and a record
//! goes into `.maker/ai/agent_runs.jsonl` (`mn_claude::audit`). The
//! project's checks can then be recorded with the run, which is what
//! "verified" is decided from (`mn_claude::verify`).

use super::mcp::McpState;
use super::{AppState, CmdResult};
use mn_claude::args::{self, McpBridge, RunOptions};
use mn_claude::audit;
use mn_claude::baseline::{self, Baseline, Limits};
use mn_claude::budget::{self, Caps, DayUsage, Ledger};
use mn_claude::events::{self, Event};
use mn_claude::firewall::{self, Firewall};
use mn_claude::history::{self, RunRecord, Tracker};
use mn_claude::review::{self, FileDetail, RejectAll, RunDiff};
use mn_claude::verify::{self, CheckBrief, ChecksOutcome, Verification};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

const EVENT: &str = "claude://event";
const DONE: &str = "claude://done";
/// How much of stderr is kept for the error shown when a run dies early.
const STDERR_TAIL: usize = 4_000;
/// Grace period between asking a run to stop and killing it.
const KILL_AFTER: Duration = Duration::from_secs(3);
/// Folders a baseline skips: the same ones a project snapshot skips.
pub(crate) const EXCLUDES: &[&str] = mn_history::backup::DEFAULT_EXCLUDES;
/// One thing at a time in a project's baseline store (capture, review, reject).
pub(crate) static BASELINES: Mutex<()> = Mutex::new(());

struct Live {
    id: String,
    root: PathBuf,
    pid: u32,
    child: Mutex<Child>,
    cancelled: AtomicBool,
    tracker: Mutex<Tracker>,
    /// The project before the run; taken when the run is closed.
    baseline: Mutex<Option<Baseline>>,
}

/// One run at a time: two agents editing the same tree would fight.
#[derive(Default)]
pub struct ClaudeState {
    live: Mutex<Option<Arc<Live>>>,
    /// A start is recording its baseline; the run is not in `live` yet.
    starting: AtomicBool,
    next: AtomicU64,
    /// Serializes read-modify-write of the history file.
    history: Mutex<()>,
    /// Checks being run for a finished run: its id, when they started and
    /// the project's fingerprint just before.
    checking: Mutex<Option<(String, u64, String)>>,
}

// ------------------------------------------------------------------ settings

/// Per-project choices. Kept in the app's data folder, not in the project:
/// a cloned repository must not be able to pre-approve shell commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Permission rules allowed without asking, usually `Bash(<command>:*)`.
    #[serde(default = "default_allow")]
    pub allow: Vec<String>,
    /// Send everything else to the app's approval prompt (needs the MCP
    /// bridge); when false such requests are denied by Claude Code.
    #[serde(default = "yes")]
    pub ask: bool,
    #[serde(default)]
    pub model: Option<String>,
    /// Connect only the app's own MCP bridge to a run, not the servers and
    /// connectors of the user's Claude account (`--strict-mcp-config`).
    #[serde(default = "yes")]
    pub strict_mcp: bool,
    /// Run the project's checks when a run finishes.
    #[serde(default)]
    pub auto_checks: bool,
    /// Spending limits per run and per day.
    #[serde(default)]
    pub caps: Caps,
    /// Give runs the `maker-plugin` skill (ADR 0026 §8): written to the
    /// project's `.claude/skills/` after the baseline, so it shows in the run's review.
    #[serde(default = "yes")]
    pub teach_plugins: bool,
}

fn default_allow() -> Vec<String> {
    args::DEFAULT_ALLOW.map(String::from).to_vec()
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self { allow: default_allow(), ask: true, model: None, strict_mcp: true, auto_checks: false, caps: Caps::default(), teach_plugins: true }
    }
}

fn project_file(data_dir: &Path, root: &Path, suffix: &str) -> PathBuf {
    data_dir.join("claude").join(format!("{}{suffix}", mn_history::key(&root.to_string_lossy())))
}

fn settings_file(data_dir: &Path, root: &Path) -> PathBuf {
    project_file(data_dir, root, ".json")
}

/// What the project's runs have cost, per day. In the app's data folder
/// (which runs cannot read or write), not in the project.
fn ledger_file(data_dir: &Path, root: &Path) -> PathBuf {
    project_file(data_dir, root, ".usage.json")
}

fn load_ledger(data_dir: &Path, root: &Path) -> Ledger {
    std::fs::read(ledger_file(data_dir, root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_ledger(data_dir: &Path, root: &Path, ledger: &Ledger) -> std::io::Result<()> {
    let path = ledger_file(data_dir, root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, serde_json::to_vec(ledger).map_err(std::io::Error::other)?)
}

/// Today in the user's time zone, as the ledger counts days.
fn today() -> i64 {
    let now = chrono::Local::now();
    budget::day_of(now.timestamp_millis().max(0) as u64, now.offset().local_minus_utc())
}

pub(crate) fn load_settings(data_dir: &Path, root: &Path) -> Settings {
    let mut s: Settings = std::fs::read(settings_file(data_dir, root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // Never trust the file further than the UI would: bad entries are dropped.
    s.allow = args::clean_allow(&s.allow).0;
    s.model = s.model.filter(|m| args::valid_model(m));
    s.caps = s.caps.clean();
    s
}

fn save_settings(data_dir: &Path, root: &Path, s: &Settings) -> std::io::Result<()> {
    let path = settings_file(data_dir, root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?)
}

#[derive(Serialize)]
pub struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    default_allow: Vec<String>,
    /// Entries of the last save that are not permission rules.
    rejected: Vec<String>,
    /// What today's runs in this project have used.
    usage: DayUsage,
    /// The same as one line, with the daily caps.
    usage_text: String,
}

fn settings_view(data_dir: &Path, root: &Path, settings: Settings, rejected: Vec<String>) -> SettingsView {
    let usage = load_ledger(data_dir, root).usage(today());
    let usage_text = budget::describe(&settings.caps, &usage);
    SettingsView { settings, default_allow: default_allow(), rejected, usage, usage_text }
}

#[tauri::command]
pub fn claude_settings(state: State<'_, AppState>) -> CmdResult<SettingsView> {
    let root = state.root()?;
    Ok(settings_view(&state.data_dir, &root, load_settings(&state.data_dir, &root), Vec::new()))
}

/// Check what the UI sent; returns the settings to save and the entries
/// of the allow-list that are not permission rules.
fn clean_settings(input: Settings) -> CmdResult<(Settings, Vec<String>)> {
    let (allow, rejected) = args::clean_allow(&input.allow);
    let model = input.model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    if let Some(m) = model.as_deref().filter(|m| !args::valid_model(m)) {
        return Err(format!("not a model name: {m}"));
    }
    Ok((Settings { allow, model, caps: input.caps.clean(), ..input }, rejected))
}

#[tauri::command]
pub fn claude_set_settings(settings: Settings, state: State<'_, AppState>) -> CmdResult<SettingsView> {
    let root = state.root()?;
    let (settings, rejected) = clean_settings(settings)?;
    save_settings(&state.data_dir, &root, &settings).map_err(|e| format!("cannot save Claude Code settings: {e}"))?;
    Ok(settings_view(&state.data_dir, &root, settings, rejected))
}

// ------------------------------------------------------------------ firewall

/// The privacy firewall's rules for a run in `root`, from the same `ai`
/// section of the project's config the app's own tools use.
pub(crate) fn firewall_for(state: &AppState, root: &Path) -> Firewall {
    let ai = state.config().ok().and_then(|c| c.extra.get("ai").cloned());
    let src = firewall::Source::from_ai_config(ai.as_ref());
    let scan = firewall::scan(root, &src, EXCLUDES);
    firewall::build(&src, &scan, &[state.data_dir.as_path()])
}

/// Write the run's deny rules where the CLI reads them (`--settings FILE`).
/// A file, not an argument: a whitelist can turn into hundreds of rules.
pub(crate) fn write_run_settings(data_dir: &Path, root: &Path, fw: &Firewall) -> CmdResult<String> {
    let path = project_file(data_dir, root, ".run-settings.json");
    // Provenance: the ledger, the published agent keys, the model engine and
    // every model library are never the agent's to write.
    let engine = mn_engine::integrity::protected_roots(&mn_engine::EngineDir::new(data_dir.join("engine")));
    let settings = crate::provenance::merge_deny(&fw.settings_json(), &crate::provenance::claude_deny_rules(&engine))?;
    let write = || -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, &settings)
    };
    // No rules, no run: the firewall fails closed.
    write().map_err(|e| format!("cannot write the privacy rules for this run: {e}"))?;
    path.to_str().map(str::to_string).ok_or_else(|| "the app's data folder has a name Claude Code cannot be given".to_string())
}

/// What a run in the open project cannot read or write, for the column.
#[tauri::command]
pub async fn claude_firewall(app: AppHandle) -> CmdResult<Firewall> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let root = state.root()?;
        Ok(firewall_for(&state, &root))
    })
    .await
    .map_err(|e| e.to_string())?
}

// -------------------------------------------------------------------- status

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

fn find_claude() -> Option<PathBuf> {
    args::candidates(std::env::var_os("PATH").as_deref(), home().as_deref()).into_iter().find(|p| p.is_file())
}

/// The app's MCP bridge for a run, when both the bridge binary (beside the
/// app, or on `PATH`) and the running app's endpoint file exist.
pub(crate) fn bridge(mcp: &McpState) -> Option<McpBridge> {
    let endpoint = mcp.endpoint_file();
    if !endpoint.is_file() {
        return None;
    }
    let name = if cfg!(windows) { "mn-mcp-server.exe" } else { "mn-mcp-server" };
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name))).filter(|p| p.is_file());
    let found = beside.or_else(|| std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|p| p.is_file())))?;
    Some(McpBridge { command: found.to_string_lossy().into_owned(), args: vec!["--endpoint".into(), endpoint.to_string_lossy().into_owned()] })
}

/// A `claude` command with the scrubbed environment and no console window.
fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear().envs(mn_pty::env::scrubbed_env());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

#[derive(Serialize)]
pub struct Status {
    found: bool,
    path: Option<String>,
    version: Option<String>,
    error: Option<String>,
    /// The app's MCP tools are connected to runs.
    bridge: bool,
    /// Id of the run in progress, if any.
    running: Option<String>,
}

#[tauri::command]
pub async fn claude_status(app: AppHandle) -> CmdResult<Status> {
    tauri::async_runtime::spawn_blocking(move || {
        let bridge = bridge(&app.state::<McpState>()).is_some();
        let running = app.state::<ClaudeState>().live.lock().unwrap().as_ref().map(|l| l.id.clone());
        let Some(exe) = find_claude() else {
            return Status { found: false, path: None, version: None, error: None, bridge, running };
        };
        let path = Some(exe.to_string_lossy().into_owned());
        match command(&exe).arg("--version").stdin(Stdio::null()).output() {
            Ok(out) => {
                let version = args::parse_version(&String::from_utf8_lossy(&out.stdout));
                let error = version.is_none().then(|| events::clip(String::from_utf8_lossy(&out.stderr).trim(), 500)).filter(|e| !e.is_empty());
                Status { found: true, path, version, error, bridge, running }
            }
            Err(e) => Status { found: true, path, version: None, error: Some(e.to_string()), bridge, running },
        }
    })
    .await
    .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------- runs

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn persist(cs: &ClaudeState, root: &Path, rec: &RunRecord) {
    let _guard = cs.history.lock().unwrap();
    let mut runs = history::load(root);
    history::upsert(&mut runs, rec.clone());
    if let Err(e) = history::save(root, &runs) {
        eprintln!("claude: cannot save run history: {e}");
    }
}

/// Recent runs of the open project, newest first.
#[tauri::command]
pub fn claude_runs(state: State<'_, AppState>, cs: State<'_, ClaudeState>) -> CmdResult<Vec<RunRecord>> {
    let root = state.root()?;
    let mut runs = history::load(&root);
    // The file says "running" for the run in flight, which `load` reads as
    // "the app died"; the live record is the truth.
    if let Some(live) = cs.live.lock().unwrap().as_ref().filter(|l| l.root == root) {
        history::upsert(&mut runs, live.tracker.lock().unwrap().record.clone());
    }
    Ok(runs)
}

/// Start a run in the open project. `resume` continues a session id.
#[tauri::command]
pub async fn claude_start(prompt: String, resume: Option<String>, app: AppHandle) -> CmdResult<RunRecord> {
    // Off the main thread: the first baseline of a project reads every file.
    tauri::async_runtime::spawn_blocking(move || start(&app, prompt, resume)).await.map_err(|e| e.to_string())?
}

/// Clears the "a start is in progress" mark however `start` returns.
struct Starting<'a>(&'a AtomicBool);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn start(app: &AppHandle, prompt: String, resume: Option<String>) -> CmdResult<RunRecord> {
    let (state, cs, mcp) = (app.state::<AppState>(), app.state::<ClaudeState>(), app.state::<McpState>());
    let root = state.root()?;
    let prompt = prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("write what Claude Code should do first".into());
    }
    let exe = find_claude().ok_or("Claude Code is not installed (no `claude` on PATH)")?;
    let settings = load_settings(&state.data_dir, &root);
    let teach_plugins = settings.teach_plugins;
    // Budget first: it is cheap, and a used-up day needs no walk of the tree.
    let limits = budget::decide_start(&settings.caps, &load_ledger(&state.data_dir, &root).usage(today()))?;
    let fw = firewall_for(&state, &root);
    if let Some(why) = &fw.blocked {
        return Err(why.clone());
    }
    let opts = RunOptions {
        resume: resume.filter(|r| !r.is_empty()),
        model: settings.model,
        max_turns: limits.max_turns,
        max_usd: limits.max_usd,
        strict_mcp: settings.strict_mcp,
        settings: Some(write_run_settings(&state.data_dir, &root, &fw)?),
        allow: settings.allow,
        bridge: bridge(&mcp),
        ask: settings.ask,
    };
    let argv = args::build_args(&opts)?;

    // Reserved until the run is registered, so two starts cannot both pass.
    if super::agents::run_live_in(app, &root) {
        return Err("another agent's run is in progress in this project; wait for it to finish (its changes would mix with this run's)".into());
    }
    if cs.live.lock().unwrap().is_some() || cs.starting.swap(true, Ordering::SeqCst) {
        return Err("a Claude Code run is already in progress".into());
    }
    let _starting = Starting(&cs.starting);
    let now = now_ms();
    let id = format!("run-{now}-{}", cs.next.fetch_add(1, Ordering::Relaxed));
    let mut record = RunRecord::new(id.clone(), &prompt, opts.resume.clone(), now);
    record.asked = opts.asks();
    record.deny_rules = fw.rules as u32;
    record.strict_mcp = opts.strict_mcp;
    record.limits = limits;
    // Answers left over from a run that died belong to no one.
    mn_claude::permission::take_answers();
    // Without a baseline the run still works; it just cannot be reviewed on its own.
    let base = {
        let _store = BASELINES.lock().unwrap();
        baseline::begin(&root, &id, EXCLUDES, &Limits::default()).inspect_err(|e| eprintln!("claude: no baseline for {id}: {e}")).ok()
    };
    if teach_plugins {
        if let Err(e) = mn_plugins::skills::install(&root, &[mn_plugins::skills::Target::Claude]) {
            eprintln!("claude: could not add the plugin skill: {e}");
        }
    }
    let (live, stdout, stderr) = launch(&exe, &argv, &root, &prompt, record.clone(), base).inspect_err(|_| baseline::discard(&root, &id))?;
    *cs.live.lock().unwrap() = Some(live.clone());
    persist(&cs, &root, &record);
    let app = app.clone();
    std::thread::Builder::new().name("claude-run".into()).spawn(move || supervise(app, live, stdout, stderr)).map_err(|e| e.to_string())?;
    Ok(record)
}

/// Start the process for `record` in `root` and hand it `prompt` on stdin.
fn launch(exe: &Path, argv: &[String], root: &Path, prompt: &str, record: RunRecord, base: Option<Baseline>) -> CmdResult<(Arc<Live>, ChildStdout, ChildStderr)> {
    let mut cmd = command(exe);
    cmd.args(argv).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        // Its own process group, so Stop reaches the commands it started too.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        let _ = child.kill();
        return Err("cannot talk to the Claude Code process".into());
    };
    // The prompt goes in on stdin (never an argument); closing it starts the run.
    let text = prompt.to_string();
    std::thread::spawn(move || {
        let _ = stdin.write_all(text.as_bytes());
    });
    let live = Live {
        id: record.id.clone(),
        root: root.to_path_buf(),
        pid: child.id(),
        child: Mutex::new(child),
        cancelled: AtomicBool::new(false),
        tracker: Mutex::new(Tracker::new(record, root)),
        baseline: Mutex::new(base),
    };
    Ok((Arc::new(live), stdout, stderr))
}

/// Call `f` for every line of `r`, tolerating bytes that are not UTF-8.
fn each_line(r: impl Read, mut f: impl FnMut(&str)) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => f(String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r'])),
        }
    }
}

type Emit = Arc<dyn Fn(&Event) + Send + Sync>;

/// Read the run to its end: every event goes to `emit` and into the run's
/// record, which is returned closed once the process has exited, together
/// with the paths that differ from its baseline (when one was taken).
fn pump(live: &Arc<Live>, stdout: impl Read, stderr: impl Read + Send + 'static, emit: Emit) -> (RunRecord, Option<Vec<String>>) {
    let tail = Arc::new(Mutex::new(String::new()));
    let err_thread = {
        let (emit, tail) = (emit.clone(), tail.clone());
        std::thread::spawn(move || {
            each_line(stderr, |line| {
                if line.trim().is_empty() {
                    return;
                }
                let mut t = tail.lock().unwrap();
                t.push_str(line);
                t.push('\n');
                if t.len() > STDERR_TAIL {
                    let cut = (t.len() - STDERR_TAIL..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                    t.drain(..cut);
                }
                drop(t);
                emit(&Event::Stderr { text: events::clip(line, 2_000) });
            });
        })
    };

    each_line(stdout, |line| {
        for ev in events::parse_line(line) {
            // An edit tool is about to write: keep the file's content if the
            // baseline could not (too large). Normally it already has it.
            if let Event::ToolUse { name, input, .. } = &ev {
                if let Some(rel) = history::edit_target(&live.root, name, input) {
                    if let Some(b) = live.baseline.lock().unwrap().as_mut() {
                        b.save_before_edit(&live.root, &rel);
                    }
                }
            }
            let (changed, over) = {
                let mut t = live.tracker.lock().unwrap();
                let changed = t.apply(&ev);
                // The CLI enforces the cost limit itself; this is the runner's
                // own check of what the run reports (only the result line does).
                let over = if matches!(ev, Event::Result { .. }) { budget::exceeded(&t.record.limits, t.record.cost_usd) } else { None };
                t.record.over_budget = over.clone().or(t.record.over_budget.take());
                (changed, over)
            };
            emit(&ev);
            if let Some(path) = changed {
                emit(&Event::FileChanged { path });
            }
            if let Some(why) = over {
                emit(&Event::Notice { text: why });
                stop(live);
            }
        }
    });

    // Poll instead of a blocking wait: Stop needs the child lock to kill.
    let exit_ok = loop {
        match live.child.lock().unwrap().try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {}
            Err(_) => break false,
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = err_thread.join();

    // Everything the run started has exited: what differs now is its work.
    let changed = live.baseline.lock().unwrap().take().and_then(|b| {
        let _store = BASELINES.lock().unwrap();
        baseline::finish(&live.root, &b, EXCLUDES, &Limits::default(), now_ms()).inspect_err(|e| eprintln!("claude: cannot record the changes of {}: {e}", live.id)).ok()
    });
    let mut t = live.tracker.lock().unwrap();
    t.record.changed = changed.as_ref().map(|c| c.changes.len() as u32);
    t.record.permissions = mn_claude::permission::take_answers();
    t.finish(now_ms(), live.cancelled.load(Ordering::SeqCst), exit_ok, &tail.lock().unwrap());
    (t.record.clone(), changed.map(|c| c.changes.into_iter().map(|c| c.path).collect()))
}

/// Book a finished run: its cost and turns into the day's ledger, and a
/// record into the project's audit log. Neither failure undoes the run.
fn after_run(data_dir: &Path, root: &Path, rec: &RunRecord, changed: Option<&[String]>) {
    let mut ledger = load_ledger(data_dir, root);
    ledger.add(today(), rec.cost_usd, rec.turns);
    if let Err(e) = save_ledger(data_dir, root, &ledger) {
        eprintln!("claude: cannot save the usage ledger: {e}");
    }
    if let Err(e) = audit::append(root, &audit::run_record(rec, changed, now_ms())) {
        eprintln!("claude: cannot write the audit record of {}: {e}", rec.id);
    }
}

fn supervise(app: AppHandle, live: Arc<Live>, stdout: impl Read, stderr: impl Read + Send + 'static) {
    let (to, id) = (app.clone(), live.id.clone());
    let (record, changed) = pump(&live, stdout, stderr, Arc::new(move |ev| {
        let _ = to.emit(EVENT, json!({ "run": id, "event": ev }));
    }));
    let cs = app.state::<ClaudeState>();
    persist(&cs, &live.root, &record);
    after_run(&app.state::<AppState>().data_dir, &live.root, &record, changed.as_deref());
    // Provenance: each file the run changed (from its baseline), then the run, as Claude Code.
    let actor = crate::provenance::Actor::new(mn_provenance::AgentSpec::claude_code(record.model.as_deref()), Some(record.id.clone()));
    let ok = record.error.is_none() && !matches!(record.status, mn_claude::history::Status::Error);
    crate::provenance::sign_external_run(&app, &live.root, &actor, &record.id, ok, &record.result, (0, 0), record.cost_usd);
    {
        let mut slot = cs.live.lock().unwrap();
        if slot.as_ref().is_some_and(|l| l.id == live.id) {
            *slot = None;
        }
    }
    let _ = app.emit(DONE, json!({ "run": record }));
}

/// Stop the run's whole process group: politely (SIGTERM) or not (SIGKILL).
/// Where there are no process groups, the process itself is killed.
fn terminate(live: &Live, force: bool) {
    // Reaped already: the pid may belong to someone else by now.
    let mut child = live.child.lock().unwrap();
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let sig = if force { 9 } else { 15 };
        // SAFETY: plain libc call. The negative pid addresses the process
        // group created for this run in `claude_start`, and the child is
        // not reaped (checked above, under the lock `supervise` reaps with).
        if unsafe { kill(-(live.pid as i32), sig) } == 0 && !force {
            return;
        }
    }
    let _ = force;
    let _ = child.kill();
}

/// Ask the run to end, and kill it if it has not after a moment.
fn stop(live: &Arc<Live>) {
    terminate(live, false);
    let live = live.clone();
    std::thread::spawn(move || {
        std::thread::sleep(KILL_AFTER);
        terminate(&live, true);
    });
}

/// Stop a run. It ends as "cancelled"; `claude://done` follows.
#[tauri::command]
pub fn claude_cancel(id: String, cs: State<'_, ClaudeState>) -> CmdResult<()> {
    let Some(live) = cs.live.lock().unwrap().clone().filter(|l| l.id == id) else {
        return Err("that run is not in progress".into());
    };
    live.cancelled.store(true, Ordering::SeqCst);
    stop(&live);
    Ok(())
}

// --------------------------------------------------------- audit and checks

/// The newest agent runs in the project's audit log, newest first, each
/// with its latest checks.
#[tauri::command]
pub async fn claude_audit(limit: Option<usize>, app: AppHandle) -> CmdResult<Vec<audit::Entry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = app.state::<AppState>().root()?;
        Ok(audit::entries(&audit::read(&root), limit.unwrap_or(100).min(1_000)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The ids of the checks configured for the open project now.
fn configured_checks(state: &AppState) -> Vec<String> {
    state.config().map(|c| c.checks.into_iter().map(|c| c.id).collect()).unwrap_or_default()
}

/// When run `rec` ended, for deciding whether checks came after it. A run
/// the app never saw the end of counts from its start.
fn ended(rec: &RunRecord) -> Option<u64> {
    rec.finished_ms.or((rec.status != history::Status::Running).then_some(rec.started_ms))
}

fn find_run(app: &AppHandle, root: &Path, id: &str) -> CmdResult<RunRecord> {
    if app.state::<ClaudeState>().live.lock().unwrap().as_ref().is_some_and(|l| l.id == id) || super::agents::is_live(app, id) {
        return Err("This run is still in progress.".into());
    }
    if let Some(r) = history::load(root).into_iter().find(|r| r.id == id) {
        return Ok(r);
    }
    // Any agent's run (Antigravity, Codex, built-in) has the same review and verify.
    mn_agents::history::load(root).iter().find(|r| r.id == id).map(mn_agents::history::to_claude_record).ok_or_else(|| "That run is no longer in this project's history.".to_string())
}

/// A Claude Code column run is starting or live in `root`.
pub(crate) fn claude_live_in(app: &AppHandle, root: &Path) -> bool {
    let cs = app.state::<ClaudeState>();
    cs.starting.load(Ordering::SeqCst) || cs.live.lock().unwrap().as_ref().is_some_and(|l| l.root == root)
}

/// A Claude Code run or another agent's editing run is live in `root`.
fn any_run_live(app: &AppHandle, root: &Path) -> bool {
    let cs = app.state::<ClaudeState>();
    cs.starting.load(Ordering::SeqCst) || cs.live.lock().unwrap().as_ref().is_some_and(|l| l.root == root) || super::agents::run_live_in(app, root)
}

fn verification_of(state: &AppState, root: &Path, rec: &RunRecord) -> Verification {
    let configured = configured_checks(state);
    // The walk is only worth it when there is an outcome to compare with.
    let now = rec.checks.as_ref().filter(|_| !configured.is_empty()).map(|_| baseline::fingerprint(root, EXCLUDES, &Limits::default()));
    verify::verify(&configured, ended(rec), rec.checks.as_ref(), now.as_deref())
}

/// Is run `id` verified: did every configured check pass after it, and is
/// the project still as those checks saw it?
#[tauri::command]
pub async fn claude_verification(id: String, app: AppHandle) -> CmdResult<Verification> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let root = state.root()?;
        let rec = find_run(&app, &root, &id)?;
        Ok(verification_of(&state, &root, &rec))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Call just before running the project's checks for finished run `id`:
/// notes the time and the project's state the checks are about to see.
#[tauri::command]
pub async fn claude_checks_begin(id: String, app: AppHandle) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = app.state::<AppState>().root()?;
        find_run(&app, &root, &id)?;
        let cs = app.state::<ClaudeState>();
        if cs.starting.load(Ordering::SeqCst) || cs.live.lock().unwrap().is_some() || super::agents::run_live_in(&app, &root) {
            return Err("A run is in progress. Its changes would be checked half-done; run the checks when it has finished.".into());
        }
        let print = baseline::fingerprint(&root, EXCLUDES, &Limits::default());
        *cs.checking.lock().unwrap() = Some((id, now_ms(), print));
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct Verified {
    run: RunRecord,
    verification: Verification,
}

/// Store the results of the checks begun with `claude_checks_begin` with
/// run `id`, write them to the audit log and say whether the run is verified.
#[tauri::command]
pub async fn claude_checks_record(id: String, results: Vec<CheckBrief>, app: AppHandle) -> CmdResult<Verified> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let root = state.root()?;
        let cs = app.state::<ClaudeState>();
        let Some((_, started_ms, fingerprint)) = cs.checking.lock().unwrap().take().filter(|(run, ..)| *run == id) else {
            return Err("These checks were not started for this run.".into());
        };
        let outcome = ChecksOutcome { started_ms, finished_ms: now_ms().max(started_ms), fingerprint, results: verify::clean(results) };
        let rec = store_checks(&cs, &root, &id, outcome.clone())?;
        let verification = verification_of(&state, &root, &rec);
        if let Err(e) = audit::append(&root, &audit::checks_record(&rec, &outcome, verification.status)) {
            eprintln!("claude: cannot write the audit record of the checks of {id}: {e}");
        }
        Ok(Verified { run: rec, verification })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Keep `outcome` with run `id` in the project's history.
fn store_checks(cs: &ClaudeState, root: &Path, id: &str, outcome: ChecksOutcome) -> CmdResult<RunRecord> {
    let _guard = cs.history.lock().unwrap();
    let mut runs = history::load(root);
    if !runs.iter().any(|r| r.id == id) {
        // Another agent's run: the outcome is kept in agent-runs.json.
        let mut agent_runs = mn_agents::history::load(root);
        let rec = agent_runs.iter_mut().find(|r| r.id == id).ok_or("That run is no longer in this project's history.")?;
        rec.checks = Some(outcome);
        let out = mn_agents::history::to_claude_record(rec);
        mn_agents::history::save(root, &agent_runs).map_err(|e| format!("cannot save the run history: {e}"))?;
        return Ok(out);
    }
    let rec = runs.iter_mut().find(|r| r.id == id).ok_or("That run is no longer in this project's history.")?;
    rec.checks = Some(outcome);
    let rec = rec.clone();
    // A run in flight is written as running by its own `persist`; `load`
    // turned it into "the app closed". Leave its entry to its owner.
    let live = cs.live.lock().unwrap().as_ref().filter(|l| l.root == root).map(|l| l.tracker.lock().unwrap().record.clone());
    if let Some(live) = live {
        history::upsert(&mut runs, live);
    }
    history::save(root, &runs).map_err(|e| format!("cannot save the run history: {e}"))?;
    Ok(rec)
}

// -------------------------------------------------------------------- review

/// Run `f` on the open project's baseline store, off the main thread.
/// `writes` is for calls that change project files: not while a run is live.
async fn with_store<T: Send + 'static>(app: AppHandle, writes: bool, f: impl FnOnce(&Path) -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = app.state::<AppState>().root()?;
        if writes && any_run_live(&app, &root) {
            return Err("A run is in progress in this project. Wait for it to finish; otherwise the rejection would be counted as that run's change.".into());
        }
        let _store = BASELINES.lock().unwrap();
        f(&root)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A run the app never saw the end of (it was closed mid-run) is closed on
/// first review: what differs from its baseline now is shown as its changes.
fn close_stale(root: &Path, id: &str, live: Option<String>) -> CmdResult<()> {
    if baseline::load_changes(root, id).is_some() {
        return Ok(());
    }
    if live.as_deref() == Some(id) {
        return Err("This run is still in progress.".into());
    }
    match baseline::unfinished(root, id) {
        Some(_) if live.is_some() => Err("This run was interrupted. Its changes can be worked out once the run in progress has finished.".into()),
        Some(b) => baseline::finish(root, &b, EXCLUDES, &Limits::default(), now_ms()).map(|_| ()),
        None => Ok(()),
    }
}

/// The files run `id` changed (added, modified, deleted, however it was
/// done), with line counts and review state.
#[tauri::command]
pub async fn claude_run_diff(id: String, app: AppHandle) -> CmdResult<RunDiff> {
    let live = app.state::<ClaudeState>().live.lock().unwrap().as_ref().map(|l| l.id.clone());
    with_store(app, false, move |root| {
        close_stale(root, &id, live)?;
        review::run_diff(root, &id)
    })
    .await
}

/// One changed file of run `id`: text before and after, and its hunks.
#[tauri::command]
pub async fn claude_run_file(id: String, path: String, app: AppHandle) -> CmdResult<FileDetail> {
    with_store(app, false, move |root| review::file_detail(root, &id, &path)).await
}

/// Put back the pre-run lines of `hunks` in `path`, or the whole file when
/// `hunks` is absent. Refused when a later edit is in the way.
#[tauri::command]
pub async fn claude_run_reject(id: String, path: String, hunks: Option<Vec<usize>>, app: AppHandle) -> CmdResult<FileDetail> {
    with_store(app, true, move |root| {
        review::reject(root, &id, &path, hunks.as_deref())?;
        review::file_detail(root, &id, &path)
    })
    .await
}

/// Reject every file of the run that can be; the rest is reported with the reason.
#[tauri::command]
pub async fn claude_run_reject_all(id: String, app: AppHandle) -> CmdResult<RejectAll> {
    with_store(app, true, move |root| review::reject_all(root, &id)).await
}

/// Mark hunks, a file (`hunks` absent) or the whole run (`path` absent) as
/// reviewed and kept, or take the mark back. Changes no project file.
#[tauri::command]
pub async fn claude_run_accept(id: String, path: Option<String>, hunks: Option<Vec<usize>>, accepted: bool, app: AppHandle) -> CmdResult<()> {
    with_store(app, false, move |root| review::accept(root, &id, path.as_deref(), hunks.as_deref(), accepted)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_asking_with_the_default_allow_list() {
        let d = tempfile::tempdir().unwrap();
        let root = Path::new("/home/u/project");
        let s = load_settings(d.path(), root);
        assert_eq!(s, Settings::default());
        assert!(s.ask && s.allow.contains(&"Bash(cargo test:*)".to_string()));
        // An empty list is a choice, not "use the defaults".
        let chosen = Settings { allow: vec![], ask: false, model: Some("sonnet".into()), ..Default::default() };
        save_settings(d.path(), root, &chosen).unwrap();
        assert_eq!(load_settings(d.path(), root), chosen);
        // Another project is unaffected.
        assert_eq!(load_settings(d.path(), Path::new("/home/u/other")), Settings::default());
    }

    #[test]
    fn a_tampered_settings_file_cannot_smuggle_flags() {
        let d = tempfile::tempdir().unwrap();
        let root = Path::new("/p");
        std::fs::create_dir_all(settings_file(d.path(), root).parent().unwrap()).unwrap();
        std::fs::write(settings_file(d.path(), root), br#"{"allow":["--dangerously-skip-permissions","Bash(npm test:*)"],"model":"--bare"}"#).unwrap();
        let s = load_settings(d.path(), root);
        assert_eq!(s.allow, ["Bash(npm test:*)"]);
        assert_eq!(s.model, None);
        assert!(s.ask);
    }

    #[test]
    fn guardrail_settings_default_safe_and_survive_a_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let root = Path::new("/p");
        // A settings file from before S6 gets the safe defaults.
        std::fs::create_dir_all(settings_file(d.path(), root).parent().unwrap()).unwrap();
        std::fs::write(settings_file(d.path(), root), br#"{"allow":[],"ask":true,"model":null}"#).unwrap();
        let s = load_settings(d.path(), root);
        assert!(s.strict_mcp && !s.auto_checks);
        assert_eq!(s.caps, Caps::default());
        let (clean, rejected) = clean_settings(Settings {
            allow: vec!["Bash(npm test:*)".into(), "--bare".into()],
            model: Some("  ".into()),
            strict_mcp: false,
            auto_checks: true,
            caps: Caps { run_usd: Some(2.0), run_turns: Some(0), day_usd: Some(-1.0), day_turns: Some(120) },
            ..Default::default()
        })
        .unwrap();
        assert_eq!(rejected, ["--bare"]);
        assert_eq!(clean.caps, Caps { run_usd: Some(2.0), run_turns: None, day_usd: None, day_turns: Some(120) });
        assert_eq!((clean.model.clone(), clean.strict_mcp, clean.auto_checks), (None, false, true));
        save_settings(d.path(), root, &clean).unwrap();
        assert_eq!(load_settings(d.path(), root), clean);
        assert!(clean_settings(Settings { model: Some("--bare".into()), ..Default::default() }).is_err());
        // Nonsense caps written into the file by hand are dropped on load.
        std::fs::write(settings_file(d.path(), root), br#"{"caps":{"run_usd":-5,"day_turns":0}}"#).unwrap();
        assert_eq!(load_settings(d.path(), root).caps, Caps::default());
    }

    #[test]
    fn teach_plugins_off_survives_a_save_from_the_ui() {
        let d = tempfile::tempdir().unwrap();
        let root = Path::new("/p");
        // What the settings form sends.
        let input: Settings = serde_json::from_str(r#"{"allow":[],"ask":true,"model":null,"strict_mcp":true,"auto_checks":false,"caps":{},"teach_plugins":false}"#).unwrap();
        let (clean, _) = clean_settings(input).unwrap();
        assert!(!clean.teach_plugins);
        save_settings(d.path(), root, &clean).unwrap();
        let view = serde_json::to_value(settings_view(d.path(), root, load_settings(d.path(), root), Vec::new())).unwrap();
        assert_eq!(view["teach_plugins"], false);
    }

    #[test]
    fn a_finished_run_is_booked_in_the_ledger_and_the_audit_log() {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let mut rec = RunRecord::new("run-1".into(), "add a chip", None, now_ms());
        rec.status = history::Status::Ok;
        (rec.turns, rec.cost_usd, rec.deny_rules, rec.strict_mcp) = (6, Some(0.19), 90, true);
        after_run(data.path(), proj.path(), &rec, Some(&["src/App.svelte".to_string()]));
        rec.id = "run-2".into();
        (rec.turns, rec.cost_usd) = (2, None);
        after_run(data.path(), proj.path(), &rec, None);
        let usage = load_ledger(data.path(), proj.path()).usage(today());
        assert_eq!((usage.runs, usage.turns), (2, 8));
        assert!((usage.usd - 0.19).abs() < 1e-9);
        // The ledger is the app's, not the project's; the audit log is the project's.
        assert!(ledger_file(data.path(), proj.path()).starts_with(data.path()));
        let log = audit::entries(&audit::read(proj.path()), 10);
        assert_eq!(log.iter().map(|e| (e.run.run.as_str(), e.run.files_total)).collect::<Vec<_>>(), [("run-2", 0), ("run-1", 1)]);
        assert_eq!((log[1].run.prompt.as_str(), log[1].run.cost_usd, log[1].run.deny_rules), ("add a chip", Some(0.19), 90));
        // With a daily cap of what was spent, the next start is refused.
        let caps = Caps { day_usd: Some(0.19), ..Default::default() };
        assert!(budget::decide_start(&caps, &usage).unwrap_err().contains("used up"));
        assert!(budget::describe(&caps, &usage).starts_with("Today: 2 runs, $0.19 of $0.19"));
    }

    #[test]
    fn checks_are_stored_with_their_run_and_decide_verified() {
        let proj = tempfile::tempdir().unwrap();
        let cs = ClaudeState::default();
        std::fs::write(proj.path().join("a.txt"), "one\n").unwrap();
        let mut rec = RunRecord::new("run-1".into(), "p", None, 1_000);
        rec.status = history::Status::Ok;
        rec.finished_ms = Some(2_000);
        persist(&cs, proj.path(), &rec);
        let print = baseline::fingerprint(proj.path(), EXCLUDES, &Limits::default());
        let brief = |status: &str| CheckBrief { id: "test".into(), label: "Tests".into(), status: status.into(), errors: 0, warnings: 0, duration_ms: 10, diagnostics: vec![], error: None };
        let outcome = ChecksOutcome { started_ms: 3_000, finished_ms: 4_000, fingerprint: print, results: vec![brief("passed")] };
        let stored = store_checks(&cs, proj.path(), "run-1", outcome.clone()).unwrap();
        assert_eq!(history::load(proj.path())[0].checks, Some(outcome.clone()));
        assert!(store_checks(&cs, proj.path(), "run-9", outcome).is_err());

        let configured = vec!["test".to_string()];
        let status = |rec: &RunRecord| {
            let now = baseline::fingerprint(proj.path(), EXCLUDES, &Limits::default());
            verify::verify(&configured, ended(rec), rec.checks.as_ref(), Some(&now)).status
        };
        assert_eq!(status(&stored), verify::Status::Verified);
        // Writing the audit record of the checks is not "the project changed".
        audit::append(proj.path(), &audit::checks_record(&stored, stored.checks.as_ref().unwrap(), verify::Status::Verified)).unwrap();
        assert_eq!(status(&stored), verify::Status::Verified);
        // An edit after the checks is.
        std::fs::write(proj.path().join("a.txt"), "two\n").unwrap();
        assert_eq!(status(&stored), verify::Status::NotVerified);
        // A run the app never saw the end of counts from its start.
        let mut stale = RunRecord::new("r".into(), "p", None, 500);
        assert_eq!(ended(&stale), None);
        stale.status = history::Status::Error;
        assert_eq!(ended(&stale), Some(500));
    }

    #[test]
    fn the_run_settings_file_holds_the_firewall_rules() {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join("notes")).unwrap();
        std::fs::write(proj.path().join("notes/diary.md"), "#encrypted\nx\n").unwrap();
        let src = firewall::Source::from_ai_config(Some(&json!({"context_boundary": {"blacklist": ["clients/"]}})));
        let fw = firewall::build(&src, &firewall::scan(proj.path(), &src, EXCLUDES), &[data.path()]);
        let path = write_run_settings(data.path(), proj.path(), &fw).unwrap();
        assert!(Path::new(&path).starts_with(data.path()) && path.ends_with(".run-settings.json"));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let deny: Vec<&str> = v["permissions"]["deny"].as_array().unwrap().iter().filter_map(|r| r.as_str()).collect();
        for want in ["Read(./**/.env*)", "Read(./**/*.pem)", "Read(./.maker/cache/**)", "Edit(./.git/**)", "Read(./**/clients/**)", "Read(./notes/diary.md)"] {
            assert!(deny.contains(&want), "{want} missing");
        }
        // The app's data folder (this file included) is itself off limits.
        assert!(deny.iter().any(|r| r.starts_with("Read(//") && r.contains(data.path().file_name().unwrap().to_str().unwrap())), "{deny:?}");
        // Provenance: the ledger, the published keys and the model engine's folder are never writable.
        for want in ["Edit(./.maker/provenance/**)", "Edit(./.maker/agents/**)"] {
            assert!(deny.contains(&want), "{want} missing");
        }
        let engine = data.path().join("engine").to_string_lossy().replace('\\', "/");
        assert!(deny.iter().any(|r| r.starts_with("Edit(//") && r.contains(engine.trim_start_matches('/'))), "{deny:?}");
        let extra = crate::provenance::claude_deny_rules(&mn_engine::integrity::protected_roots(&mn_engine::EngineDir::new(data.path().join("engine"))));
        assert_eq!(deny.len(), fw.rules + extra.len());
    }

    #[cfg(unix)]
    fn fake_claude(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("claude");
        std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    #[cfg(unix)]
    fn collector() -> (Emit, Arc<Mutex<Vec<Event>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        (Arc::new(move |ev: &Event| s.lock().unwrap().push(ev.clone())), seen)
    }

    /// The whole pipe with a stand-in for the CLI that replays a recorded run:
    /// prompt on stdin, scrubbed environment, events out, record closed.
    #[cfg(unix)]
    #[test]
    fn a_replayed_run_streams_events_and_closes_its_record() {
        let d = tempfile::tempdir().unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/mn-claude/testdata/edit.jsonl");
        std::env::set_var("CLAUDE_CODE_SESSION_ID", "outer-session");
        // Besides replaying the recording, the stand-in changes files the way
        // a shell command would: no edit tool reports any of these.
        let exe = fake_claude(
            d.path(),
            &format!(
                "cat > prompt.txt\necho \"$*\" > argv.txt\necho \"leak=[$CLAUDE_CODE_SESSION_ID]\" >&2\nprintf 'one\\nTWO\\nthree\\n' > notes.txt\nrm old.txt\nmkdir -p target && echo x > target/built\ncat '{}'",
                sample.display()
            ),
        );
        std::fs::write(d.path().join("notes.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(d.path().join("old.txt"), "kept until the run\n").unwrap();
        // The flags a guarded run gets: limits, the firewall's rules, only the app's MCP.
        let data = tempfile::tempdir().unwrap();
        let fw = firewall::build(&firewall::Source::default(), &firewall::Scan::default(), &[data.path()]);
        let rules = write_run_settings(data.path(), d.path(), &fw).unwrap();
        let argv = args::build_args(&RunOptions { allow: default_allow(), max_turns: Some(40), max_usd: Some(1.5), strict_mcp: true, settings: Some(rules.clone()), ..Default::default() }).unwrap();
        let base = baseline::begin(d.path(), "run-t", EXCLUDES, &Limits::default()).unwrap();
        assert!(base.before.files.contains_key("notes.txt") && base.before.files.contains_key("claude"));
        let (live, out, err) = launch(&exe, &argv, d.path(), "say hi", RunRecord::new("run-t".into(), "say hi", None, now_ms()), Some(base)).unwrap();
        // The recording was made in this folder; paths are compared as text.
        *live.tracker.lock().unwrap() = Tracker::new(RunRecord::new("run-t".into(), "say hi", None, now_ms()), Path::new("/tmp/mn-claude-samples/work"));
        let (emit, seen) = collector();
        let (rec, changed) = pump(&live, out, err, emit);

        assert_eq!((rec.status, rec.turns, rec.result.as_str()), (history::Status::Ok, 4, "done"));
        assert_eq!(changed.as_deref().map(<[String]>::len), Some(4));
        assert!(rec.over_budget.is_none());
        assert_eq!(rec.files, ["a.txt"]);
        assert!(rec.finished_ms.is_some() && rec.error.is_none());
        let seen = seen.lock().unwrap();
        assert!(matches!(seen.iter().find(|e| !matches!(e, Event::Stderr { .. })), Some(Event::Init { .. })));
        assert!(seen.contains(&Event::FileChanged { path: "a.txt".into() }));
        assert!(seen.contains(&Event::Stderr { text: "leak=[]".into() }), "the outer session leaked: {seen:?}");
        assert_eq!(std::fs::read_to_string(d.path().join("prompt.txt")).unwrap(), "say hi");
        let argv_seen = std::fs::read_to_string(d.path().join("argv.txt")).unwrap();
        assert_eq!(
            argv_seen.trim_end(),
            format!(
                "-p --output-format stream-json --verbose --permission-mode acceptEdits --max-turns 40 --max-budget-usd 1.50 --settings {rules} --strict-mcp-config --allowedTools Read Glob Grep LS {}",
                default_allow().join(" ")
            )
        );
        assert!(std::fs::read_to_string(&rules).unwrap().contains("Read(./**/.env*)"));

        // The run's own diff: everything that differs from the baseline, and
        // nothing from an excluded folder.
        assert_eq!(rec.changed, Some(4));
        let diff = review::run_diff(d.path(), "run-t").unwrap();
        let rows: Vec<_> = diff.files.iter().map(|f| (f.path.as_str(), f.kind, f.added, f.removed)).collect();
        use baseline::Kind::{Added, Deleted, Modified};
        assert_eq!(rows, [("argv.txt", Added, 1, 0), ("notes.txt", Modified, 1, 1), ("old.txt", Deleted, 0, 1), ("prompt.txt", Added, 1, 0)]);
        let notes = review::file_detail(d.path(), "run-t", "notes.txt").unwrap();
        assert_eq!((notes.before.as_deref(), notes.after.as_deref()), (Some("one\ntwo\nthree\n"), Some("one\nTWO\nthree\n")));
        // Rejecting puts the earlier state back, file by file.
        review::reject(d.path(), "run-t", "notes.txt", Some(&[0])).unwrap();
        review::reject(d.path(), "run-t", "old.txt", None).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("notes.txt")).unwrap(), "one\ntwo\nthree\n");
        assert_eq!(std::fs::read_to_string(d.path().join("old.txt")).unwrap(), "kept until the run\n");
        assert!(d.path().join("prompt.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_the_run_and_what_it_started() {
        let d = tempfile::tempdir().unwrap();
        let exe = fake_claude(d.path(), "cat > /dev/null\nsleep 60 &\necho $! > child.pid\nwait");
        let (live, out, err) = launch(&exe, &[], d.path(), "p", RunRecord::new("run-s".into(), "p", None, now_ms()), None).unwrap();
        let pid_file = d.path().join("child.pid");
        let started = std::time::Instant::now();
        while !std::fs::read_to_string(&pid_file).is_ok_and(|t| t.ends_with('\n')) {
            assert!(started.elapsed() < Duration::from_secs(10), "the stand-in never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        let l = live.clone();
        let worker = std::thread::spawn(move || pump(&l, out, err, collector().0).0);
        live.cancelled.store(true, Ordering::SeqCst);
        terminate(&live, false);
        let rec = worker.join().unwrap();
        assert_eq!(rec.status, history::Status::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(10), "stop did not reach the background command");
        // The command the run started is gone too (same process group).
        let child: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !Path::new(&format!("/proc/{child}")).exists() || std::fs::read_to_string(format!("/proc/{child}/stat")).is_ok_and(|s| s.contains(") Z "))
        });
        assert!(gone || !Path::new("/proc").exists(), "sleep {child} survived");
        // Stopping a finished run is harmless.
        terminate(&live, true);
    }

    /// A run that reports a cost over its limit is ended by the runner even
    /// if the process would carry on, and its record says why.
    #[cfg(unix)]
    #[test]
    fn a_run_that_reports_a_cost_over_its_limit_is_stopped() {
        let d = tempfile::tempdir().unwrap();
        let line = r#"{"type":"result","subtype":"success","is_error":false,"session_id":"s","num_turns":3,"duration_ms":10,"total_cost_usd":0.75,"result":"done"}"#;
        let exe = fake_claude(d.path(), &format!("cat > /dev/null\necho '{line}'\nsleep 60"));
        let mut record = RunRecord::new("run-b".into(), "p", None, now_ms());
        record.limits = budget::RunLimits { max_turns: None, max_usd: Some(0.5) };
        let (live, out, err) = launch(&exe, &[], d.path(), "p", record, None).unwrap();
        let started = std::time::Instant::now();
        let (emit, seen) = collector();
        let (rec, _) = pump(&live, out, err, emit);
        assert!(started.elapsed() < Duration::from_secs(20), "the run was left running");
        assert_eq!(rec.over_budget.as_deref(), Some("Stopped: the run cost $0.75 and its limit was $0.50."));
        // It did finish its answer; the note is extra, not a failure.
        assert_eq!((rec.status, rec.cost_usd), (history::Status::Ok, Some(0.75)));
        assert!(seen.lock().unwrap().contains(&Event::Notice { text: "Stopped: the run cost $0.75 and its limit was $0.50.".into() }));
    }

    #[test]
    fn lines_survive_bad_utf8_and_missing_final_newline() {
        let mut got = Vec::new();
        each_line(&b"one\r\ntw\xffo\nthree"[..], |l| got.push(l.to_string()));
        assert_eq!(got, ["one", "tw\u{fffd}o", "three"]);
    }
}
