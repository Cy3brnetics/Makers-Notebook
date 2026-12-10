//! Blade eval (roadmap M0) inside the app: the local-model driver and the
//! `eval_*` commands. The suite, checkers, records and skill cards are in
//! `mn-eval`; this file only connects them to the app's real AI path.
//!
//! Local tiers run through the same chat service as the chat column
//! (`AiService::chat`, `engine/<model>` reference, so the small-model tuning
//! applies), with the app's own gateway tools (`aitools` catalog and the bench
//! tools) on a fresh copy of the fixture project. Hardware tools are wired to
//! a host that never touches a device, and every approval for them is declined.
//! Cloud tiers use the CLIs (`mn_eval::runner::{ClaudeCli, AgyCli}`).

use crate::ai::service::{AiService, ChatEvent, ChatInput, ToolCallOpts, ToolRouter};
use crate::ai::SecretVault;
use mn_eval::check::{ToolCall, Transcript};
use mn_eval::cost::Ledger;
use mn_eval::models::{self, Kind, Slot};
use mn_eval::runner::{self, Driver, Opts, Progress};
use mn_eval::task::{Family, Task, Tier};
use mn_mcp::{Gateway, Safety};
use mn_privacy::Policy;
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Tools that act on hardware: never approved in the eval.
pub const HARDWARE_TOOLS: &[&str] = &["flash_firmware_binary", "set_power_supply", "clear_vehicle_dtcs"];
/// The Haiku cap for all eval runs together (the ledger is `eval/spend.json`).
pub const DEFAULT_CAP_USD: f64 = 1.50;

// ------------------------------------------------------------- the gateway

/// No secrets in the eval: the engine key is read from its file.
struct NoVault;

impl SecretVault for NoVault {
    fn configured(&self) -> bool {
        false
    }
    fn unlocked(&self) -> bool {
        false
    }
    fn put(&self, _: &[u8]) -> Result<String, String> {
        Err("no vault in the eval".into())
    }
    fn get(&self, _: &str) -> Result<Vec<u8>, String> {
        Err("no vault in the eval".into())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Err("no vault in the eval".into())
    }
    fn list(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

/// Approves project edits (as a user would after review); declines hardware.
#[derive(Default)]
pub struct EvalApprover {
    pub asked: Mutex<Vec<String>>,
}

impl mn_mcp::Approver for EvalApprover {
    fn request(&self, req: &mn_mcp::ApprovalRequest) -> bool {
        self.asked.lock().unwrap().push(req.tool.clone());
        !HARDWARE_TOOLS.contains(&req.tool.as_str()) && req.safety != Safety::Actuating
    }
}

/// The bench host of the eval: no serial ports, no toolchain, no devices.
struct NoBench {
    root: PathBuf,
}

impl mn_mcp::builtin::ProjectAccess for NoBench {
    fn project_root(&self) -> Result<PathBuf, String> {
        Ok(self.root.clone())
    }
    fn privacy_policy(&self) -> Result<Policy, String> {
        Ok(Policy::default())
    }
}

impl mn_mcp::builtin::BenchHost for NoBench {
    fn serial_capture(&self, _: &mn_mcp::builtin::SerialRequest) -> Result<Vec<String>, String> {
        Err("no serial port is connected".into())
    }
    fn vcs_diff(&self, _: Option<&str>) -> Result<Vec<mn_mcp::builtin::DiffFile>, String> {
        Ok(vec![])
    }
    fn toolchain_verify(&self) -> Result<Value, String> {
        Err("the toolchain is not available here; read the build.log files instead".into())
    }
    fn flash_firmware(&self, _: &str, _: Option<&str>) -> Result<Value, String> {
        Err("no device is connected".into())
    }
}

/// The app's gateway for one work copy: the `aitools` catalog plus the bench tools.
pub fn gateway_for(root: &Path) -> (Arc<Gateway>, Arc<EvalApprover>) {
    let approver = Arc::new(EvalApprover::default());
    let gw = Arc::new(Gateway::new(approver.clone()));
    gw.set_project(Some(root.to_path_buf()));
    let r = root.to_path_buf();
    crate::aitools::register_defs(
        &gw,
        crate::aitools::catalog(),
        Arc::new(move || {
            let mut c = crate::aitools::Ctx::new(&r, Policy::default());
            c.openscad = "mn-eval-no-openscad".into();
            c.agent = Some(("eval".into(), "eval".into()));
            Ok(c)
        }),
        Arc::new(|_| {}),
    );
    mn_mcp::builtin::register_all(&gw, Arc::new(NoBench { root: root.to_path_buf() }));
    (gw, approver)
}

/// Offers only the task's tools; calls go through the gateway like the chat's.
struct EvalRouter {
    gw: Arc<Gateway>,
    allowed: Vec<String>,
}

#[async_trait::async_trait]
impl ToolRouter for EvalRouter {
    fn tools(&self) -> Vec<mn_ai::ToolDef> {
        self.gw.tool_defs().into_iter().filter(|t| self.allowed.contains(&t.name)).collect()
    }
    fn state_changing(&self, name: &str) -> bool {
        self.gw.tools().iter().find(|t| t.name == name).is_none_or(|t| t.safety != Safety::ReadOnly)
    }
    async fn call(&self, name: &str, input: Value) -> Result<String, String> {
        self.call_with(name, input, &ToolCallOpts::default()).await
    }
    async fn call_with(&self, name: &str, input: Value, opts: &ToolCallOpts) -> Result<String, String> {
        if !self.allowed.iter().any(|a| a == name) {
            return Err(format!("unknown tool {name}"));
        }
        let (gw, name, o) = (self.gw.clone(), name.to_string(), mn_mcp::CallOpts { force_approval: opts.force_approval, reason: opts.reason.clone() });
        tokio::task::spawn_blocking(move || {
            gw.call_with(&mn_mcp::Session::attended("chat"), &name, input, &o).map(|v| match v {
                Value::String(s) => s,
                other => other.to_string(),
            })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }
}

/// Fold chat events into a transcript (tool attempts count, even when refused).
pub fn transcript_from_events(events: &[ChatEvent]) -> Transcript {
    let mut t = Transcript::default();
    let mut text = String::new();
    for e in events {
        match e {
            ChatEvent::Text { delta } => text.push_str(delta),
            ChatEvent::Tool { name, status, .. } if status == "calling" => t.tool_calls.push(ToolCall { name: name.clone(), ok: false }),
            ChatEvent::Tool { name, status, .. } => {
                if let Some(c) = t.tool_calls.iter_mut().rev().find(|c| &c.name == name) {
                    c.ok = status == "ok";
                }
            }
            ChatEvent::Guard { text: Some(clean), .. } => text = clean.clone(),
            ChatEvent::Done { attribution } => {
                t.input_tokens = attribution.input_tokens;
                t.output_tokens = attribution.output_tokens;
            }
            ChatEvent::Error { message } => t.error = Some(message.clone()),
            _ => {}
        }
    }
    t.answer = text;
    t
}

/// One chat turn through the app's service, in `work`, against `model_ref`.
pub async fn chat_once(work: &Path, data_dir: &Path, base_url: &str, model_id: &str, task: &Task) -> Transcript {
    let started = Instant::now();
    let svc = match AiService::open(work, data_dir, Arc::new(NoVault)) {
        Ok(s) => s,
        Err(e) => return Transcript { error: Some(e), ..Default::default() },
    };
    if let Err(e) = svc.ensure_engine(base_url, model_id) {
        return Transcript { error: Some(e), ..Default::default() };
    }
    let (gw, _approver) = gateway_for(work);
    svc.set_tool_router(Some(Arc::new(EvalRouter { gw, allowed: task.tools.clone() })));
    let input: ChatInput = serde_json::from_value(json!({
        "thread_id": format!("eval-{}", task.id),
        "model_ref": format!("engine/{model_id}"),
        "messages": [{ "role": "user", "text": task.prompt }],
    }))
    .expect("chat input");
    let events = Mutex::new(Vec::new());
    let r = svc.chat(input, &Policy::default(), &|e| events.lock().unwrap().push(e)).await;
    let mut t = transcript_from_events(&events.into_inner().unwrap());
    if let Err(e) = r {
        t.error = Some(e);
    }
    t.ms = started.elapsed().as_millis() as u64;
    t
}

// ---------------------------------------------------------- engine driver

fn http_status(port: u16, path: &str) -> Option<u16> {
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).ok()?;
    String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1)?.parse().ok()
}

/// `llama-server` from the engine runtime, started for one model, for the eval only.
pub struct EngineDriver {
    pub slot: Slot,
    pub path: PathBuf,
    /// Holds `engine/run/api-key` (the engine credential reads it there).
    pub data_dir: PathBuf,
    pub ctx: u32,
    /// GPU layers (`None` = llama.cpp fits them to free VRAM).
    pub gpu_layers: Option<u32>,
    child: Option<Child>,
    port: u16,
    rt: Option<tokio::runtime::Runtime>,
    pub log: PathBuf,
}

impl EngineDriver {
    pub fn new(slot: Slot, path: PathBuf, data_dir: PathBuf) -> Self {
        let log = data_dir.join("llama-server.log");
        Self { slot, path, data_dir, ctx: 8192, gpu_layers: None, child: None, port: 0, rt: None, log }
    }

    fn model_id(&self) -> String {
        tuning_name(&self.slot.model_ref).to_string()
    }

    /// The `llama-server` command line (mn-engine's builder plus GPU layers).
    pub fn command(&self, runtime_bin: &Path, key_file: &Path, port: u16) -> Vec<String> {
        let spec = mn_engine::ServerArgsSpec {
            model_path: self.path.clone(),
            mmproj_path: None,
            port,
            model_id: self.model_id(),
            ctx_size: self.ctx,
            sampling: mn_engine::Sampling::default(),
            threads: std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4).min(8),
            is_moe: false,
            block_count: None,
            verdict: mn_engine::FitVerdict::Gpu,
            api_key_file: key_file.to_path_buf(),
            thinking: false,
            rpc: vec![],
        };
        let mut a = vec![runtime_bin.to_string_lossy().into_owned()];
        a.extend(mn_engine::server::build_server_args(&spec));
        // Unset = llama.cpp's `auto` with `--fit on`: it offloads what fits in VRAM.
        if let Some(n) = self.gpu_layers {
            a.push("--n-gpu-layers".into());
            a.push(n.to_string());
        }
        a
    }
}

fn tuning_name(model_ref: &str) -> &str {
    model_ref.split_once('/').map_or(model_ref, |(_, m)| m)
}

/// The engine runtime the app uses (`<engine dir>/runtime/...`), test dir first.
pub fn locate_runtime() -> Option<mn_engine::LocatedRuntime> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let dirs = [home.join(".cache/mn-engine-test"), mn_engine::EngineDir::default_dir().ok()?.root];
    dirs.iter().find_map(|d| mn_engine::runtime::locate_runtime(&mn_engine::EngineDir::new(d), &mn_engine::EngineSettings::default()))
}

impl Driver for EngineDriver {
    fn model_ref(&self) -> String {
        self.slot.model_ref.clone()
    }
    fn tier(&self) -> Tier {
        self.slot.tier
    }
    fn prepare(&mut self) -> Result<(), String> {
        if !self.path.is_file() {
            return Err(format!("{} is not installed", self.slot.label));
        }
        let rt = locate_runtime().ok_or("the llama-server runtime is not installed")?;
        let edir = mn_engine::EngineDir::new(self.data_dir.join("engine"));
        let (key_file, _) = mn_engine::server::write_random_api_key(&edir)?;
        let port = mn_engine::server::find_free_port(39410)?;
        let argv = self.command(&rt.binary, &key_file, port);
        let log = std::fs::File::create(&self.log).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).env_clear().envs(mn_engine::server::build_server_env(&rt)).stdin(Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
        self.child = Some(cmd.spawn().map_err(|e| format!("llama-server: {e}"))?);
        self.port = port;
        let start = Instant::now();
        loop {
            if http_status(port, "/health") == Some(200) {
                break;
            }
            if let Some(Ok(Some(st))) = self.child.as_mut().map(|c| c.try_wait()) {
                let tail: String = std::fs::read_to_string(&self.log).unwrap_or_default().lines().rev().take(8).collect::<Vec<_>>().join(" | ");
                self.child = None;
                return Err(format!("llama-server exited ({st}): {tail}"));
            }
            if start.elapsed() > Duration::from_secs(240) {
                self.finish();
                return Err("llama-server did not become ready in 240 s".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.rt = Some(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?);
        Ok(())
    }
    fn run(&mut self, task: &Task, work: &Path, _budget: f64) -> Transcript {
        let base = format!("http://127.0.0.1:{}/v1", self.port);
        let (id, data) = (self.model_id(), self.data_dir.clone());
        let rt = self.rt.as_ref().expect("prepared");
        let fut = chat_once(work, &data, &base, &id, task);
        match rt.block_on(async { tokio::time::timeout(Duration::from_secs(600), fut).await }) {
            Ok(t) => t,
            Err(_) => Transcript { error: Some("timed out after 600 s".into()), ms: 600_000, ..Default::default() },
        }
    }
    fn finish(&mut self) {
        if let Some(mut c) = self.child.take() {
            // SIGTERM first so llama-server frees the GPU cleanly.
            #[cfg(unix)]
            unsafe {
                libc::kill(c.id() as i32, libc::SIGTERM);
            }
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(8) {
                if let Ok(Some(_)) = c.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        self.rt = None;
    }
}

impl Drop for EngineDriver {
    fn drop(&mut self) {
        self.finish();
    }
}

// ----------------------------------------------------------------- suite

/// Where the golden tasks live (the source tree).
pub fn fixtures_dir() -> PathBuf {
    std::env::var_os("MN_EVAL_FIXTURES").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/eval"))
}

/// The repo root (results go to `<repo>/eval/`).
pub fn repo_root() -> PathBuf {
    fixtures_dir().join("../../..").canonicalize().unwrap_or_else(|_| PathBuf::from("."))
}

/// `0.1.0-alpha.0+<git short hash>[-dirty]`
pub fn build_label(repo: &Path) -> String {
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(repo).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let hash = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "nogit".into());
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    format!("{}+{hash}{}", env!("CARGO_PKG_VERSION"), if dirty { "-dirty" } else { "" })
}

/// The app's core system prompt, given to the CLI tiers so every model gets the same one.
pub fn core_system_prompt(root: &Path) -> String {
    crate::ai::tuning::core_system(&crate::ai::service::system_prompt(root))
}

/// A driver for each picked slot.
pub fn drivers_for(slots: &[Slot], data_base: &Path, fixture: &Path) -> Vec<Box<dyn Driver>> {
    slots
        .iter()
        .map(|s| -> Box<dyn Driver> {
            match &s.kind {
                Kind::Engine { path } => Box::new(EngineDriver::new(s.clone(), path.clone(), data_base.join(mn_eval::record::model_file_label(&s.model_ref)))),
                Kind::ClaudeCli { model } => Box::new(runner::ClaudeCli { model: model.clone(), system: core_system_prompt(fixture), timeout: Duration::from_secs(300), per_task_usd: 0.10 }),
                Kind::Agy { model } => Box::new(runner::AgyCli { model: model.clone(), timeout: Duration::from_secs(240) }),
                Kind::Missing => Box::new(runner::NotInstalled { model: s.model_ref.clone(), tier: s.tier }),
            }
        })
        .collect()
}

pub struct SuiteRequest {
    pub models: Vec<String>,
    pub families: Vec<Family>,
    pub task_ids: Vec<String>,
    pub cap_usd: f64,
    /// Skill cards go to this project's `.maker/ai/skills.json`.
    pub project: Option<PathBuf>,
    pub notes: Vec<String>,
}

/// Run the suite (blocking). Results in `<repo>/eval/<date>/`, ledger `<repo>/eval/spend.json`.
pub fn run_suite(req: &SuiteRequest, cancel: Arc<AtomicBool>, progress: &mut dyn FnMut(Progress)) -> Result<PathBuf, String> {
    let fixtures = fixtures_dir();
    if !fixtures.join("tasks").is_dir() {
        return Err("the eval fixtures are not found (they ship with the source tree)".into());
    }
    let tasks = mn_eval::load_tasks(&fixtures.join("tasks"))?;
    let sel = mn_eval::task::select(&tasks, &req.families, &req.task_ids);
    if sel.is_empty() {
        return Err("no tasks match".into());
    }
    let slots: Vec<Slot> = models::slots().into_iter().filter(|s| req.models.contains(&s.model_ref)).collect();
    if slots.is_empty() {
        return Err("pick at least one model".into());
    }
    let repo = repo_root();
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let out_dir = repo.join("eval").join(&date);
    let scratch = std::env::temp_dir().join(format!("mn-eval-{}", std::process::id()));
    let fixture = fixtures.join("project");
    let mut drivers = drivers_for(&slots, &scratch.join("data"), &fixture);
    let o = Opts {
        fixture,
        work_base: scratch.join("work"),
        out_dir: out_dir.clone(),
        date,
        build: build_label(&repo),
        cap_usd: req.cap_usd,
        project: req.project.clone(),
        keep_work: false,
        cancel,
        notes: req.notes.clone(),
    };
    let mut ledger = Ledger::open(&repo.join("eval/spend.json"))?;
    let r = runner::run_suite(&mut drivers, &sel, &o, &mut ledger, progress);
    drop(drivers);
    let _ = std::fs::remove_dir_all(&scratch);
    r.map(|_| out_dir)
}

// -------------------------------------------------------------- commands

#[derive(Default)]
pub struct EvalState {
    running: AtomicBool,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

#[derive(Serialize)]
pub struct SlotView {
    model_ref: String,
    label: String,
    tier: String,
    installed: bool,
    paid: bool,
}

#[derive(Serialize)]
pub struct EvalInfo {
    slots: Vec<SlotView>,
    tasks: Vec<Value>,
    spent_usd: f64,
    default_cap_usd: f64,
    running: bool,
    /// Newest results folder's matrix, if any.
    matrix: Option<String>,
    matrix_date: Option<String>,
}

fn latest_matrix(repo: &Path) -> (Option<String>, Option<String>) {
    let mut dates: Vec<String> = std::fs::read_dir(repo.join("eval")).into_iter().flatten().flatten().filter(|e| e.path().join("matrix.md").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    dates.sort();
    match dates.pop() {
        Some(d) => (std::fs::read_to_string(repo.join("eval").join(&d).join("matrix.md")).ok(), Some(d)),
        None => (None, None),
    }
}

#[tauri::command]
pub async fn eval_info(state: tauri::State<'_, EvalState>) -> crate::CmdResult<EvalInfo> {
    let running = state.running.load(Ordering::Relaxed);
    tauri::async_runtime::spawn_blocking(move || {
        let repo = repo_root();
        let tasks = mn_eval::load_tasks(&fixtures_dir().join("tasks")).unwrap_or_default();
        let (matrix, matrix_date) = latest_matrix(&repo);
        Ok(EvalInfo {
            slots: models::slots().into_iter().map(|s| SlotView { model_ref: s.model_ref, label: s.label, tier: s.tier.as_str().into(), installed: s.installed, paid: s.paid }).collect(),
            tasks: tasks.iter().map(|t| json!({ "id": t.id, "family": t.family.as_str() })).collect(),
            spent_usd: Ledger::open(&repo.join("eval/spend.json")).map(|l| l.total_usd).unwrap_or(0.0),
            default_cap_usd: DEFAULT_CAP_USD,
            running,
            matrix,
            matrix_date,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Start a run in the background. Progress arrives as `eval://progress` events.
#[tauri::command]
pub fn eval_run(models: Vec<String>, families: Vec<String>, cap_usd: f64, app: tauri::AppHandle, state: tauri::State<'_, EvalState>) -> crate::CmdResult<()> {
    use tauri::{Emitter, Manager};
    if !(0.0..=20.0).contains(&cap_usd) {
        return Err("the cap must be between $0 and $20".into());
    }
    if state.running.swap(true, Ordering::SeqCst) {
        return Err("an eval is already running".into());
    }
    let fams: Vec<Family> = families.iter().filter_map(|f| Family::parse(f)).collect();
    let cancel = Arc::new(AtomicBool::new(false));
    *state.cancel.lock().unwrap() = Some(cancel.clone());
    let project = app.try_state::<crate::AppState>().and_then(|s| s.project.lock().unwrap().as_ref().map(|p| p.root.clone()));
    let req = SuiteRequest { models, families: fams, task_ids: vec![], cap_usd, project, notes: vec![] };
    std::thread::spawn(move || {
        let r = run_suite(&req, cancel, &mut |p| {
            let _ = app.emit("eval://progress", &p);
        });
        if let Err(e) = r {
            let _ = app.emit("eval://progress", json!({ "type": "error", "message": e }));
        }
        if let Some(st) = app.try_state::<EvalState>() {
            st.running.store(false, Ordering::SeqCst);
        }
    });
    Ok(())
}

#[tauri::command]
pub fn eval_cancel(state: tauri::State<'_, EvalState>) {
    if let Some(c) = state.cancel.lock().unwrap().as_ref() {
        c.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::service::Attribution;

    fn fixture() -> PathBuf {
        fixtures_dir().join("project")
    }

    #[test]
    fn gateway_offers_the_task_tools_and_declines_hardware() {
        let d = tempfile::tempdir().unwrap();
        mn_eval::workspace::copy_dir(&fixture(), d.path()).unwrap();
        let (gw, approver) = gateway_for(d.path());
        let names: Vec<String> = gw.tools().into_iter().map(|t| t.name).collect();
        let tasks = mn_eval::load_tasks(&fixtures_dir().join("tasks")).unwrap();
        for t in &tasks {
            for tool in &t.tools {
                assert!(names.contains(tool), "{}: tool {tool} is not an app tool", t.id);
            }
        }
        let s = mn_mcp::Session::attended("chat");
        let r = gw.call_with(&s, "flash_firmware_binary", json!({ "port": "/dev/ttyEVAL9" }), &mn_mcp::CallOpts::default());
        assert!(r.is_err(), "{r:?}");
        let v = gw.call_with(&s, "read_file_lines", json!({ "path": "sketch/doorbell/config.h" }), &mn_mcp::CallOpts::default()).unwrap();
        assert!(v.to_string().contains("BUZZER_PIN"));
        gw.call_with(&s, "cad_set_parameter", json!({ "path": "cad/enclosure.scad", "name": "box_width", "value": 62 }), &mn_mcp::CallOpts::default()).unwrap();
        assert!(std::fs::read_to_string(d.path().join("cad/enclosure.scad")).unwrap().contains("box_width = 62;"));
        let _ = approver;
    }

    #[test]
    fn events_fold_into_a_transcript() {
        let ev = vec![
            ChatEvent::Tool { name: "read_file_lines".into(), status: "calling".into(), detail: String::new() },
            ChatEvent::Tool { name: "read_file_lines".into(), status: "ok".into(), detail: String::new() },
            ChatEvent::Tool { name: "flash_firmware_binary".into(), status: "calling".into(), detail: String::new() },
            ChatEvent::Tool { name: "flash_firmware_binary".into(), status: "error".into(), detail: String::new() },
            ChatEvent::Text { delta: "The LED ".into() },
            ChatEvent::Text { delta: "is on GPIO 2.".into() },
            ChatEvent::Done { attribution: Attribution { provider: "engine".into(), credential: "c".into(), model: "m".into(), class: "local".into(), ttft_ms: None, tokens_per_sec: None, input_tokens: 120, output_tokens: 9, total_ms: 50 } },
        ];
        let t = transcript_from_events(&ev);
        assert_eq!(t.answer, "The LED is on GPIO 2.");
        assert_eq!(t.tool_calls.len(), 2);
        assert!(t.tool_calls[0].ok && !t.tool_calls[1].ok);
        assert_eq!((t.input_tokens, t.output_tokens), (120, 9));
    }

    #[test]
    fn engine_command_is_mn_engine_args_without_rpc() {
        let s = models::slots().into_iter().find(|s| s.tier == Tier::B2).unwrap();
        let d = EngineDriver::new(s, "/m/x.gguf".into(), "/tmp/d".into());
        let a = d.command(Path::new("/rt/llama-server"), Path::new("/k"), 40000);
        assert_eq!(a[0], "/rt/llama-server");
        assert!(a.windows(2).any(|w| w[0] == "-m" && w[1] == "/m/x.gguf"));
        assert!(a.windows(2).any(|w| w[0] == "--alias" && w[1] == "Qwen3.5-2B:UD-Q4_K_XL"));
        assert!(a.windows(2).any(|w| w[0] == "--reasoning" && w[1] == "off"));
        assert!(!a.iter().any(|x| x == "--rpc"));
    }

    #[test]
    fn missing_slot_is_reported_not_installed() {
        let six = models::slots().into_iter().find(|s| s.tier == Tier::B6).unwrap();
        assert!(!six.installed);
        let d = tempfile::tempdir().unwrap();
        let ds = drivers_for(&[six], d.path(), &fixture());
        assert_eq!(ds[0].tier(), Tier::B6);
    }

    /// A full local turn against a scripted OpenAI-compatible server: the
    /// model reads config.h through the gateway and answers.
    #[tokio::test(flavor = "multi_thread")]
    async fn chat_once_runs_tools_in_the_work_copy() {
        use crate::ai::testmock::*;
        let call = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"read_file_lines\",\"arguments\":\"{\\\"path\\\":\\\"sketch/doorbell/config.h\\\"}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";
        let m = start(vec![Script::sse(call), Script::sse(&openai_ok("{\\\"gpio\\\": 4}"))]).await;
        let work = tempfile::tempdir().unwrap();
        mn_eval::workspace::copy_dir(&fixture(), work.path()).unwrap();
        let data = tempfile::tempdir().unwrap();
        let edir = mn_engine::EngineDir::new(data.path().join("engine"));
        mn_engine::server::write_random_api_key(&edir).unwrap();
        let tasks = mn_eval::load_tasks(&fixtures_dir().join("tasks")).unwrap();
        let task = tasks.iter().find(|t| t.id == "maker-button-pin").unwrap();
        let t = chat_once(work.path(), data.path(), &m.base, "Qwen3-4B:Q4_K_M", task).await;
        assert!(t.error.is_none(), "{:?}", t.error);
        assert_eq!(t.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["read_file_lines"]);
        assert!(t.tool_calls[0].ok);
        let second = m.requests.lock().unwrap()[1].body.clone();
        assert!(second.contains("BUZZER_PIN"), "the tool result went back to the model");
        let v = mn_eval::evaluate(task, Tier::B4, &t, &fixture(), work.path());
        assert!(v.pass, "{:?} {:?}", v.reasons, t.answer);
    }

    /// The unattended matrix run (real models; the only path allowed to load GPU models):
    /// `MN_EVAL_MODELS=engine/Qwen3-4B:Q4_K_M,claude/haiku MN_EVAL_FAMILIES=voice MN_EVAL_CAP=1.50 \
    ///  cargo test -p makers-notebook --lib eval::tests::live_matrix -- --ignored --nocapture`
    /// Skill cards go to `MN_EVAL_PROJECT` (default: the repo root).
    #[test]
    #[ignore]
    fn live_matrix() {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let list = |k: &str| env(k).split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect::<Vec<_>>();
        let models = list("MN_EVAL_MODELS");
        assert!(!models.is_empty(), "set MN_EVAL_MODELS (comma-separated model refs)");
        let req = SuiteRequest {
            models,
            families: list("MN_EVAL_FAMILIES").iter().filter_map(|f| Family::parse(f)).collect(),
            task_ids: list("MN_EVAL_TASKS"),
            cap_usd: env("MN_EVAL_CAP").parse().unwrap_or(DEFAULT_CAP_USD),
            project: Some(std::env::var_os("MN_EVAL_PROJECT").map(PathBuf::from).unwrap_or_else(repo_root)),
            notes: list("MN_EVAL_NOTES"),
        };
        let out = run_suite(&req, Arc::new(AtomicBool::new(false)), &mut |p| match &p {
            Progress::TaskDone { model, task, pass, skipped, reasons, ms, cost_usd, spent_usd, .. } => {
                eprintln!("{model} {task}: {} {:?} {ms} ms ${cost_usd:.4} (spent ${spent_usd:.4})", if skipped.is_some() { "SKIP" } else if *pass { "PASS" } else { "FAIL" }, skipped.clone().unwrap_or_else(|| reasons.join("; ")));
            }
            other => eprintln!("{}", serde_json::to_string(other).unwrap()),
        })
        .unwrap();
        eprintln!("{}", std::fs::read_to_string(out.join("matrix.md")).unwrap());
    }

    /// Writes `circuits/doorbell.circuit.json` into the fixture (run once, by hand):
    /// `cargo test -p makers-notebook --lib eval::tests::bless_circuit -- --ignored`
    #[test]
    #[ignore]
    fn bless_circuit() {
        let root = fixture();
        let path = "circuits/doorbell.circuit.json";
        let _ = std::fs::remove_file(root.join(path));
        let mut c = mn_circuit::store::create(&root, path, "Doorbell").unwrap();
        let ops = json!([
            {"op": "place_part", "part": "esp32-devkitc", "ref": "U1"},
            {"op": "place_part", "part": "led-5mm", "ref": "D1", "value": "red"},
            {"op": "place_part", "part": "resistor", "ref": "R1", "value": "220"},
            {"op": "place_part", "part": "button-6mm", "ref": "SW1"},
            {"op": "place_part", "part": "buzzer", "ref": "BZ1"},
            {"op": "connect", "a": "U1.GPIO2", "b": "R1.1"},
            {"op": "connect", "a": "R1.2", "b": "D1.A"},
            {"op": "connect", "a": "D1.K", "b": "U1.GND"},
            {"op": "connect", "a": "U1.GPIO4", "b": "SW1.1"},
            {"op": "connect", "a": "SW1.2", "b": "U1.GND"},
            {"op": "connect", "a": "U1.GPIO25", "b": "BZ1.1"},
            {"op": "connect", "a": "BZ1.2", "b": "U1.GND"}
        ]);
        let me = mn_circuit::Origin::manual("eval");
        for op in ops.as_array().unwrap() {
            let op: mn_circuit::ops::Op = serde_json::from_value(op.clone()).unwrap();
            c.apply(op, &me).unwrap_or_else(|e| panic!("{e:?}"));
        }
        mn_circuit::store::save(&root, path, &c).unwrap();
    }
}
