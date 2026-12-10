//! The flow executor: pure, deterministic, event-driven.
//!
//! - **Effects behind traits.** Tools ([`ToolRunner`]; the app applies the
//!   gateway, guard and constitution there), models and loop recipes
//!   ([`ModelRunner`]), time ([`Clock`]), notifications ([`Notifier`]),
//!   human answers ([`Approver`]), sandboxed scripts ([`ScriptRunner`]) and
//!   delegation ([`Delegator`]). The executor itself does no I/O.
//! - **Activation queue.** A trigger's payload becomes the first message;
//!   each node consumes one message and emits on its output ports; every
//!   edge from that port gets a copy. FIFO, edges in sorted order, so the
//!   same inputs always give the same run.
//! - **Structured scopes.** Containers (`for_each`, `loop_until`, `retry`,
//!   `try`) open a scope per iteration; every message spawned inside carries
//!   it, and the scope ends when nothing spawned in it is still in flight.
//!   That makes iteration one-at-a-time (backpressure), lets `try`/`retry`
//!   abort exactly their body, and needs no wiring back if a branch drops.
//! - **Timers** (`wait`, `rate_limit`, retry backoff) sleep through the
//!   clock only when nothing else is ready.
//! - **Capability checks** before every effect (see [`crate::caps`]); a run
//!   a trigger started is unattended: never actuating tools, state-changing
//!   ones only with `unattended.<group>`.
//! - **Limits** (runtime, model calls, tokens, cost, iterations, node runs),
//!   per-node timeouts (runners get the deadline), cancellation between
//!   nodes, loop guards (iteration caps, unchanged-result detection).
//! - **Debugger**: an event stream, wire samples (last N per edge, cut),
//!   per-node latency/token stats, breakpoints, single steps, and a journal
//!   of every effect so a run can be replayed without side effects.
//! - **Persistence**: [`RunState`] is a complete serde snapshot; a run
//!   waiting for a human is saved and resumed later.

use crate::caps::{Capabilities, Capability, ToolPolicy};
use crate::catalog::{self, ToolMeta};
use crate::expr::{self, Scope};
use crate::json::{cut, to_text, Cut};
use crate::model::{Edge, Flow, Node, PortRef};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const RUN_SCHEMA_VERSION: u32 = 1;
const MAX_QUEUE: usize = 10_000;
const SLEEP_SLICE_MS: u64 = 250;

// ===================================================================== traits

/// Gateway tools. `meta` gives group and safety (use `mode_safety()` so
/// confirm-each-call tools count as actuating); `call` must go through the
/// gateway (guard, tool modes, approvals) with
/// `Session::unattended(..)` when `ctx.unattended`.
pub trait ToolRunner {
    fn meta(&self, name: &str) -> Option<ToolMeta>;
    fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, String>;
}

/// Models: one contract-checked step (mn-loop objective), or a whole loop
/// recipe (mn-loop `Runner`). The runner must keep within `req.budget` and
/// filter the tools a loop may use with `ctx.policy`.
pub trait ModelRunner {
    fn step(&self, req: &ModelRequest, ctx: &CallCtx) -> Result<ModelResult, String>;
    fn run_loop(&self, req: &LoopRequest, ctx: &CallCtx) -> Result<LoopResult, String>;
}

pub trait Clock {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

pub trait Notifier {
    fn notify(&self, n: &Notification);
}

/// Ask the human. Return [`HumanReply::Pending`] when nobody can answer now
/// (unattended run, window closed): the run waits, is saved, and continues
/// when [`Executor::answer`] is called.
pub trait Approver {
    fn request(&self, req: &HumanRequest) -> HumanReply;
}

/// Sandboxed scripts (QuickJS / bwrap kernels, or a container sandbox).
pub trait ScriptRunner {
    fn run(&self, req: &ScriptRequest, ctx: &CallCtx) -> Result<Value, String>;
}

/// Other agents (mn-workflow `delegate`, mn-agents roster).
pub trait Delegator {
    fn delegate(&self, req: &DelegateRequest, ctx: &CallCtx) -> Result<Value, String>;
}

/// Everything the executor may touch.
#[derive(Clone, Copy)]
pub struct Services<'a> {
    pub tools: &'a dyn ToolRunner,
    pub models: &'a dyn ModelRunner,
    pub clock: &'a dyn Clock,
    pub notifier: &'a dyn Notifier,
    pub approver: &'a dyn Approver,
    pub scripts: &'a dyn ScriptRunner,
    pub delegator: &'a dyn Delegator,
}

/// Wall clock with real sleeps.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// For hosts without a script sandbox.
pub struct NoScripts;

impl ScriptRunner for NoScripts {
    fn run(&self, _: &ScriptRequest, _: &CallCtx) -> Result<Value, String> {
        Err("scripts are not available in this build".into())
    }
}

/// For hosts without delegation.
pub struct NoDelegate;

impl Delegator for NoDelegate {
    fn delegate(&self, _: &DelegateRequest, _: &CallCtx) -> Result<Value, String> {
        Err("delegation is not available in this build".into())
    }
}

// ===================================================================== requests

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// The user's own models (`ai.local`).
    Local,
    /// Cloud models that cost money (`ai.paid`).
    Paid,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub model_calls: u32,
    pub tokens: u64,
    pub cost_usd: f64,
    pub tool_calls: u32,
}

impl Usage {
    fn add(&mut self, o: &Usage) {
        self.model_calls += o.model_calls;
        self.tokens += o.tokens;
        self.cost_usd += o.cost_usd;
        self.tool_calls += o.tool_calls;
    }
}

/// What is left of the flow's limits for this call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub model_calls: u32,
    pub tokens: u64,
    pub cost_usd: f64,
}

/// Per call: who is calling, until when, and with which tool rules.
#[derive(Debug, Clone)]
pub struct CallCtx {
    pub run_id: String,
    pub flow_id: String,
    pub flow_name: String,
    pub node: String,
    /// A trigger started the run: nobody is watching.
    pub unattended: bool,
    /// Give up after this time (ms since the epoch).
    pub deadline_ms: u64,
    /// Tools a loop may use (groups, unattended rules).
    pub policy: ToolPolicy,
    /// Set when the user presses Stop.
    pub cancel: Arc<AtomicBool>,
}

/// One contract-checked model call (mn-loop objective contract).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub role: String,
    pub objective: String,
    pub inputs: BTreeMap<String, String>,
    /// text | json | choice | outline | edit
    pub output: String,
    pub schema: Option<Value>,
    pub choices: Vec<String>,
    pub max_words: u32,
    pub tier: Tier,
    pub model: Option<String>,
    pub budget: Budget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResult {
    /// The output met its contract.
    pub ok: bool,
    pub text: String,
    /// Parsed output (JSON, the chosen option, …).
    pub output: Value,
    pub usage: Usage,
    pub problems: Vec<String>,
}

/// A loop recipe run. `job` is `{"recipe": name, ...inputs}`: the serde
/// shape of `mn_loop::Job`, so the app can `serde_json::from_value` it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopRequest {
    /// The flow's name for the step: an mn-loop recipe name, or `cleanup`
    /// (a sweep job on the paid tier).
    pub recipe: String,
    pub job: Value,
    pub tier: Tier,
    pub model: Option<String>,
    pub budget: Budget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopResult {
    pub ok: bool,
    /// mn-loop `StopReason` name (completed, needs_human, no_progress, …).
    pub stop: String,
    pub summary: String,
    /// Recipe output. For `sweep`: `{ found, fixed, leftovers }`.
    pub output: Value,
    pub usage: Usage,
    /// The loop made progress (files changed, a check went fail → pass).
    pub progress: bool,
    pub changed_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptRequest {
    pub language: String,
    pub code: String,
    pub input: Value,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DelegateRequest {
    /// auto | local | cluster | cloud
    pub to: String,
    /// A pool model by name (empty = pick by `to`).
    #[serde(default)]
    pub model: String,
    pub task: String,
    pub context: Value,
    pub scope: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub flow_id: String,
    pub flow_name: String,
    pub run_id: String,
    pub node: String,
    pub title: String,
    pub body: String,
    /// info | success | warning | error
    pub level: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanKind {
    Approval,
    Ask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanRequest {
    pub id: String,
    pub kind: HumanKind,
    pub flow_id: String,
    pub flow_name: String,
    pub run_id: String,
    pub node: String,
    pub title: String,
    pub detail: String,
    pub choices: Vec<String>,
    pub unattended: bool,
    /// After this the default applies (approval: denied).
    pub deadline_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", content = "value", rename_all = "snake_case")]
pub enum HumanReply {
    Approved,
    Denied,
    Answer(Value),
    /// Nobody can answer now: the run waits.
    Pending,
}

// ===================================================================== run options and status

#[derive(Debug, Clone, PartialEq)]
pub struct RunOptions {
    /// Trigger id to start from.
    pub trigger: String,
    /// `None`: the trigger's test payload.
    pub payload: Option<Value>,
    /// Started by a trigger (no one watching).
    pub unattended: bool,
    pub run_id: Option<String>,
    pub breakpoints: BTreeSet<String>,
    /// Wire samples kept per edge.
    pub samples_per_edge: usize,
    /// Answer every effect from this journal (no side effects).
    pub replay: Option<Vec<JournalEntry>>,
    pub replay_of: Option<String>,
}

impl RunOptions {
    /// The user pressed Run (attended).
    pub fn manual(trigger: &str) -> Self {
        RunOptions { trigger: trigger.into(), payload: None, unattended: false, run_id: None, breakpoints: BTreeSet::new(), samples_per_edge: 5, replay: None, replay_of: None }
    }

    /// A trigger fired (unattended).
    pub fn triggered(trigger: &str, payload: Value) -> Self {
        RunOptions { payload: Some(payload), unattended: true, ..RunOptions::manual(trigger) }
    }

    pub fn from_fire(f: &crate::triggers::TriggerFire) -> Self {
        RunOptions { unattended: f.unattended, ..RunOptions::triggered(&f.trigger, f.payload.clone()) }
    }

    /// Replay a recorded run: same trigger and payload, every effect answered
    /// from its journal. Attended, no side effects.
    pub fn replay(rec: &RunRecord) -> Self {
        RunOptions { payload: Some(rec.payload.clone()), replay: Some(rec.journal.clone()), replay_of: Some(rec.run_id.clone()), ..RunOptions::manual(&rec.trigger) }
    }

    /// Run again for real with the recorded trigger payload (attended).
    pub fn rerun(rec: &RunRecord) -> Self {
        RunOptions { payload: Some(rec.payload.clone()), ..RunOptions::manual(&rec.trigger) }
    }

    pub fn with_payload(mut self, v: Value) -> Self {
        self.payload = Some(v);
        self
    }

    pub fn with_run_id(mut self, id: &str) -> Self {
        self.run_id = Some(id.into());
        self
    }

    pub fn with_breakpoints<'b>(mut self, ids: impl IntoIterator<Item = &'b str>) -> Self {
        self.breakpoints = ids.into_iter().map(str::to_string).collect();
        self
    }

    pub fn with_samples_per_edge(mut self, n: usize) -> Self {
        self.samples_per_edge = n.max(1);
        self
    }

    pub fn unattended(mut self, yes: bool) -> Self {
        self.unattended = yes;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Cancelled,
    MaxRuntime,
    MaxModelCalls,
    MaxTokens,
    MaxCost,
    MaxNodeRuns,
    /// Too many messages in flight.
    Backpressure,
    /// A replay no longer matches its record.
    Diverged,
}

impl StopReason {
    pub fn describe(self) -> &'static str {
        match self {
            StopReason::Cancelled => "stopped by you",
            StopReason::MaxRuntime => "ran out of time",
            StopReason::MaxModelCalls => "hit the model-call limit",
            StopReason::MaxTokens => "hit the token limit",
            StopReason::MaxCost => "hit the cost limit",
            StopReason::MaxNodeRuns => "hit the node-run limit",
            StopReason::Backpressure => "had too many messages in flight",
            StopReason::Diverged => "no longer matches the recorded run",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Status {
    /// Created, not started.
    Ready,
    /// More to do (after a single step).
    Running,
    /// Before this node, at a breakpoint.
    Paused { node: String },
    /// Waiting for a human answer.
    Waiting { request: HumanRequest },
    Done { summary: String },
    Failed { node: Option<String>, error: String },
    Stopped { reason: StopReason, detail: String },
}

impl Status {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Status::Done { .. } | Status::Failed { .. } | Status::Stopped { .. })
    }

    /// One line for the run history.
    pub fn line(&self) -> String {
        match self {
            Status::Ready => "ready".into(),
            Status::Running => "running".into(),
            Status::Paused { node } => format!("paused before {node}"),
            Status::Waiting { request } => format!("waiting for you: {}", request.title),
            Status::Done { summary } => format!("done: {summary}"),
            Status::Failed { node, error } => format!("failed{}: {error}", node.as_deref().map(|n| format!(" at {n}")).unwrap_or_default()),
            Status::Stopped { reason, detail } => format!("stopped: {}{}", reason.describe(), if detail.is_empty() { String::new() } else { format!(" ({detail})") }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    /// Until done, paused, waiting or stopped.
    Run,
    /// One node, then return.
    Step,
}

// ===================================================================== debugger records

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeSample {
    pub at_ms: u64,
    pub value: Value,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeStats {
    pub runs: u32,
    pub errors: u32,
    pub last_ms: u64,
    pub total_ms: u64,
    pub tokens: u64,
    pub model_calls: u32,
    pub cost_usd: f64,
    pub last_error: Option<String>,
}

impl NodeStats {
    /// `120 ms`, `1.4 s · 2.3k tok · $0.12`.
    pub fn badge(&self) -> String {
        let mut s = if self.last_ms >= 1000 { format!("{:.1} s", self.last_ms as f64 / 1000.0) } else { format!("{} ms", self.last_ms) };
        if self.tokens > 0 {
            s += &if self.tokens >= 1000 { format!(" · {:.1}k tok", self.tokens as f64 / 1000.0) } else { format!(" · {} tok", self.tokens) };
        }
        if self.cost_usd > 0.0 {
            s += &format!(" · ${:.2}", self.cost_usd);
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub at_ms: u64,
    pub node: Option<String>,
    pub level: String,
    pub text: String,
}

/// One effect, recorded for replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub seq: u32,
    pub node: String,
    /// tool | model | loop | script | delegate | human
    pub kind: String,
    /// Hash of the request (what was asked).
    pub request: String,
    pub outcome: Result<Value, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FlowEvent {
    Started { run_id: String, flow_id: String, trigger: String, unattended: bool },
    NodeStarted { node: String, seq: u64 },
    /// `stats`: the node's totals so far (latency / token badges).
    NodeFinished { node: String, ms: u64, outputs: Vec<String>, stats: NodeStats },
    NodeFailed { node: String, error: String, handled_by: Option<String> },
    /// A message moved along an edge (drives the wire pulse).
    Edge { edge: String, sample: EdgeSample },
    Log { node: Option<String>, level: String, text: String },
    Paused { node: String },
    Waiting { request: HumanRequest },
    Usage { usage: Usage },
    Finished { status: Status },
}

/// The persistent record of a run (`.maker/flows/runs/<flow>/<run>.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub schema_version: u32,
    pub run_id: String,
    pub flow_id: String,
    pub flow_name: String,
    pub flow_fingerprint: String,
    pub trigger: String,
    pub payload: Value,
    pub unattended: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub status: Status,
    pub usage: Usage,
    pub nodes: BTreeMap<String, NodeStats>,
    /// Edge key (`a.out->b.in`) → last samples, oldest first.
    pub edges: BTreeMap<String, Vec<EdgeSample>>,
    /// Last output per node (cut).
    pub outputs: BTreeMap<String, Value>,
    pub log: Vec<LogLine>,
    pub journal: Vec<JournalEntry>,
    pub replay_of: Option<String>,
}

// ===================================================================== state

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activation {
    pub id: u64,
    pub node: String,
    /// Input port ("" for the trigger that starts the run).
    pub port: String,
    pub value: Value,
    /// Scope stack, outermost first.
    pub scopes: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    pub id: u64,
    pub ready_at: u64,
    pub node: String,
    pub port: String,
    pub value: Value,
    pub scopes: Vec<u64>,
    /// Retry backoff: start the next attempt of this loop instance.
    pub retry: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeState {
    pub owner: String,
    pub instance: u64,
    /// Messages and timers in flight that carry this scope.
    pub outstanding: u64,
    /// Full stack including this scope.
    pub chain: Vec<u64>,
}

/// A live container (loop / try / retry) instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopInst {
    pub id: u64,
    pub node: String,
    pub kind: String,
    pub parent: Vec<u64>,
    pub input: Value,
    pub items: Vec<Value>,
    /// for_each: item index; loop_until: iterations started; retry: attempts started.
    pub index: u64,
    pub results: Vec<Value>,
    pub current: Value,
    pub got: Option<Value>,
    pub unchanged: u32,
    pub error: Option<(String, String)>,
    pub scope: u64,
    pub max: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub request: HumanRequest,
    pub activation: Activation,
    pub since_ms: u64,
}

/// Complete, serialisable executor state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunState {
    pub schema_version: u32,
    pub run_id: String,
    pub flow_id: String,
    pub flow_name: String,
    pub flow_fingerprint: String,
    pub trigger: String,
    pub payload: Value,
    pub unattended: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    /// Time spent waiting for humans (not counted against max_runtime).
    pub waited_ms: u64,
    pub status: Status,
    pub queue: VecDeque<Activation>,
    pub timers: Vec<Timer>,
    pub scopes: BTreeMap<u64, ScopeState>,
    pub loops: BTreeMap<u64, LoopInst>,
    pub next_id: u64,
    pub joins: BTreeMap<String, BTreeMap<String, Value>>,
    pub rate: BTreeMap<String, u64>,
    pub vars: Map<String, Value>,
    pub last: BTreeMap<String, Value>,
    pub usage: Usage,
    pub stats: BTreeMap<String, NodeStats>,
    pub samples: BTreeMap<String, VecDeque<EdgeSample>>,
    pub samples_per_edge: usize,
    pub outputs: BTreeMap<String, Value>,
    pub log: Vec<LogLine>,
    pub journal: Vec<JournalEntry>,
    pub replay: Option<Vec<JournalEntry>>,
    pub replay_pos: usize,
    pub replay_of: Option<String>,
    pub breakpoints: BTreeSet<String>,
    /// Activation allowed past its breakpoint (continue / step).
    pub resume_past: Option<u64>,
    /// Node runs so far.
    pub seq: u64,
    pub waiting: Option<Waiting>,
    pub human_answer: Option<HumanReply>,
}

enum Fault {
    Error(String),
    Stop(StopReason, String),
    Suspend(Box<HumanRequest>),
    /// The run already ended inside the node (logic.stop).
    Ended,
}

impl From<String> for Fault {
    fn from(e: String) -> Self {
        Fault::Error(e)
    }
}

struct Pending {
    from: String,
    port: String,
    value: Value,
    scopes: Vec<u64>,
}

fn hash(v: &Value) -> String {
    Sha256::digest(v.to_string().as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// Inline sub-flows: `call` → `call__<inner>` nodes, edges rewired.
fn flatten(flow: &Flow) -> Result<Flow, String> {
    let mut f = flow.clone();
    for _ in 0..5 {
        let subs: Vec<Node> = f.nodes.iter().filter(|n| n.ty == "flow.subflow" && !n.disabled).cloned().collect();
        if subs.is_empty() {
            return Ok(f);
        }
        for sn in subs {
            let sid = sn.param_str("subflow");
            let sub = flow.subflow(&sid).ok_or_else(|| format!("{}: unknown sub-flow '{sid}'", sn.id))?;
            let pre = format!("{}__", sn.id);
            let input = sub.nodes.iter().find(|n| n.ty == "flow.input").ok_or_else(|| format!("sub-flow {sid} has no flow.input node"))?;
            let outputs: Vec<String> = sub.nodes.iter().filter(|n| n.ty == "flow.output").map(|n| n.id.clone()).collect();
            for n in &sub.nodes {
                let mut m = n.clone();
                m.id = format!("{pre}{}", n.id);
                f.nodes.push(m);
            }
            for e in &sub.edges {
                f.edges.push(Edge::new(PortRef::new(&format!("{pre}{}", e.from.node), &e.from.port), PortRef::new(&format!("{pre}{}", e.to.node), &e.to.port)));
            }
            let mut edges = vec![];
            for e in std::mem::take(&mut f.edges) {
                if e.to.node == sn.id {
                    edges.push(Edge::new(e.from, PortRef::new(&format!("{pre}{}", input.id), "in")));
                } else if e.from.node == sn.id {
                    for o in &outputs {
                        edges.push(Edge::new(PortRef::new(&format!("{pre}{o}"), "out"), e.to.clone()));
                    }
                } else {
                    edges.push(e);
                }
            }
            f.edges = edges;
            f.nodes.retain(|n| n.id != sn.id);
        }
    }
    Err("sub-flows are nested too deeply (at most 4 levels)".into())
}

/// A leftover as an `mn_loop::sweep::Finding`: objects keep their fields,
/// `path:line: message` lines are split, anything else is a message.
fn finding(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let s = |k: &str, d: &str| o.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
            let mut f = json!({ "path": s("path", ""), "line": o.get("line").and_then(Value::as_u64).unwrap_or(0), "rule": s("rule", "leftover"), "message": s("message", "") });
            for k in ["evidence", "local_only"] {
                if let Some(x) = o.get(k) {
                    f[k] = x.clone();
                }
            }
            f
        }
        other => {
            let t = to_text(other);
            let re = regex::Regex::new(r"^\s*([^\s:]+):(\d+):?\s*(.*)$").expect("static regex");
            match re.captures(&t) {
                Some(c) => json!({ "path": &c[1], "line": c[2].parse::<u64>().unwrap_or(0), "rule": "leftover", "message": c[3].trim() }),
                None => json!({ "path": "", "line": 0, "rule": "leftover", "message": t.trim() }),
            }
        }
    }
}

// ===================================================================== executor

/// Receives every [`FlowEvent`] as it happens (the app forwards them to the UI).
pub type EventSink<'a> = Box<dyn FnMut(&FlowEvent) + 'a>;

pub struct Executor<'a> {
    flow: Flow,
    caps: Capabilities,
    policy: ToolPolicy,
    s: Services<'a>,
    st: RunState,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    on_event: Option<EventSink<'a>>,
    nodes: BTreeMap<String, Node>,
    out_edges: BTreeMap<(String, String), Vec<Edge>>,
    connected_in: BTreeMap<String, BTreeSet<String>>,
    buf: Vec<Pending>,
}

impl<'a> Executor<'a> {
    /// Prepare a run. `caps` are the *effective* grants (file ∩ ledger);
    /// the flow file's own list is never used here.
    pub fn start(flow: &Flow, caps: &Capabilities, services: Services<'a>, opts: RunOptions) -> Result<Executor<'a>, String> {
        let errors = crate::validate::errors(flow, &Default::default());
        if let Some(e) = errors.first() {
            return Err(format!("fix the flow first: {}{}", if e.at.is_empty() { String::new() } else { format!("{}: ", e.at) }, e.message));
        }
        let trig = flow.triggers.iter().find(|t| t.id == opts.trigger).ok_or_else(|| crate::names::unknown("trigger", &opts.trigger, flow.triggers.iter().map(|t| t.id.as_str())))?;
        if opts.unattended && !caps.contains(&Capability::Triggers) && opts.replay.is_none() {
            return Err("this flow may not start by itself: the user has not granted `triggers`".into());
        }
        let payload = opts.payload.clone().unwrap_or_else(|| if trig.ty == "trigger.manual" { trig.param("payload") } else { catalog::spec(&trig.ty).map(|s| s.sample.clone()).unwrap_or(Value::Null) });
        let now = services.clock.now_ms();
        let run_id = opts.run_id.clone().unwrap_or_else(|| crate::model::new_id("r_"));
        let unattended = opts.unattended && opts.replay.is_none();
        let st = RunState {
            schema_version: RUN_SCHEMA_VERSION,
            run_id,
            flow_id: flow.id.clone(),
            flow_name: flow.name.clone(),
            flow_fingerprint: flow.fingerprint(),
            trigger: trig.id.clone(),
            payload: payload.clone(),
            unattended,
            started_at_ms: now,
            finished_at_ms: None,
            waited_ms: 0,
            status: Status::Ready,
            queue: VecDeque::from([Activation { id: 1, node: trig.id.clone(), port: String::new(), value: payload, scopes: vec![] }]),
            timers: vec![],
            scopes: BTreeMap::new(),
            loops: BTreeMap::new(),
            next_id: 2,
            joins: BTreeMap::new(),
            rate: BTreeMap::new(),
            vars: Map::new(),
            last: BTreeMap::new(),
            usage: Usage::default(),
            stats: BTreeMap::new(),
            samples: BTreeMap::new(),
            samples_per_edge: opts.samples_per_edge.max(1),
            outputs: BTreeMap::new(),
            log: vec![],
            journal: vec![],
            replay: opts.replay.clone(),
            replay_pos: 0,
            replay_of: opts.replay_of.clone(),
            breakpoints: opts.breakpoints.clone(),
            resume_past: None,
            seq: 0,
            waiting: None,
            human_answer: None,
        };
        Self::build(flow, caps, services, st)
    }

    /// Continue a saved run (e.g. one that was waiting for an approval).
    pub fn resume(flow: &Flow, caps: &Capabilities, services: Services<'a>, state: RunState) -> Result<Executor<'a>, String> {
        if state.flow_fingerprint != flow.fingerprint() {
            return Err("the flow changed since this run paused; start a new run".into());
        }
        Self::build(flow, caps, services, state)
    }

    fn build(flow: &Flow, caps: &Capabilities, services: Services<'a>, st: RunState) -> Result<Executor<'a>, String> {
        let flat = flatten(flow)?;
        let nodes: BTreeMap<String, Node> = flat.all_nodes().map(|n| (n.id.clone(), n.clone())).collect();
        let mut out_edges: BTreeMap<(String, String), Vec<Edge>> = BTreeMap::new();
        let mut connected_in: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut edges = flat.edges.clone();
        edges.sort();
        for e in edges {
            connected_in.entry(e.to.node.clone()).or_default().insert(e.to.port.clone());
            out_edges.entry((e.from.node.clone(), e.from.port.clone())).or_default().push(e);
        }
        let policy = ToolPolicy::from_caps(caps, st.unattended);
        Ok(Executor { flow: flat, caps: caps.clone(), policy, s: services, st, cancel: Arc::new(AtomicBool::new(false)), pause: Arc::new(AtomicBool::new(false)), on_event: None, nodes, out_edges, connected_in, buf: vec![] })
    }

    pub fn on_event(&mut self, f: EventSink<'a>) {
        self.on_event = Some(f);
    }

    /// Set it (from any thread) to stop the run before the next node.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    /// Set it (from any thread) to pause before the next node.
    pub fn pause_flag(&self) -> Arc<AtomicBool> {
        self.pause.clone()
    }

    pub fn set_breakpoints(&mut self, ids: BTreeSet<String>) {
        self.st.breakpoints = ids;
    }

    pub fn status(&self) -> &Status {
        &self.st.status
    }

    pub fn state(&self) -> &RunState {
        &self.st
    }

    pub fn into_state(self) -> RunState {
        self.st
    }

    pub fn record(&self) -> RunRecord {
        let st = &self.st;
        RunRecord {
            schema_version: RUN_SCHEMA_VERSION,
            run_id: st.run_id.clone(),
            flow_id: st.flow_id.clone(),
            flow_name: st.flow_name.clone(),
            flow_fingerprint: st.flow_fingerprint.clone(),
            trigger: st.trigger.clone(),
            payload: st.payload.clone(),
            unattended: st.unattended,
            started_at_ms: st.started_at_ms,
            finished_at_ms: st.finished_at_ms,
            status: st.status.clone(),
            usage: st.usage.clone(),
            nodes: st.stats.clone(),
            edges: st.samples.iter().map(|(k, v)| (k.clone(), v.iter().cloned().collect())).collect(),
            outputs: st.outputs.clone(),
            log: st.log.clone(),
            journal: st.journal.clone(),
            replay_of: st.replay_of.clone(),
        }
    }

    /// The human's answer for a waiting run.
    pub fn answer(&mut self, reply: HumanReply) -> Result<(), String> {
        if !matches!(self.st.status, Status::Waiting { .. }) {
            return Err("this run is not waiting for an answer".into());
        }
        if reply == HumanReply::Pending {
            return Err("an answer cannot be Pending".into());
        }
        self.st.human_answer = Some(reply);
        Ok(())
    }

    // ----------------------------------------------------------------- plumbing

    fn ev(&mut self, e: FlowEvent) {
        if let Some(f) = self.on_event.as_mut() {
            f(&e);
        }
    }

    fn now(&self) -> u64 {
        self.s.clock.now_ms()
    }

    fn elapsed(&self) -> u64 {
        self.now().saturating_sub(self.st.started_at_ms).saturating_sub(self.st.waited_ms)
    }

    fn log(&mut self, node: Option<&str>, level: &str, text: String) {
        let line = LogLine { at_ms: self.now(), node: node.map(str::to_string), level: level.into(), text: text.clone() };
        if self.st.log.len() < 500 {
            self.st.log.push(line);
        }
        self.ev(FlowEvent::Log { node: node.map(str::to_string), level: level.into(), text });
    }

    fn finish(&mut self, status: Status) {
        if self.st.status.is_terminal() {
            return;
        }
        self.st.queue.clear();
        self.st.timers.clear();
        self.st.finished_at_ms = Some(self.now());
        self.st.status = status.clone();
        self.ev(FlowEvent::Finished { status });
    }

    fn stop(&mut self, reason: StopReason, detail: String) {
        self.finish(Status::Stopped { reason, detail });
    }

    fn summary(&self) -> String {
        let u = &self.st.usage;
        let mut s = format!("{} node run{}", self.st.seq, if self.st.seq == 1 { "" } else { "s" });
        if u.model_calls > 0 {
            s += &format!(", {} model call{}, {} tokens", u.model_calls, if u.model_calls == 1 { "" } else { "s" }, u.tokens);
        }
        if u.cost_usd > 0.0 {
            s += &format!(", ${:.2}", u.cost_usd);
        }
        if u.tool_calls > 0 {
            s += &format!(", {} tool call{}", u.tool_calls, if u.tool_calls == 1 { "" } else { "s" });
        }
        s
    }

    fn new_id(&mut self) -> u64 {
        let id = self.st.next_id;
        self.st.next_id += 1;
        id
    }

    fn incr(&mut self, scopes: &[u64]) {
        for s in scopes {
            if let Some(x) = self.st.scopes.get_mut(s) {
                x.outstanding += 1;
            }
        }
    }

    fn decr(&mut self, scopes: &[u64]) {
        for s in scopes {
            if let Some(x) = self.st.scopes.get_mut(s) {
                x.outstanding = x.outstanding.saturating_sub(1);
            }
        }
    }

    fn emit(&mut self, from: &str, port: &str, value: Value, scopes: Vec<u64>) {
        self.buf.push(Pending { from: from.into(), port: port.into(), value, scopes });
    }

    /// Deliver buffered emissions: record outputs and wire samples, queue
    /// activations, count them in their scopes.
    fn flush(&mut self) {
        let buf = std::mem::take(&mut self.buf);
        for p in buf {
            let (cutv, _) = cut(&p.value, Cut::default());
            self.st.outputs.insert(p.from.clone(), cutv);
            self.st.last.insert(p.from.clone(), p.value.clone());
            let edges = self.out_edges.get(&(p.from.clone(), p.port.clone())).cloned().unwrap_or_default();
            for e in edges {
                let (v, truncated) = cut(&p.value, Cut::default());
                let sample = EdgeSample { at_ms: self.now(), value: v, truncated };
                let key = e.key();
                let cap = self.st.samples_per_edge;
                let q = self.st.samples.entry(key.clone()).or_default();
                q.push_back(sample.clone());
                while q.len() > cap {
                    q.pop_front();
                }
                self.ev(FlowEvent::Edge { edge: key, sample });
                let id = self.new_id();
                self.incr(&p.scopes);
                self.st.queue.push_back(Activation { id, node: e.to.node.clone(), port: e.to.port.clone(), value: p.value.clone(), scopes: p.scopes.clone() });
            }
        }
        if self.st.queue.len() > MAX_QUEUE {
            self.stop(StopReason::Backpressure, format!("more than {MAX_QUEUE} messages waiting"));
        }
    }

    fn add_timer(&mut self, ready_at: u64, node: &str, port: &str, value: Value, scopes: Vec<u64>, retry: Option<u64>) {
        let id = self.new_id();
        self.incr(&scopes);
        self.st.timers.push(Timer { id, ready_at, node: node.into(), port: port.into(), value, scopes, retry });
    }

    // ----------------------------------------------------------------- main loop

    /// Run until done / paused / waiting / stopped, or one node (`Step`).
    pub fn advance(&mut self, mode: Advance) -> Status {
        if self.st.status == Status::Ready {
            let e = FlowEvent::Started { run_id: self.st.run_id.clone(), flow_id: self.st.flow_id.clone(), trigger: self.st.trigger.clone(), unattended: self.st.unattended };
            self.ev(e);
            self.st.status = Status::Running;
        }
        loop {
            if self.st.status.is_terminal() {
                return self.st.status.clone();
            }
            if let Some(w) = self.st.waiting.clone() {
                if self.st.human_answer.is_none() {
                    if let Some(d) = w.request.deadline_ms.filter(|d| self.now() >= *d) {
                        let _ = d;
                        let def = match w.request.kind {
                            HumanKind::Approval => HumanReply::Denied,
                            HumanKind::Ask => HumanReply::Answer(self.nodes.get(&w.request.node).map(|n| n.param("default")).unwrap_or(Value::Null)),
                        };
                        self.log(Some(&w.request.node), "warning", "no answer in time: using the default".into());
                        self.st.human_answer = Some(def);
                    } else {
                        self.st.status = Status::Waiting { request: w.request.clone() };
                        return self.st.status.clone();
                    }
                }
                self.st.waiting = None;
                self.st.waited_ms += self.now().saturating_sub(w.since_ms);
                self.st.status = Status::Running;
                self.run_activation(w.activation, true);
                if mode == Advance::Step && !self.st.status.is_terminal() && self.st.waiting.is_none() {
                    return Status::Running;
                }
                continue;
            }
            if matches!(self.st.status, Status::Paused { .. }) {
                self.st.status = Status::Running;
            }
            if self.cancel.load(Ordering::SeqCst) {
                self.stop(StopReason::Cancelled, String::new());
                continue;
            }
            let limits = self.flow.limits.clone();
            if self.elapsed() > limits.max_runtime_ms {
                self.stop(StopReason::MaxRuntime, format!("more than {} s", limits.max_runtime_ms / 1000));
                continue;
            }
            if self.st.queue.is_empty() {
                let Some(t) = self.st.timers.iter().min_by_key(|t| (t.ready_at, t.id)).cloned() else {
                    let s = self.summary();
                    self.finish(Status::Done { summary: s });
                    continue;
                };
                // sleep until the timer, in slices, watching Stop and the runtime limit
                let deadline = self.st.started_at_ms + self.st.waited_ms + limits.max_runtime_ms;
                let mut stopped = false;
                while self.now() < t.ready_at {
                    if self.cancel.load(Ordering::SeqCst) {
                        self.stop(StopReason::Cancelled, String::new());
                        stopped = true;
                        break;
                    }
                    let now = self.now();
                    if now >= deadline {
                        self.stop(StopReason::MaxRuntime, format!("more than {} s", limits.max_runtime_ms / 1000));
                        stopped = true;
                        break;
                    }
                    self.s.clock.sleep_ms((t.ready_at.min(deadline) - now).clamp(1, SLEEP_SLICE_MS));
                }
                if stopped {
                    continue;
                }
                self.st.timers.retain(|x| x.id != t.id);
                self.fire_timer(t);
                continue;
            }
            let front = self.st.queue.front().cloned().expect("not empty");
            // (the pause flag is only taken when it is honoured)
            if self.st.resume_past != Some(front.id) && (self.st.breakpoints.contains(&front.node) || self.pause.swap(false, Ordering::SeqCst)) {
                self.st.resume_past = Some(front.id);
                self.st.status = Status::Paused { node: front.node.clone() };
                self.ev(FlowEvent::Paused { node: front.node.clone() });
                return self.st.status.clone();
            }
            self.st.queue.pop_front();
            if self.st.seq >= limits.max_node_runs as u64 {
                self.stop(StopReason::MaxNodeRuns, format!("{} node runs", limits.max_node_runs));
                continue;
            }
            self.run_activation(front, false);
            if mode == Advance::Step && !self.st.status.is_terminal() && !matches!(self.st.status, Status::Waiting { .. }) {
                return Status::Running;
            }
        }
    }

    fn fire_timer(&mut self, t: Timer) {
        match t.retry {
            Some(inst) => {
                if let Err(f) = self.start_iteration(inst) {
                    self.fault(f, &t.scopes, &t.node);
                }
            }
            None => self.emit(&t.node, &t.port, t.value.clone(), t.scopes.clone()),
        }
        self.flush();
        self.decr(&t.scopes);
        self.settle();
    }

    fn run_activation(&mut self, act: Activation, resumed: bool) {
        let Some(node) = self.nodes.get(&act.node).cloned() else {
            self.finish(Status::Failed { node: Some(act.node.clone()), error: "unknown node".into() });
            return;
        };
        if !resumed {
            self.st.seq += 1;
            self.st.stats.entry(node.id.clone()).or_default().runs += 1;
            let seq = self.st.seq;
            self.ev(FlowEvent::NodeStarted { node: node.id.clone(), seq });
        }
        let t0 = self.now();
        let r = if node.disabled { self.pass_through(&node, &act) } else { self.exec_node(&node, &act) };
        match r {
            Err(Fault::Suspend(request)) => {
                let request = *request;
                self.buf.clear();
                self.st.waiting = Some(Waiting { request: request.clone(), activation: act, since_ms: self.now() });
                self.st.status = Status::Waiting { request: request.clone() };
                self.ev(FlowEvent::Waiting { request });
                return;
            }
            Err(Fault::Ended) => {
                self.buf.clear();
                return;
            }
            Err(f) => {
                self.buf.clear();
                let ms = self.now().saturating_sub(t0);
                let s = self.st.stats.entry(node.id.clone()).or_default();
                s.last_ms = ms;
                s.total_ms += ms;
                self.fault(f, &act.scopes, &node.id);
            }
            Ok(()) => {
                let ms = self.now().saturating_sub(t0);
                let s = self.st.stats.entry(node.id.clone()).or_default();
                s.last_ms = ms;
                s.total_ms += ms;
                let mut outs: Vec<String> = self.buf.iter().map(|p| p.port.clone()).collect();
                outs.dedup();
                let stats = self.st.stats.get(&node.id).cloned().unwrap_or_default();
                self.ev(FlowEvent::NodeFinished { node: node.id.clone(), ms, outputs: outs, stats });
                self.flush();
            }
        }
        if self.st.status.is_terminal() {
            return;
        }
        self.decr(&act.scopes);
        self.settle();
    }

    fn fault(&mut self, f: Fault, scopes: &[u64], node: &str) {
        match f {
            Fault::Error(e) => self.handle_error(scopes, node, e),
            Fault::Stop(reason, detail) => self.stop(reason, detail),
            Fault::Suspend(_) | Fault::Ended => {}
        }
    }

    fn pass_through(&mut self, node: &Node, act: &Activation) -> Result<(), Fault> {
        if let Some(spec) = catalog::spec(&node.ty) {
            let port = if spec.container { Some("done".to_string()) } else { spec.output_ports(node).into_iter().next() };
            if let Some(p) = port {
                if !(spec.container && act.port == "next") {
                    self.emit(&node.id, &p, act.value.clone(), act.scopes.clone());
                }
            }
        } else if matches!(node.ty.as_str(), "flow.input" | "flow.output") {
            self.emit(&node.id, "out", act.value.clone(), act.scopes.clone());
        }
        Ok(())
    }

    /// End every scope with nothing left in flight, deepest first.
    fn settle(&mut self) {
        for _ in 0..1_000_000 {
            if self.st.status.is_terminal() {
                return;
            }
            let next = self.st.scopes.iter().filter(|(_, s)| s.outstanding == 0).max_by_key(|(id, s)| (s.chain.len(), std::cmp::Reverse(**id))).map(|(id, _)| *id);
            let Some(sid) = next else { return };
            self.on_drain(sid);
            self.flush();
        }
    }

    // ----------------------------------------------------------------- errors

    fn handle_error(&mut self, scopes: &[u64], node: &str, error: String) {
        {
            let s = self.st.stats.entry(node.to_string()).or_default();
            s.errors += 1;
            s.last_error = Some(error.clone());
        }
        let handler = scopes.iter().rev().find(|sid| {
            self.st.scopes.get(sid).and_then(|s| self.st.loops.get(&s.instance)).is_some_and(|i| i.kind == "logic.try" || i.kind == "logic.retry")
        });
        match handler.copied() {
            Some(sid) => {
                let inst_id = self.st.scopes[&sid].instance;
                let owner = self.st.scopes[&sid].owner.clone();
                if let Some(i) = self.st.loops.get_mut(&inst_id) {
                    i.error = Some((node.to_string(), error.clone()));
                }
                self.ev(FlowEvent::NodeFailed { node: node.into(), error: error.clone(), handled_by: Some(owner.clone()) });
                self.log(Some(node), "warning", format!("error handled by {owner}: {error}"));
                self.abort_scope(sid);
            }
            None => {
                self.ev(FlowEvent::NodeFailed { node: node.into(), error: error.clone(), handled_by: None });
                self.finish(Status::Failed { node: Some(node.into()), error });
            }
        }
    }

    /// Drop everything still in flight inside scope `sid` (it failed).
    fn abort_scope(&mut self, sid: u64) {
        let queue = std::mem::take(&mut self.st.queue);
        for a in queue {
            if a.scopes.contains(&sid) {
                self.decr(&a.scopes);
            } else {
                self.st.queue.push_back(a);
            }
        }
        let timers = std::mem::take(&mut self.st.timers);
        for t in timers {
            if t.scopes.contains(&sid) {
                self.decr(&t.scopes);
            } else {
                self.st.timers.push(t);
            }
        }
        let nested: Vec<u64> = self.st.scopes.iter().filter(|(id, s)| **id != sid && s.chain.contains(&sid)).map(|(id, _)| *id).collect();
        for n in nested {
            if let Some(s) = self.st.scopes.remove(&n) {
                self.st.loops.remove(&s.instance);
            }
        }
        let key = format!("|{sid}|");
        self.st.joins.retain(|k, _| !k.contains(&key));
    }

    // ----------------------------------------------------------------- containers

    fn enter_container(&mut self, node: &Node, act: &Activation, scope: &Scope) -> Result<(), Fault> {
        let flow_max = self.flow.limits.max_iterations.max(1) as u64;
        let id = self.new_id();
        let mut inst = LoopInst {
            id,
            node: node.id.clone(),
            kind: node.ty.clone(),
            parent: act.scopes.clone(),
            input: act.value.clone(),
            items: vec![],
            index: 0,
            results: vec![],
            current: act.value.clone(),
            got: None,
            unchanged: 0,
            error: None,
            scope: 0,
            max: 1,
        };
        match node.ty.as_str() {
            "logic.for_each" => {
                let v = expr::eval(&node.param_str("items"), scope).map_err(|e| format!("items: {e}"))?;
                let Value::Array(items) = v else { return Err(Fault::Error(format!("for_each needs a list; items gave {}", crate::json::one_line(&v)))) };
                let max = node.param_u64("max_items").max(1);
                if items.len() as u64 > max {
                    return Err(Fault::Error(format!("for_each got {} items, more than max_items ({max})", items.len())));
                }
                inst.max = max;
                if items.is_empty() {
                    self.emit(&node.id, "done", json!([]), act.scopes.clone());
                    return Ok(());
                }
                inst.items = items;
            }
            "logic.loop_until" => inst.max = node.param_u64("max_iterations").max(1).min(flow_max),
            "logic.retry" => inst.max = node.param_u64("max_attempts").max(1).min(flow_max.max(1)),
            _ => inst.max = 1,
        }
        self.st.loops.insert(id, inst);
        self.start_iteration(id)
    }

    fn start_iteration(&mut self, inst_id: u64) -> Result<(), Fault> {
        let sid = self.new_id();
        let Some(inst) = self.st.loops.get_mut(&inst_id) else { return Ok(()) };
        inst.scope = sid;
        inst.got = None;
        let mut chain = inst.parent.clone();
        chain.push(sid);
        let (node, value) = match inst.kind.as_str() {
            "logic.for_each" => (inst.node.clone(), inst.items.get(inst.index as usize).cloned().unwrap_or(Value::Null)),
            "logic.loop_until" => {
                inst.index += 1;
                (inst.node.clone(), inst.current.clone())
            }
            "logic.retry" => {
                inst.index += 1;
                inst.error = None;
                (inst.node.clone(), inst.input.clone())
            }
            _ => (inst.node.clone(), inst.input.clone()),
        };
        self.st.scopes.insert(sid, ScopeState { owner: node.clone(), instance: inst_id, outstanding: 0, chain: chain.clone() });
        self.emit(&node, "body", value, chain);
        Ok(())
    }

    fn on_drain(&mut self, sid: u64) {
        let Some(scope) = self.st.scopes.remove(&sid) else { return };
        let Some(mut inst) = self.st.loops.remove(&scope.instance) else { return };
        if inst.scope != sid {
            self.st.loops.insert(inst.id, inst);
            return;
        }
        let node = inst.node.clone();
        let parent = inst.parent.clone();
        let mut again = false;
        match inst.kind.as_str() {
            "logic.for_each" => {
                if let Some(v) = inst.got.take() {
                    inst.results.push(v);
                }
                inst.index += 1;
                if (inst.index as usize) < inst.items.len() {
                    again = true;
                } else {
                    self.emit(&node, "done", Value::Array(std::mem::take(&mut inst.results)), parent.clone());
                }
            }
            "logic.loop_until" => {
                let n = inst.index;
                match inst.got.take() {
                    None => self.emit(&node, "done", json!({ "value": inst.current, "iterations": n, "stopped": "no_result" }), parent.clone()),
                    Some(v) => {
                        let spec_node = self.nodes.get(&node).cloned();
                        let until = spec_node.as_ref().map(|x| x.param_str("until")).unwrap_or_default();
                        let unchanged_limit = spec_node.as_ref().map(|x| x.param_u64("stop_when_unchanged")).unwrap_or(0) as u32;
                        let scope = self.scope_with(v.clone(), &parent);
                        match expr::eval_bool(&until, &scope) {
                            Err(e) => {
                                self.handle_error(&parent, &node, format!("until: {e}"));
                                return;
                            }
                            Ok(true) => self.emit(&node, "done", json!({ "value": v, "iterations": n, "stopped": "until" }), parent.clone()),
                            Ok(false) => {
                                inst.unchanged = if v == inst.current { inst.unchanged + 1 } else { 0 };
                                if unchanged_limit > 0 && inst.unchanged >= unchanged_limit {
                                    self.log(Some(&node), "info", format!("stopped: the result did not change for {} rounds", inst.unchanged));
                                    self.emit(&node, "done", json!({ "value": v, "iterations": n, "stopped": "no_progress" }), parent.clone());
                                } else if n >= inst.max {
                                    self.emit(&node, "done", json!({ "value": v, "iterations": n, "stopped": "max_iterations" }), parent.clone());
                                } else {
                                    inst.current = v;
                                    again = true;
                                }
                            }
                        }
                    }
                }
            }
            "logic.retry" => match inst.error.take() {
                Some((at, err)) if inst.index < inst.max => {
                    let n = self.nodes.get(&node).cloned();
                    let base = n.as_ref().map(|x| x.param_f64("backoff_ms")).unwrap_or(1000.0);
                    let factor = n.as_ref().map(|x| x.param_f64("factor")).unwrap_or(2.0).max(1.0);
                    let cap = n.as_ref().map(|x| x.param_f64("max_backoff_ms")).unwrap_or(60_000.0);
                    let wait = (base * factor.powi(inst.index as i32 - 1)).min(cap).max(0.0) as u64;
                    self.log(Some(&node), "warning", format!("attempt {} failed at {at}: {err}; retrying in {wait} ms", inst.index));
                    let inst_id = inst.id;
                    let ready = self.now() + wait;
                    self.st.loops.insert(inst_id, inst);
                    self.add_timer(ready, &node, "body", Value::Null, parent, Some(inst_id));
                    return;
                }
                Some((at, err)) => {
                    let attempts = inst.index;
                    self.emit(&node, "failed", json!({ "error": err, "node": at, "attempts": attempts, "value": inst.input }), parent.clone());
                }
                None => {
                    let v = inst.got.take().unwrap_or_else(|| inst.input.clone());
                    self.emit(&node, "done", v, parent.clone());
                }
            },
            _ => match inst.error.take() {
                Some((at, err)) => self.emit(&node, "catch", json!({ "error": err, "node": at, "value": inst.input }), parent.clone()),
                None => {
                    let v = inst.got.take().unwrap_or_else(|| inst.input.clone());
                    self.emit(&node, "done", v, parent.clone());
                }
            },
        }
        if again {
            let id = inst.id;
            self.st.loops.insert(id, inst);
            if let Err(f) = self.start_iteration(id) {
                self.fault(f, &parent, &node);
            }
        }
    }

    // ----------------------------------------------------------------- scope for expressions

    fn scope_with(&self, msg: Value, scopes: &[u64]) -> Scope {
        let lp = scopes.iter().rev().find_map(|sid| self.st.scopes.get(sid).and_then(|s| self.st.loops.get(&s.instance)));
        let loop_v = match lp {
            Some(i) if i.kind == "logic.for_each" => json!({ "index": i.index, "iteration": i.index + 1, "attempt": 1, "count": i.items.len() }),
            Some(i) => json!({ "index": i.index.saturating_sub(1), "iteration": i.index, "attempt": i.index }),
            None => json!({}),
        };
        let date = chrono::DateTime::from_timestamp_millis(self.st.started_at_ms as i64).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default();
        Scope::new()
            .with("msg", msg)
            .with("vars", Value::Object(self.st.vars.clone()))
            .with("trigger", self.st.payload.clone())
            .with("run", json!({ "id": self.st.run_id, "unattended": self.st.unattended, "started_at_ms": self.st.started_at_ms, "trigger": self.st.trigger, "date": date, "flow": self.st.flow_name }))
            .with("nodes", Value::Object(self.st.last.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
            .with("loop", loop_v)
    }

    // ----------------------------------------------------------------- effects

    fn ctx(&self, node: &str, timeout_ms: u64) -> CallCtx {
        CallCtx {
            run_id: self.st.run_id.clone(),
            flow_id: self.st.flow_id.clone(),
            flow_name: self.st.flow_name.clone(),
            node: node.into(),
            unattended: self.st.unattended,
            deadline_ms: if timeout_ms == 0 { u64::MAX } else { self.now() + timeout_ms },
            policy: self.policy.clone(),
            cancel: self.cancel.clone(),
        }
    }

    /// Run an effect live (journaled) or answer it from the replay journal.
    fn external<T: Serialize + DeserializeOwned>(&mut self, node: &str, kind: &str, request: &Value, timeout_ms: u64, live: impl FnOnce(&Self, &CallCtx) -> Result<T, String>) -> Result<T, Fault> {
        let req_hash = hash(&json!([kind, node, request]));
        if let Some(journal) = &self.st.replay {
            let Some(entry) = journal.get(self.st.replay_pos).cloned() else {
                return Err(Fault::Stop(StopReason::Diverged, format!("{node}: the recorded run has no more effects")));
            };
            if entry.node != node || entry.kind != kind || entry.request != req_hash {
                return Err(Fault::Stop(StopReason::Diverged, format!("{node}: the recorded run did a different {} here ({} at {})", kind, entry.kind, entry.node)));
            }
            self.st.replay_pos += 1;
            self.st.journal.push(entry.clone());
            return match entry.outcome {
                Ok(v) => serde_json::from_value(v).map_err(|e| Fault::Error(format!("recorded result: {e}"))),
                Err(e) => Err(Fault::Error(e)),
            };
        }
        let ctx = self.ctx(node, timeout_ms);
        let r = live(self, &ctx);
        let r = match r {
            Ok(v) if timeout_ms > 0 && self.now() > ctx.deadline_ms => {
                drop(v);
                Err(format!("timed out after {timeout_ms} ms"))
            }
            other => other,
        };
        let outcome = match &r {
            Ok(v) => Ok(serde_json::to_value(v).unwrap_or(Value::Null)),
            Err(e) => Err(e.clone()),
        };
        let seq = self.st.journal.len() as u32;
        self.st.journal.push(JournalEntry { seq, node: node.into(), kind: kind.into(), request: req_hash, outcome });
        r.map_err(Fault::Error)
    }

    fn budget(&self, call_cap: u64, cost_cap: Option<f64>) -> Budget {
        let l = &self.flow.limits;
        let u = &self.st.usage;
        let mut calls = l.max_model_calls.saturating_sub(u.model_calls);
        if call_cap > 0 {
            calls = calls.min(call_cap as u32);
        }
        let mut cost = (l.max_cost_usd - u.cost_usd).max(0.0);
        if let Some(c) = cost_cap {
            cost = cost.min(c.max(0.0));
        }
        Budget { model_calls: calls, tokens: l.max_tokens.saturating_sub(u.tokens), cost_usd: cost }
    }

    fn ai_gate(&self, node: &Node, tier: Tier, b: &Budget) -> Result<(), Fault> {
        let cap = if tier == Tier::Paid { Capability::AiPaid } else { Capability::AiLocal };
        if !self.caps.contains(&cap) {
            return Err(Fault::Error(format!("{} needs capability {cap}, which this flow was not granted", node.ty)));
        }
        if b.model_calls == 0 {
            return Err(Fault::Stop(StopReason::MaxModelCalls, format!("{} model calls", self.flow.limits.max_model_calls)));
        }
        if b.tokens == 0 {
            return Err(Fault::Stop(StopReason::MaxTokens, format!("{} tokens", self.flow.limits.max_tokens)));
        }
        if tier == Tier::Paid && b.cost_usd <= 0.0 {
            return Err(Fault::Stop(StopReason::MaxCost, format!("${:.2} limit; set limits.max_cost_usd to allow paid steps", self.flow.limits.max_cost_usd)));
        }
        Ok(())
    }

    fn account(&mut self, node: &str, u: &Usage) -> Result<(), Fault> {
        self.st.usage.add(u);
        {
            let s = self.st.stats.entry(node.to_string()).or_default();
            s.tokens += u.tokens;
            s.model_calls += u.model_calls;
            s.cost_usd += u.cost_usd;
        }
        let usage = self.st.usage.clone();
        self.ev(FlowEvent::Usage { usage: usage.clone() });
        let l = &self.flow.limits;
        if usage.model_calls > l.max_model_calls {
            return Err(Fault::Stop(StopReason::MaxModelCalls, format!("{} of {} model calls", usage.model_calls, l.max_model_calls)));
        }
        if usage.tokens > l.max_tokens {
            return Err(Fault::Stop(StopReason::MaxTokens, format!("{} of {} tokens", usage.tokens, l.max_tokens)));
        }
        if usage.cost_usd > l.max_cost_usd + 1e-9 {
            return Err(Fault::Stop(StopReason::MaxCost, format!("${:.2} of ${:.2}", usage.cost_usd, l.max_cost_usd)));
        }
        Ok(())
    }

    fn tier(node: &Node) -> Tier {
        if node.param_str("tier") == "paid" {
            Tier::Paid
        } else {
            Tier::Local
        }
    }

    fn timeout_of(node: &Node) -> u64 {
        let t = node.param_u64("timeout_ms");
        if t > 0 {
            t
        } else {
            catalog::spec(&node.ty).map(|s| s.timeout_ms).unwrap_or(0)
        }
    }

    /// `name`: the flow's name for the step (sweep, cleanup or the ai.loop
    /// recipe); `recipe`: the mn-loop recipe the job JSON is for.
    fn run_loop(&mut self, node: &Node, name: &str, recipe: &str, mut job: Map<String, Value>, tier: Tier, b: Budget) -> Result<Value, Fault> {
        job.insert("recipe".into(), json!(recipe));
        if recipe == "plan_project" && !job.contains_key("today") {
            let today = chrono::DateTime::from_timestamp_millis(self.st.started_at_ms as i64).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default();
            job.insert("today".into(), json!(today));
        }
        let model = Some(node.param_str("model")).filter(|m| !m.is_empty());
        let req = LoopRequest { recipe: name.into(), job: Value::Object(job), tier, model, budget: b };
        let reqv = json!({ "recipe": req.recipe, "job": req.job, "tier": req.tier, "model": req.model });
        let timeout = Self::timeout_of(node);
        let r: LoopResult = self.external(&node.id, "loop", &reqv, timeout, |me, ctx| me.s.models.run_loop(&req, ctx))?;
        self.account(&node.id, &r.usage)?;
        Ok(json!({ "ok": r.ok, "stop": r.stop, "summary": r.summary, "progress": r.progress, "changed_files": r.changed_files, "output": r.output }))
    }

    fn human(&mut self, node: &Node, kind: HumanKind, title: String, detail: String, choices: Vec<String>) -> Result<HumanReply, Fault> {
        let mins = node.param_u64("timeout_min");
        let req = HumanRequest {
            id: format!("{}:{}:{}", self.st.run_id, node.id, self.st.seq),
            kind,
            flow_id: self.st.flow_id.clone(),
            flow_name: self.st.flow_name.clone(),
            run_id: self.st.run_id.clone(),
            node: node.id.clone(),
            title: title.clone(),
            detail: detail.clone(),
            choices: choices.clone(),
            unattended: self.st.unattended,
            deadline_ms: if mins > 0 { Some(self.now() + mins * 60_000) } else { None },
        };
        let reqv = json!({ "kind": kind, "title": title, "detail": detail, "choices": choices });
        if let Some(a) = self.st.human_answer.take() {
            let seq = self.st.journal.len() as u32;
            let req_hash = hash(&json!(["human", node.id, reqv]));
            if self.st.replay.is_none() {
                self.st.journal.push(JournalEntry { seq, node: node.id.clone(), kind: "human".into(), request: req_hash, outcome: Ok(serde_json::to_value(&a).unwrap_or(Value::Null)) });
            }
            return Ok(a);
        }
        if self.st.replay.is_some() {
            return self.external(&node.id, "human", &reqv, 0, |_, _| Err::<HumanReply, String>("replay".into()));
        }
        match self.s.approver.request(&req) {
            HumanReply::Pending => Err(Fault::Suspend(Box::new(req))),
            reply => {
                let seq = self.st.journal.len() as u32;
                self.st.journal.push(JournalEntry { seq, node: node.id.clone(), kind: "human".into(), request: hash(&json!(["human", node.id, reqv])), outcome: Ok(serde_json::to_value(&reply).unwrap_or(Value::Null)) });
                Ok(reply)
            }
        }
    }

    // ----------------------------------------------------------------- nodes

    fn exec_node(&mut self, node: &Node, act: &Activation) -> Result<(), Fault> {
        let id = node.id.clone();
        let sc = act.scopes.clone();
        let msg = act.value.clone();
        let scope = self.scope_with(msg.clone(), &act.scopes);
        let text = |p: &str, scope: &Scope| -> Result<String, String> { expr::render_text(&node.param_str(p), scope).map_err(|e| format!("{p}: {e}")) };
        let ty = node.ty.as_str();
        if ty.starts_with("trigger.") || ty == "flow.input" || ty == "flow.output" {
            self.emit(&id, "out", msg, sc);
            return Ok(());
        }
        match ty {
            "tool.call" => {
                let name = node.param_str("tool");
                let meta = self.s.tools.meta(&name).ok_or_else(|| format!("unknown tool '{name}'"))?;
                self.policy.check(&meta)?;
                let args = expr::render(&node.param("args"), &scope).map_err(|e| format!("args: {e}"))?;
                if !args.is_object() {
                    return Err(Fault::Error(format!("args must be an object, got {}", crate::json::one_line(&args))));
                }
                let req = json!({ "tool": name, "args": args });
                let timeout = Self::timeout_of(node);
                self.st.usage.tool_calls += 1;
                let v: Value = self.external(&id, "tool", &req, timeout, |me, ctx| me.s.tools.call(&name, &args, ctx))?;
                self.emit(&id, "out", v, sc);
            }
            "ai.model" => {
                let tier = Self::tier(node);
                let b = self.budget(0, None);
                self.ai_gate(node, tier, &b)?;
                let mut inputs = BTreeMap::new();
                if let Value::Object(m) = node.param("inputs") {
                    for (k, v) in m {
                        let r = expr::render(&v, &scope).map_err(|e| format!("inputs.{k}: {e}"))?;
                        inputs.insert(k, to_text(&r));
                    }
                }
                let output = node.param_str("output");
                let schema = Some(node.param("schema")).filter(|s| output == "json" && s.as_object().is_some_and(|o| !o.is_empty()));
                let req = ModelRequest {
                    role: node.param_str("role"),
                    objective: text("objective", &scope)?,
                    inputs,
                    output,
                    schema,
                    choices: node.param_list("choices"),
                    max_words: node.param_u64("max_words").clamp(1, 4000) as u32,
                    tier,
                    model: Some(node.param_str("model")).filter(|m| !m.is_empty()),
                    budget: b,
                };
                let reqv = json!({ "role": req.role, "objective": req.objective, "inputs": req.inputs, "output": req.output, "schema": req.schema, "choices": req.choices, "max_words": req.max_words, "tier": req.tier, "model": req.model });
                let timeout = Self::timeout_of(node);
                let r: ModelResult = self.external(&id, "model", &reqv, timeout, |me, ctx| me.s.models.step(&req, ctx))?;
                self.account(&id, &r.usage)?;
                self.emit(&id, "out", json!({ "ok": r.ok, "text": r.text, "output": r.output, "problems": r.problems }), sc);
            }
            "ai.loop" => {
                let tier = Self::tier(node);
                let b = self.budget(node.param_u64("max_model_calls"), None);
                self.ai_gate(node, tier, &b)?;
                let recipe = node.param_str("recipe");
                let job = expr::render(&node.param("job"), &scope).map_err(|e| format!("job: {e}"))?;
                let Value::Object(job) = job else { return Err(Fault::Error("job must be an object".into())) };
                let v = self.run_loop(node, &recipe, &recipe, job, tier, b)?;
                self.emit(&id, "out", v, sc);
            }
            "ai.sweep" => {
                let tier = Self::tier(node);
                let b = self.budget(0, None);
                self.ai_gate(node, tier, &b)?;
                let finders: Vec<&str> = match node.param_str("look_for").as_str() {
                    "errors" => vec!["check_errors"],
                    "warnings" => vec!["warnings"],
                    "tests" => vec!["failing_tests"],
                    "todos" => vec!["todos"],
                    "markdown" => vec!["markdown"],
                    _ => vec![],
                };
                let mut job = Map::new();
                job.insert("scope".into(), json!({ "paths": node.param_list("scope"), "checks": node.param_list("checks"), "finders": finders, "local_only": node.param_list("local_only") }));
                job.insert("sweep".into(), json!({ "stale_passes": node.param_u64("stale_passes").max(1), "max_passes": node.param_u64("max_passes").max(1), "window": 10 }));
                job.insert("cleanup".into(), Value::Null);
                let mut v = self.run_loop(node, "sweep", "sweep", job, tier, b)?;
                let out = v["output"].clone();
                let flag = |k: &str| out.get(k).cloned().filter(|x| x.is_boolean() || x.is_number()).unwrap_or(json!(false));
                v["found"] = flag("found");
                v["fixed"] = flag("fixed");
                v["leftovers"] = out.get("leftovers").cloned().filter(Value::is_array).unwrap_or(json!([]));
                self.emit(&id, "out", v, sc);
            }
            "ai.cleanup" => {
                let b = self.budget(0, Some(node.param_f64("max_cost_usd")));
                self.ai_gate(node, Tier::Paid, &b)?;
                let leftovers = expr::render(&node.param("leftovers"), &scope).map_err(|e| format!("leftovers: {e}"))?;
                let findings: Vec<Value> = match leftovers {
                    Value::Array(a) => a.iter().map(finding).collect(),
                    Value::Null => vec![],
                    other => vec![finding(&other)],
                };
                let mut job = Map::new();
                job.insert("scope".into(), json!({ "paths": node.param_list("scope"), "checks": node.param_list("checks"), "finders": ["findings"], "findings": findings }));
                job.insert("sweep".into(), json!({ "stale_passes": 2, "max_passes": node.param_u64("max_passes").max(1), "window": 10 }));
                job.insert("cleanup".into(), Value::Null);
                let v = self.run_loop(node, "cleanup", "sweep", job, Tier::Paid, b)?;
                self.emit(&id, "out", v, sc);
            }
            "ai.delegate" => {
                if !self.caps.contains(&Capability::Delegate) {
                    return Err(Fault::Error("ai.delegate needs capability delegate, which this flow was not granted".into()));
                }
                let req = DelegateRequest { to: node.param_str("to"), model: node.param_str("model"), task: text("task", &scope)?, context: msg.clone(), scope: node.param_list("scope") };
                let reqv = serde_json::to_value(&req).unwrap_or(Value::Null);
                let timeout = Self::timeout_of(node);
                let v: Value = self.external(&id, "delegate", &reqv, timeout, |me, ctx| me.s.delegator.delegate(&req, ctx))?;
                self.emit(&id, "out", v, sc);
            }
            "ai.route" => {
                let t = text("text", &scope)?;
                let r = mn_tune::router::route(&t, false, &[]);
                let hard = match node.param_str("escalate_at").as_str() {
                    "medium" => r.difficulty >= mn_tune::router::Difficulty::Medium,
                    _ => r.difficulty >= mn_tune::router::Difficulty::Hard,
                };
                let route = json!({ "task": r.task, "difficulty": r.difficulty, "tier": r.suggested_tier, "needs_plan": r.needs_plan, "reasons": r.reasons });
                let out = match msg {
                    Value::Object(mut m) => {
                        m.insert("route".into(), route);
                        Value::Object(m)
                    }
                    other => json!({ "value": other, "route": route }),
                };
                self.emit(&id, if hard { "escalate" } else { "local" }, out, sc);
            }
            "logic.if" => {
                let c = expr::eval_bool(&node.param_str("condition"), &scope).map_err(|e| format!("condition: {e}"))?;
                self.emit(&id, if c { "then" } else { "else" }, msg, sc);
            }
            "logic.switch" => {
                let v = expr::eval(&node.param_str("value"), &scope).map_err(|e| format!("value: {e}"))?;
                let t = to_text(&v);
                let port = node.param_list("cases").iter().find(|c| **c == t).map(|c| catalog::case_port(c)).unwrap_or_else(|| "default".into());
                self.emit(&id, &port, msg, sc);
            }
            "logic.for_each" | "logic.loop_until" | "logic.retry" | "logic.try" => {
                if act.port == "next" {
                    let inst = act.scopes.iter().rev().find_map(|s| self.st.scopes.get(s).filter(|x| x.owner == id).map(|x| x.instance));
                    match inst.and_then(|i| self.st.loops.get_mut(&i)) {
                        Some(i) => i.got = Some(msg),
                        None => return Err(Fault::Error(format!("a message reached {id}.next from outside its body"))),
                    }
                } else {
                    self.enter_container(node, act, &scope)?;
                }
            }
            "logic.wait" => {
                let ready = self.now() + node.param_u64("ms");
                self.add_timer(ready, &id, "out", msg, sc, None);
            }
            "logic.merge" => {
                if node.param_str("mode") == "all" {
                    let key = format!("{id}|{}|", sc.iter().map(|s| s.to_string()).collect::<Vec<_>>().join("|"));
                    let want: BTreeSet<String> = self.connected_in.get(&id).cloned().unwrap_or_default();
                    let slot = self.st.joins.entry(key.clone()).or_default();
                    slot.insert(act.port.clone(), msg);
                    if want.iter().all(|p| slot.contains_key(p)) {
                        let got = self.st.joins.remove(&key).unwrap_or_default();
                        self.emit(&id, "out", Value::Object(got.into_iter().collect()), sc);
                    }
                } else {
                    self.emit(&id, "out", msg, sc);
                }
            }
            "logic.rate_limit" => {
                let per = node.param_f64("per_minute").max(0.01);
                let interval = (60_000.0 / per).round() as u64;
                let now = self.now();
                let next_free = self.st.rate.get(&id).copied().unwrap_or(0);
                if node.param_str("mode") == "drop" {
                    if now >= next_free {
                        self.st.rate.insert(id.clone(), now + interval);
                        self.emit(&id, "out", msg, sc);
                    } else {
                        self.log(Some(&id), "info", "dropped by the rate limit".into());
                    }
                } else {
                    let ready = now.max(next_free);
                    self.st.rate.insert(id.clone(), ready + interval);
                    if ready <= now {
                        self.emit(&id, "out", msg, sc);
                    } else {
                        self.add_timer(ready, &id, "out", msg, sc, None);
                    }
                }
            }
            "logic.stop" => {
                let m = text("message", &scope)?;
                if node.param_str("status") == "failed" {
                    self.finish(Status::Failed { node: Some(id), error: m });
                } else {
                    self.finish(Status::Done { summary: m });
                }
                return Err(Fault::Ended);
            }
            "data.set" => {
                if let Value::Object(vars) = node.param("vars") {
                    for (k, v) in vars {
                        let r = expr::render(&v, &scope).map_err(|e| format!("vars.{k}: {e}"))?;
                        self.st.vars.insert(k, r);
                    }
                }
                let fields = node.param("fields");
                let out = match fields {
                    Value::Object(f) if !f.is_empty() => {
                        let mut base = match msg {
                            Value::Object(m) => m,
                            other => {
                                let mut m = Map::new();
                                m.insert("value".into(), other);
                                m
                            }
                        };
                        for (k, v) in f {
                            let r = expr::render(&v, &scope).map_err(|e| format!("fields.{k}: {e}"))?;
                            base.insert(k, r);
                        }
                        Value::Object(base)
                    }
                    _ => msg,
                };
                self.emit(&id, "out", out, sc);
            }
            "data.template" => {
                let t = text("template", &scope)?;
                self.emit(&id, "out", json!(t), sc);
            }
            "data.pick" => {
                let path = node.param_str("path");
                let v = expr::pick(&path, &scope).map_err(|e| format!("path: {e}"))?;
                if v.is_null() && node.param_bool("required") {
                    return Err(Fault::Error(format!("{path} found nothing")));
                }
                self.emit(&id, "out", v, sc);
            }
            "data.regex" => {
                let t = text("text", &scope)?;
                let re = regex::RegexBuilder::new(&node.param_str("pattern")).size_limit(1 << 20).build().map_err(|e| format!("pattern: {e}"))?;
                let one = |c: regex::Captures| {
                    let mut groups = Map::new();
                    for (i, name) in re.capture_names().enumerate().skip(1) {
                        let key = name.map(str::to_string).unwrap_or_else(|| i.to_string());
                        groups.insert(key, c.get(i).map(|m| json!(m.as_str())).unwrap_or(Value::Null));
                    }
                    json!({ "matched": true, "match": c.get(0).map(|m| m.as_str()).unwrap_or(""), "groups": groups })
                };
                let out = if node.param_bool("all") {
                    Value::Array(re.captures_iter(&t).take(1000).map(one).collect())
                } else {
                    re.captures(&t).map(one).unwrap_or_else(|| json!({ "matched": false, "match": null, "groups": {} }))
                };
                self.emit(&id, "out", out, sc);
            }
            "data.compute" => {
                let v = expr::eval(&node.param_str("expr"), &scope).map_err(|e| format!("expr: {e}"))?;
                let target = node.param_str("target");
                let out = if target.is_empty() {
                    v
                } else {
                    let mut base = match msg {
                        Value::Object(m) => m,
                        other => {
                            let mut m = Map::new();
                            m.insert("value".into(), other);
                            m
                        }
                    };
                    base.insert(target, v);
                    Value::Object(base)
                };
                self.emit(&id, "out", out, sc);
            }
            "human.approval" => {
                let (title, detail) = (text("title", &scope)?, text("detail", &scope)?);
                let reply = self.human(node, HumanKind::Approval, title, detail, vec![])?;
                let yes = match reply {
                    HumanReply::Approved => true,
                    HumanReply::Answer(v) => expr::truthy(&v),
                    _ => false,
                };
                self.emit(&id, if yes { "approved" } else { "denied" }, msg, sc);
            }
            "human.ask" => {
                let q = text("question", &scope)?;
                let choices = node.param_list("choices");
                let reply = self.human(node, HumanKind::Ask, q, String::new(), choices)?;
                let answer = match reply {
                    HumanReply::Answer(v) => v,
                    _ => node.param("default"),
                };
                let out = match msg {
                    Value::Object(mut m) => {
                        m.insert("answer".into(), answer);
                        Value::Object(m)
                    }
                    other => json!({ "value": other, "answer": answer }),
                };
                self.emit(&id, "answer", out, sc);
            }
            "human.notify" => {
                let n = Notification {
                    flow_id: self.st.flow_id.clone(),
                    flow_name: self.st.flow_name.clone(),
                    run_id: self.st.run_id.clone(),
                    node: id.clone(),
                    title: text("title", &scope)?,
                    body: text("body", &scope)?,
                    level: node.param_str("level"),
                };
                if self.st.replay.is_some() {
                    self.log(Some(&id), "info", format!("(replay) would notify: {}", n.title));
                } else {
                    self.s.notifier.notify(&n);
                }
                self.emit(&id, "out", msg, sc);
            }
            "code.script" => {
                if !self.caps.contains(&Capability::Script) {
                    return Err(Fault::Error("code.script needs capability script, which this flow was not granted".into()));
                }
                let timeout = Self::timeout_of(node);
                let req = ScriptRequest { language: node.param_str("language"), code: node.param_str("code"), input: msg, timeout_ms: timeout };
                let reqv = serde_json::to_value(&req).unwrap_or(Value::Null);
                let v: Value = self.external(&id, "script", &reqv, timeout, |me, ctx| me.s.scripts.run(&req, ctx))?;
                self.emit(&id, "out", v, sc);
            }
            other => return Err(Fault::Error(format!("cannot run node type {other}"))),
        }
        Ok(())
    }
}
