//! Fleet scheduler: one place that knows every host (this machine included),
//! every worker on it and every job waiting, and decides where work runs.
//!
//! It is a pure state machine. Nothing here talks to a network: the app feeds
//! it host status ([`Fleet::ingest_status`]) and job results
//! ([`Fleet::complete`]), and carries out the [`Action`]s it returns (gate
//! spawns and stops, agent starts, saving [`FleetPrefs`]).
//!
//! - [`Fleet::dispatch`]: least-loaded ready worker that serves the model;
//!   a chat stays on the worker that holds its prompt cache when that worker
//!   is free or nearly free; paused, draining, pinned and full hosts respected;
//!   a worker never gets more jobs than it has slots.
//! - [`Fleet::complete`]: frees the slot, updates tokens/s and health
//!   (consecutive failures mark a worker unhealthy, with doubling backoff, and
//!   one probe job is let through after the backoff).
//! - [`Fleet::next_queued`]: queued jobs that can run now, highest priority first.
//! - [`Fleet::plan_placement`], [`suggest_setup`]: VRAM bin-packing with
//!   explanations, and one-click setups.
//! - [`Fleet::rebalance_hint`], [`Fleet::snapshot`], [`Fleet::apply`]: what the
//!   control panel shows and the commands it sends.
//!
//! About llama-server slots (`--parallel N`): the server divides its context
//! between slots, so `N` slots of `ctx` need a server context of `N × ctx`.
//! ADR 0024 fixed `--parallel 1` because a 16k context split four ways hurt.
//! [`Fleet::plan_placement`] only proposes more slots when
//! [`FleetConfig::allow_parallel_slots`] is on and every slot still gets the
//! full requested context; today's gate and agent always run one slot.

use crate::spawn::{GateRequest, GateStatus, ModelId, WorkerId};
use crate::{ClusterError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Host id used for this machine.
pub const LOCAL_HOST_ID: &str = "local";

pub type JobId = String;

// ------------------------------------------------------------------ state

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuState {
    pub name: String,
    pub vram_total_mb: u64,
    pub vram_free_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Health {
    /// Spawned, model still loading.
    Starting,
    /// Has at least one free slot.
    Ready,
    /// Every slot is taken.
    Busy,
    Unhealthy { reason: String },
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerState {
    pub id: String,
    pub model: String,
    pub ctx: u32,
    pub port: u16,
    /// llama-server parallel slots; each one runs one job.
    pub slots: u32,
    /// Jobs running now.
    pub busy: u32,
    /// Jobs waiting for this worker in particular (cache affinity).
    pub queued: u32,
    /// Generation speed, exponentially weighted.
    pub tok_per_s: Option<f32>,
    pub started_ms: u64,
    pub lease_until_ms: Option<u64>,
    pub health: Health,
}

/// A model file on a host and whether it fits there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFit {
    pub id: String,
    pub size_mb: u64,
    pub fits_gpu: bool,
    pub fits_split: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostState {
    pub node_id: String,
    pub name: String,
    pub online: bool,
    pub gpus: Vec<GpuState>,
    pub ram_free_mb: u64,
    pub workers: Vec<WorkerState>,
    pub models_present: Vec<ModelFit>,
    pub latency_ms: Option<u32>,
    /// User toggle: take no new work.
    pub paused: bool,
    pub max_workers: u32,
    /// Higher wins ties between equally loaded hosts.
    pub priority: i32,
    pub tags: Vec<String>,
    /// When the last status arrived (0: never; such hosts are not expired).
    #[serde(default)]
    pub last_seen_ms: u64,
}

impl HostState {
    pub fn new(node_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            node_id: node_id.into(),
            name: name.into(),
            online: true,
            gpus: Vec::new(),
            ram_free_mb: 0,
            workers: Vec::new(),
            models_present: Vec::new(),
            latency_ms: None,
            paused: false,
            max_workers: 2,
            priority: 0,
            tags: Vec::new(),
            last_seen_ms: 0,
        }
    }

    pub fn vram_free_mb(&self) -> u64 {
        self.gpus.iter().map(|g| g.vram_free_mb).sum()
    }

    pub fn vram_total_mb(&self) -> u64 {
        self.gpus.iter().map(|g| g.vram_total_mb).sum()
    }

    fn live_workers(&self) -> usize {
        self.workers
            .iter()
            .filter(|w| w.health != Health::Stopped)
            .count()
    }

    fn model(&self, id: &str) -> Option<&ModelFit> {
        self.models_present.iter().find(|m| m.id == id)
    }
}

/// Size class used by [`ModelWant::Tier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Under 3 GB: routers, classifiers.
    Tiny,
    /// 3 to 9 GB.
    Small,
    /// 9 GB and up.
    Large,
}

impl Tier {
    pub fn of(size_mb: u64) -> Self {
        match size_mb {
            0..3000 => Self::Tiny,
            3000..9000 => Self::Small,
            _ => Self::Large,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ModelWant {
    Exact(String),
    AnyOf(Vec<String>),
    Tier(Tier),
}

impl ModelWant {
    fn label(&self) -> String {
        match self {
            Self::Exact(m) => m.clone(),
            Self::AnyOf(ms) => ms.join(" | "),
            Self::Tier(t) => format!("any {t:?} model").to_lowercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub model: ModelWant,
    pub est_tokens: u32,
    /// Thread id: keep a chat on the worker that holds its prompt cache.
    pub affinity: Option<String>,
    pub pin_host: Option<String>,
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Send the job to this worker now; its slot is taken.
    Run { host: String, worker: String },
    /// The job waits in the fleet queue; [`Fleet::next_queued`] releases it.
    Queue { position: u32, reason: String },
    /// No worker can take it soon; starting this one would. The job is queued too.
    NeedSpawn {
        host: String,
        model: String,
        ctx: u32,
        why: String,
    },
    Reject { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOutcome {
    pub ok: bool,
    pub tokens: u32,
    pub ms: u64,
}

/// Tunables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetConfig {
    /// Consecutive failures that mark a worker unhealthy.
    pub fail_threshold: u32,
    pub backoff_base_ms: u64,
    pub backoff_max_ms: u64,
    /// A chat waits for its cached worker only while that worker's queue is shorter than this.
    pub affinity_queue_max: u32,
    /// Weight of the newest tokens/s sample.
    pub ewma_alpha: f32,
    pub max_queue: usize,
    pub default_ctx: u32,
    pub default_lease_s: u32,
    /// Let placement propose `--parallel N` (see the module notes).
    pub allow_parallel_slots: bool,
    pub max_slots: u32,
    /// A host whose last status is older than this is taken offline (4 missed 15 s polls).
    pub stale_after_ms: u64,
    /// A worker started for queued jobs that has not reported by then is forgotten.
    pub spawn_timeout_ms: u64,
}

impl Default for FleetConfig {
    fn default() -> Self {
        Self {
            fail_threshold: 3,
            backoff_base_ms: 15_000,
            backoff_max_ms: 300_000,
            affinity_queue_max: 1,
            ewma_alpha: 0.3,
            max_queue: 64,
            default_ctx: 8192,
            default_lease_s: 3600,
            allow_parallel_slots: false,
            max_slots: 4,
            stale_after_ms: 60_000,
            spawn_timeout_ms: 600_000,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct WorkerRt {
    fails: u32,
    backoff_ms: u64,
    backoff_until_ms: u64,
    probing: bool,
}

#[derive(Debug, Clone)]
struct Running {
    host: String,
    worker: String,
    started_ms: u64,
}

#[derive(Debug, Clone)]
struct Queued {
    job: Job,
    seq: u64,
    enqueued_ms: u64,
    /// The worker holding this chat's cache, when the job waits for it.
    target: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub host: String,
    pub model: String,
    pub ctx: u32,
}

#[derive(Debug, Clone)]
struct PendingMove {
    from: String,
    to: String,
    model: String,
    new_worker: String,
}

/// Everything the scheduler knows.
#[derive(Debug, Clone)]
pub struct Fleet {
    hosts: Vec<HostState>,
    cfg: FleetConfig,
    rt: HashMap<(String, String), WorkerRt>,
    running: HashMap<JobId, Running>,
    queue: Vec<Queued>,
    affinity: HashMap<String, (String, String)>,
    pins: Vec<Pin>,
    draining: HashSet<String>,
    /// Workers taking no new jobs, stopped once idle.
    retiring: HashSet<(String, String)>,
    moves: Vec<PendingMove>,
    deferred: Vec<Action>,
    seq: u64,
    worker_seq: u64,
    clock_ms: u64,
    sizes: HashMap<String, u64>,
    /// Workers asked for by [`Fleet::spawn_for`] and not reported yet: kept as
    /// `Starting` across polls so a second job does not ask for another one.
    pending: HashMap<(String, String), (WorkerState, u64)>,
}

// --------------------------------------------------------------- commands

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UserCmd {
    Pause { host: String },
    Resume { host: String },
    SetPriority { host: String, priority: i32 },
    SetMaxWorkers { host: String, max: u32 },
    PinModel { host: String, model: String, ctx: u32 },
    Unpin { host: String, model: String },
    /// Finish running jobs, take no more, then stop the host's workers.
    Drain { host: String },
    StopWorker { host: String, worker: String },
    MoveModel { from: String, to: String, model: String },
    SetParallelSlots { host: String, worker: String, slots: u32 },
}

/// Something for the app to carry out. Remote hosts use the spawn gate
/// ([`Action::gate_request`]); [`LOCAL_HOST_ID`] uses the local engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Spawn {
        host: String,
        worker: WorkerId,
        model: ModelId,
        ctx: u32,
        lease_s: u32,
    },
    Stop { host: String, worker: WorkerId },
    /// Restart a worker with a new slot count (needs gate and agent support, see module notes).
    Restart {
        host: String,
        worker: WorkerId,
        slots: u32,
    },
    /// Preferences changed; write [`Fleet::prefs`] to `fleet.json`.
    SavePrefs,
}

impl Action {
    /// The gate request for a remote spawn or stop, given the port chosen for
    /// a spawn (see [`crate::spawn::free_port`]).
    pub fn gate_request(&self, port: u16) -> Option<Result<GateRequest>> {
        match self {
            Self::Spawn {
                worker,
                model,
                ctx,
                lease_s,
                ..
            } => Some(
                GateRequest::spawn(worker.clone(), model.clone(), *ctx, port, *lease_s)
                    .map_err(|e| ClusterError::Invalid(e.to_string())),
            ),
            Self::Stop { worker, .. } => Some(Ok(GateRequest::Stop {
                worker: worker.clone(),
            })),
            _ => None,
        }
    }
}

// ----------------------------------------------------------- status input

/// One worker as reported by a gate `status` or an agent poll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerStatus {
    pub id: String,
    pub model: String,
    pub ctx: u32,
    pub port: u16,
    pub slots: u32,
    pub started_ms: u64,
    pub lease_until_ms: Option<u64>,
    /// `None` keeps the health the fleet already has (a new worker starts as `Starting`).
    pub health: Option<Health>,
}

/// A host poll result for [`Fleet::ingest_status`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostStatus {
    pub online: bool,
    pub latency_ms: Option<u32>,
    pub gpus: Vec<GpuState>,
    pub ram_free_mb: u64,
    pub workers: Vec<WorkerStatus>,
    pub models_present: Vec<ModelFit>,
}

/// Worker list from a gate `status` reply. Gate workers have one slot; their
/// health comes from the worker's own `GET /node`.
pub fn workers_from_gate(status: &GateStatus) -> Vec<WorkerStatus> {
    status
        .workers
        .iter()
        .map(|w| WorkerStatus {
            id: w.worker.to_string(),
            model: w.model.to_string(),
            ctx: w.ctx,
            port: w.port,
            slots: 1,
            started_ms: w.started_ms,
            lease_until_ms: Some(w.expires_ms),
            health: None,
        })
        .collect()
}

// ---------------------------------------------------------------- views

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostView {
    #[serde(flatten)]
    pub state: HostState,
    pub draining: bool,
    pub running_jobs: u32,
    /// Free slots across ready workers.
    pub free_slots: u32,
    pub pins: Vec<Pin>,
    /// Per worker: when an unhealthy worker gets its next probe.
    pub retry_at_ms: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedView {
    pub job_id: JobId,
    pub model: String,
    pub priority: i32,
    pub waiting_ms: u64,
    pub waiting_for: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunningView {
    pub job_id: JobId,
    pub host: String,
    pub worker: String,
    pub running_ms: u64,
}

/// Everything a per-host control panel needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetView {
    pub hosts: Vec<HostView>,
    pub queue: Vec<QueuedView>,
    pub running: Vec<RunningView>,
    pub hints: Vec<Hint>,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hint {
    /// Start `model` on an idle host to take queued work.
    Spawn {
        host: String,
        model: String,
        message: String,
    },
    /// A worker keeps failing.
    Restart {
        host: String,
        worker: String,
        message: String,
    },
    /// Jobs wait for a model only a paused host has.
    Resume { host: String, message: String },
}

impl Hint {
    pub fn message(&self) -> &str {
        match self {
            Self::Spawn { message, .. }
            | Self::Restart { message, .. }
            | Self::Resume { message, .. } => message,
        }
    }
}

// ------------------------------------------------------------ placement

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    pub model: String,
    pub copies: u32,
    pub ctx: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gpu", content = "percent", rename_all = "snake_case")]
pub enum GpuLayers {
    /// Every layer on the GPU.
    All,
    /// About this share of the layers on the GPU, the rest in RAM.
    Partial(u8),
    /// CPU only.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub host: String,
    pub model: String,
    pub ctx: u32,
    pub gpu_layers_hint: GpuLayers,
    /// Parallel slots; each gets the full `ctx`.
    pub slots: u32,
    /// The model file must be copied or pulled to the host first.
    pub needs_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Placement {
    pub assignments: Vec<Assignment>,
    pub unplaced: Vec<(String, String)>,
    pub notes: Vec<String>,
}

/// Memory a model needs at a context size, in MB: `(weights + kv + overhead, kv)`.
///
/// Without the GGUF header this is an estimate: KV cache of `size / 40` MB per
/// 1k tokens (at least 16), which matches 7 to 14B GQA models at f16 KV within
/// about 30 %, plus 300 MB of compute buffers.
pub fn mem_need_mb(size_mb: u64, ctx: u32) -> (u64, u64) {
    let per_1k = (size_mb / 40).max(16);
    let kv = per_1k * u64::from(ctx).div_ceil(1024);
    (size_mb + kv + 300, kv)
}

/// VRAM kept free on every host: 10 % of total, at least 512 MB.
pub fn headroom_mb(vram_total_mb: u64) -> u64 {
    (vram_total_mb / 10).max(512)
}

fn mb(v: u64) -> String {
    format!("{:.1} GB", v as f64 / 1024.0)
}

// ----------------------------------------------------------------- fleet

impl Fleet {
    pub fn new(hosts: Vec<HostState>) -> Self {
        Self::with_config(hosts, FleetConfig::default())
    }

    pub fn with_config(hosts: Vec<HostState>, cfg: FleetConfig) -> Self {
        Self {
            hosts,
            cfg,
            rt: HashMap::new(),
            running: HashMap::new(),
            queue: Vec::new(),
            affinity: HashMap::new(),
            pins: Vec::new(),
            draining: HashSet::new(),
            retiring: HashSet::new(),
            moves: Vec::new(),
            deferred: Vec::new(),
            seq: 0,
            worker_seq: 0,
            clock_ms: 0,
            sizes: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub fn config(&self) -> &FleetConfig {
        &self.cfg
    }

    pub fn hosts(&self) -> &[HostState] {
        &self.hosts
    }

    pub fn host(&self, id: &str) -> Option<&HostState> {
        self.hosts.iter().find(|h| h.node_id == id)
    }

    fn host_mut(&mut self, id: &str) -> Option<&mut HostState> {
        self.hosts.iter_mut().find(|h| h.node_id == id)
    }

    /// Add a host, or replace the one with the same id.
    pub fn upsert_host(&mut self, host: HostState) {
        match self.host_mut(&host.node_id) {
            Some(h) => *h = host,
            None => self.hosts.push(host),
        }
    }

    /// Forget a host entirely: its workers, pins, running jobs and every
    /// queued job's wait for one of its workers (those jobs go to any worker).
    pub fn remove_host(&mut self, id: &str) {
        self.hosts.retain(|h| h.node_id != id);
        self.pins.retain(|p| p.host != id);
        self.draining.remove(id);
        self.retiring.retain(|(h, _)| h != id);
        self.affinity.retain(|_, (h, _)| h != id);
        self.rt.retain(|(h, _), _| h != id);
        self.running.retain(|_, r| r.host != id);
        self.pending.retain(|(h, _), _| h != id);
        self.moves.retain(|m| m.from != id && m.to != id);
        for q in &mut self.queue {
            if q.target.as_ref().is_some_and(|(h, _)| h == id) {
                q.target = None;
            }
        }
        self.recount_queued();
    }

    /// Take offline every host (other than this machine) whose last status is
    /// older than [`FleetConfig::stale_after_ms`], and forget spawns that never
    /// reported. Returns the hosts taken offline now.
    pub fn expire_stale(&mut self, now_ms: u64) -> Vec<String> {
        self.clock_ms = self.clock_ms.max(now_ms);
        let limit = self.cfg.stale_after_ms;
        let mut gone = Vec::new();
        for h in &mut self.hosts {
            if h.node_id == LOCAL_HOST_ID || h.last_seen_ms == 0 || !h.online {
                continue;
            }
            if now_ms.saturating_sub(h.last_seen_ms) > limit {
                h.online = false;
                gone.push(h.node_id.clone());
            }
        }
        let timeout = self.cfg.spawn_timeout_ms;
        let late: Vec<(String, String)> = self.pending.iter().filter(|(_, (_, at))| now_ms.saturating_sub(*at) > timeout).map(|(k, _)| k.clone()).collect();
        for (h, w) in late {
            self.spawn_finished(&h, &w);
        }
        gone
    }

    /// The spawn action for a [`Decision::NeedSpawn`], with the new worker
    /// shown as `Starting` until its host reports it (or [`Fleet::spawn_finished`]).
    pub fn spawn_for(&mut self, host: &str, model: &str, ctx: u32) -> std::result::Result<Action, String> {
        let action = self.spawn_action(host, model, ctx)?;
        if let Action::Spawn { worker, .. } = &action {
            let now = self.clock_ms;
            let w = WorkerState {
                id: worker.to_string(),
                model: model.to_string(),
                ctx,
                port: 0,
                slots: 1,
                busy: 0,
                queued: 0,
                tok_per_s: None,
                started_ms: now,
                lease_until_ms: None,
                health: Health::Starting,
            };
            self.pending.insert((host.to_string(), w.id.clone()), (w.clone(), now));
            if let Some(h) = self.host_mut(host) {
                h.workers.push(w);
            }
        }
        Ok(action)
    }

    /// A spawn from [`Fleet::spawn_for`] finished (it worked, failed, or the
    /// worker runs under another id): drop the placeholder unless the host
    /// already reported the worker.
    pub fn spawn_finished(&mut self, host: &str, worker: &str) {
        if self.pending.remove(&(host.to_string(), worker.to_string())).is_some() {
            if let Some(h) = self.host_mut(host) {
                h.workers.retain(|w| !(w.id == worker && w.port == 0 && w.health == Health::Starting));
            }
        }
    }

    /// A starting worker answered its health check: it takes jobs now.
    pub fn worker_ready(&mut self, host: &str, worker: &str) {
        if let Some(w) = self.worker_mut(host, worker) {
            if w.health == Health::Starting {
                w.health = if w.busy >= w.slots { Health::Busy } else { Health::Ready };
            }
        }
    }

    /// Queued jobs, oldest first (ids only).
    pub fn queued_ids(&self) -> Vec<JobId> {
        self.queue.iter().map(|q| q.job.id.clone()).collect()
    }

    fn worker(&self, host: &str, worker: &str) -> Option<&WorkerState> {
        self.host(host)?.workers.iter().find(|w| w.id == worker)
    }

    fn worker_mut(&mut self, host: &str, worker: &str) -> Option<&mut WorkerState> {
        self.host_mut(host)?.workers.iter_mut().find(|w| w.id == worker)
    }

    /// Record a model's file size for models no host has yet (placement of copies).
    pub fn note_model_size(&mut self, model: &str, size_mb: u64) {
        self.sizes.insert(model.to_string(), size_mb);
    }

    fn model_size(&self, model: &str) -> Option<u64> {
        self.hosts
            .iter()
            .find_map(|h| h.model(model).map(|m| m.size_mb))
            .or_else(|| self.sizes.get(model).copied())
    }

    fn matches(&self, want: &ModelWant, model: &str) -> bool {
        match want {
            ModelWant::Exact(m) => m == model,
            ModelWant::AnyOf(ms) => ms.iter().any(|m| m == model),
            ModelWant::Tier(t) => self.model_size(model).is_some_and(|s| Tier::of(s) == *t),
        }
    }

    /// The host takes new work at all.
    fn host_open(&self, h: &HostState, pin_host: Option<&str>) -> bool {
        h.online && !h.paused && !self.draining.contains(&h.node_id) && pin_host.is_none_or(|p| p == h.node_id)
    }

    /// The worker may receive a job (slot capacity is checked separately).
    fn worker_usable(&self, h: &HostState, w: &WorkerState, now: u64) -> bool {
        if self.retiring.contains(&(h.node_id.clone(), w.id.clone())) {
            return false;
        }
        if w.lease_until_ms.is_some_and(|t| t <= now) {
            return false;
        }
        match &w.health {
            Health::Ready | Health::Busy => true,
            Health::Unhealthy { .. } => {
                let rt = self.rt.get(&(h.node_id.clone(), w.id.clone()));
                // One probe job after the backoff, on an otherwise idle worker.
                rt.is_some_and(|r| !r.probing && now >= r.backoff_until_ms) && w.busy == 0
            }
            Health::Starting | Health::Stopped => false,
        }
    }

    /// Best worker with a free slot for `job`: lowest load, then host priority,
    /// then speed, then fewer busy slots on the host, then host order.
    fn pick_free(&self, job: &Job, now: u64) -> Option<(String, String)> {
        let mut best: Option<(&HostState, &WorkerState, usize)> = None;
        for (hi, h) in self.hosts.iter().enumerate() {
            if !self.host_open(h, job.pin_host.as_deref()) {
                continue;
            }
            for w in &h.workers {
                if !self.matches(&job.model, &w.model)
                    || w.busy >= w.slots
                    || !self.worker_usable(h, w, now)
                {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((bh, bw, bi)) => {
                        // busy/slots compared without division.
                        let load = u64::from(w.busy) * u64::from(bw.slots.max(1));
                        let bload = u64::from(bw.busy) * u64::from(w.slots.max(1));
                        let host_busy = |x: &HostState| x.workers.iter().map(|w| w.busy).sum::<u32>();
                        load.cmp(&bload)
                            .then(bh.priority.cmp(&h.priority))
                            .then(
                                bw.tok_per_s
                                    .unwrap_or(0.0)
                                    .partial_cmp(&w.tok_per_s.unwrap_or(0.0))
                                    .unwrap_or(std::cmp::Ordering::Equal),
                            )
                            .then(host_busy(h).cmp(&host_busy(bh)))
                            .then(hi.cmp(&bi))
                            .is_lt()
                    }
                };
                if better {
                    best = Some((h, w, hi));
                }
            }
        }
        best.map(|(h, w, _)| (h.node_id.clone(), w.id.clone()))
    }

    fn take_slot(&mut self, job: &Job, host: &str, worker: &str, now: u64) {
        let key = (host.to_string(), worker.to_string());
        if let Some(w) = self.worker_mut(host, worker) {
            w.busy += 1;
            if matches!(w.health, Health::Unhealthy { .. }) {
                self.rt.entry(key).or_default().probing = true;
            } else if w.busy >= w.slots {
                w.health = Health::Busy;
            }
        }
        self.running.insert(
            job.id.clone(),
            Running {
                host: host.to_string(),
                worker: worker.to_string(),
                started_ms: now,
            },
        );
        if let Some(thread) = &job.affinity {
            self.affinity
                .insert(thread.clone(), (host.to_string(), worker.to_string()));
        }
    }

    /// The worker holding this chat's cache, if it can still serve the job.
    fn affinity_target(&self, job: &Job, now: u64) -> Option<(String, String)> {
        let (h, w) = self.affinity.get(job.affinity.as_ref()?)?;
        let host = self.host(h)?;
        let worker = host.workers.iter().find(|x| &x.id == w)?;
        (self.host_open(host, job.pin_host.as_deref())
            && self.matches(&job.model, &worker.model)
            && self.worker_usable(host, worker, now))
        .then(|| (h.clone(), w.clone()))
    }

    /// Best host to start a worker for `job` on: open, below its worker limit,
    /// with a file that fits. Returns `(host, model, ctx, why)`.
    fn spawn_option(&self, job: &Job) -> Option<(String, String, u32, String)> {
        let mut best: Option<(&HostState, &ModelFit, (bool, u64, i32))> = None;
        for h in &self.hosts {
            if !self.host_open(h, job.pin_host.as_deref()) || h.live_workers() as u32 >= h.max_workers {
                continue;
            }
            for m in &h.models_present {
                if !self.matches(&job.model, &m.id) || !(m.fits_gpu || m.fits_split) {
                    continue;
                }
                let score = (m.fits_gpu, h.vram_free_mb(), h.priority);
                if best.as_ref().is_none_or(|(_, _, s)| score > *s) {
                    best = Some((h, m, score));
                }
            }
        }
        best.map(|(h, m, _)| {
            let ctx = self
                .pins
                .iter()
                .find(|p| p.host == h.node_id && p.model == m.id)
                .map(|p| p.ctx)
                .unwrap_or(self.cfg.default_ctx);
            let fit = if m.fits_gpu { "fits in GPU" } else { "fits split GPU/RAM" };
            let why = format!(
                "{} is on {} and {fit} ({} VRAM free); {} of {} workers in use",
                m.id,
                h.name,
                mb(h.vram_free_mb()),
                h.live_workers(),
                h.max_workers
            );
            (h.node_id.clone(), m.id.clone(), ctx, why)
        })
    }

    fn enqueue(&mut self, job: &Job, now: u64, target: Option<(String, String)>) -> u32 {
        self.seq += 1;
        self.queue.push(Queued {
            job: job.clone(),
            seq: self.seq,
            enqueued_ms: now,
            target,
        });
        self.recount_queued();
        // Position among jobs that run before it.
        self.queue
            .iter()
            .filter(|q| q.job.priority >= job.priority && q.seq <= self.seq)
            .count() as u32
    }

    fn recount_queued(&mut self) {
        let mut counts: HashMap<(String, String), u32> = HashMap::new();
        for q in &self.queue {
            if let Some(t) = &q.target {
                *counts.entry(t.clone()).or_default() += 1;
            }
        }
        for h in &mut self.hosts {
            for w in &mut h.workers {
                w.queued = counts
                    .get(&(h.node_id.clone(), w.id.clone()))
                    .copied()
                    .unwrap_or(0);
            }
        }
    }

    /// Decide where `job` runs. `Run` takes a slot at once; `Queue` and
    /// `NeedSpawn` put the job in the queue.
    pub fn dispatch(&mut self, job: &Job, now_ms: u64) -> Decision {
        self.expire_stale(now_ms);
        if self.running.contains_key(&job.id) || self.queue.iter().any(|q| q.job.id == job.id) {
            return Decision::Reject {
                reason: format!("job {} is already scheduled", job.id),
            };
        }
        if let Some(p) = &job.pin_host {
            match self.host(p) {
                None => return Decision::Reject { reason: format!("unknown host {p}") },
                Some(h) if !h.online => return Decision::Reject { reason: format!("{} is offline", h.name) },
                _ => {}
            }
        }
        // 1. The chat's cached worker, when it is free or its queue is short.
        if let Some((h, w)) = self.affinity_target(job, now_ms) {
            let worker = self.worker(&h, &w).cloned();
            if let Some(worker) = worker {
                if worker.busy < worker.slots {
                    self.take_slot(job, &h, &w, now_ms);
                    return Decision::Run { host: h, worker: w };
                }
                if worker.queued < self.cfg.affinity_queue_max && self.queue.len() < self.cfg.max_queue {
                    let position = self.enqueue(job, now_ms, Some((h.clone(), w.clone())));
                    return Decision::Queue {
                        position,
                        reason: format!("waiting for {w} on {h}, which holds this chat's prompt cache"),
                    };
                }
            }
        }
        // 2. Least-loaded free worker.
        if let Some((h, w)) = self.pick_free(job, now_ms) {
            self.take_slot(job, &h, &w, now_ms);
            return Decision::Run { host: h, worker: w };
        }
        if self.queue.len() >= self.cfg.max_queue {
            return Decision::Reject {
                reason: format!("the queue is full ({} jobs)", self.cfg.max_queue),
            };
        }
        // 3. Every matching worker is full, or there is none.
        let busy_match = self.hosts.iter().any(|h| {
            self.host_open(h, job.pin_host.as_deref())
                && h.workers.iter().any(|w| {
                    self.matches(&job.model, &w.model)
                        && (self.worker_usable(h, w, now_ms) || w.health == Health::Starting)
                })
        });
        // Do not ask for another worker while one for this model is already starting.
        let starting = self.hosts.iter().any(|h| {
            h.workers
                .iter()
                .any(|w| w.health == Health::Starting && self.matches(&job.model, &w.model))
        });
        if !starting {
            if let Some((host, model, ctx, why)) = self.spawn_option(job) {
                self.enqueue(job, now_ms, None);
                return Decision::NeedSpawn { host, model, ctx, why };
            }
        }
        if busy_match {
            let position = self.enqueue(job, now_ms, None);
            let reason = if starting {
                format!("a worker for {} is starting", job.model.label())
            } else {
                format!("every worker serving {} is busy", job.model.label())
            };
            return Decision::Queue { position, reason };
        }
        Decision::Reject {
            reason: self.why_no_worker(job),
        }
    }

    fn why_no_worker(&self, job: &Job) -> String {
        let want = job.model.label();
        let any_file = self
            .hosts
            .iter()
            .any(|h| h.models_present.iter().any(|m| self.matches(&job.model, &m.id)));
        if !any_file {
            return format!("no host has {want}; pull or copy it to a host first");
        }
        let open: Vec<&HostState> = self
            .hosts
            .iter()
            .filter(|h| self.host_open(h, job.pin_host.as_deref()))
            .collect();
        if open.is_empty() {
            return "every host that could run it is paused, draining or offline".into();
        }
        if open.iter().all(|h| h.live_workers() as u32 >= h.max_workers) {
            return format!("no worker serves {want} and every open host is at its worker limit");
        }
        format!("{want} does not fit in the free memory of any open host")
    }

    /// A job finished. Unknown ids are ignored (returns `false`).
    pub fn complete(&mut self, job_id: &str, outcome: JobOutcome) -> bool {
        let Some(run) = self.running.remove(job_id) else {
            return false;
        };
        let key = (run.host.clone(), run.worker.clone());
        let now = self.clock_ms;
        let cfg = self.cfg.clone();
        let rt = self.rt.entry(key.clone()).or_default();
        let was_probe = std::mem::take(&mut rt.probing);
        let new_health = if outcome.ok {
            rt.fails = 0;
            rt.backoff_ms = 0;
            None
        } else {
            rt.fails += 1;
            if rt.fails >= cfg.fail_threshold || was_probe {
                rt.backoff_ms = if rt.backoff_ms == 0 {
                    cfg.backoff_base_ms
                } else {
                    (rt.backoff_ms * 2).min(cfg.backoff_max_ms)
                };
                rt.backoff_until_ms = now + rt.backoff_ms;
                Some(Health::Unhealthy {
                    reason: format!(
                        "{} consecutive failures; next try in {} s",
                        rt.fails,
                        rt.backoff_ms / 1000
                    ),
                })
            } else {
                None
            }
        };
        if let Some(w) = self.worker_mut(&run.host, &run.worker) {
            w.busy = w.busy.saturating_sub(1);
            if outcome.ok && outcome.tokens > 0 && outcome.ms > 0 {
                let rate = outcome.tokens as f32 * 1000.0 / outcome.ms as f32;
                w.tok_per_s = Some(match w.tok_per_s {
                    Some(old) => old + cfg.ewma_alpha * (rate - old),
                    None => rate,
                });
            }
            match new_health {
                Some(h) => w.health = h,
                None if (outcome.ok || !matches!(w.health, Health::Unhealthy { .. }))
                    && w.health != Health::Stopped
                    && w.health != Health::Starting =>
                {
                    w.health = if w.busy >= w.slots { Health::Busy } else { Health::Ready };
                }
                None => {}
            }
        }
        self.stop_idle_retiring();
        true
    }

    fn stop_idle_retiring(&mut self) {
        let idle: Vec<(String, String)> = self
            .retiring
            .iter()
            .filter(|(h, w)| self.worker(h, w).is_none_or(|x| x.busy == 0))
            .cloned()
            .collect();
        for (h, w) in idle {
            self.retiring.remove(&(h.clone(), w.clone()));
            if let Some(worker) = self.worker_mut(&h, &w) {
                worker.health = Health::Stopped;
            }
            if let Ok(id) = WorkerId::new(&w) {
                self.deferred.push(Action::Stop { host: h, worker: id });
            }
        }
    }

    /// Actions that became due on their own: stops after a drain or move once
    /// the workers are idle.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.deferred)
    }

    /// Queued jobs that can run now, highest priority first (then oldest).
    /// Each returned job holds its slot.
    pub fn next_queued(&mut self, now_ms: u64) -> Vec<(JobId, String, String)> {
        self.expire_stale(now_ms);
        let mut order: Vec<usize> = (0..self.queue.len()).collect();
        order.sort_by(|&a, &b| {
            let (qa, qb) = (&self.queue[a], &self.queue[b]);
            qb.job.priority.cmp(&qa.job.priority).then(qa.seq.cmp(&qb.seq))
        });
        let mut started = Vec::new();
        let mut taken: HashSet<usize> = HashSet::new();
        for i in order {
            let q = self.queue[i].clone();
            let target_ok = q.target.as_ref().and_then(|_| self.affinity_target(&q.job, now_ms));
            let choice = match target_ok {
                // Waiting for the cached worker: run only there.
                Some((h, w)) => self
                    .worker(&h, &w)
                    .filter(|x| x.busy < x.slots)
                    .map(|_| (h, w)),
                None => self.pick_free(&q.job, now_ms),
            };
            if let Some((h, w)) = choice {
                self.take_slot(&q.job, &h, &w, now_ms);
                started.push((q.job.id.clone(), h, w));
                taken.insert(i);
            }
        }
        let mut idx = 0;
        self.queue.retain(|_| {
            let keep = !taken.contains(&idx);
            idx += 1;
            keep
        });
        self.recount_queued();
        started
    }

    /// Drop a queued or running job without a result (cancelled by the user).
    pub fn cancel(&mut self, job_id: &str) {
        self.queue.retain(|q| q.job.id != job_id);
        if let Some(run) = self.running.remove(job_id) {
            if let Some(w) = self.worker_mut(&run.host, &run.worker) {
                w.busy = w.busy.saturating_sub(1);
                if w.health == Health::Busy {
                    w.health = Health::Ready;
                }
            }
            self.rt.entry((run.host, run.worker)).or_default().probing = false;
        }
        self.recount_queued();
        self.stop_idle_retiring();
    }

    /// Merge a poll of one host. Busy counts, tokens/s and failure state are
    /// kept for workers that are still there; workers no longer reported are removed.
    pub fn ingest_status(&mut self, node_id: &str, status: HostStatus) {
        let now = self.clock_ms;
        self.ingest_status_at(node_id, status, now);
    }

    /// [`Fleet::ingest_status`] at a known time: an online status refreshes
    /// the host's `last_seen_ms` (see [`Fleet::expire_stale`]).
    pub fn ingest_status_at(&mut self, node_id: &str, mut status: HostStatus, now_ms: u64) {
        self.clock_ms = self.clock_ms.max(now_ms);
        // Workers being spawned stay visible until the host reports them.
        let reported: HashSet<String> = status.workers.iter().map(|w| w.id.clone()).collect();
        let mut keep_pending = Vec::new();
        self.pending.retain(|(h, w), (state, _)| {
            if h != node_id {
                return true;
            }
            if reported.contains(w) {
                return false;
            }
            keep_pending.push(state.clone());
            true
        });
        let Some(host) = self.host_mut(node_id) else {
            return;
        };
        if status.online {
            host.last_seen_ms = now_ms.max(1);
        }
        for p in keep_pending {
            status.workers.push(WorkerStatus {
                id: p.id.clone(),
                model: p.model.clone(),
                ctx: p.ctx,
                port: p.port,
                slots: p.slots,
                started_ms: p.started_ms,
                lease_until_ms: None,
                health: Some(Health::Starting),
            });
        }
        host.online = status.online;
        host.latency_ms = status.latency_ms;
        host.gpus = status.gpus;
        host.ram_free_mb = status.ram_free_mb;
        host.models_present = status.models_present;
        let old: HashMap<String, WorkerState> =
            host.workers.drain(..).map(|w| (w.id.clone(), w)).collect();
        for ws in status.workers {
            let prev = old.get(&ws.id);
            let mut health = ws
                .health
                .clone()
                .or_else(|| prev.map(|p| p.health.clone()))
                .unwrap_or(Health::Starting);
            let busy = prev.map(|p| p.busy).unwrap_or(0);
            // A failing worker stays unhealthy until a probe succeeds, whatever the poll says.
            if let Some(Health::Unhealthy { .. }) = prev.map(|p| &p.health) {
                if matches!(health, Health::Ready | Health::Busy) {
                    health = prev.map(|p| p.health.clone()).unwrap_or(health);
                }
            }
            if matches!(health, Health::Ready | Health::Busy) {
                health = if busy >= ws.slots.max(1) { Health::Busy } else { Health::Ready };
            }
            host.workers.push(WorkerState {
                id: ws.id.clone(),
                model: ws.model,
                ctx: ws.ctx,
                port: ws.port,
                slots: ws.slots.max(1),
                busy,
                queued: prev.map(|p| p.queued).unwrap_or(0),
                tok_per_s: prev.and_then(|p| p.tok_per_s),
                started_ms: ws.started_ms,
                lease_until_ms: ws.lease_until_ms,
                health,
            });
        }
        let live: HashSet<String> = host.workers.iter().map(|w| w.id.clone()).collect();
        self.rt.retain(|(h, w), _| h != node_id || live.contains(w));
        self.retiring.retain(|(h, w)| h != node_id || live.contains(w));
        self.affinity.retain(|_, (h, w)| h != node_id || live.contains(w));

        // A move completes once the new worker is ready: the old ones retire.
        let ready_moves: Vec<PendingMove> = self
            .moves
            .iter()
            .filter(|m| {
                m.to == node_id
                    && self
                        .worker(&m.to, &m.new_worker)
                        .is_some_and(|w| matches!(w.health, Health::Ready | Health::Busy))
            })
            .cloned()
            .collect();
        for m in &ready_moves {
            let olds: Vec<String> = self
                .host(&m.from)
                .map(|h| {
                    h.workers
                        .iter()
                        .filter(|w| w.model == m.model && w.health != Health::Stopped)
                        .map(|w| w.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            for w in olds {
                self.retiring.insert((m.from.clone(), w));
            }
        }
        self.moves
            .retain(|m| !ready_moves.iter().any(|r| r.new_worker == m.new_worker && r.to == m.to));
        // Drained hosts stop workers as they go idle.
        if self.draining.contains(node_id) {
            let ids: Vec<String> = self
                .host(node_id)
                .map(|h| h.workers.iter().filter(|w| w.health != Health::Stopped).map(|w| w.id.clone()).collect())
                .unwrap_or_default();
            for w in ids {
                self.retiring.insert((node_id.to_string(), w));
            }
        }
        self.recount_queued();
        self.stop_idle_retiring();
    }

    fn new_worker_id(&mut self, host: &str) -> WorkerId {
        loop {
            self.worker_seq += 1;
            let id = format!("fw{}", self.worker_seq);
            if self.worker(host, &id).is_none() {
                return WorkerId::new(&id).expect("fw<n> is a valid worker id");
            }
        }
    }

    /// The spawn action for `model` on `host`, checked against the host's state.
    pub fn spawn_action(&mut self, host: &str, model: &str, ctx: u32) -> std::result::Result<Action, String> {
        let h = self.host(host).ok_or_else(|| format!("unknown host {host}"))?;
        if !h.online {
            return Err(format!("{} is offline", h.name));
        }
        if h.live_workers() as u32 >= h.max_workers {
            return Err(format!("{} already runs {} of {} workers", h.name, h.live_workers(), h.max_workers));
        }
        if h.model(model).is_none() {
            return Err(format!("{model} is not on {}; copy or pull it first", h.name));
        }
        let model = ModelId::new(model).map_err(|e| e.to_string())?;
        if !(crate::spawn::CTX_MIN..=crate::spawn::CTX_MAX).contains(&ctx) {
            return Err("context size out of range".into());
        }
        let worker = self.new_worker_id(host);
        Ok(Action::Spawn {
            host: host.to_string(),
            worker,
            model,
            ctx,
            lease_s: self.cfg.default_lease_s,
        })
    }

    /// Carry out a user command on the fleet state and return what the app must do.
    pub fn apply(&mut self, cmd: UserCmd) -> std::result::Result<Vec<Action>, String> {
        let need = |f: &Fleet, h: &str| -> std::result::Result<(), String> {
            f.host(h).map(|_| ()).ok_or_else(|| format!("unknown host {h}"))
        };
        match cmd {
            UserCmd::Pause { host } => {
                need(self, &host)?;
                self.host_mut(&host).expect("checked").paused = true;
                Ok(vec![Action::SavePrefs])
            }
            UserCmd::Resume { host } => {
                need(self, &host)?;
                self.host_mut(&host).expect("checked").paused = false;
                self.draining.remove(&host);
                Ok(vec![Action::SavePrefs])
            }
            UserCmd::SetPriority { host, priority } => {
                need(self, &host)?;
                self.host_mut(&host).expect("checked").priority = priority;
                Ok(vec![Action::SavePrefs])
            }
            UserCmd::SetMaxWorkers { host, max } => {
                need(self, &host)?;
                if !(1..=32).contains(&max) {
                    return Err("max workers must be 1 to 32".into());
                }
                self.host_mut(&host).expect("checked").max_workers = max;
                Ok(vec![Action::SavePrefs])
            }
            UserCmd::PinModel { host, model, ctx } => {
                need(self, &host)?;
                ModelId::new(&model).map_err(|e| e.to_string())?;
                let has_worker = self
                    .host(&host)
                    .is_some_and(|h| h.workers.iter().any(|w| w.model == model && w.health != Health::Stopped));
                let spawn = if has_worker {
                    None
                } else {
                    Some(self.spawn_action(&host, &model, ctx)?)
                };
                self.pins.retain(|p| !(p.host == host && p.model == model));
                self.pins.push(Pin { host, model, ctx });
                Ok(spawn.into_iter().chain([Action::SavePrefs]).collect())
            }
            UserCmd::Unpin { host, model } => {
                let before = self.pins.len();
                self.pins.retain(|p| !(p.host == host && p.model == model));
                if self.pins.len() == before {
                    return Err(format!("{model} is not pinned on {host}"));
                }
                Ok(vec![Action::SavePrefs])
            }
            UserCmd::Drain { host } => {
                need(self, &host)?;
                self.draining.insert(host.clone());
                let ids: Vec<String> = self
                    .host(&host)
                    .map(|h| h.workers.iter().filter(|w| w.health != Health::Stopped).map(|w| w.id.clone()).collect())
                    .unwrap_or_default();
                for w in ids {
                    self.retiring.insert((host.clone(), w));
                }
                // Jobs queued for this host's workers may go elsewhere now.
                for q in &mut self.queue {
                    if q.target.as_ref().is_some_and(|(h, _)| h == &host) {
                        q.target = None;
                    }
                }
                self.recount_queued();
                self.stop_idle_retiring();
                Ok(self.take_actions())
            }
            UserCmd::StopWorker { host, worker } => {
                let id = WorkerId::new(&worker).map_err(|e| e.to_string())?;
                let w = self
                    .worker_mut(&host, &worker)
                    .ok_or_else(|| format!("no worker {worker} on {host}"))?;
                w.health = Health::Stopped;
                self.retiring.remove(&(host.clone(), worker));
                Ok(vec![Action::Stop { host, worker: id }])
            }
            UserCmd::MoveModel { from, to, model } => {
                need(self, &from)?;
                if from == to {
                    return Err("source and target host are the same".into());
                }
                let ctx = self
                    .host(&from)
                    .and_then(|h| h.workers.iter().find(|w| w.model == model).map(|w| w.ctx))
                    .ok_or_else(|| format!("{model} is not running on {from}"))?;
                let spawn = self.spawn_action(&to, &model, ctx)?;
                if let Action::Spawn { worker, .. } = &spawn {
                    self.moves.push(PendingMove {
                        from,
                        to,
                        model,
                        new_worker: worker.to_string(),
                    });
                }
                Ok(vec![spawn])
            }
            UserCmd::SetParallelSlots { host, worker, slots } => {
                let id = WorkerId::new(&worker).map_err(|e| e.to_string())?;
                if !(1..=self.cfg.max_slots).contains(&slots) {
                    return Err(format!("slots must be 1 to {}", self.cfg.max_slots));
                }
                let w = self
                    .worker(&host, &worker)
                    .ok_or_else(|| format!("no worker {worker} on {host}"))?;
                if w.slots == slots {
                    return Ok(Vec::new());
                }
                // The slot count changes when the restarted worker reports it.
                Ok(vec![Action::Restart { host, worker: id, slots }])
            }
        }
    }

    /// Workers serving `model`, as `(host, worker)`.
    fn workers_of(&self, model: &str) -> Vec<(&HostState, &WorkerState)> {
        self.hosts
            .iter()
            .flat_map(|h| h.workers.iter().map(move |w| (h, w)))
            .filter(|(_, w)| w.model == model && w.health != Health::Stopped)
            .collect()
    }

    /// The model a queued job would most likely use: an exact id, or the first
    /// matching model a host has.
    fn queued_model(&self, job: &Job) -> Option<String> {
        match &job.model {
            ModelWant::Exact(m) => Some(m.clone()),
            want => self
                .hosts
                .iter()
                .flat_map(|h| h.workers.iter().map(|w| w.model.clone()).chain(h.models_present.iter().map(|m| m.id.clone())))
                .find(|m| self.matches(want, m)),
        }
    }

    /// Suggestions for the control panel.
    pub fn rebalance_hint(&self) -> Vec<Hint> {
        let mut hints = Vec::new();
        let mut per_model: BTreeMap<String, u32> = BTreeMap::new();
        for q in &self.queue {
            if let Some(m) = self.queued_model(&q.job) {
                *per_model.entry(m).or_default() += 1;
            }
        }
        for (model, n) in &per_model {
            let serving: Vec<&str> = self.workers_of(model).iter().map(|(h, _)| h.name.as_str()).collect();
            let on = if serving.is_empty() {
                "no host".to_string()
            } else {
                serving.join(", ")
            };
            let idle = self.hosts.iter().filter(|h| {
                h.online
                    && !h.paused
                    && !self.draining.contains(&h.node_id)
                    && h.workers.iter().all(|w| w.busy == 0)
                    && (h.live_workers() as u32) < h.max_workers
                    && !h.workers.iter().any(|w| &w.model == model && w.health != Health::Stopped)
            });
            let mut offered = false;
            for h in idle {
                if let Some(m) = h.model(model).filter(|m| m.fits_gpu || m.fits_split) {
                    let size = mem_need_mb(m.size_mb, self.cfg.default_ctx).0;
                    hints.push(Hint::Spawn {
                        host: h.node_id.clone(),
                        model: model.clone(),
                        message: format!(
                            "{} is idle while {n} job{} queue for {model} on {on}; spawn {model} on {} (needs about {}, {} free)",
                            h.name,
                            if *n == 1 { "" } else { "s" },
                            h.name,
                            mb(size),
                            mb(h.vram_free_mb())
                        ),
                    });
                    offered = true;
                    break;
                }
            }
            if !offered {
                if let Some(h) = self
                    .hosts
                    .iter()
                    .find(|h| h.paused && h.online && h.model(model).is_some())
                {
                    hints.push(Hint::Resume {
                        host: h.node_id.clone(),
                        message: format!("{n} job(s) wait for {model}; {} has it but is paused", h.name),
                    });
                }
            }
        }
        for h in &self.hosts {
            for w in &h.workers {
                if let Health::Unhealthy { reason } = &w.health {
                    hints.push(Hint::Restart {
                        host: h.node_id.clone(),
                        worker: w.id.clone(),
                        message: format!("{} on {} is unhealthy ({reason}); restart it or stop it", w.id, h.name),
                    });
                }
            }
        }
        hints
    }

    pub fn snapshot(&self) -> FleetView {
        let now = self.clock_ms;
        let hosts = self
            .hosts
            .iter()
            .map(|h| {
                let running_jobs = self.running.values().filter(|r| r.host == h.node_id).count() as u32;
                let free_slots = h
                    .workers
                    .iter()
                    .filter(|w| matches!(w.health, Health::Ready | Health::Busy))
                    .map(|w| w.slots.saturating_sub(w.busy))
                    .sum();
                let retry_at_ms = h
                    .workers
                    .iter()
                    .filter(|w| matches!(w.health, Health::Unhealthy { .. }))
                    .filter_map(|w| {
                        self.rt
                            .get(&(h.node_id.clone(), w.id.clone()))
                            .map(|r| (w.id.clone(), r.backoff_until_ms))
                    })
                    .collect();
                HostView {
                    state: h.clone(),
                    draining: self.draining.contains(&h.node_id),
                    running_jobs,
                    free_slots,
                    pins: self.pins.iter().filter(|p| p.host == h.node_id).cloned().collect(),
                    retry_at_ms,
                }
            })
            .collect();
        let mut queue: Vec<&Queued> = self.queue.iter().collect();
        queue.sort_by(|a, b| b.job.priority.cmp(&a.job.priority).then(a.seq.cmp(&b.seq)));
        let mut running: Vec<RunningView> = self
            .running
            .iter()
            .map(|(id, r)| RunningView {
                job_id: id.clone(),
                host: r.host.clone(),
                worker: r.worker.clone(),
                running_ms: now.saturating_sub(r.started_ms),
            })
            .collect();
        running.sort_by(|a, b| a.job_id.cmp(&b.job_id));
        FleetView {
            hosts,
            queue: queue
                .into_iter()
                .map(|q| QueuedView {
                    job_id: q.job.id.clone(),
                    model: q.job.model.label(),
                    priority: q.job.priority,
                    waiting_ms: now.saturating_sub(q.enqueued_ms),
                    waiting_for: q.target.as_ref().map(|(h, w)| format!("{w}@{h}")),
                })
                .collect(),
            running,
            hints: self.rebalance_hint(),
            now_ms: now,
        }
    }

    /// Bin-pack `wants` onto hosts by free VRAM, largest models first.
    ///
    /// Each copy goes to an open host below its worker limit, preferring, in
    /// order: a host without a copy of that model yet (parallelism), a full GPU
    /// fit over a GPU/RAM split, a host that already has the file, then the
    /// tightest fit (so big models keep room on big GPUs), then host priority.
    pub fn plan_placement(&self, wants: &[Want]) -> Placement {
        let mut out = Placement::default();
        let mut used_vram: HashMap<String, u64> = HashMap::new();
        let mut used_ram: HashMap<String, u64> = HashMap::new();
        let mut planned: HashMap<String, u32> = HashMap::new();
        let mut copies_on: HashMap<(String, String), u32> = HashMap::new();

        let mut order: Vec<&Want> = wants.iter().collect();
        order.sort_by_key(|w| std::cmp::Reverse(self.model_size(&w.model).unwrap_or(0)));

        for want in order {
            let Some(size) = self.model_size(&want.model) else {
                out.unplaced.push((want.model.clone(), "no host has this model file, so its size is unknown".into()));
                continue;
            };
            let ctx = want.ctx.clamp(crate::spawn::CTX_MIN, crate::spawn::CTX_MAX);
            let (need, kv) = mem_need_mb(size, ctx);
            for copy in 1..=want.copies.max(1) {
                // (host, avail vram, gpu layers, has file, spread)
                let mut best: Option<(&HostState, u64, GpuLayers, bool, bool, u64)> = None;
                let mut refusals: Vec<String> = Vec::new();
                for h in &self.hosts {
                    if !h.online || h.paused || self.draining.contains(&h.node_id) {
                        refusals.push(format!("{} is offline, paused or draining", h.name));
                        continue;
                    }
                    let count = h.live_workers() as u32 + planned.get(&h.node_id).copied().unwrap_or(0);
                    if count >= h.max_workers {
                        refusals.push(format!("{} is at its limit of {} workers", h.name, h.max_workers));
                        continue;
                    }
                    let avail = (h.vram_free_mb())
                        .saturating_sub(headroom_mb(h.vram_total_mb()))
                        .saturating_sub(used_vram.get(&h.node_id).copied().unwrap_or(0));
                    let ram = h.ram_free_mb.saturating_sub(used_ram.get(&h.node_id).copied().unwrap_or(0));
                    let layers = if avail >= need {
                        GpuLayers::All
                    } else if avail + ram.saturating_sub(1024) >= need {
                        let gpu_part = avail.saturating_sub(kv + 300);
                        let pct = (gpu_part * 100 / size.max(1)).min(99) as u8;
                        if pct == 0 { GpuLayers::None } else { GpuLayers::Partial(pct) }
                    } else {
                        refusals.push(format!(
                            "{} has {} VRAM and {} RAM free, {} needed",
                            h.name,
                            mb(avail),
                            mb(ram),
                            mb(need)
                        ));
                        continue;
                    };
                    let has_file = h.model(&want.model).is_some();
                    let spread = copies_on.get(&(h.node_id.clone(), want.model.clone())).copied().unwrap_or(0) == 0;
                    let leftover = avail.saturating_sub(need);
                    let rank = |l: GpuLayers| match l {
                        GpuLayers::All => 2,
                        GpuLayers::Partial(_) => 1,
                        GpuLayers::None => 0,
                    };
                    let better = match &best {
                        None => true,
                        Some((bh, _, bl, bf, bs, bleft)) => (spread, rank(layers), has_file)
                            .cmp(&(*bs, rank(*bl), *bf))
                            .then(bleft.cmp(&leftover))
                            .then(h.priority.cmp(&bh.priority))
                            .is_gt(),
                    };
                    if better {
                        best = Some((h, avail, layers, has_file, spread, leftover));
                    }
                }
                let Some((h, avail, layers, has_file, spread, _)) = best else {
                    let why = if refusals.is_empty() {
                        "there are no hosts".to_string()
                    } else {
                        refusals.join("; ")
                    };
                    out.unplaced.push((want.model.clone(), format!("copy {copy}: {why}")));
                    continue;
                };
                // Slots: only while every slot keeps the full requested context.
                let mut slots = 1;
                if self.cfg.allow_parallel_slots && layers == GpuLayers::All {
                    while slots < self.cfg.max_slots && need + kv * u64::from(slots) <= avail {
                        slots += 1;
                    }
                }
                let gpu_need = match layers {
                    GpuLayers::All => need + kv * u64::from(slots - 1),
                    _ => avail,
                };
                *used_vram.entry(h.node_id.clone()).or_default() += gpu_need;
                if layers != GpuLayers::All {
                    *used_ram.entry(h.node_id.clone()).or_default() += need.saturating_sub(avail);
                }
                *planned.entry(h.node_id.clone()).or_default() += 1;
                *copies_on.entry((h.node_id.clone(), want.model.clone())).or_default() += 1;
                let fit = match layers {
                    GpuLayers::All => format!("fits fully in GPU ({} needed, {} free after headroom)", mb(need), mb(avail)),
                    GpuLayers::Partial(p) => format!("about {p}% of layers on GPU, the rest in RAM ({} needed, {} VRAM free)", mb(need), mb(avail)),
                    GpuLayers::None => format!("runs on CPU from RAM ({} needed)", mb(need)),
                };
                let mut note = format!("{} copy {copy} -> {}: {fit}", want.model, h.name);
                note.push_str(if has_file { "; file already there" } else { "; file must be copied or pulled first" });
                if !spread {
                    note.push_str("; second copy on the same host because no other host had room");
                }
                if slots > 1 {
                    note.push_str(&format!(
                        "; {slots} parallel slots of {ctx} tokens each (server context {})",
                        u64::from(slots) * u64::from(ctx)
                    ));
                }
                out.notes.push(note);
                out.assignments.push(Assignment {
                    host: h.node_id.clone(),
                    model: want.model.clone(),
                    ctx,
                    gpu_layers_hint: layers,
                    slots,
                    needs_file: !has_file,
                });
            }
        }
        out
    }

    /// Preferences to save in `fleet.json`.
    pub fn prefs(&self) -> FleetPrefs {
        let hosts = self
            .hosts
            .iter()
            .map(|h| {
                (
                    h.node_id.clone(),
                    HostPrefs {
                        paused: h.paused,
                        priority: h.priority,
                        max_workers: h.max_workers,
                        pins: self
                            .pins
                            .iter()
                            .filter(|p| p.host == h.node_id)
                            .map(|p| PinPref { model: p.model.clone(), ctx: p.ctx })
                            .collect(),
                    },
                )
            })
            .collect();
        FleetPrefs { v: 1, hosts }
    }

    /// Apply saved preferences to the hosts present.
    pub fn apply_prefs(&mut self, prefs: &FleetPrefs) {
        for (id, p) in &prefs.hosts {
            if let Some(h) = self.host_mut(id) {
                h.paused = p.paused;
                h.priority = p.priority;
                h.max_workers = p.max_workers.clamp(1, 32);
                let pins: Vec<Pin> = p
                    .pins
                    .iter()
                    .map(|pp| Pin { host: id.clone(), model: pp.model.clone(), ctx: pp.ctx })
                    .collect();
                self.pins.retain(|x| &x.host != id);
                self.pins.extend(pins);
            }
        }
    }

    /// Pinned models that have no live worker on their host: what the app
    /// should spawn at startup or after a lease ends.
    pub fn missing_pins(&mut self) -> Vec<Action> {
        let missing: Vec<Pin> = self
            .pins
            .iter()
            .filter(|p| {
                self.host(&p.host).is_some_and(|h| {
                    h.online && !h.paused && !h.workers.iter().any(|w| w.model == p.model && w.health != Health::Stopped)
                })
            })
            .cloned()
            .collect();
        missing
            .into_iter()
            .filter_map(|p| self.spawn_action(&p.host, &p.model, p.ctx).ok())
            .collect()
    }
}

// ------------------------------------------------------------ persistence

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinPref {
    pub model: String,
    pub ctx: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPrefs {
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_max_workers")]
    pub max_workers: u32,
    #[serde(default)]
    pub pins: Vec<PinPref>,
}

fn default_max_workers() -> u32 {
    2
}

/// `<app data>/cluster/fleet.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FleetPrefs {
    #[serde(default)]
    pub v: u32,
    #[serde(default)]
    pub hosts: BTreeMap<String, HostPrefs>,
}

impl FleetPrefs {
    /// Path of `fleet.json` under the app data directory.
    pub fn path_in(data_dir: &Path) -> std::path::PathBuf {
        data_dir.join("cluster").join("fleet.json")
    }

    /// Read `fleet.json`; a missing file gives empty preferences.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Write `fleet.json` atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&FleetPrefs { v: 1, ..self.clone() })?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------- presets

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub placement: Placement,
    pub what_you_get: String,
}

pub const PRESET_ONE_PER_HOST: &str = "Two workers, one per host";
pub const PRESET_BIG_AND_ROUTER: &str = "Big model on the bigger GPU, small router model local";
pub const PRESET_SAME_MODEL: &str = "Same model on both for parallel plan steps";

/// One-click setups for the hosts given, built from `available_models`
/// (`size_mb` is what matters; presence comes from each host's `models_present`).
/// A preset is offered only when everything in it can be placed.
pub fn suggest_setup(hosts: &[HostState], available_models: &[ModelFit]) -> Vec<Preset> {
    let hosts: Vec<HostState> = hosts.iter().filter(|h| h.online && !h.paused).cloned().collect();
    if hosts.len() < 2 {
        return Vec::new();
    }
    // Files a host lacks can be copied; their sizes come from the list given.
    let make = |hs: Vec<HostState>| {
        let mut f = Fleet::new(hs);
        for m in available_models {
            f.note_model_size(&m.id, m.size_mb);
        }
        f
    };
    let fleet = make(hosts.clone());
    let ctx = fleet.cfg.default_ctx;
    let mut out = Vec::new();
    let fits_fully = |h: &HostState, size: u64| {
        let avail = h.vram_free_mb().saturating_sub(headroom_mb(h.vram_total_mb()));
        mem_need_mb(size, ctx).0 <= avail
    };
    let mut by_size: Vec<&ModelFit> = available_models.iter().collect();
    by_size.sort_by_key(|m| std::cmp::Reverse(m.size_mb));

    // 1. Each host runs the biggest model that fits it fully.
    let mut placement = Placement::default();
    for h in hosts.iter().take(2) {
        if let Some(m) = by_size.iter().find(|m| fits_fully(h, m.size_mb)) {
            let single = make(vec![h.clone()]).plan_placement(&[Want { model: m.id.clone(), copies: 1, ctx }]);
            placement.assignments.extend(single.assignments);
            placement.notes.extend(single.notes);
            placement.unplaced.extend(single.unplaced);
        } else {
            placement.unplaced.push(("(any)".into(), format!("no model fits {}", h.name)));
        }
    }
    if placement.unplaced.is_empty() && placement.assignments.len() == 2 {
        let names: Vec<String> = placement.assignments.iter().map(|a| format!("{} on {}", a.model, host_name(&hosts, &a.host))).collect();
        out.push(Preset {
            name: PRESET_ONE_PER_HOST.into(),
            what_you_get: format!(
                "Two jobs run at the same time, one per host: {}. Each host uses its own best-fitting model.",
                names.join(" and ")
            ),
            placement,
        });
    }

    // 2. Biggest model on the biggest GPU, the smallest model on this machine
    //    (or on the other host when this machine is not in the list).
    let mut by_vram: Vec<&HostState> = hosts.iter().collect();
    by_vram.sort_by_key(|h| std::cmp::Reverse(h.vram_free_mb()));
    let big_host = by_vram[0];
    let small_host = hosts
        .iter()
        .find(|h| h.node_id == LOCAL_HOST_ID && h.node_id != big_host.node_id)
        .unwrap_or(by_vram[1]);
    let big = by_size.iter().find(|m| fits_fully(big_host, m.size_mb));
    let small = by_size.iter().rev().find(|m| Tier::of(m.size_mb) == Tier::Tiny || m.size_mb <= 3000);
    if let (Some(big), Some(small)) = (big, small) {
        if big.id != small.id {
            let mut p = make(vec![big_host.clone()]).plan_placement(&[Want { model: big.id.clone(), copies: 1, ctx }]);
            let s = make(vec![small_host.clone()]).plan_placement(&[Want { model: small.id.clone(), copies: 1, ctx: 4096 }]);
            p.assignments.extend(s.assignments);
            p.notes.extend(s.notes);
            p.unplaced.extend(s.unplaced);
            if p.unplaced.is_empty() {
                out.push(Preset {
                    name: PRESET_BIG_AND_ROUTER.into(),
                    what_you_get: format!(
                        "{} on {} does the hard work; {} on {} answers quick routing and classification steps without waiting.",
                        big.id, big_host.name, small.id, small_host.name
                    ),
                    placement: p,
                });
            }
        }
    }

    // 3. The biggest model that fits fully on two hosts, one copy on each.
    if let Some(m) = by_size.iter().find(|m| hosts.iter().filter(|h| fits_fully(h, m.size_mb)).count() >= 2) {
        let p = fleet.plan_placement(&[Want { model: m.id.clone(), copies: 2, ctx }]);
        let distinct: HashSet<&str> = p.assignments.iter().map(|a| a.host.as_str()).collect();
        if p.unplaced.is_empty() && distinct.len() == 2 {
            out.push(Preset {
                name: PRESET_SAME_MODEL.into(),
                what_you_get: format!(
                    "{} runs on two hosts, so two plan steps or two chats run at once with the same answers style.",
                    m.id
                ),
                placement: p,
            });
        }
    }
    out
}

fn host_name<'a>(hosts: &'a [HostState], id: &'a str) -> &'a str {
    hosts.iter().find(|h| h.node_id == id).map(|h| h.name.as_str()).unwrap_or(id)
}

#[cfg(test)]
mod tests;
