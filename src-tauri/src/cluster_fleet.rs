//! Spawn-only SSH gate and the fleet scheduler (crates/mn-cluster/SPAWN.md,
//! `mn_cluster::fleet`). A child module of `cluster`, so it reuses the SSH
//! session, tunnel and audit helpers there.
//!
//! - Gate install/remove: plans built by `mn_cluster::spawn`, shown to the
//!   user (`cluster_gate_plan`), run over the normal SSH session in the
//!   order uploads → `before_commands` edits → commands → `after_commands`
//!   edits (each edit: read, `FileOp::apply`, atomic write, `chmod` via exec).
//! - Spawn: the dedicated `mn-spawn` vault key (never a login key), the
//!   node's `SpawnPolicy` (`<app data>/cluster/spawn-policy.json`), user
//!   approval when the policy asks, `exec(req.wire())`, `parse_gate_output`,
//!   a local port forward over the spawn session, and the worker registered
//!   as an AI provider whose token lives in memory only. Every gate call is
//!   audited; tokens never are.
//! - Fleet: one `Fleet` (this machine + nodes) fed by the 15 s poll; user
//!   commands and presets return actions that are carried out here;
//!   `fleet/<model>` chat references are routed through `dispatch`.

use super::*;
use mn_cluster::fleet::{self, Action, Decision, Fleet, FleetPrefs, FleetView, HostState, HostStatus, Job, JobOutcome, ModelFit, Preset, UserCmd, WorkerStatus, LOCAL_HOST_ID};
use mn_cluster::plan::{EditPhase, FileEdit};
use mn_cluster::spawn::{self as gate, ActiveWorker, GateInstallOptions, GateReply, GateRequest, SpawnPolicy};

// ------------------------------------------------------------ plan runner

/// What running a plan needs from the remote side (SSH in the app, a fake in tests).
#[async_trait::async_trait]
pub trait PlanExec: Send + Sync {
    async fn upload(&self, source: &str, dest: &str) -> Result<(), String>;
    async fn read(&self, path: &str) -> Result<Option<String>, String>;
    async fn write(&self, path: &str, content: &str) -> Result<(), String>;
    /// `(exit code, stdout, stderr)`.
    async fn exec(&self, cmd: &str) -> Result<(Option<u32>, String, String), String>;
}

async fn run_checked(x: &dyn PlanExec, cmd: &str, done: &mut Vec<String>) -> Result<(), String> {
    let (code, out, err) = x.exec(cmd).await?;
    done.push(cmd.to_string());
    if code.unwrap_or(1) != 0 {
        let detail = if err.trim().is_empty() { out.trim().to_string() } else { err.trim().to_string() };
        return Err(format!("remote command `{cmd}` failed (exit {code:?}): {}", detail.chars().take(300).collect::<String>()));
    }
    Ok(())
}

async fn apply_edit(x: &dyn PlanExec, e: &FileEdit, done: &mut Vec<String>) -> Result<(), String> {
    let existing = x.read(&e.path).await?;
    let content = e.op.apply(existing.as_deref()).map_err(err)?;
    x.write(&e.path, &content).await?;
    done.push(format!("write {}", e.path));
    run_checked(x, &format!("chmod {:o} {}", e.mode, e.path), done).await
}

/// Run a plan in its documented order; stops at the first failure.
/// Returns what ran (for the audit log).
pub async fn execute_plan(x: &dyn PlanExec, plan: &Plan) -> Result<Vec<String>, (Vec<String>, String)> {
    let mut done = Vec::new();
    let r: Result<(), String> = async {
        for u in &plan.uploads {
            x.upload(&u.source, &u.dest).await?;
            done.push(format!("upload {} -> {}", u.source, u.dest));
            run_checked(x, &format!("chmod {:o} {}", u.mode, u.dest), &mut done).await?;
        }
        for e in plan.edits.iter().filter(|e| e.phase == EditPhase::BeforeCommands) {
            apply_edit(x, e, &mut done).await?;
        }
        for c in &plan.commands {
            run_checked(x, c, &mut done).await?;
        }
        for e in plan.edits.iter().filter(|e| e.phase == EditPhase::AfterCommands) {
            apply_edit(x, e, &mut done).await?;
        }
        Ok(())
    }
    .await;
    match r {
        Ok(()) => Ok(done),
        Err(e) => Err((done, e)),
    }
}

struct SshExec(Arc<Client>);

#[async_trait::async_trait]
impl PlanExec for SshExec {
    async fn upload(&self, source: &str, dest: &str) -> Result<(), String> {
        let local = match source {
            "mn-engine" => locate_local_mn_engine_binary()?,
            other => return Err(format!("unknown upload source '{other}'")),
        };
        let sftp = self.0.sftp().await.map_err(err)?;
        let part = format!("{dest}.part");
        let failed: Mutex<Option<String>> = Mutex::new(None);
        sftp.run_queue(&[TransferJob::Upload { local, remote: part.clone() }], Conflict::Overwrite, |ev| {
            if let TransferEvent::Failed { error, .. } = ev {
                *failed.lock().unwrap() = Some(error);
            }
        })
        .await;
        if let Some(e) = failed.into_inner().unwrap() {
            return Err(format!("upload of {source} failed: {e}"));
        }
        sftp.rename(&part, dest).await.map_err(err)
    }
    async fn read(&self, path: &str) -> Result<Option<String>, String> {
        let sftp = self.0.sftp().await.map_err(err)?;
        if !sftp.exists(path).await.map_err(err)? {
            return Ok(None);
        }
        let bytes = sftp.read(path, 1024 * 1024).await.map_err(err)?;
        String::from_utf8(bytes).map(Some).map_err(|_| format!("{path} is not text"))
    }
    async fn write(&self, path: &str, content: &str) -> Result<(), String> {
        let sftp = self.0.sftp().await.map_err(err)?;
        sftp.write_atomic(path, content.as_bytes()).await.map_err(err)
    }
    async fn exec(&self, cmd: &str) -> Result<(Option<u32>, String, String), String> {
        let o = self.0.exec(cmd).await.map_err(err)?;
        Ok((o.code, o.stdout, o.stderr))
    }
}

// ------------------------------------------------------------ state

/// A worker started through a gate.
#[derive(Debug, Clone, Serialize)]
pub struct SpawnedWorker {
    pub node_id: String,
    pub worker: String,
    pub model: String,
    pub ctx: u32,
    /// Port on the node.
    pub port: u16,
    pub local_port: Option<u16>,
    pub base_url: String,
    pub provider_id: String,
    pub expires_ms: u64,
    pub started_ms: u64,
}

/// What `cluster_spawn` returns: the reply without the token.
#[derive(Debug, Clone, Serialize)]
pub struct SpawnView {
    pub node_id: String,
    pub worker: String,
    pub model: String,
    pub port: u16,
    pub local_port: Option<u16>,
    pub base_url: String,
    /// Pick `<provider_id>/<model>` in the chat model list.
    pub provider_id: String,
    pub expires_ms: u64,
}

/// For [`crate::ai::AiManager`] when a project opens.
pub struct ActiveWorkerView {
    pub provider_id: String,
    pub base_url: String,
    pub model: String,
    pub secret_ref: String,
}

pub struct FleetRt {
    fleet: Mutex<Fleet>,
    prefs_path: PathBuf,
    spawned: Mutex<HashMap<(String, String), SpawnedWorker>>,
    forwards: Mutex<HashMap<(String, String), Forward>>,
    spawn_sessions: tokio::sync::Mutex<HashMap<String, Arc<Client>>>,
    /// Queued jobs released by `next_queued`, waiting for their chat to pick them up.
    released: Mutex<HashMap<String, (String, String)>>,
    /// Wakes waiting chats when a slot frees.
    wake: tokio::sync::Notify,
}

impl FleetRt {
    pub fn new(data_dir: &Path) -> Self {
        let prefs_path = FleetPrefs::path_in(data_dir);
        let mut f = Fleet::new(vec![HostState::new(LOCAL_HOST_ID, "This machine")]);
        if let Ok(p) = FleetPrefs::load(&prefs_path) {
            f.apply_prefs(&p);
        }
        Self { fleet: Mutex::new(f), prefs_path, spawned: Mutex::default(), forwards: Mutex::default(), spawn_sessions: tokio::sync::Mutex::default(), released: Mutex::default(), wake: tokio::sync::Notify::new() }
    }
}

fn policies_path(cs: &ClusterState) -> PathBuf {
    cs.cluster_dir().join("spawn-policy.json")
}

fn load_policies(cs: &ClusterState) -> HashMap<String, SpawnPolicy> {
    fs::read(policies_path(cs)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn worker_provider_id(node_id: &str, worker: &str) -> String {
    format!("w-{node_id}-{worker}")
}

impl ClusterState {
    /// Spawned workers to register as AI providers (memory-only tokens).
    pub fn active_workers(&self) -> Vec<ActiveWorkerView> {
        let now = now_ms();
        self.fleet
            .spawned
            .lock()
            .unwrap()
            .values()
            .filter(|w| w.expires_ms > now)
            .map(|w| ActiveWorkerView { provider_id: w.provider_id.clone(), base_url: w.base_url.clone(), model: w.model.clone(), secret_ref: format!("mem:{}", w.provider_id) })
            .collect()
    }

    fn active_for_policy(&self) -> Vec<ActiveWorker> {
        self.fleet.spawned.lock().unwrap().values().map(|w| ActiveWorker { node_id: w.node_id.clone(), worker: w.worker.clone(), model: w.model.clone(), port: w.port }).collect()
    }

    fn spawned_on(&self, node_id: &str) -> Vec<SpawnedWorker> {
        self.fleet.spawned.lock().unwrap().values().filter(|w| w.node_id == node_id).cloned().collect()
    }
}

// ------------------------------------------------------------ fleet feed

fn mb(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// Host status for the fleet from an agent poll plus the gate workers we started.
pub fn host_status_from(info: &AgentNodeInfo, latency_ms: u64, agent_port: u16, spawned: &[SpawnedWorker]) -> HostStatus {
    let gpus: Vec<fleet::GpuState> = info.hardware.gpus.iter().map(|g| fleet::GpuState { name: g.name.clone(), vram_total_mb: mb(g.vram_total_bytes), vram_free_mb: mb(g.vram_free_bytes) }).collect();
    let vram: u64 = gpus.iter().map(|g| g.vram_total_mb).sum();
    let ram = mb(info.hardware.ram_available_bytes);
    let mut workers = Vec::new();
    if let AgentServerStatus::Running { ref model, .. } = info.server {
        workers.push(WorkerStatus { id: "agent".into(), model: model.clone(), ctx: 0, port: agent_port, slots: 1, started_ms: 0, lease_until_ms: None, health: Some(fleet::Health::Ready) });
    }
    workers.extend(spawned.iter().map(|w| WorkerStatus { id: w.worker.clone(), model: w.model.clone(), ctx: w.ctx, port: w.port, slots: 1, started_ms: w.started_ms, lease_until_ms: Some(w.expires_ms), health: None }));
    let models_present = info
        .models
        .iter()
        .map(|m| {
            let size = mb(m.bytes);
            ModelFit { id: m.id.clone(), size_mb: size, fits_gpu: size > 0 && size < vram, fits_split: size < vram + ram }
        })
        .collect();
    HostStatus { online: true, latency_ms: Some(latency_ms.min(u32::MAX as u64) as u32), gpus, ram_free_mb: ram, workers, models_present }
}

/// Called by the 15 s poll.
pub(super) fn ingest_poll(cs: &ClusterState, node: &Node, result: Result<(&AgentNodeInfo, u64), ()>) {
    let spawned = cs.spawned_on(&node.id);
    let mut f = cs.fleet.fleet.lock().unwrap();
    if f.host(&node.id).is_none() {
        f.upsert_host(HostState::new(node.id.clone(), node.name.clone()));
    }
    let status = match result {
        Ok((info, latency)) => host_status_from(info, latency, node.agent_port, &spawned),
        Err(()) => HostStatus { online: false, latency_ms: None, gpus: Vec::new(), ram_free_mb: 0, workers: Vec::new(), models_present: Vec::new() },
    };
    f.ingest_status_at(&node.id, status, now_ms());
}

/// Refresh this machine's host from the engine status.
fn ingest_local(app: &AppHandle, cs: &ClusterState) {
    let mut workers = Vec::new();
    if let Some(em) = app.try_state::<super::super::engine::EngineManager>() {
        if let mn_engine::ServerStatus::Running { model, port, .. } = em.status() {
            workers.push(WorkerStatus { id: "engine".into(), model, ctx: 0, port, slots: 1, started_ms: 0, lease_until_ms: None, health: Some(fleet::Health::Ready) });
        }
    }
    let models_present = app
        .try_state::<super::super::engine::EngineManager>()
        .and_then(|em| em.models_snapshot().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|m| ModelFit { id: m.id.clone(), size_mb: mb(m.bytes), fits_gpu: true, fits_split: true })
        .collect();
    let (gpus, ram_free_mb) = local_hardware();
    cs.fleet.fleet.lock().unwrap().ingest_status_at(LOCAL_HOST_ID, HostStatus { online: true, latency_ms: Some(0), gpus, ram_free_mb, workers, models_present }, now_ms());
}

/// This machine's GPUs and free RAM for the fleet view (was: always none / 0 MB).
/// The probe runs `nvidia-smi`, so it is cached for 10 s.
fn local_hardware() -> (Vec<fleet::GpuState>, u64) {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, mn_engine::HardwareInfo)>> = std::sync::Mutex::new(None);
    let mut g = CACHE.lock().unwrap();
    let fresh = g.as_ref().is_some_and(|(t, _)| t.elapsed() < std::time::Duration::from_secs(10));
    if !fresh {
        *g = Some((std::time::Instant::now(), mn_engine::HardwareInfo::probe()));
    }
    let hw = &g.as_ref().unwrap().1;
    let gpus = hw.gpus.iter().map(|g| fleet::GpuState { name: g.name.clone(), vram_total_mb: mb(g.vram_total_bytes), vram_free_mb: mb(g.vram_free_bytes) }).collect();
    (gpus, mb(hw.ram_available_bytes))
}

// ------------------------------------------------------------ routing

/// The pool model reference for a fleet decision.
pub fn model_ref_for(host: &str, worker: &str, model: &str, spawned_provider: &dyn Fn(&str, &str) -> Option<String>) -> Option<String> {
    if host == LOCAL_HOST_ID {
        return Some(format!("engine/{model}"));
    }
    if worker == "agent" {
        return Some(format!("node-{host}/{model}"));
    }
    spawned_provider(host, worker).map(|p| format!("{p}/{model}"))
}

/// A chat routed by the fleet.
pub struct FleetRouted {
    pub job_id: String,
    pub model_ref: String,
}

/// What [`route_in`] decided.
pub enum RouteStep {
    Run(FleetRouted),
    /// The job sits in the fleet queue; `spawn` starts a worker for it first.
    Wait { job_id: String, spawn: Option<Action> },
}

impl RouteStep {
    pub fn run(self) -> Option<FleetRouted> {
        match self {
            Self::Run(r) => Some(r),
            Self::Wait { .. } => None,
        }
    }
}

fn routed(f: &mut Fleet, job_id: &str, host: &str, worker: &str, model: &str, spawned_provider: &dyn Fn(&str, &str) -> Option<String>) -> CmdResult<FleetRouted> {
    match model_ref_for(host, worker, model, spawned_provider) {
        Some(r) => Ok(FleetRouted { job_id: job_id.to_string(), model_ref: r }),
        None => {
            f.complete(job_id, JobOutcome { ok: false, tokens: 0, ms: 0 });
            Err(format!("the fleet picked worker {worker} on {host}, but it is not registered here"))
        }
    }
}

/// Decide where a `fleet/<model>` chat runs. `Ok(None)` for other references.
pub fn route_in(f: &mut Fleet, model_ref: &str, thread: &str, job_id: &str, now: u64, spawned_provider: &dyn Fn(&str, &str) -> Option<String>) -> CmdResult<Option<RouteStep>> {
    let Some(model) = model_ref.strip_prefix("fleet/").filter(|m| !m.is_empty()) else { return Ok(None) };
    let job = Job { id: job_id.to_string(), model: fleet::ModelWant::Exact(model.to_string()), est_tokens: 2000, affinity: Some(thread.to_string()), pin_host: None, priority: 0 };
    match f.dispatch(&job, now) {
        Decision::Run { host, worker } => routed(f, job_id, &host, &worker, model, spawned_provider).map(|r| Some(RouteStep::Run(r))),
        Decision::Queue { .. } => Ok(Some(RouteStep::Wait { job_id: job_id.to_string(), spawn: None })),
        Decision::NeedSpawn { host, model: m, ctx, why } => match f.spawn_for(&host, &m, ctx) {
            Ok(a) => {
                eprintln!("fleet: starting {m} on {host} for a queued chat: {why}");
                Ok(Some(RouteStep::Wait { job_id: job_id.to_string(), spawn: Some(a) }))
            }
            Err(e) => {
                f.cancel(job_id);
                Err(format!("no worker serves {model} and one cannot be started on {host}: {e}"))
            }
        },
        Decision::Reject { reason } => {
            f.cancel(job_id);
            Err(format!("the fleet cannot run {model}: {reason}"))
        }
    }
}

/// One look at the queue for a waiting job: release what can run now (into
/// `released`, shared by every waiter), then `Some` when this job runs or was
/// cancelled, `None` to keep waiting.
pub fn pump_in(f: &mut Fleet, released: &mut HashMap<String, (String, String)>, job_id: &str, now: u64, spawned_provider: &dyn Fn(&str, &str) -> Option<String>) -> Option<CmdResult<FleetRouted>> {
    for (j, h, w) in f.next_queued(now) {
        released.insert(j, (h, w));
    }
    if let Some((h, w)) = released.remove(job_id) {
        let model = f.host(&h).and_then(|x| x.workers.iter().find(|x| x.id == w)).map(|x| x.model.clone()).unwrap_or_default();
        return Some(routed(f, job_id, &h, &w, &model, spawned_provider));
    }
    if !f.queued_ids().iter().any(|j| j == job_id) {
        return Some(Err("the queued chat was cancelled".into()));
    }
    None
}

/// How long a chat waits in the fleet queue (model loads included).
const QUEUE_WAIT_MS: u64 = 10 * 60 * 1000;

/// Cancels the job when the waiting chat goes away (stopped, errored, timed out).
struct QueueGuard {
    app: AppHandle,
    job_id: String,
    armed: bool,
}

impl Drop for QueueGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(cs) = self.app.try_state::<ClusterState>() {
            cs.fleet.released.lock().unwrap().remove(&self.job_id);
            cs.fleet.fleet.lock().unwrap().cancel(&self.job_id);
            cs.fleet.wake.notify_waiters();
            cs.emit_status(&self.app);
        }
    }
}

fn spawned_lookup(cs: &ClusterState) -> impl Fn(&str, &str) -> Option<String> {
    let spawned = cs.fleet.spawned.lock().unwrap().clone();
    move |h: &str, w: &str| spawned.get(&(h.to_string(), w.to_string())).map(|s| s.provider_id.clone())
}

/// Start a worker for queued jobs. This machine uses the engine; a node uses
/// its agent when the agent runs no model yet, else its spawn gate.
async fn spawn_for_queue(app: &AppHandle, action: &Action) -> CmdResult<()> {
    let Action::Spawn { host, worker, model, ctx, lease_s } = action else { return Ok(()) };
    let r = if host == LOCAL_HOST_ID {
        let em = app.state::<super::super::engine::EngineManager>();
        super::super::engine::engine_start(Some(model.to_string()), None, None, Some(*ctx), None, None, app.clone(), em).await.map(|_| ())
    } else {
        let agent_busy = {
            let cs = app.state::<ClusterState>();
            let f = cs.fleet.fleet.lock().unwrap();
            f.host(host).is_some_and(|h| h.workers.iter().any(|w| w.id == "agent" && w.health != fleet::Health::Stopped))
        };
        if agent_busy {
            spawn_on_node(app, host, model.as_str(), *ctx, *lease_s, Some(worker.to_string())).await.map(|_| ())
        } else {
            super::agent_start_model(app, host, model.as_str(), Some(*ctx)).await
        }
    };
    if let Some(cs) = app.try_state::<ClusterState>() {
        // A gate worker keeps its id; the engine and agent ones report under theirs.
        if r.is_err() || host == LOCAL_HOST_ID || !cs.fleet.spawned.lock().unwrap().contains_key(&(host.clone(), worker.to_string())) {
            cs.fleet.fleet.lock().unwrap().spawn_finished(host, worker.as_str());
        }
        cs.emit_status(app);
    }
    r
}

/// Mark gate workers ready once their llama-server answers `GET /health`
/// (that endpoint needs no key).
async fn probe_spawned_ready(app: &AppHandle) {
    let Some(cs) = app.try_state::<ClusterState>() else { return };
    let starting: Vec<(String, String, String)> = {
        let spawned = cs.fleet.spawned.lock().unwrap().clone();
        let f = cs.fleet.fleet.lock().unwrap();
        spawned
            .values()
            .filter(|w| f.host(&w.node_id).and_then(|h| h.workers.iter().find(|x| x.id == w.worker)).is_some_and(|x| x.health == fleet::Health::Starting))
            .map(|w| (w.node_id.clone(), w.worker.clone(), w.base_url.trim_end_matches("/v1").to_string()))
            .collect()
    };
    for (host, worker, root) in starting {
        let url = format!("{root}/health");
        let ok = tauri::async_runtime::spawn_blocking(move || {
            let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(2))).build().new_agent();
            agent.get(&url).call().is_ok()
        })
        .await
        .unwrap_or(false);
        if ok {
            cs.fleet.fleet.lock().unwrap().worker_ready(&host, &worker);
        }
    }
}

/// Wait in the fleet queue until a slot frees or a started worker is ready.
async fn wait_queued(app: &AppHandle, job_id: String, spawn: Option<Action>) -> CmdResult<FleetRouted> {
    let mut guard = QueueGuard { app: app.clone(), job_id: job_id.clone(), armed: true };
    let cs = app.try_state::<ClusterState>().ok_or("the cluster is not available")?;
    cs.emit_status(app);
    if let Some(a) = &spawn {
        if let Err(e) = spawn_for_queue(app, a).await {
            return Err(format!("could not start a worker for the queued chat: {e}"));
        }
    }
    let deadline = now_ms() + QUEUE_WAIT_MS;
    let mut last_probe = 0u64;
    loop {
        ingest_local(app, &cs);
        if now_ms().saturating_sub(last_probe) >= 2000 {
            last_probe = now_ms();
            probe_spawned_ready(app).await;
        }
        let step = {
            let lookup = spawned_lookup(&cs);
            let mut f = cs.fleet.fleet.lock().unwrap();
            let mut rel = cs.fleet.released.lock().unwrap();
            pump_in(&mut f, &mut rel, &job_id, now_ms(), &lookup)
        };
        if let Some(r) = step {
            guard.armed = r.is_err();
            cs.emit_status(app);
            return r;
        }
        if now_ms() > deadline {
            return Err(format!("no fleet worker became free within {} minutes", QUEUE_WAIT_MS / 60_000));
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), cs.fleet.wake.notified()).await;
    }
}

/// Route a `fleet/<model>` chat: run now, or wait in the queue (starting a
/// worker when none serves the model). `Ok(None)` for other references.
pub async fn fleet_route(app: &AppHandle, model_ref: &str, thread: &str) -> CmdResult<Option<FleetRouted>> {
    if !model_ref.starts_with("fleet/") {
        return Ok(None);
    }
    let cs = app.try_state::<ClusterState>().ok_or("the cluster is not available")?;
    ingest_local(app, &cs);
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let job = format!("chat-{}-{}", now_ms(), N.fetch_add(1, Ordering::Relaxed));
    let step = {
        let lookup = spawned_lookup(&cs);
        let mut f = cs.fleet.fleet.lock().unwrap();
        route_in(&mut f, model_ref, thread, &job, now_ms(), &lookup)?
    };
    match step {
        None => Ok(None),
        Some(RouteStep::Run(r)) => Ok(Some(r)),
        Some(RouteStep::Wait { job_id, spawn, .. }) => wait_queued(app, job_id, spawn).await.map(Some),
    }
}

pub fn fleet_complete(app: &AppHandle, job_id: &str, outcome: JobOutcome) {
    if let Some(cs) = app.try_state::<ClusterState>() {
        cs.fleet.fleet.lock().unwrap().complete(job_id, outcome);
        cs.fleet.wake.notify_waiters();
    }
}

/// Drop everything the fleet knows about a removed node (its gate workers too).
pub(super) async fn forget_node(app: &AppHandle, cs: &ClusterState, node_id: &str) {
    for w in cs.spawned_on(node_id) {
        forget_worker(app, cs, &w);
    }
    if let Some(c) = cs.fleet.spawn_sessions.lock().await.remove(node_id) {
        c.disconnect().await;
    }
    cs.fleet.fleet.lock().unwrap().remove_host(node_id);
    cs.fleet.wake.notify_waiters();
}

/// Cancel a queued (or running) fleet job; its waiting chat ends with an error.
#[tauri::command]
pub fn fleet_cancel(job_id: String, app: AppHandle, cs: State<'_, ClusterState>) {
    cs.fleet.fleet.lock().unwrap().cancel(&job_id);
    cs.fleet.wake.notify_waiters();
    cs.emit_status(&app);
}

// ------------------------------------------------------------ actions

/// Carries out fleet actions (the app: gate, engine, agent; tests: a fake).
#[async_trait::async_trait]
pub trait ActionRunner: Send + Sync {
    async fn spawn(&self, host: &str, worker: &str, model: &str, ctx: u32, lease_s: u32) -> Result<(), String>;
    async fn stop(&self, host: &str, worker: &str) -> Result<(), String>;
    /// Model a worker runs, for restarts.
    fn model_of(&self, host: &str, worker: &str) -> Option<(String, u32)>;
    fn save_prefs(&self) -> Result<(), String>;
}

/// Run actions in order; returns the failures (the rest still run).
pub async fn execute_actions(r: &dyn ActionRunner, actions: &[Action]) -> Vec<String> {
    let mut errors = Vec::new();
    for a in actions {
        let res = match a {
            Action::Spawn { host, worker, model, ctx, lease_s } => r.spawn(host, worker.as_str(), model.as_str(), *ctx, *lease_s).await,
            Action::Stop { host, worker } => r.stop(host, worker.as_str()).await,
            Action::Restart { host, worker, .. } => match r.model_of(host, worker.as_str()) {
                Some((model, ctx)) => match r.stop(host, worker.as_str()).await {
                    Ok(()) => r.spawn(host, worker.as_str(), &model, ctx, fleet::FleetConfig::default().default_lease_s).await,
                    Err(e) => Err(e),
                },
                None => Err(format!("worker {worker} on {host} is unknown")),
            },
            Action::SavePrefs => r.save_prefs(),
        };
        if let Err(e) = res {
            errors.push(e);
        }
    }
    errors
}

struct AppRunner(AppHandle);

#[async_trait::async_trait]
impl ActionRunner for AppRunner {
    async fn spawn(&self, host: &str, worker: &str, model: &str, ctx: u32, lease_s: u32) -> Result<(), String> {
        if host == LOCAL_HOST_ID {
            let em = self.0.state::<super::super::engine::EngineManager>();
            return super::super::engine::engine_start(Some(model.to_string()), None, None, Some(ctx), None, None, self.0.clone(), em).await.map(|_| ());
        }
        spawn_on_node(&self.0, host, model, ctx, lease_s, Some(worker.to_string())).await.map(|_| ())
    }
    async fn stop(&self, host: &str, worker: &str) -> Result<(), String> {
        if host == LOCAL_HOST_ID {
            let em = self.0.state::<super::super::engine::EngineManager>();
            return super::super::engine::engine_stop(self.0.clone(), em).await.map(|_| ());
        }
        if worker == "agent" {
            let cs = self.0.state::<ClusterState>();
            let node = cs.store.get(host).map_err(err)?.ok_or_else(|| format!("unknown cluster node '{host}'"))?;
            let local_port = cs.runtime.lock().unwrap().get(host).and_then(|r| r.local_port);
            if let Some(c) = cs.agent_client_for(&node, local_port) {
                tauri::async_runtime::spawn_blocking(move || c.stop()).await.map_err(err)?.map_err(err)?;
            }
            unregister_ai_provider(&self.0, host);
            return Ok(());
        }
        stop_on_node(&self.0, host, worker).await
    }
    fn model_of(&self, host: &str, worker: &str) -> Option<(String, u32)> {
        let cs = self.0.state::<ClusterState>();
        let f = cs.fleet.fleet.lock().unwrap();
        f.host(host)?.workers.iter().find(|w| w.id == worker).map(|w| (w.model.clone(), if w.ctx == 0 { f.config().default_ctx } else { w.ctx }))
    }
    fn save_prefs(&self) -> Result<(), String> {
        let cs = self.0.state::<ClusterState>();
        let prefs = cs.fleet.fleet.lock().unwrap().prefs();
        prefs.save(&cs.fleet.prefs_path).map_err(err)
    }
}

async fn run_actions(app: &AppHandle, actions: Vec<Action>) -> CmdResult<Vec<Action>> {
    let errors = execute_actions(&AppRunner(app.clone()), &actions).await;
    if let Some(cs) = app.try_state::<ClusterState>() {
        cs.emit_status(app);
    }
    if errors.is_empty() {
        Ok(actions)
    } else {
        Err(errors.join("; "))
    }
}

// ------------------------------------------------------------ gate

/// The dedicated spawn key (created on first use). It is never associated
/// with a host as a login key.
fn spawn_key(rs: &super::super::remote::RemoteState) -> CmdResult<(mn_keyvault::KeyInfo, PrivateKey)> {
    rs.with_vault(|v| {
        let existing = v.keys()?.into_iter().find(|k| k.name == gate::SPAWN_KEY_COMMENT);
        let k = match existing {
            Some(k) => k,
            None => v.generate(KeyKind::Ed25519, gate::SPAWN_KEY_COMMENT)?,
        };
        let pk = v.private_key(&k.id)?;
        Ok((k, pk))
    })
}

fn node_and_probe(cs: &ClusterState, node_id: &str) -> CmdResult<(Node, NodeProbe)> {
    let node = cs.store.get(node_id).map_err(err)?.ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let probe = node.probe.clone().ok_or("probe the node first")?;
    Ok((node, probe))
}

#[tauri::command]
pub fn cluster_gate_plan(node_id: String, cs: State<'_, ClusterState>, rs: State<'_, super::super::remote::RemoteState>) -> CmdResult<Plan> {
    let (node, probe) = node_and_probe(&cs, &node_id)?;
    let (key, _) = spawn_key(&rs)?;
    gate::plan_install_gate(&node, &probe, &key.public, &GateInstallOptions::default()).map_err(err)
}

async fn run_gate_plan(node_id: &str, action: &str, build: impl FnOnce(&Node, &NodeProbe, &str) -> mn_cluster::Result<Plan>, app: &AppHandle) -> CmdResult<()> {
    let cs = app.state::<ClusterState>();
    let rs = app.state::<super::super::remote::RemoteState>();
    let (node, probe) = node_and_probe(&cs, node_id)?;
    let (key, _) = spawn_key(&rs)?;
    let plan = build(&node, &probe, &key.public).map_err(err)?;
    let client = ensure_ssh_client(&node, None, None, &cs, &rs).await?;
    match execute_plan(&SshExec(client), &plan).await {
        Ok(done) => {
            cs.log_audit(node_id, action, done, "ok");
            Ok(())
        }
        Err((done, e)) => {
            cs.log_audit(node_id, action, done, &format!("error: {e}"));
            Err(e)
        }
    }
}

/// Install the gate: the UI shows `cluster_gate_plan` first (the cluster's
/// plan-approval step); calling this is the approval.
#[tauri::command]
pub async fn cluster_gate_install(node_id: String, app: AppHandle) -> CmdResult<()> {
    run_gate_plan(&node_id, "gate_install", |n, p, k| gate::plan_install_gate(n, p, k, &GateInstallOptions::default()), &app).await?;
    set_gate_installed(&app, &node_id, true)
}

fn set_gate_installed(app: &AppHandle, node_id: &str, on: bool) -> CmdResult<()> {
    let cs = app.state::<ClusterState>();
    let mut node = cs.store.get(node_id).map_err(err)?.ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    node.gate_installed = on;
    cs.store.upsert(node).map_err(err)?;
    cs.emit_status(app);
    Ok(())
}

#[tauri::command]
pub async fn cluster_gate_remove(node_id: String, app: AppHandle) -> CmdResult<()> {
    // Workers die with the gate files; forget them here too.
    let cs = app.state::<ClusterState>();
    for w in cs.spawned_on(&node_id) {
        forget_worker(&app, &cs, &w);
    }
    cs.fleet.spawn_sessions.lock().await.remove(&node_id);
    run_gate_plan(&node_id, "gate_remove", gate::plan_remove_gate, &app).await?;
    set_gate_installed(&app, &node_id, false)
}

#[tauri::command]
pub fn cluster_spawn_policy_get(node_id: String, cs: State<'_, ClusterState>) -> SpawnPolicy {
    load_policies(&cs).remove(&node_id).unwrap_or_default()
}

#[tauri::command]
pub fn cluster_spawn_policy_set(node_id: String, policy: SpawnPolicy, cs: State<'_, ClusterState>) -> CmdResult<SpawnPolicy> {
    if policy.max_lease_s == 0 || policy.max_lease_s > gate::LEASE_MAX_S {
        return Err("max lease out of range".into());
    }
    let mut all = load_policies(&cs);
    all.insert(node_id, policy.clone());
    let path = policies_path(&cs);
    fs::create_dir_all(cs.cluster_dir()).map_err(err)?;
    fs::write(&path, serde_json::to_vec_pretty(&all).map_err(err)?).map_err(err)?;
    Ok(policy)
}

async fn spawn_session(app: &AppHandle, node: &Node) -> CmdResult<Arc<Client>> {
    let cs = app.state::<ClusterState>();
    let rs = app.state::<super::super::remote::RemoteState>();
    if let Some(c) = cs.fleet.spawn_sessions.lock().await.get(&node.id).filter(|c| !c.is_closed()) {
        return Ok(c.clone());
    }
    let profile = rs.hosts().into_iter().find(|h| h.id == node.host_profile_id).ok_or_else(|| format!("unknown host profile '{}'", node.host_profile_id))?;
    let (_, key) = spawn_key(&rs)?;
    let client = Arc::new(Client::connect(&profile, Auth::Key(Box::new(key)), &rs.known(), None).await.map_err(err)?);
    cs.fleet.spawn_sessions.lock().await.insert(node.id.clone(), client.clone());
    Ok(client)
}

async fn gate_call(app: &AppHandle, node: &Node, req: &GateRequest) -> CmdResult<GateReply> {
    let cs = app.state::<ClusterState>();
    let result: mn_cluster::Result<GateReply> = match spawn_session(app, node).await {
        Ok(client) => match client.exec(&req.wire()).await {
            Ok(o) => gate::parse_gate_output(req, o.code, &o.stdout, &o.stderr),
            Err(e) => Err(mn_cluster::ClusterError::Invalid(e.to_string())),
        },
        Err(e) => Err(mn_cluster::ClusterError::Invalid(e)),
    };
    let _ = append_audit(&cs.cluster_dir(), &gate::audit_entry(&node.id, req, &gate::outcome_text(&result)));
    result.map_err(err)
}

fn ask_user(app: &AppHandle, node: &Node, req: &GateRequest) -> bool {
    let Some(mcp) = app.try_state::<super::super::mcp::McpState>() else { return false };
    mcp.ask(&mn_mcp::ApprovalRequest {
        tool: "cluster_spawn".into(),
        device: Some(node.name.clone()),
        safety: mn_mcp::Safety::StateChanging,
        origin: "cluster".into(),
        args: serde_json::json!({ "node": node.id, "request": req.wire() }),
        summary: format!("Start a model worker on {} through its spawn gate:\n{}", node.name, req.wire()),
        reason: Some("the node's spawn policy asks before every spawn".into()),
    })
}

async fn spawn_on_node(app: &AppHandle, node_id: &str, model: &str, ctx: u32, lease_s: u32, worker: Option<String>) -> CmdResult<SpawnView> {
    let cs = app.state::<ClusterState>();
    let node = cs.store.get(node_id).map_err(err)?.ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    if !node.gate_installed {
        return Err(format!(
            "the spawn gate is not installed on {}, so its restricted key cannot log in. Install it under Fleet → Spawn gate → Review install, or start the model from the node's card (one model at a time).",
            node.name
        ));
    }
    let current = cs.active_for_policy();
    let worker = worker.unwrap_or_else(|| format!("w{:x}", now_ms() & 0xff_ffff));
    let port = gate::free_port(node_id, gate::DEFAULT_GATE_PORT_MIN..=gate::DEFAULT_GATE_PORT_MAX, &current).ok_or("no free gate port on this node")?;
    let req = GateRequest::spawn(gate::WorkerId::new(&worker).map_err(err)?, gate::ModelId::new(model).map_err(err)?, ctx, port, lease_s).map_err(err)?;
    let policy = load_policies(&cs).remove(node_id).unwrap_or_default();
    policy.check(node_id, &req, &current)?;
    if policy.require_user_approval {
        let (a, n, r) = (app.clone(), node.clone(), req.clone());
        if !tauri::async_runtime::spawn_blocking(move || ask_user(&a, &n, &r)).await.map_err(err)? {
            return Err("the spawn was not approved".into());
        }
    }
    let GateReply::Spawned(reply) = gate_call(app, &node, &req).await? else { return Err("the gate answered something other than a spawn".into()) };
    let (local_port, base_url) = match node.transport {
        Transport::Wireguard => (None, format!("http://{}:{}/v1", node.wg_ip.clone().unwrap_or_default(), reply.port)),
        Transport::Ssh => {
            let client = spawn_session(app, &node).await?;
            let fwd = client.forward_local(0, "127.0.0.1", reply.port).await.map_err(err)?;
            let lp = fwd.local_port;
            cs.fleet.forwards.lock().unwrap().insert((node_id.to_string(), worker.clone()), fwd);
            (Some(lp), format!("http://127.0.0.1:{lp}/v1"))
        }
    };
    let provider_id = worker_provider_id(node_id, &worker);
    super::super::ai::mem_secret_set(&provider_id, &reply.token);
    let w = SpawnedWorker { node_id: node_id.to_string(), worker: worker.clone(), model: model.to_string(), ctx, port: reply.port, local_port, base_url: base_url.clone(), provider_id: provider_id.clone(), expires_ms: reply.expires_ms, started_ms: now_ms() };
    cs.fleet.spawned.lock().unwrap().insert((node_id.to_string(), worker.clone()), w);
    if let (Some(st), Some(ai)) = (app.try_state::<AppState>(), app.try_state::<super::super::ai::AiManager>()) {
        let _ = ai.ensure_worker(&st, &provider_id, &base_url, model, &format!("mem:{provider_id}"));
    }
    cs.emit_status(app);
    Ok(SpawnView { node_id: node_id.to_string(), worker, model: model.to_string(), port: reply.port, local_port, base_url, provider_id, expires_ms: reply.expires_ms })
}

fn forget_worker(app: &AppHandle, cs: &ClusterState, w: &SpawnedWorker) {
    if let Some(f) = cs.fleet.forwards.lock().unwrap().remove(&(w.node_id.clone(), w.worker.clone())) {
        f.stop();
    }
    cs.fleet.spawned.lock().unwrap().remove(&(w.node_id.clone(), w.worker.clone()));
    super::super::ai::mem_secret_remove(&w.provider_id);
    if let (Some(st), Some(ai)) = (app.try_state::<AppState>(), app.try_state::<super::super::ai::AiManager>()) {
        let _ = ai.remove_worker(&st, &w.provider_id);
    }
}

async fn stop_on_node(app: &AppHandle, node_id: &str, worker: &str) -> CmdResult<()> {
    let cs = app.state::<ClusterState>();
    let node = cs.store.get(node_id).map_err(err)?.ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let req = GateRequest::Stop { worker: gate::WorkerId::new(worker).map_err(err)? };
    let r = gate_call(app, &node, &req).await;
    if let Some(w) = cs.spawned_on(node_id).into_iter().find(|w| w.worker == worker) {
        forget_worker(app, &cs, &w);
    }
    cs.emit_status(app);
    r.map(|_| ())
}

#[tauri::command]
pub async fn cluster_spawn(node_id: String, model: String, ctx: u32, lease_s: u32, app: AppHandle) -> CmdResult<SpawnView> {
    spawn_on_node(&app, &node_id, model.trim(), ctx, lease_s, None).await
}

#[tauri::command]
pub async fn cluster_spawn_stop(node_id: String, worker: String, app: AppHandle) -> CmdResult<()> {
    stop_on_node(&app, &node_id, &worker).await
}

// ------------------------------------------------------------ fleet commands

#[tauri::command]
pub fn fleet_view(app: AppHandle, cs: State<'_, ClusterState>) -> FleetView {
    ingest_local(&app, &cs);
    let mut f = cs.fleet.fleet.lock().unwrap();
    f.expire_stale(now_ms());
    f.snapshot()
}

#[tauri::command]
pub async fn fleet_cmd(cmd: UserCmd, app: AppHandle) -> CmdResult<Vec<Action>> {
    let actions = {
        let cs = app.state::<ClusterState>();
        let mut f = cs.fleet.fleet.lock().unwrap();
        f.apply(cmd)?
    };
    run_actions(&app, actions).await
}

fn available_models(hosts: &[HostState]) -> Vec<ModelFit> {
    let mut by_id: std::collections::BTreeMap<String, ModelFit> = Default::default();
    for m in hosts.iter().flat_map(|h| h.models_present.iter()) {
        let e = by_id.entry(m.id.clone()).or_insert_with(|| m.clone());
        e.size_mb = e.size_mb.max(m.size_mb);
    }
    by_id.into_values().collect()
}

#[tauri::command]
pub fn fleet_presets(app: AppHandle, cs: State<'_, ClusterState>) -> Vec<Preset> {
    ingest_local(&app, &cs);
    let f = cs.fleet.fleet.lock().unwrap();
    fleet::suggest_setup(f.hosts(), &available_models(f.hosts()))
}

/// Pin every assignment of a preset, then start what is missing.
pub fn preset_actions(f: &mut Fleet, name: &str) -> CmdResult<Vec<Action>> {
    let presets = fleet::suggest_setup(f.hosts(), &available_models(f.hosts()));
    let p = presets.into_iter().find(|p| p.name == name).ok_or_else(|| format!("no preset named '{name}' fits these hosts"))?;
    let mut actions = Vec::new();
    for a in &p.placement.assignments {
        actions.extend(f.apply(UserCmd::PinModel { host: a.host.clone(), model: a.model.clone(), ctx: a.ctx })?);
    }
    for a in f.missing_pins() {
        if !actions.contains(&a) {
            actions.push(a);
        }
    }
    Ok(actions)
}

#[tauri::command]
pub async fn fleet_apply_preset(name: String, app: AppHandle) -> CmdResult<Vec<Action>> {
    let actions = {
        let cs = app.state::<ClusterState>();
        ingest_local(&app, &cs);
        let mut f = cs.fleet.fleet.lock().unwrap();
        preset_actions(&mut f, &name)?
    };
    run_actions(&app, actions).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_cluster::plan::{FileOp, Upload};

    #[derive(Default)]
    struct FakeExec {
        log: Mutex<Vec<String>>,
        files: Mutex<HashMap<String, String>>,
        fail_on: Option<&'static str>,
    }

    #[async_trait::async_trait]
    impl PlanExec for FakeExec {
        async fn upload(&self, source: &str, dest: &str) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("upload {source} {dest}"));
            Ok(())
        }
        async fn read(&self, path: &str) -> Result<Option<String>, String> {
            self.log.lock().unwrap().push(format!("read {path}"));
            Ok(self.files.lock().unwrap().get(path).cloned())
        }
        async fn write(&self, path: &str, content: &str) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("write {path}"));
            self.files.lock().unwrap().insert(path.into(), content.into());
            Ok(())
        }
        async fn exec(&self, cmd: &str) -> Result<(Option<u32>, String, String), String> {
            self.log.lock().unwrap().push(format!("exec {cmd}"));
            Ok((Some(if self.fail_on.is_some_and(|f| cmd.contains(f)) { 1 } else { 0 }), String::new(), "boom".into()))
        }
    }

    fn plan() -> Plan {
        Plan {
            commands: vec!["cmd-a".into(), "cmd-b".into()],
            uploads: vec![Upload { source: "mn-engine".into(), dest: "/h/bin/mn-engine".into(), mode: 0o755 }],
            edits: vec![
                FileEdit { phase: EditPhase::AfterCommands, path: "/h/.ssh/authorized_keys".into(), mode: 0o600, op: FileOp::Write { content: "after".into() } },
                FileEdit { phase: EditPhase::BeforeCommands, path: "/h/gate.json".into(), mode: 0o600, op: FileOp::Write { content: "{}".into() } },
            ],
        }
    }

    #[tokio::test]
    async fn plan_runs_uploads_then_before_edits_then_commands_then_after_edits() {
        let x = FakeExec::default();
        execute_plan(&x, &plan()).await.unwrap();
        let log = x.log.lock().unwrap().clone();
        assert_eq!(
            log,
            vec![
                "upload mn-engine /h/bin/mn-engine",
                "exec chmod 755 /h/bin/mn-engine",
                "read /h/gate.json",
                "write /h/gate.json",
                "exec chmod 600 /h/gate.json",
                "exec cmd-a",
                "exec cmd-b",
                "read /h/.ssh/authorized_keys",
                "write /h/.ssh/authorized_keys",
                "exec chmod 600 /h/.ssh/authorized_keys",
            ]
        );
    }

    #[tokio::test]
    async fn a_failing_command_stops_before_the_key_line_is_added() {
        let x = FakeExec { fail_on: Some("cmd-a"), ..Default::default() };
        let (done, e) = execute_plan(&x, &plan()).await.unwrap_err();
        assert!(e.contains("cmd-a") && e.contains("boom"), "{e}");
        assert!(done.iter().any(|d| d == "cmd-a"));
        assert!(!x.files.lock().unwrap().contains_key("/h/.ssh/authorized_keys"), "the spawn key must not be authorised after a failure");
    }

    #[tokio::test]
    async fn add_authorized_key_edit_keeps_existing_lines() {
        let x = FakeExec::default();
        x.files.lock().unwrap().insert("/h/.ssh/authorized_keys".into(), "ssh-ed25519 AAAAexisting me@host\n".into());
        let line = "restrict,command=\"/h/bin/mn-engine gate\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl mn-spawn".to_string();
        let p = Plan { commands: vec![], uploads: vec![], edits: vec![FileEdit { phase: EditPhase::AfterCommands, path: "/h/.ssh/authorized_keys".into(), mode: 0o600, op: FileOp::AddAuthorizedKey { line } }] };
        // A malformed line is refused by the crate; a refused edit writes nothing.
        let r = execute_plan(&x, &p).await;
        let text = x.files.lock().unwrap().get("/h/.ssh/authorized_keys").cloned().unwrap();
        assert!(text.contains("AAAAexisting"), "{text}");
        if r.is_ok() {
            assert!(text.contains("mn-spawn"));
        }
    }

    fn host(id: &str, models: &[(&str, u64)], vram: u64) -> HostState {
        let mut h = HostState::new(id, id);
        h.gpus = vec![fleet::GpuState { name: "gpu".into(), vram_total_mb: vram, vram_free_mb: vram }];
        h.models_present = models.iter().map(|(m, s)| ModelFit { id: m.to_string(), size_mb: *s, fits_gpu: true, fits_split: true }).collect();
        h
    }

    fn ready(id: &str, model: &str) -> WorkerStatus {
        WorkerStatus { id: id.into(), model: model.into(), ctx: 8192, port: 18100, slots: 1, started_ms: 0, lease_until_ms: None, health: Some(fleet::Health::Ready) }
    }

    #[test]
    fn fleet_routes_chats_to_the_right_provider() {
        let mut f = Fleet::new(vec![host(LOCAL_HOST_ID, &[], 0), host("rocky", &[("qwen-9b", 6000)], 8000)]);
        let st = HostStatus { online: true, latency_ms: Some(3), gpus: vec![], ram_free_mb: 0, workers: vec![ready("w1", "qwen-9b")], models_present: vec![] };
        f.ingest_status("rocky", st);
        let lookup = |h: &str, w: &str| (h == "rocky" && w == "w1").then(|| "w-rocky-w1".to_string());
        assert!(route_in(&mut f, "engine/x", "t", "j0", 1, &lookup).unwrap().is_none(), "only fleet/ references are routed");
        let r = route_in(&mut f, "fleet/qwen-9b", "t1", "j1", 1, &lookup).unwrap().unwrap().run().unwrap();
        assert_eq!(r.model_ref, "w-rocky-w1/qwen-9b");
        assert!(f.complete("j1", JobOutcome { ok: true, tokens: 10, ms: 100 }));
        // Nothing serves this model: a clear error, and the job is not left queued.
        let e = route_in(&mut f, "fleet/missing", "t2", "j2", 2, &lookup).err().unwrap();
        assert!(e.contains("missing"), "{e}");
        assert!(f.snapshot().queue.is_empty());
        assert_eq!(model_ref_for(LOCAL_HOST_ID, "engine", "m", &lookup).unwrap(), "engine/m");
        assert_eq!(model_ref_for("rocky", "agent", "m", &lookup).unwrap(), "node-rocky/m");
    }

    #[test]
    fn a_busy_worker_queues_the_chat_and_it_runs_when_the_slot_frees() {
        let mut rocky = host("rocky", &[("qwen-9b", 6000)], 8000);
        rocky.max_workers = 1;
        let mut f = Fleet::new(vec![host(LOCAL_HOST_ID, &[], 0), rocky]);
        f.ingest_status_at("rocky", HostStatus { online: true, latency_ms: Some(3), gpus: vec![], ram_free_mb: 0, workers: vec![ready("w1", "qwen-9b")], models_present: vec![] }, 1);
        let lookup = |h: &str, w: &str| (h == "rocky" && w == "w1").then(|| "w-rocky-w1".to_string());
        let mut released = HashMap::new();
        route_in(&mut f, "fleet/qwen-9b", "t1", "j1", 1, &lookup).unwrap().unwrap().run().unwrap();
        let RouteStep::Wait { job_id, spawn, .. } = route_in(&mut f, "fleet/qwen-9b", "t2", "j2", 2, &lookup).unwrap().unwrap() else { panic!("second chat must wait") };
        assert_eq!(job_id, "j2");
        assert!(spawn.is_none(), "rocky is at its worker limit: wait, no spawn");
        assert_eq!(f.snapshot().queue.len(), 1, "the waiting chat shows in the fleet queue");
        assert!(pump_in(&mut f, &mut released, "j2", 3, &lookup).is_none(), "still waiting");
        f.complete("j1", JobOutcome { ok: true, tokens: 10, ms: 100 });
        let r = pump_in(&mut f, &mut released, "j2", 4, &lookup).unwrap().unwrap();
        assert_eq!(r.model_ref, "w-rocky-w1/qwen-9b");
        assert!(f.snapshot().queue.is_empty());
        // A cancelled job (Fleet panel) ends the wait with an error.
        route_in(&mut f, "fleet/qwen-9b", "t3", "j3", 5, &lookup).unwrap().unwrap();
        f.cancel("j3");
        assert!(pump_in(&mut f, &mut released, "j3", 6, &lookup).unwrap().is_err());
    }

    #[test]
    fn no_worker_for_the_model_asks_for_a_spawn_and_queues() {
        let mut f = Fleet::new(vec![host(LOCAL_HOST_ID, &[], 0), host("rocky", &[("qwen-4b", 3000)], 8000)]);
        f.ingest_status_at("rocky", HostStatus { online: true, latency_ms: Some(3), gpus: vec![], ram_free_mb: 0, workers: vec![], models_present: vec![ModelFit { id: "qwen-4b".into(), size_mb: 3000, fits_gpu: true, fits_split: true }] }, 1);
        let lookup = |_: &str, _: &str| None;
        let RouteStep::Wait { spawn: Some(Action::Spawn { host, model, .. }), .. } = route_in(&mut f, "fleet/qwen-4b", "t", "j1", 2, &lookup).unwrap().unwrap() else { panic!("expected a spawn") };
        assert_eq!((host.as_str(), model.as_str()), ("rocky", "qwen-4b"));
        // A second chat waits for the starting worker instead of asking for another.
        let RouteStep::Wait { spawn, .. } = route_in(&mut f, "fleet/qwen-4b", "t2", "j2", 3, &lookup).unwrap().unwrap() else { panic!() };
        assert!(spawn.is_none());
    }

    #[derive(Default)]
    struct FakeRunner(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl ActionRunner for FakeRunner {
        async fn spawn(&self, host: &str, worker: &str, model: &str, ctx: u32, _lease_s: u32) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("spawn {host} {worker} {model} {ctx}"));
            if host == "bad" {
                return Err("gate refused".into());
            }
            Ok(())
        }
        async fn stop(&self, host: &str, worker: &str) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("stop {host} {worker}"));
            Ok(())
        }
        fn model_of(&self, _host: &str, worker: &str) -> Option<(String, u32)> {
            (worker == "w1").then(|| ("qwen".to_string(), 4096))
        }
        fn save_prefs(&self) -> Result<(), String> {
            self.0.lock().unwrap().push("save".into());
            Ok(())
        }
    }

    #[tokio::test]
    async fn actions_run_in_order_and_failures_are_collected() {
        let w = |s: &str| gate::WorkerId::new(s).unwrap();
        let actions = vec![
            Action::Spawn { host: "bad".into(), worker: w("w9"), model: gate::ModelId::new("m").unwrap(), ctx: 8192, lease_s: 60 },
            Action::Restart { host: "rocky".into(), worker: w("w1"), slots: 1 },
            Action::Stop { host: "rocky".into(), worker: w("w2") },
            Action::SavePrefs,
        ];
        let r = FakeRunner::default();
        let errors = execute_actions(&r, &actions).await;
        assert_eq!(errors, vec!["gate refused".to_string()]);
        assert_eq!(*r.0.lock().unwrap(), vec!["spawn bad w9 m 8192", "stop rocky w1", "spawn rocky w1 qwen 4096", "stop rocky w2", "save"]);
    }

    #[test]
    fn pause_command_yields_save_prefs_and_host_status_maps_agent_info() {
        let mut f = Fleet::new(vec![host(LOCAL_HOST_ID, &[], 0), host("rocky", &[], 8000)]);
        let actions = f.apply(UserCmd::Pause { host: "rocky".into() }).unwrap();
        assert!(actions.contains(&Action::SavePrefs));
        let info: AgentNodeInfo = serde_json::from_value(serde_json::json!({
            "version": "1", "hardware": {"gpus": [{"name":"RX580","vendor":"amd","vram_total_bytes": 8_589_934_592u64, "vram_free_bytes": 4_294_967_296u64}], "ram_total_bytes": 1, "ram_available_bytes": 2_147_483_648u64, "cpu_logical_cores": 4, "cpu_physical_cores": 4, "vulkan_loader": true},
            "models": [], "server": {"state": "stopped"}, "rpc": {"state": "stopped"}
        }))
        .unwrap_or_else(|e| panic!("agent info fixture: {e}"));
        let st = host_status_from(&info, 12, 39290, &[]);
        assert_eq!((st.gpus[0].vram_total_mb, st.gpus[0].vram_free_mb, st.ram_free_mb), (8192, 4096, 2048));
        assert!(st.workers.is_empty());
    }
}
