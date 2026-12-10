//! Flows (`mn-flow`, `docs/flows.md`): files, grants, runs with the debugger,
//! triggers, and the AI builder ops.
//!
//! Trait backends:
//! - **tools** → the gateway, after the guard and the assistant's constitution
//!   (the same path as runs); unattended runs use an unattended session
//!   (`flow:<id>`), and every call is signed as `flow/<id>` (provenance);
//! - **models / loops** → the mn-loop runner on the app's pool. `ai.loop`,
//!   `ai.sweep`, `ai.cleanup` deserialize the node's job into `mn_loop::Job`;
//!   a sweep's result becomes `{found, fixed, leftovers}` (leftovers = hard +
//!   left issues). The free-form `ai.model` node maps to mn-loop's generic
//!   `Answer` job: its role, objective, named inputs and output shape (and
//!   JSON schema or choices) are the question, and the reply is checked here
//!   against that contract (JSON parsed and checked against the schema, a
//!   choice matched) before it counts as `ok`;
//! - **approvals** → the existing approval prompt for attended runs; an
//!   unattended approval or any question waits (`flow_waiting` / `flow_answer`),
//!   saved to disk so it survives a restart;
//! - **notifications** → `flow://notify` (toasts);
//! - **scripts** → the container sandbox (`node`/`python3` in the sandbox
//!   image, no network) when it is ready, else refused;
//! - **delegation** → `delegate.rs`, the chat's `delegate` tool path: the
//!   same policy, decision, constitution review and approval prompt, with
//!   the flow's granted tool groups as the parent's tools. An unattended
//!   run never asks: a delegation that needs approval fails instead.
//!
//! Triggers (`docs/flows.md`, "Triggers"):
//! - bus events arrive from the forwarder in `lib.rs` ([`route`]); serial
//!   lines only reach flows when an enabled flow listens to them
//!   ([`SerialWatch`], rebuilt on flow changes and every scheduler tick),
//!   tagged with the monitor's port, and a regex match is published as
//!   `on_serial_regex`;
//! - the scheduler thread (every 20 s): cron schedules, debounced fires,
//!   `cron_interval_timer` once a minute, `on_app_idle_timeout` after 5, 15,
//!   30 and 60 idle minutes (the UI reports activity: `flow_activity`);
//! - webhooks: a loopback listener (`127.0.0.1`, port 7320 or the next free
//!   one, remembered) started when a flow has a webhook trigger:
//!   `POST /flows/<flow id>/<trigger id>` with `Authorization: Bearer <token>`.
//!
//! `flow_grant`, `flow_revoke` and `flow_webhook_token` are user commands
//! only; no AI tool reaches them. `flow_apply_ops` applies as `Actor::Ai`
//! (the entry point for an AI builder; the UI edits through `flow_save`).

use crate::{AppState, CmdResult};
use mn_flow::caps::{Capabilities, Capability, ToolPolicy};
use mn_flow::catalog::{Safety as FSafety, ToolMeta};
use mn_flow::exec::{self, Advance, Approver, CallCtx, DelegateRequest, Delegator, Executor, FlowEvent, HumanKind, HumanReply, HumanRequest, LoopRequest, LoopResult, ModelRequest, ModelResult, ModelRunner, Notification, Notifier, RunOptions, RunState, ScriptRequest, ScriptRunner, Services, Status, Tier as FTier, ToolRunner, Usage};
use mn_flow::grants::Ledger;
use mn_flow::model::Flow;
use mn_events::Topic;
use mn_flow::triggers::webhook::RateLimiter;
use mn_flow::triggers::{self, Offer, SerialWatch, TriggerEvent, TriggerFire, TriggerQueue};
use mn_flow::validate::{Problem, ValidateCtx};
use mn_flow::view::FlowView;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

const KEEP_RUNS: usize = 50;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Debugger commands to a live run.
enum Ctl {
    Continue,
    Step,
    Answer(HumanReply),
}

struct Live {
    flow_id: String,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    ctl: Sender<Ctl>,
    breakpoints: Arc<Mutex<Option<BTreeSet<String>>>>,
}

pub struct FlowsState {
    ledger_path: PathBuf,
    ledger: Mutex<Ledger>,
    live: Mutex<HashMap<String, Live>>,
    /// run id → (project root, request): runs waiting for a person.
    waiting: Mutex<HashMap<String, (PathBuf, HumanRequest)>>,
    queues: Mutex<HashMap<String, TriggerQueue>>,
    last_tick: Mutex<Option<chrono::NaiveDateTime>>,
    next: AtomicU64,
    /// Serial triggers of the open project (see [`SerialWatch`]); `serial_on`
    /// mirrors `wants_lines` so a line costs one atomic load when nothing listens.
    serial: Mutex<Option<(PathBuf, SerialWatch)>>,
    serial_on: AtomicBool,
    /// The serial monitor's port (from `on_serial_connect` / `on_serial_disconnect`).
    serial_port: Mutex<String>,
    /// The loopback webhook listener's port, once started.
    hook_port: Mutex<Option<u16>>,
    hook_limits: Mutex<HashMap<String, (u32, RateLimiter)>>,
    data_dir: PathBuf,
    /// Last UI activity (ms) and how many idle steps were published since.
    activity_ms: AtomicU64,
    idle_fired: Mutex<usize>,
    last_minute: Mutex<Option<chrono::NaiveDateTime>>,
}

impl FlowsState {
    pub fn new(data_dir: &Path) -> Self {
        // Grants are bound to this machine: kept in app data, never in the project.
        let ledger_path = data_dir.join("flows").join("grants.json");
        Self {
            ledger: Mutex::new(Ledger::load(&ledger_path)),
            ledger_path,
            live: Mutex::default(),
            waiting: Mutex::default(),
            queues: Mutex::default(),
            last_tick: Mutex::default(),
            next: AtomicU64::new(1),
            serial: Mutex::default(),
            serial_on: AtomicBool::new(false),
            serial_port: Mutex::default(),
            hook_port: Mutex::default(),
            hook_limits: Mutex::default(),
            data_dir: data_dir.to_path_buf(),
            activity_ms: AtomicU64::new(now_ms()),
            idle_fired: Mutex::new(0),
            last_minute: Mutex::default(),
        }
    }

    fn effective(&self, root: &Path, flow: &Flow) -> Capabilities {
        self.ledger.lock().unwrap().effective(&root.to_string_lossy(), flow)
    }
}

// ------------------------------------------------------------------ pure helpers

/// A gateway tool as the flow engine sees it (confirm-each-call tools count as actuating).
pub fn tool_meta(t: &mn_mcp::ToolInfo) -> ToolMeta {
    let safety = match t.safety {
        mn_mcp::Safety::ReadOnly => FSafety::ReadOnly,
        mn_mcp::Safety::Actuating => FSafety::Actuating,
        mn_mcp::Safety::StateChanging if t.default_mode == mn_mcp::ToolMode::Ask => FSafety::Actuating,
        mn_mcp::Safety::StateChanging => FSafety::StateChanging,
    };
    ToolMeta { name: t.name.clone(), group: t.group.clone(), safety }
}

/// An editor save never changes grants or webhook token hashes: they are
/// carried over from the file on disk (and dropped when there is none).
pub fn keep_grants(old: Option<&Flow>, mut new: Flow) -> Flow {
    new.capabilities = old.map(|o| o.capabilities.clone()).unwrap_or_default();
    for t in new.triggers.iter_mut() {
        let kept = old.and_then(|o| o.triggers.iter().find(|x| x.id == t.id && x.ty == t.ty)).and_then(|x| x.params.get("token_sha256").cloned());
        match kept {
            Some(h) => {
                t.params.insert("token_sha256".into(), h);
            }
            None => {
                t.params.remove("token_sha256");
            }
        }
    }
    new
}

/// A bus event as a flow trigger event (paths are project-relative: `path`).
pub fn trigger_event(topic: &str, payload: &Value, at_ms: u64) -> TriggerEvent {
    let mut p = payload.as_object().cloned().unwrap_or_default();
    if let Some(f) = payload.get("file").and_then(Value::as_str) {
        p.entry("path").or_insert_with(|| json!(f.replace('\\', "/")));
    }
    if let Some(l) = payload.pointer("/parsed_json/line").and_then(Value::as_str) {
        p.entry("line").or_insert_with(|| json!(l));
    }
    TriggerEvent { topic: topic.to_string(), payload: Value::Object(p), at_ms }
}

/// The `on_serial_data` payload the serial sink publishes (one line).
pub fn serial_data_payload(line: &str) -> Value {
    json!({ "parsed_json": { "line": line } })
}

/// Where the bus forwarder (`lib.rs`) sends an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The UI (status bar, activity log) and the flow triggers.
    UiAndFlows,
    /// Flow triggers only (too frequent for the activity log).
    FlowsOnly,
    /// A serial line: only [`on_serial_line`] (cheap when nothing listens).
    SerialLine,
}

pub fn route(topic: Topic) -> Route {
    match topic {
        Topic::SerialData => Route::SerialLine,
        Topic::CronIntervalTimer => Route::FlowsOnly,
        _ => Route::UiAndFlows,
    }
}

/// The serial monitor's port after a bus event.
pub fn serial_port_after(topic: Topic, payload: &Value, current: &str) -> String {
    let port = payload.get("port").and_then(Value::as_str).unwrap_or("");
    match topic {
        Topic::SerialConnect if !port.is_empty() => port.to_string(),
        Topic::SerialDisconnect if port.is_empty() || port == current => String::new(),
        _ => current.to_string(),
    }
}

/// The triggers one `on_serial_data` event starts, and the `on_serial_regex`
/// payload for each regex match.
pub fn serial_hits<'a>(watch: &'a SerialWatch, port: &str, payload: &Value) -> Vec<(triggers::SerialHit<'a>, Option<Value>)> {
    let Some(line) = payload.pointer("/parsed_json/line").or_else(|| payload.get("line")).and_then(Value::as_str) else { return vec![] };
    watch
        .line(port, line)
        .into_iter()
        .map(|h| {
            let ev = h.pattern.as_ref().map(|pat| {
                let mut v = h.fire.payload.clone();
                v["pattern"] = json!(pat);
                v["flow"] = json!(h.flow.id);
                v["trigger"] = json!(h.fire.trigger);
                v
            });
            (h, ev)
        })
        .collect()
}

/// The `check_finished` signal for a finished check (the fields the node
/// catalog documents for `trigger.check`).
pub fn check_signal(r: &mn_checks::CheckResult) -> Value {
    let v = serde_json::to_value(r).unwrap_or_default();
    let ok = v["status"] == "passed";
    json!({ "check": r.id, "ok": ok, "passed": u8::from(ok), "failed": u8::from(!ok), "status": v["status"], "errors": r.errors, "warnings": r.warnings, "duration_ms": r.duration_ms })
}

/// Idle steps (minutes) for `on_app_idle_timeout`.
pub const IDLE_STEPS_MIN: &[u64] = &[5, 15, 30, 60];

/// After `idle_ms` without UI activity with `fired` steps already published:
/// the new count and the step to publish (only the latest one passed, so a
/// sleeping laptop does not publish a backlog).
pub fn idle_due(idle_ms: u64, fired: usize) -> Option<(usize, u64)> {
    let passed = IDLE_STEPS_MIN.iter().take_while(|m| idle_ms >= *m * 60_000).count();
    (passed > fired).then(|| (passed, IDLE_STEPS_MIN[passed - 1]))
}

/// `cron_interval_timer`: once per wall-clock minute.
pub fn minute_due(last: Option<chrono::NaiveDateTime>, now: chrono::NaiveDateTime) -> Option<Value> {
    use chrono::Timelike;
    let m = now.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(now);
    if last.is_some_and(|l| l.with_second(0).and_then(|t| t.with_nanosecond(0)) == Some(m)) {
        return None;
    }
    Some(json!({ "at": m.format("%Y-%m-%dT%H:%M:%S").to_string(), "minute": m.minute(), "hour": m.hour(), "interval_secs": 60 }))
}

/// A webhook POST checked against the flow: the fire, or an HTTP status and
/// a reason. The token is checked before anything about the flow is said.
pub fn webhook_gate(flow: &Flow, caps: &Capabilities, trigger: &str, token: &str, body: Value, limiter: &mut RateLimiter, now: u64) -> Result<TriggerFire, (u16, String)> {
    let t = flow.triggers.iter().find(|t| t.id == trigger && t.ty == "trigger.webhook").ok_or((404, "no such webhook".to_string()))?;
    if !triggers::webhook::verify_token(token, &t.param_str("token_sha256")) {
        return Err((401, "missing or wrong token".into()));
    }
    if t.disabled {
        return Err((409, "this webhook trigger is disabled".into()));
    }
    if !caps.contains(&Capability::Triggers) || !caps.contains(&Capability::Webhook) {
        return Err((403, "this flow was not granted triggers and webhook (Access panel)".into()));
    }
    if !limiter.allow(now) {
        return Err((429, "rate limit: try again in a minute".into()));
    }
    let ev = TriggerEvent { topic: "on_webhook_receive".into(), payload: json!({ "flow": flow.id, "trigger": trigger, "token": token, "body": body }), at_ms: now };
    triggers::match_event(flow, caps, &ev).into_iter().find(|f| f.trigger == trigger).ok_or((403, "the trigger did not accept the request".into()))
}

/// The `delegate` arguments (`mn_workflow::delegate`) for an `ai.delegate` node.
pub fn delegate_args(req: &DelegateRequest) -> Result<Value, String> {
    let mut a = json!({ "task": req.task, "context_sources": req.scope });
    if !req.model.trim().is_empty() {
        a["model"] = json!(req.model.trim());
    }
    match req.to.as_str() {
        "" | "auto" => {}
        w @ ("local" | "cluster" | "cloud") => a["want"] = json!(w),
        other => return Err(format!("ai.delegate: unknown target \"{other}\" (auto, local, cluster or cloud)")),
    }
    Ok(a)
}

/// The `ai.model` node as an mn-loop `Answer` question (the contract in words).
pub fn model_question(req: &ModelRequest) -> String {
    let mut q = format!("Role: {}\nObjective: {}\n", req.role, req.objective);
    for (k, v) in &req.inputs {
        q += &format!("\n<input name=\"{k}\">\n{v}\n</input>\n");
    }
    q += &match req.output.as_str() {
        "json" => format!("\nReply with JSON only{}.", req.schema.as_ref().map(|s| format!(" matching this JSON schema: {s}")).unwrap_or_default()),
        "choice" => format!("\nReply with exactly one of: {}.", req.choices.join(", ")),
        "outline" => "\nReply with a short numbered outline.".into(),
        "edit" => "\nReply with one SEARCH/REPLACE edit block.".into(),
        _ => String::new(),
    };
    if req.max_words > 0 {
        q += &format!("\nAt most {} words.", req.max_words);
    }
    q
}

/// Check a reply against the node's output contract: `(ok, parsed, problems)`.
pub fn check_output(req: &ModelRequest, text: &str) -> (bool, Value, Vec<String>) {
    let t = text.trim();
    match req.output.as_str() {
        "json" => {
            let body = t.trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
            match serde_json::from_str::<Value>(body) {
                Err(e) => (false, Value::Null, vec![format!("not JSON: {e}")]),
                Ok(v) => match &req.schema {
                    Some(s) => match mn_mcp::schema::validate(s, &v) {
                        Ok(()) => (true, v, vec![]),
                        Err(errs) => (false, v, errs),
                    },
                    None => (true, v, vec![]),
                },
            }
        }
        "choice" => match req.choices.iter().find(|c| t.eq_ignore_ascii_case(c) || t.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case(c)) {
            Some(c) => (true, json!(c), vec![]),
            None => (false, json!(t), vec![format!("not one of: {}", req.choices.join(", "))]),
        },
        _ => (!t.is_empty(), json!(t), if t.is_empty() { vec!["empty reply".into()] } else { vec![] }),
    }
}

/// The sweep's result for flows: `{found, fixed, leftovers}`.
pub fn sweep_output(run: &mn_loop::Run) -> Option<Value> {
    let r = mn_loop::sweep::report(run)?;
    let finding = |i: &mn_loop::Issue| json!({ "file": i.path, "line": i.line, "message": i.message, "finder": i.finder.name(), "key": i.key });
    let leftovers: Vec<Value> = r.hard.iter().map(|h| finding(&h.issue)).chain(r.left.iter().map(finding)).collect();
    Some(json!({ "found": r.start.issues, "fixed": r.fixes.iter().filter(|f| f.replaced_by.is_none()).count(), "leftovers": leftovers, "curve": r.curve_text(), "headline": r.headline() }))
}

/// A finished mn-loop run as the flow engine's loop result.
pub fn loop_result(run: &mn_loop::Run, cost_usd: f64) -> LoopResult {
    let stop = run.stop_reason();
    let stop_name = stop.map(|s| serde_json::to_value(s).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()).unwrap_or_else(|| "paused".into());
    let output = sweep_output(run).unwrap_or_else(|| json!({ "answer": run.outcome.answer, "citations": run.outcome.citations, "files_changed": run.outcome.files_changed, "questions": run.outcome.questions }));
    LoopResult {
        ok: stop == Some(mn_loop::StopReason::Completed),
        stop: stop_name,
        summary: mn_loop::explain(run),
        output,
        usage: Usage { model_calls: run.usage.model_calls, tokens: u64::from(run.usage.tokens()), cost_usd, tool_calls: run.usage.tool_calls },
        progress: !run.outcome.files_changed.is_empty(),
        changed_files: run.outcome.files_changed.clone(),
    }
}

// ------------------------------------------------------------------ backends

/// Gateway tools filtered by the flow's tool policy (for loops).
struct PolicyTools {
    inner: crate::airuns::GatewayTools,
    policy: ToolPolicy,
}

impl crate::airuns::RunTools for PolicyTools {
    fn list(&self) -> Vec<crate::airuns::RunToolInfo> {
        let metas: HashMap<String, ToolMeta> = self.inner.gw.tools().iter().map(|t| (t.name.clone(), tool_meta(t))).collect();
        self.inner.list().into_iter().filter(|t| metas.get(&t.name).is_some_and(|m| self.policy.allows(m))).collect()
    }
    fn call(&self, name: &str, args: Value, force: bool, reason: Option<String>, cloud: bool) -> Result<String, String> {
        let meta = self.inner.gw.tools().iter().find(|t| t.name == name).map(tool_meta).ok_or_else(|| format!("unknown tool {name}"))?;
        self.policy.check(&meta)?;
        self.inner.call(name, args, force, reason, cloud)
    }
}

struct AppBackends {
    app: AppHandle,
    root: PathBuf,
    flow_id: String,
    flow_name: String,
}

impl AppBackends {
    fn actor(&self, run_id: &str) -> crate::provenance::Actor {
        crate::provenance::Actor::flow(&self.flow_id, &format!("flow:{run_id}"))
    }

    fn svc(&self) -> Result<Arc<crate::ai::service::AiService>, String> {
        let st = self.app.state::<AppState>();
        self.app.state::<crate::ai::AiManager>().service(&st)
    }

    /// The model for a tier: the node's own, else the running engine model
    /// (local) or `escalate_to` (paid).
    fn model_for(&self, tier: FTier, model: &Option<String>) -> Result<String, String> {
        if let Some(m) = model.as_ref().filter(|m| !m.trim().is_empty()) {
            return Ok(m.clone());
        }
        match tier {
            FTier::Local => match self.app.try_state::<crate::engine::EngineManager>().map(|e| e.status()) {
                Some(mn_engine::ServerStatus::Running { model, .. }) => Ok(format!("engine/{model}")),
                _ => Err("no local model: start one in Models, or set the node's model".into()),
            },
            FTier::Paid => crate::ai::tuning::load_local(&self.root).escalate_to.ok_or_else(|| "no paid model: set the escalation model (AI controls > Models & runs) or the node's model".into()),
        }
    }

    fn run_job(&self, job: mn_loop::Job, tier: FTier, model: &Option<String>, budget: &exec::Budget, ctx: &CallCtx) -> Result<mn_loop::Run, String> {
        let svc = self.svc()?;
        let model_ref = self.model_for(tier, model)?;
        let cloud = svc.is_cloud_ref(&model_ref).ok_or_else(|| format!("no credential is configured for '{model_ref}'"))?;
        if cloud && tier == FTier::Local {
            return Err(format!("'{model_ref}' is a cloud model; this node runs on the local tier (ai.local)"));
        }
        let st = self.app.state::<AppState>();
        let (_, policy) = crate::ai::policy_for(&st)?;
        let cloud_allowed = st.config().ok().and_then(|c| c.extra.get("ai").and_then(|a| a.get("cloud_allowed")).and_then(Value::as_bool)).unwrap_or(true);
        let run_actor = svc.resolve_ref(&model_ref).map(|(p, m)| svc.actor_for(&p, &m, Some(format!("flow:{}", ctx.run_id))));
        let author = crate::airuns::Author { cell: Arc::default(), base: run_actor };
        let gw = self.app.state::<crate::mcp::McpState>().gateway.clone();
        let backend = Arc::new(PolicyTools { inner: crate::airuns::GatewayTools { gw, app: Some(self.app.clone()), author: author.clone() }, policy: ctx.policy.clone() });
        let token = tokio_util::sync::CancellationToken::new();
        let d = crate::airuns::Driver {
            author,
            svc: svc.clone(),
            backend,
            reviewer: crate::assistant::reviewer(&self.app),
            policy,
            cloud_allowed,
            handle: tauri::async_runtime::handle().inner().clone(),
            cancel: ctx.cancel.clone(),
            token,
        };
        let profile = crate::airuns::profile_for(&model_ref, cloud);
        let mut limits = mn_loop::Limits::for_job(&job, profile.tier);
        limits.max_steps = limits.max_steps.min(budget.model_calls.max(1));
        limits.max_tokens = limits.max_tokens.min(budget.tokens.min(u64::from(u32::MAX)) as u32).max(1000);
        let id = format!("f{}-{}", now_ms(), ctx.node);
        let run = mn_loop::Run::new(id.clone(), job.clone(), profile, vec![], limits);
        let file = crate::airuns::RunFile { id, created_ms: now_ms(), updated_ms: now_ms(), goal: job.goal(), recipe: job.kind().name().into(), model_ref, inputs: Default::default(), run, answers: vec![], parent: None, live: true, summary: None, guard_notices: vec![] };
        let out = crate::airuns::drive(&d, file, Some(job), &mut |_| {});
        Ok(out.run)
    }
}

impl ToolRunner for AppBackends {
    fn meta(&self, name: &str) -> Option<ToolMeta> {
        self.app.state::<crate::mcp::McpState>().gateway.tools().iter().find(|t| t.name == name).map(tool_meta)
    }

    fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, String> {
        let gw = self.app.state::<crate::mcp::McpState>().gateway.clone();
        let state_changing = gw.tools().iter().find(|t| t.name == name).is_none_or(|t| t.safety != mn_mcp::Safety::ReadOnly);
        // The guard and the constitution, as for runs and chat (strictest wins).
        let settings = crate::ai::guard::load_settings(&self.root);
        let mut cx = mn_guard::TurnState::new();
        let (mut verdict, _) = mn_guard::check_tool_call(&mn_guard::ToolCall { name, args, state_changing }, &mut cx, &settings);
        if let (Some(r), false) = (crate::assistant::reviewer(&self.app), matches!(verdict, mn_guard::Verdict::Deny { .. })) {
            verdict = crate::ai::service::combine_verdicts(verdict, r.review(name, args));
        }
        let actor = self.actor(&ctx.run_id);
        let opts = match verdict {
            mn_guard::Verdict::Deny { reason } => {
                crate::provenance::sign_blocked(&self.app, &actor, name, args, &reason);
                return Err(format!("Blocked by the guard: {reason}"));
            }
            mn_guard::Verdict::RequireApproval { reason } => mn_mcp::CallOpts { force_approval: true, reason: Some(reason) },
            mn_guard::Verdict::Allow => mn_mcp::CallOpts::default(),
        };
        let origin = format!("flow:{}", ctx.flow_id);
        let session = if ctx.unattended { mn_mcp::Session::unattended(&origin) } else { mn_mcp::Session::attended(&origin) };
        crate::tooldest::with_cloud(true, || crate::provenance::call_signed(&self.app, &gw, &session, name, args.clone(), &opts, Some(actor))).map_err(|e| e.to_string())
    }
}

impl ModelRunner for AppBackends {
    fn step(&self, req: &ModelRequest, ctx: &CallCtx) -> Result<ModelResult, String> {
        // Inputs come from messages (tool results, files): guarded as untrusted text first.
        let settings = crate::ai::guard::load_settings(&self.root);
        let mut guarded = req.clone();
        for v in guarded.inputs.values_mut() {
            *v = mn_guard::inbound(v, &mn_guard::Source::ToolResult { tool: "flow".into() }, &settings).text;
        }
        let job = mn_loop::Job::Answer { question: model_question(&guarded), task: mn_loop::TaskKind::guess(&req.objective) };
        let run = self.run_job(job, req.tier, &req.model, &req.budget, ctx)?;
        let text = run.outcome.answer.clone().unwrap_or_default();
        let (ok, output, problems) = check_output(req, &text);
        Ok(ModelResult { ok, text, output, usage: Usage { model_calls: run.usage.model_calls, tokens: u64::from(run.usage.tokens()), cost_usd: 0.0, tool_calls: run.usage.tool_calls }, problems })
    }

    fn run_loop(&self, req: &LoopRequest, ctx: &CallCtx) -> Result<LoopResult, String> {
        let job: mn_loop::Job = serde_json::from_value(req.job.clone()).map_err(|e| format!("not a loop job: {e}"))?;
        let run = self.run_job(job, req.tier, &req.model, &req.budget, ctx)?;
        let cost = mn_loop::sweep::report(&run).and_then(|r| r.paid.map(|p| p.cost_micros as f64 / 1e6)).unwrap_or(0.0);
        Ok(loop_result(&run, cost))
    }
}

impl Notifier for AppBackends {
    fn notify(&self, n: &Notification) {
        let _ = self.app.emit("flow://notify", n);
    }
}

impl Approver for AppBackends {
    fn request(&self, req: &HumanRequest) -> HumanReply {
        // Attended approvals use the app's approval prompt; anything else waits for an answer.
        if req.kind == HumanKind::Approval && !req.unattended {
            let ask = mn_mcp::ApprovalRequest {
                tool: "flow_approval".into(),
                device: None,
                safety: mn_mcp::Safety::StateChanging,
                origin: format!("flow:{}", req.flow_id),
                args: json!({ "flow": req.flow_name, "node": req.node }),
                summary: format!("{}: {}\n{}", self.flow_name, req.title, req.detail),
                reason: None,
            };
            return if self.app.state::<crate::mcp::McpState>().ask(&ask) { HumanReply::Approved } else { HumanReply::Denied };
        }
        HumanReply::Pending
    }
}

impl ScriptRunner for AppBackends {
    fn run(&self, req: &ScriptRequest, _ctx: &CallCtx) -> Result<Value, String> {
        let (stack, argv) = match req.language.as_str() {
            "js" | "javascript" => ("node", vec!["node".to_string(), "-e".into(), format!("const input = {};\nconst result = (() => {{ {} }})();\nprocess.stdout.write(JSON.stringify(result === undefined ? null : result));", req.input, req.code)]),
            "python" | "py" => ("python", vec!["python3".to_string(), "-c".into(), format!("import json\ninput = json.loads({:?})\ndef main(input):\n{}\nprint(json.dumps(main(input)))", req.input.to_string(), req.code.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n"))]),
            other => return Err(format!("scripts in {other} are not supported (js or python)")),
        };
        let cs = self.app.state::<crate::containers::ContainersState>();
        let args = json!({ "command": argv, "profile": stack, "timeout_secs": (req.timeout_ms / 1000).clamp(1, 600) });
        let t = crate::containers::parse_args(&args)?;
        let creq = crate::containers::request_for(&self.root, &t);
        let r = crate::containers::run_sandboxed(&cs, &self.root, &creq)?;
        if r.exit != Some(0) {
            return Err(format!("the script failed: {}", r.stderr.text.chars().take(2000).collect::<String>()));
        }
        serde_json::from_str(r.stdout.text.trim()).map_err(|e| format!("the script's output is not JSON: {e}"))
    }
}

impl Delegator for AppBackends {
    fn delegate(&self, req: &DelegateRequest, ctx: &CallCtx) -> Result<Value, String> {
        let args = delegate_args(req)?;
        // The flow's tools are the ceiling for the sub-agent's (like a chat's).
        let parent_tools: Vec<String> = self.app.state::<crate::mcp::McpState>().gateway.tools().iter().filter(|t| ctx.policy.allows(&tool_meta(t))).map(|t| t.name.clone()).collect();
        let from_model = self.model_for(FTier::Local, &None).or_else(|_| self.model_for(FTier::Paid, &None)).unwrap_or_else(|_| "flow".into());
        let cloud_parent = self.svc().ok().and_then(|s| s.is_cloud_ref(&from_model)).unwrap_or(false);
        let call = crate::ai::service::DelegateCall { thread_id: format!("flow:{}", ctx.run_id), from_model, cloud_parent, args, parent_tools, force_approval: None };
        let (text, ok) = crate::delegate::run_for_flow(&self.app, call, &format!("flow:{}", ctx.flow_id), !ctx.unattended)?;
        if !ok {
            return Err(text);
        }
        let summary = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect::<String>();
        Ok(json!({ "ok": true, "stop": "completed", "summary": summary, "output": text, "model": req.model }))
    }
}

// ------------------------------------------------------------------ runs

fn emit(app: &AppHandle, run_id: &str, flow_id: &str, ev: &FlowEvent) {
    let _ = app.emit("flow://event", json!({ "run_id": run_id, "flow_id": flow_id, "event": ev }));
}

/// Drive a run on its own thread, from a fresh start or a saved state.
fn spawn(app: &AppHandle, root: PathBuf, flow: Flow, start: Result<RunOptions, RunState>, answer: Option<HumanReply>) -> CmdResult<String> {
    let fs = app.state::<FlowsState>();
    let caps = fs.effective(&root, &flow);
    let run_id = match &start {
        Ok(o) => o.run_id.clone().unwrap_or_else(|| format!("fr{}-{}", now_ms(), fs.next.fetch_add(1, Ordering::Relaxed))),
        Err(st) => st.run_id.clone(),
    };
    let (tx, rx): (Sender<Ctl>, Receiver<Ctl>) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let pause = Arc::new(AtomicBool::new(false));
    let bps: Arc<Mutex<Option<BTreeSet<String>>>> = Arc::default();
    fs.live.lock().unwrap().insert(run_id.clone(), Live { flow_id: flow.id.clone(), cancel: cancel.clone(), pause: pause.clone(), ctl: tx, breakpoints: bps.clone() });
    let app2 = app.clone();
    let rid = run_id.clone();
    std::thread::Builder::new()
        .name(format!("flow-{rid}"))
        .spawn(move || {
            let b = AppBackends { app: app2.clone(), root: root.clone(), flow_id: flow.id.clone(), flow_name: flow.name.clone() };
            let services = Services { tools: &b, models: &b, clock: &exec::SystemClock, notifier: &b, approver: &b, scripts: &b, delegator: &b };
            let started = match start {
                Ok(mut o) => {
                    o.run_id = Some(rid.clone());
                    Executor::start(&flow, &caps, services, o)
                }
                Err(st) => Executor::resume(&flow, &caps, services, st),
            };
            let mut ex = match started {
                Ok(e) => e,
                Err(e) => {
                    emit(&app2, &rid, &flow.id, &FlowEvent::Finished { status: Status::Failed { node: None, error: e } });
                    app2.state::<FlowsState>().live.lock().unwrap().remove(&rid);
                    return;
                }
            };
            let (a3, r3, f3) = (app2.clone(), rid.clone(), flow.id.clone());
            ex.on_event(Box::new(move |e: &FlowEvent| emit(&a3, &r3, &f3, e)));
            // Stop / Pause from the UI reach the executor between nodes.
            let (c, p) = (ex.cancel_flag(), ex.pause_flag());
            let watcher = {
                let (cancel, pause) = (cancel.clone(), pause.clone());
                std::thread::spawn(move || loop {
                    if cancel.load(Ordering::SeqCst) {
                        c.store(true, Ordering::SeqCst);
                        break;
                    }
                    p.store(pause.swap(false, Ordering::SeqCst) || p.load(Ordering::SeqCst), Ordering::SeqCst);
                    if Arc::strong_count(&cancel) <= 2 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                })
            };
            if let Some(a) = answer {
                let _ = ex.answer(a);
            }
            let mut mode = Advance::Run;
            loop {
                if let Some(b) = bps.lock().unwrap().take() {
                    ex.set_breakpoints(b);
                }
                let status = ex.advance(mode);
                mode = Advance::Run;
                match status {
                    s if s.is_terminal() => break,
                    Status::Waiting { request } => {
                        let _ = mn_flow::store::save_state(&root, ex.state());
                        app2.state::<FlowsState>().waiting.lock().unwrap().insert(rid.clone(), (root.clone(), request.clone()));
                        if request.unattended {
                            crate::assistant::observe(&app2, mn_assistant::ambient::ObsKind::TaskDone { task: format!("flow {} waits for you: {}", flow.name, request.title), secs: 0, ok: true }, &rid);
                        }
                        match rx.recv() {
                            Ok(Ctl::Answer(a)) => {
                                app2.state::<FlowsState>().waiting.lock().unwrap().remove(&rid);
                                let _ = mn_flow::store::delete_state(&root, &flow.id, &rid);
                                if let Err(e) = ex.answer(a) {
                                    emit(&app2, &rid, &flow.id, &FlowEvent::Log { node: None, level: "error".into(), text: e });
                                }
                            }
                            Ok(_) => {}
                            // The app is closing: the saved state resumes later.
                            Err(_) => return,
                        }
                    }
                    Status::Paused { .. } | Status::Running | Status::Ready => match rx.recv() {
                        Ok(Ctl::Step) => mode = Advance::Step,
                        Ok(Ctl::Continue) => {}
                        Ok(Ctl::Answer(a)) => {
                            let _ = ex.answer(a);
                        }
                        Err(_) => break,
                    },
                    _ => break,
                }
                if cancel.load(Ordering::SeqCst) {
                    ex.cancel_flag().store(true, Ordering::SeqCst);
                }
            }
            let rec = ex.record();
            let _ = mn_flow::store::save_run(&root, &rec);
            let _ = mn_flow::store::prune_runs(&root, &flow.id, KEEP_RUNS);
            let st = app2.state::<FlowsState>();
            st.live.lock().unwrap().remove(&rid);
            st.waiting.lock().unwrap().remove(&rid);
            drop(watcher);
            crate::provenance::sign_in(
                &app2,
                &root,
                &crate::provenance::Actor::flow(&flow.id, &format!("flow:{rid}")),
                crate::provenance::Sign::Run { run: &format!("flow:{rid}"), summary: &mn_provenance::RunSummary { ok: matches!(rec.status, Status::Done { .. }), summary: rec.status.line(), files: vec![], tokens_in: rec.usage.tokens, tokens_out: 0, cost_microusd: Some((rec.usage.cost_usd * 1e6).round() as u64) } },
            );
        })
        .map_err(|e| e.to_string())?;
    Ok(run_id)
}

// ------------------------------------------------------------------ triggers

/// A bus event (or an app signal): fires matching flows that were granted `triggers`.
pub fn on_event(app: &AppHandle, topic: &str, payload: &Value) {
    let Some(fs) = app.try_state::<FlowsState>() else { return };
    let Ok(root) = app.state::<AppState>().root() else { return };
    let ev = trigger_event(topic, payload, now_ms());
    let Ok(entries) = mn_flow::store::list_flows(&root) else { return };
    for e in entries.into_iter().filter(|e| e.error.is_none() && !e.triggers.is_empty()) {
        let Ok(flow) = mn_flow::store::load_flow(&root, &e.path) else { continue };
        let caps = fs.effective(&root, &flow);
        for fire in triggers::match_event(&flow, &caps, &ev) {
            offer(app, &root, &flow, fire);
        }
    }
}

/// An app signal (`check_finished`, `plan_step_ready`, `assistant_observation`), off the caller's thread.
pub fn signal(app: &AppHandle, topic: &'static str, payload: Value) {
    let a = app.clone();
    tauri::async_runtime::spawn_blocking(move || on_event(&a, topic, &payload));
}

fn offer(app: &AppHandle, root: &Path, flow: &Flow, fire: TriggerFire) -> Offer {
    let fs = app.state::<FlowsState>();
    let deb = flow.triggers.iter().find(|t| t.id == fire.trigger).map(triggers::debounce_ms).unwrap_or(0);
    let o = fs.queues.lock().unwrap().entry(flow.id.clone()).or_insert_with(|| TriggerQueue::new(8)).offer(fire, now_ms(), deb);
    drain(app, root, flow);
    o
}

/// Bookkeeping for every bus event, on the forwarder's task: the serial
/// port, and window focus as activity.
pub fn observe_bus(app: &AppHandle, topic: Topic, payload: &Value) {
    let Some(fs) = app.try_state::<FlowsState>() else { return };
    if matches!(topic, Topic::SerialConnect | Topic::SerialDisconnect) {
        let mut p = fs.serial_port.lock().unwrap();
        *p = serial_port_after(topic, payload, &p);
    }
    if topic == Topic::WindowFocus {
        note_activity(&fs);
    }
}

/// One serial line (`on_serial_data`). Returns at once unless an enabled
/// flow listens to serial lines; a regex match is published as `on_serial_regex`
/// when it queued a run (not for every coalesced repeat).
pub fn on_serial_line(app: &AppHandle, payload: &Value) {
    let Some(fs) = app.try_state::<FlowsState>() else { return };
    if !fs.serial_on.load(Ordering::Relaxed) {
        return;
    }
    let port = fs.serial_port.lock().unwrap().clone();
    let hits: Vec<(PathBuf, Flow, TriggerFire, Option<Value>)> = {
        let g = fs.serial.lock().unwrap();
        let Some((root, w)) = g.as_ref() else { return };
        serial_hits(w, &port, payload).into_iter().map(|(h, ev)| (root.clone(), h.flow.clone(), h.fire, ev)).collect()
    };
    for (root, flow, fire, ev) in hits {
        if offer(app, &root, &flow, fire) == Offer::Queued {
            if let Some(ev) = ev {
                app.state::<AppState>().publish(Topic::SerialRegex, "flows", ev);
            }
        }
    }
}

/// Rebuild the serial watch from the open project's flows (after a flow
/// changed, and on every scheduler tick for edits made outside the app).
pub fn refresh_watch(app: &AppHandle) {
    let Some(fs) = app.try_state::<FlowsState>() else { return };
    let Ok(root) = app.state::<AppState>().root() else {
        *fs.serial.lock().unwrap() = None;
        fs.serial_on.store(false, Ordering::Relaxed);
        return;
    };
    let flows: Vec<(Flow, Capabilities)> = mn_flow::store::list_flows(&root)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.error.is_none() && e.triggers.iter().any(|t| t == "trigger.serial" || t == "trigger.event"))
        .filter_map(|e| mn_flow::store::load_flow(&root, &e.path).ok())
        .map(|f| {
            let c = fs.effective(&root, &f);
            (f, c)
        })
        .collect();
    let w = SerialWatch::build(flows.iter().map(|(f, c)| (f, c)));
    fs.serial_on.store(w.wants_lines(), Ordering::Relaxed);
    *fs.serial.lock().unwrap() = Some((root, w));
}

fn note_activity(fs: &FlowsState) {
    fs.activity_ms.store(now_ms(), Ordering::Relaxed);
    *fs.idle_fired.lock().unwrap() = 0;
}

/// The UI saw input (throttled there): resets the idle timer.
#[tauri::command]
pub fn flow_activity(fs: State<'_, FlowsState>) {
    note_activity(&fs);
}

fn drain(app: &AppHandle, root: &Path, flow: &Flow) {
    let fs = app.state::<FlowsState>();
    let busy = fs.live.lock().unwrap().values().any(|l| l.flow_id == flow.id);
    if busy {
        return;
    }
    let ready = fs.queues.lock().unwrap().get_mut(&flow.id).map(|q| q.ready(now_ms())).unwrap_or_default();
    if let Some(f) = ready.into_iter().next() {
        if let Err(e) = spawn(app, root.to_path_buf(), flow.clone(), Ok(RunOptions::from_fire(&f)), None) {
            eprintln!("flows: cannot start {}: {e}", flow.name);
        }
    }
}

/// Every 20 seconds: schedules, debounced fires that are due, the
/// once-a-minute `cron_interval_timer`, idle steps, the serial watch, and
/// the webhook listener once a flow has a webhook trigger.
pub fn spawn_scheduler(app: AppHandle) {
    std::thread::Builder::new()
        .name("flow-scheduler".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(20));
            let Some(fs) = app.try_state::<FlowsState>() else { continue };
            let now = chrono::Local::now().naive_local();
            let st = app.state::<AppState>();
            let minute = minute_due(*fs.last_minute.lock().unwrap(), now);
            if let Some(p) = minute {
                *fs.last_minute.lock().unwrap() = Some(now);
                st.publish(Topic::CronIntervalTimer, "flows", p);
            }
            let idle_ms = now_ms().saturating_sub(fs.activity_ms.load(Ordering::Relaxed));
            let due = idle_due(idle_ms, *fs.idle_fired.lock().unwrap());
            if let Some((n, minutes)) = due {
                *fs.idle_fired.lock().unwrap() = n;
                st.publish(Topic::AppIdleTimeout, "flows", json!({ "idle_minutes": minutes, "idle_secs": idle_ms / 1000 }));
            }
            refresh_watch(&app);
            let Ok(root) = st.root() else { continue };
            let last = fs.last_tick.lock().unwrap().replace(now).unwrap_or(now);
            let Ok(entries) = mn_flow::store::list_flows(&root) else { continue };
            if entries.iter().any(|e| e.triggers.iter().any(|t| t == "trigger.webhook")) && fs.hook_port.lock().unwrap().is_none() {
                if let Err(e) = ensure_listener(&app) {
                    eprintln!("flows: webhook listener: {e}");
                }
            }
            for e in entries.into_iter().filter(|e| e.error.is_none()) {
                let Ok(flow) = mn_flow::store::load_flow(&root, &e.path) else { continue };
                let caps = fs.effective(&root, &flow);
                for (t, when) in triggers::due_schedules(&flow, &caps, last, now) {
                    offer(&app, &root, &flow, triggers::schedule_fire(&t, when));
                }
                drain(&app, &root, &flow);
            }
        })
        .ok();
}

// ------------------------------------------------------------------ webhook listener

const HOOK_PORT: u16 = 7320;
const HOOK_BODY_MAX: usize = 256 * 1024;

pub fn webhook_url(port: u16, flow: &str, trigger: &str) -> String {
    format!("http://127.0.0.1:{port}/flows/{flow}/{trigger}")
}

/// Start the loopback listener if it is not running; returns its port. It
/// binds 127.0.0.1 only: the port used last time (else 7320), else any
/// free port, and remembers it so URLs stay the same across restarts.
pub fn ensure_listener(app: &AppHandle) -> CmdResult<u16> {
    let fs = app.state::<FlowsState>();
    let mut slot = fs.hook_port.lock().unwrap();
    if let Some(p) = *slot {
        return Ok(p);
    }
    let saved = fs.data_dir.join("flows").join("webhook.json");
    let want = std::fs::read(&saved).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["port"].as_u64()).and_then(|p| u16::try_from(p).ok()).unwrap_or(HOOK_PORT);
    let l = std::net::TcpListener::bind(("127.0.0.1", want)).or_else(|_| std::net::TcpListener::bind(("127.0.0.1", 0))).map_err(|e| format!("cannot listen on 127.0.0.1: {e}"))?;
    let addr = l.local_addr().map_err(|e| e.to_string())?;
    if !triggers::webhook::is_loopback(&addr.to_string()) {
        return Err(format!("refusing a non-loopback listener ({addr})"));
    }
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let _ = std::fs::create_dir_all(fs.data_dir.join("flows"));
    let _ = mn_flow::store::write_atomic(&saved, &json!({ "port": addr.port() }).to_string());
    let router = axum::Router::new().route("/flows/{flow}/{trigger}", axum::routing::post(hook_post)).layer(axum::extract::DefaultBodyLimit::max(HOOK_BODY_MAX)).with_state(app.clone());
    tauri::async_runtime::spawn(async move {
        match tokio::net::TcpListener::from_std(l) {
            Ok(l) => {
                if let Err(e) = axum::serve(l, router).await {
                    eprintln!("flows: webhook listener stopped: {e}");
                }
            }
            Err(e) => eprintln!("flows: webhook listener: {e}"),
        }
    });
    *slot = Some(addr.port());
    Ok(addr.port())
}

async fn hook_post(axum::extract::State(app): axum::extract::State<AppHandle>, axum::extract::Path((flow, trigger)): axum::extract::Path<(String, String)>, h: axum::http::HeaderMap, body: axum::body::Bytes) -> axum::response::Response {
    use axum::response::IntoResponse;
    let token = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").trim().to_string();
    let r = tauri::async_runtime::spawn_blocking(move || webhook_hit(&app, &flow, &trigger, &token, &body)).await.unwrap_or_else(|e| Err((500, e.to_string())));
    match r {
        Ok(v) => (axum::http::StatusCode::ACCEPTED, axum::Json(v)).into_response(),
        Err((code, msg)) => (axum::http::StatusCode::from_u16(code).unwrap_or(axum::http::StatusCode::BAD_REQUEST), axum::Json(json!({ "error": msg }))).into_response(),
    }
}

fn webhook_hit(app: &AppHandle, flow_id: &str, trigger: &str, token: &str, body: &[u8]) -> Result<Value, (u16, String)> {
    let root = app.state::<AppState>().root().map_err(|e| (503, e))?;
    let entry = mn_flow::store::list_flows(&root).unwrap_or_default().into_iter().find(|e| e.error.is_none() && e.id == flow_id).ok_or((404, "no such webhook".to_string()))?;
    let flow = mn_flow::store::load_flow(&root, &entry.path).map_err(|e| (500, e))?;
    let fs = app.state::<FlowsState>();
    let caps = fs.effective(&root, &flow);
    let body: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({ "text": String::from_utf8_lossy(body) }));
    let rate = flow.triggers.iter().find(|t| t.id == trigger).map(|t| t.param_u64("rate_per_minute")).filter(|r| *r > 0).unwrap_or(6) as u32;
    let fire = {
        let mut lim = fs.hook_limits.lock().unwrap();
        let slot = lim.entry(format!("{flow_id}/{trigger}")).or_insert_with(|| (rate, RateLimiter::new(rate)));
        if slot.0 != rate {
            *slot = (rate, RateLimiter::new(rate));
        }
        webhook_gate(&flow, &caps, trigger, token, body.clone(), &mut slot.1, now_ms())?
    };
    let queued = offer(app, &root, &flow, fire);
    app.state::<AppState>().publish(Topic::WebhookReceive, "flows", triggers::webhook::bus_payload(&format!("{flow_id}/{trigger}"), body, "flows", false, Some((flow_id, trigger))));
    Ok(json!({ "accepted": queued != Offer::Dropped, "queued": queued }))
}

// ------------------------------------------------------------------ commands

fn ctx(app: &AppHandle) -> CmdResult<(PathBuf, Vec<ToolMeta>)> {
    let root = app.state::<AppState>().root()?;
    let tools = app.state::<crate::mcp::McpState>().gateway.tools().iter().map(tool_meta).collect();
    Ok((root, tools))
}

fn view(app: &AppHandle, root: &Path, path: &str, flow: Flow) -> FlowView {
    let tools: Vec<ToolMeta> = app.state::<crate::mcp::McpState>().gateway.tools().iter().map(tool_meta).collect();
    let fs = app.state::<FlowsState>();
    let ledger = fs.ledger.lock().unwrap();
    mn_flow::view::build(&root.to_string_lossy(), path, flow, &ledger, &tools)
}

fn safe_flow_path(path: &str) -> CmdResult<String> {
    let p = path.trim().replace('\\', "/");
    if !p.starts_with("flows/") || !p.ends_with(mn_flow::FLOW_EXT) || p.contains("..") {
        return Err(format!("{path} is not a flow file (flows/<name>{})", mn_flow::FLOW_EXT));
    }
    Ok(p)
}

#[tauri::command]
pub fn flow_list(state: State<'_, AppState>) -> CmdResult<Vec<mn_flow::store::FlowEntry>> {
    mn_flow::store::list_flows(&state.root()?)
}

#[tauri::command]
pub fn flow_load(path: String, app: AppHandle) -> CmdResult<FlowView> {
    let (root, _) = ctx(&app)?;
    let flow = mn_flow::store::load_flow(&root, &path)?;
    Ok(view(&app, &root, &path, flow))
}

/// Save (grants and webhook token hashes in `flow` are ignored).
#[tauri::command]
pub fn flow_save(path: Option<String>, flow: Flow, app: AppHandle) -> CmdResult<FlowView> {
    let (root, _) = ctx(&app)?;
    let rel = match path {
        Some(p) => safe_flow_path(&p)?,
        None => format!("{}/{}{}", mn_flow::store::FLOWS_DIR, mn_flow::store::slug(&flow.name), mn_flow::FLOW_EXT),
    };
    let old = mn_flow::store::load_flow(&root, &rel).ok();
    let before = std::fs::read(root.join(&rel)).ok();
    let flow = keep_grants(old.as_ref(), flow);
    mn_flow::store::save_flow_at(&root, &rel, &flow)?;
    crate::provenance::sign_human_edit(&app, "flows", &rel, before.as_deref(), std::fs::read(root.join(&rel)).ok().as_deref());
    refresh_watch(&app);
    Ok(view(&app, &root, &rel, flow))
}

#[tauri::command]
pub fn flow_create(name: String, starter: Option<String>, app: AppHandle) -> CmdResult<FlowView> {
    let (root, _) = ctx(&app)?;
    let flow = match starter.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => mn_flow::starters::instantiate(s, Some(&name))?,
        None => Flow::new(&name),
    };
    let rel = mn_flow::store::save_flow(&root, &flow)?;
    refresh_watch(&app);
    Ok(view(&app, &root, &rel, flow))
}

#[tauri::command]
pub fn flow_delete(path: String, app: AppHandle) -> CmdResult<()> {
    let (root, _) = ctx(&app)?;
    if let Ok(f) = mn_flow::store::load_flow(&root, &path) {
        let fs = app.state::<FlowsState>();
        let mut l = fs.ledger.lock().unwrap();
        l.forget(&root.to_string_lossy(), &f.id);
        let _ = l.save(&fs.ledger_path);
    }
    let r = mn_flow::store::delete_flow(&root, &path);
    refresh_watch(&app);
    r
}

#[tauri::command]
pub fn flow_import(text: String, app: AppHandle) -> CmdResult<FlowView> {
    let (root, _) = ctx(&app)?;
    let flow = mn_flow::import_flow(&text)?;
    let rel = mn_flow::store::save_flow(&root, &flow)?;
    refresh_watch(&app);
    Ok(view(&app, &root, &rel, flow))
}

#[tauri::command]
pub fn flow_export(path: String, app: AppHandle) -> CmdResult<String> {
    let (root, _) = ctx(&app)?;
    Ok(mn_flow::export_flow(&mn_flow::store::load_flow(&root, &path)?))
}

#[tauri::command]
pub fn flow_validate(flow: Flow, app: AppHandle) -> CmdResult<Vec<Problem>> {
    let (root, tools) = ctx(&app)?;
    let caps = app.state::<FlowsState>().effective(&root, &flow);
    Ok(mn_flow::validate::validate(&flow, &ValidateCtx::with_tools(tools).granted(caps)))
}

fn set_grant(app: &AppHandle, path: &str, capability: &str, on: bool) -> CmdResult<FlowView> {
    let (root, _) = ctx(app)?;
    let cap = Capability::parse(capability)?;
    let flow = mn_flow::store::load_flow(&root, path)?;
    let mut caps = flow.capabilities.clone();
    if on {
        caps.insert(cap.clone());
    } else {
        caps.remove(&cap);
    }
    let flow = mn_flow::store::set_capabilities(&root, path, caps)?;
    let fs = app.state::<FlowsState>();
    {
        let mut l = fs.ledger.lock().unwrap();
        let project = root.to_string_lossy();
        if on {
            l.grant(&project, &flow, cap, now_ms());
        } else {
            l.revoke(&project, &flow, &cap);
        }
        l.save(&fs.ledger_path)?;
    }
    refresh_watch(app);
    Ok(view(app, &root, path, flow))
}

/// User only (the Access panel); never an AI tool.
#[tauri::command]
pub fn flow_grant(path: String, capability: String, app: AppHandle) -> CmdResult<FlowView> {
    set_grant(&app, &path, &capability, true)
}

/// User only; never an AI tool.
#[tauri::command]
pub fn flow_revoke(path: String, capability: String, app: AppHandle) -> CmdResult<FlowView> {
    set_grant(&app, &path, &capability, false)
}

/// User only: a new webhook token (shown once; only its hash is stored).
#[tauri::command]
pub fn flow_webhook_token(path: String, trigger: String, app: AppHandle) -> CmdResult<Value> {
    let (root, _) = ctx(&app)?;
    let rel = safe_flow_path(&path)?;
    let mut flow = mn_flow::store::load_flow(&root, &rel)?;
    let t = flow.triggers.iter_mut().find(|t| t.id == trigger && t.ty == "trigger.webhook").ok_or("no webhook trigger with that id")?;
    let (token, hash) = mn_flow::triggers::webhook::issue_token();
    t.params.insert("token_sha256".into(), json!(hash));
    mn_flow::store::save_flow_at(&root, &rel, &flow)?;
    let port = ensure_listener(&app)?;
    Ok(json!({ "token": token, "url": webhook_url(port, &flow.id, &trigger), "listener": format!("on: 127.0.0.1:{port}") }))
}

#[tauri::command]
pub fn flow_run(path: String, trigger: Option<String>, payload: Option<Value>, breakpoints: Vec<String>, app: AppHandle) -> CmdResult<Value> {
    let (root, _) = ctx(&app)?;
    let flow = mn_flow::store::load_flow(&root, &path)?;
    let trig = trigger.or_else(|| flow.triggers.first().map(|t| t.id.clone())).ok_or("this flow has no trigger to start from")?;
    let mut o = RunOptions::manual(&trig).with_breakpoints(breakpoints.iter().map(String::as_str));
    if let Some(p) = payload {
        o = o.with_payload(p);
    }
    Ok(json!({ "run_id": spawn(&app, root, flow, Ok(o), None)? }))
}

fn live_do(fs: &FlowsState, run_id: &str, f: impl FnOnce(&Live)) -> CmdResult<()> {
    let g = fs.live.lock().unwrap();
    let l = g.get(run_id).ok_or("that run is not running")?;
    f(l);
    Ok(())
}

#[tauri::command]
pub fn flow_stop(run_id: String, fs: State<'_, FlowsState>) -> CmdResult<()> {
    live_do(&fs, &run_id, |l| {
        l.cancel.store(true, Ordering::SeqCst);
        let _ = l.ctl.send(Ctl::Continue);
    })
}

#[tauri::command]
pub fn flow_pause(run_id: String, fs: State<'_, FlowsState>) -> CmdResult<()> {
    live_do(&fs, &run_id, |l| l.pause.store(true, Ordering::SeqCst))
}

#[tauri::command]
pub fn flow_step(run_id: String, fs: State<'_, FlowsState>) -> CmdResult<()> {
    live_do(&fs, &run_id, |l| {
        let _ = l.ctl.send(Ctl::Step);
    })
}

#[tauri::command]
pub fn flow_continue(run_id: String, fs: State<'_, FlowsState>) -> CmdResult<()> {
    live_do(&fs, &run_id, |l| {
        let _ = l.ctl.send(Ctl::Continue);
    })
}

#[tauri::command]
pub fn flow_breakpoints(run_id: String, nodes: Vec<String>, fs: State<'_, FlowsState>) -> CmdResult<()> {
    live_do(&fs, &run_id, |l| *l.breakpoints.lock().unwrap() = Some(nodes.into_iter().collect()))
}

/// Answer a waiting run (live, or saved before the app restarted).
#[tauri::command]
pub fn flow_answer(run_id: String, reply: HumanReply, app: AppHandle) -> CmdResult<()> {
    let fs = app.state::<FlowsState>();
    if let Some(l) = fs.live.lock().unwrap().get(&run_id) {
        return l.ctl.send(Ctl::Answer(reply)).map_err(|e| e.to_string());
    }
    let (root, _) = ctx(&app)?;
    // A saved run (the app restarted while it waited): find its flow and resume it.
    for e in mn_flow::store::list_flows(&root)? {
        if let Ok(st) = mn_flow::store::load_state(&root, &e.id, &run_id) {
            let flow = mn_flow::store::load_flow(&root, &e.path)?;
            let _ = mn_flow::store::delete_state(&root, &e.id, &run_id);
            spawn(&app, root, flow, Err(st), Some(reply))?;
            return Ok(());
        }
    }
    Err("no run is waiting under that id".into())
}

/// Requests waiting for a person (live runs and runs saved before a restart).
#[tauri::command]
pub fn flow_waiting(app: AppHandle) -> CmdResult<Vec<HumanRequest>> {
    let fs = app.state::<FlowsState>();
    let mut out: Vec<HumanRequest> = fs.waiting.lock().unwrap().values().map(|(_, r)| r.clone()).collect();
    if let Ok(root) = app.state::<AppState>().root() {
        for e in mn_flow::store::list_flows(&root).unwrap_or_default() {
            let dir = mn_flow::store::runs_dir(&root, &e.id);
            for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let n = f.file_name().to_string_lossy().to_string();
                if let Some(id) = n.strip_suffix(".state.json") {
                    if out.iter().any(|r| r.run_id == id) {
                        continue;
                    }
                    if let Ok(st) = mn_flow::store::load_state(&root, &e.id, id) {
                        if let Some(w) = st.waiting.as_ref() {
                            out.push(w.request.clone());
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[tauri::command]
pub fn flow_runs(flow_id: String, state: State<'_, AppState>) -> CmdResult<Vec<mn_flow::store::RunSummary>> {
    mn_flow::store::list_runs(&state.root()?, &flow_id)
}

#[tauri::command]
pub fn flow_run_record(flow_id: String, run_id: String, state: State<'_, AppState>) -> CmdResult<exec::RunRecord> {
    mn_flow::store::load_run(&state.root()?, &flow_id, &run_id)
}

#[tauri::command]
pub fn flow_replay(path: String, run_id: String, breakpoints: Vec<String>, app: AppHandle) -> CmdResult<Value> {
    let (root, _) = ctx(&app)?;
    let flow = mn_flow::store::load_flow(&root, &path)?;
    let rec = mn_flow::store::load_run(&root, &flow.id, &run_id)?;
    let o = RunOptions::replay(&rec).with_breakpoints(breakpoints.iter().map(String::as_str));
    Ok(json!({ "run_id": spawn(&app, root, flow, Ok(o), None)? }))
}

#[tauri::command]
pub fn flow_rerun(path: String, run_id: String, app: AppHandle) -> CmdResult<Value> {
    let (root, _) = ctx(&app)?;
    let flow = mn_flow::store::load_flow(&root, &path)?;
    let rec = mn_flow::store::load_run(&root, &flow.id, &run_id)?;
    Ok(json!({ "run_id": spawn(&app, root, flow, Ok(RunOptions::rerun(&rec)), None)? }))
}

/// The AI builder's edits: applied as `Actor::Ai` (cannot grant, raise
/// limits or set tokens), saved, and the AI-added nodes recorded (badges).
#[tauri::command]
pub fn flow_apply_ops(path: String, ops: Value, app: AppHandle) -> CmdResult<mn_flow::ops::ApplyReport> {
    let (root, tools) = ctx(&app)?;
    let rel = safe_flow_path(&path)?;
    let flow = mn_flow::store::load_flow(&root, &rel)?;
    let caps = app.state::<FlowsState>().effective(&root, &flow);
    let ops = mn_flow::ops::parse_ops(ops)?;
    let report = mn_flow::ops::apply_all(flow, ops, mn_flow::ops::Actor::Ai, &ValidateCtx::with_tools(tools).granted(caps));
    mn_flow::store::save_flow_at(&root, &rel, &report.flow)?;
    refresh_watch(&app);
    let ids: Vec<String> = report.created.iter().map(|(_, id)| id.clone()).collect();
    note_ai_nodes(&root, &report.flow.id, &ids);
    Ok(report)
}

/// Nodes an AI added, per flow (`.maker/flows/origin.json`), for the badges.
pub fn note_ai_nodes(root: &Path, flow_id: &str, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let p = root.join(".maker/flows/origin.json");
    let mut v: Value = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
    let list = v.as_object_mut().expect("object").entry(flow_id.to_string()).or_insert_with(|| json!([]));
    if let Some(a) = list.as_array_mut() {
        for id in ids {
            if !a.iter().any(|x| x == id) {
                a.push(json!(id));
            }
        }
    }
    let _ = mn_flow::store::write_atomic(&p, &serde_json::to_string_pretty(&v).unwrap_or_default());
}

/// Ids of the nodes an AI added to a flow.
#[tauri::command]
pub fn flow_ai_nodes(flow_id: String, state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let p = state.root()?.join(".maker/flows/origin.json");
    let v: Value = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
    Ok(v.get(&flow_id).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default())
}

#[tauri::command]
pub fn flow_ops_schema() -> Value {
    mn_flow::ops::ops_schema()
}

#[tauri::command]
pub fn flow_summary(flow: Flow) -> String {
    mn_flow::ops::flow_summary(&flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn info(name: &str, safety: mn_mcp::Safety, default_mode: mn_mcp::ToolMode) -> mn_mcp::ToolInfo {
        mn_mcp::ToolInfo { name: name.into(), description: String::new(), input_schema: json!({}), safety, source: mn_mcp::Source::Builtin, group: "project_write".into(), mode: default_mode, default_mode }
    }

    #[test]
    fn gateway_tools_map_to_flow_metas_and_confirm_each_call_is_actuating() {
        assert_eq!(tool_meta(&info("read", mn_mcp::Safety::ReadOnly, mn_mcp::ToolMode::Allow)).safety, FSafety::ReadOnly);
        assert_eq!(tool_meta(&info("edit_file", mn_mcp::Safety::StateChanging, mn_mcp::ToolMode::AskOnce)).safety, FSafety::StateChanging);
        assert_eq!(tool_meta(&info("flash", mn_mcp::Safety::StateChanging, mn_mcp::ToolMode::Ask)).safety, FSafety::Actuating);
    }

    #[test]
    fn editor_saves_keep_grants_and_token_hashes() {
        let mut old = Flow::new("x");
        old.capabilities.insert(Capability::Triggers);
        old.triggers.push(mn_flow::model::Node::new("hook", "trigger.webhook").with("token_sha256", json!("abc")));
        let mut new = old.clone();
        new.capabilities.insert(Capability::parse("tools.project_write").unwrap());
        new.triggers[0].params.insert("token_sha256".into(), json!("attacker"));
        new.triggers.push(mn_flow::model::Node::new("hook2", "trigger.webhook").with("token_sha256", json!("planted")));
        let saved = keep_grants(Some(&old), new);
        assert_eq!(saved.capabilities, old.capabilities, "grants come only from the Access panel");
        assert_eq!(saved.triggers[0].params["token_sha256"], json!("abc"));
        assert!(!saved.triggers[1].params.contains_key("token_sha256"));
        assert!(keep_grants(None, saved).capabilities.is_empty(), "a new file starts with nothing");
    }

    #[test]
    fn bus_events_become_trigger_events() {
        let e = trigger_event("on_file_save", &json!({ "file": "src\\a.rs" }), 5);
        assert_eq!(e.payload["path"], "src/a.rs");
        let s = trigger_event("on_serial_data", &json!({ "parsed_json": { "line": "Brownout detector" } }), 5);
        assert_eq!(s.payload["line"], "Brownout detector");
    }

    fn caps_of(list: &[&str]) -> Capabilities {
        list.iter().map(|c| Capability::parse(c).unwrap()).collect()
    }

    #[test]
    fn serial_lines_reach_serial_triggers_with_the_monitors_port() {
        // The forwarder sends serial lines to the serial path, not to the UI.
        assert_eq!(route(Topic::SerialData), Route::SerialLine);
        assert_eq!(route(Topic::SerialRegex), Route::UiAndFlows);
        assert_eq!(route(Topic::FileSave), Route::UiAndFlows);
        assert_eq!(route(Topic::CronIntervalTimer), Route::FlowsOnly);
        // The port comes from the connect events the serial commands publish.
        let port = serial_port_after(Topic::SerialConnect, &json!({ "port": "/dev/ttyUSB0", "baud": 115200 }), "");
        assert_eq!(port, "/dev/ttyUSB0");
        assert_eq!(serial_port_after(Topic::FileSave, &json!({}), &port), port);
        assert_eq!(serial_port_after(Topic::SerialDisconnect, &json!({ "port": "/dev/ttyUSB0" }), &port), "");
        let mut f = Flow::new("brownout");
        f.triggers.push(mn_flow::model::Node::new("bo", "trigger.serial").with("pattern", json!("(?i)(?P<what>brownout)")).with("port", json!("/dev/ttyUSB0")));
        let on = caps_of(&["triggers"]);
        let w = SerialWatch::build([(&f, &on)]);
        assert!(w.wants_lines());
        // Exactly what the serial sink publishes.
        let line = serial_data_payload("E (12) Brownout detector was triggered");
        let hits = serial_hits(&w, &port, &line);
        assert_eq!(hits.len(), 1);
        let (h, regex_ev) = &hits[0];
        assert_eq!(h.fire.trigger, "bo");
        assert_eq!(h.fire.payload["port"], "/dev/ttyUSB0");
        let ev = regex_ev.as_ref().expect("a regex match is published as on_serial_regex");
        assert_eq!((ev["flow"].as_str(), ev["trigger"].as_str(), ev["groups"]["what"].as_str()), (Some(f.id.as_str()), Some("bo"), Some("Brownout")));
        assert!(serial_hits(&w, "/dev/ttyACM0", &line).is_empty(), "another port");
        assert!(!SerialWatch::build([(&f, &Capabilities::new())]).wants_lines(), "not granted: lines are skipped");
    }

    #[test]
    fn webhook_posts_are_gated_by_token_grants_and_rate() {
        let (token, hash) = mn_flow::triggers::webhook::issue_token();
        let mut f = Flow::new("hook");
        f.triggers.push(mn_flow::model::Node::new("in", "trigger.webhook").with("token_sha256", json!(hash)));
        let on = caps_of(&["triggers", "webhook"]);
        let mut rl = RateLimiter::new(2);
        let code = |r: Result<TriggerFire, (u16, String)>| r.err().map(|e| e.0);
        assert_eq!(code(webhook_gate(&f, &on, "nope", &token, json!({}), &mut rl, 1)), Some(404));
        assert_eq!(code(webhook_gate(&f, &on, "in", "wrong", json!({}), &mut rl, 1)), Some(401));
        assert_eq!(code(webhook_gate(&f, &caps_of(&["triggers"]), "in", &token, json!({}), &mut rl, 1)), Some(403));
        let fire = webhook_gate(&f, &on, "in", &token, json!({ "title": "flux" }), &mut rl, 1).unwrap();
        assert_eq!(fire.payload, json!({ "title": "flux" }));
        assert!(webhook_gate(&f, &on, "in", &token, json!({}), &mut rl, 2).is_ok());
        assert_eq!(code(webhook_gate(&f, &on, "in", &token, json!({}), &mut rl, 3)), Some(429));
        assert_eq!(webhook_url(7320, "f_1", "in"), "http://127.0.0.1:7320/flows/f_1/in");
    }

    #[test]
    fn the_check_signal_has_the_catalog_fields_and_fires_check_triggers() {
        let r = |status: mn_checks::Status| mn_checks::CheckResult { id: "build".into(), label: "Build".into(), command: "make".into(), cwd: ".".into(), status, exit_code: Some(2), duration_ms: 5400, started_ms: 1, finished_ms: 2, errors: 2, warnings: 1, diagnostics: vec![], output_tail: String::new(), output_truncated: false, error: None };
        let v = check_signal(&r(mn_checks::Status::Failed));
        assert_eq!(v, json!({ "check": "build", "ok": false, "passed": 0, "failed": 1, "status": "failed", "errors": 2, "warnings": 1, "duration_ms": 5400 }));
        // Every field the catalog promises is there.
        let sample = &mn_flow::catalog::spec("trigger.check").unwrap().sample;
        for k in sample.as_object().unwrap().keys() {
            assert!(v.get(k).is_some(), "check_finished lacks {k}");
        }
        assert_eq!(check_signal(&r(mn_checks::Status::Passed))["passed"], 1);
        let mut f = Flow::new("on fail");
        f.triggers.push(mn_flow::model::Node::new("c", "trigger.check").with("check", json!("build")).with("on", json!("failed")));
        let fired = triggers::match_event(&f, &caps_of(&["triggers"]), &trigger_event("check_finished", &v, 1));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].payload["failed"], 1);
    }

    #[test]
    fn idle_steps_and_the_minute_timer() {
        assert_eq!(idle_due(4 * 60_000, 0), None);
        assert_eq!(idle_due(5 * 60_000, 0), Some((1, 5)));
        assert_eq!(idle_due(6 * 60_000, 1), None, "each step once");
        assert_eq!(idle_due(40 * 60_000, 1), Some((3, 30)), "a long sleep publishes the latest step only");
        let t = |h, m, s| chrono::NaiveDate::from_ymd_opt(2026, 12, 9).unwrap().and_hms_opt(h, m, s).unwrap();
        let p = minute_due(None, t(10, 31, 20)).unwrap();
        assert_eq!((p["at"].as_str(), p["minute"].as_u64(), p["hour"].as_u64()), (Some("2026-12-09T10:31:00"), Some(31), Some(10)));
        assert!(minute_due(Some(t(10, 31, 0)), t(10, 31, 40)).is_none(), "once per minute");
        assert!(minute_due(Some(t(10, 31, 40)), t(10, 32, 0)).is_some());
    }

    #[test]
    fn delegate_nodes_become_delegate_tool_arguments() {
        let r = |to: &str, model: &str| DelegateRequest { to: to.into(), model: model.into(), task: "review".into(), context: json!(null), scope: vec!["src/a.rs".into()] };
        let a = delegate_args(&r("auto", "")).unwrap();
        assert_eq!(a, json!({ "task": "review", "context_sources": ["src/a.rs"] }));
        assert_eq!(delegate_args(&r("cloud", "")).unwrap()["want"], "cloud");
        assert_eq!(delegate_args(&r("local", "qwen3.5-4b")).unwrap()["model"], "qwen3.5-4b");
        assert!(delegate_args(&r("claude", "")).is_err());
        // The tool path's own parser accepts every shape we build.
        for to in ["auto", "local", "cluster", "cloud"] {
            assert!(mn_workflow::delegate::parse_delegate_args(&delegate_args(&r(to, "")).unwrap()).is_ok(), "{to}");
        }
    }

    fn sources(dir: &Path, exts: &[&str], out: &mut String) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if !p.ends_with("node_modules") {
                    sources(&p, exts, out);
                }
            } else if p.extension().is_some_and(|x| exts.iter().any(|e| x == *e)) {
                let t = std::fs::read_to_string(&p).unwrap_or_default();
                // Production code only: tests may name any topic.
                out.push_str(t.split("#[cfg(test)]").next().unwrap_or(""));
            }
        }
    }

    #[test]
    fn every_produced_topic_has_a_publisher_in_this_build() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut rust = String::new();
        sources(&here.join("src"), &["rs"], &mut rust);
        let mut ui = String::new();
        sources(&here.join("../src"), &["ts", "svelte"], &mut ui);
        // Published by the webview through `emit_ui_event` (its allow-list is in lib.rs).
        let from_ui = [Topic::ColumnFocus, Topic::FileClose, Topic::DesktopSwitch, Topic::CadRecompile];
        for t in mn_events::PRODUCED {
            assert!(rust.contains(&format!("Topic::{t:?}")), "{} is marked produced but nothing in src-tauri publishes it", t.name());
            if from_ui.contains(t) {
                assert!(ui.contains(&format!("emitUiEvent(\"{}\"", t.name())), "{} is only published from the UI, and the UI never sends it", t.name());
            }
        }
    }

    fn req(output: &str) -> ModelRequest {
        ModelRequest { role: "triage".into(), objective: "Classify the error".into(), inputs: BTreeMap::from([("log".to_string(), "E: x".to_string())]), output: output.into(), schema: None, choices: vec![], max_words: 40, tier: FTier::Local, model: None, budget: exec::Budget { model_calls: 3, tokens: 1000, cost_usd: 0.0 } }
    }

    #[test]
    fn the_free_form_model_node_maps_to_an_answer_job_with_its_contract_checked() {
        let mut r = req("json");
        r.schema = Some(json!({ "type": "object", "required": ["kind"], "properties": { "kind": { "type": "string" } } }));
        let q = model_question(&r);
        assert!(q.contains("Objective: Classify the error") && q.contains("<input name=\"log\">") && q.contains("JSON schema") && q.contains("At most 40 words"));
        assert!(check_output(&r, "```json\n{\"kind\": \"linker\"}\n```").0);
        let (ok, _, problems) = check_output(&r, "{\"other\": 1}");
        assert!(!ok && !problems.is_empty());
        assert!(!check_output(&r, "linker error").0);
        let mut c = req("choice");
        c.choices = vec!["local".into(), "escalate".into()];
        assert_eq!(check_output(&c, " Escalate. ").1, json!("escalate"));
        assert!(!check_output(&c, "maybe").0);
        assert!(check_output(&req("text"), "fine").0 && !check_output(&req("text"), " ").0);
    }

    #[test]
    fn a_sweep_run_becomes_found_fixed_leftovers() {
        let job = mn_loop::Pipeline::local(mn_loop::Scope::new(&["src/**"])).job();
        let mut run = mn_loop::Run::new("x", job, mn_loop::ModelProfile::from_name("qwen3.5-2b"), vec![], mn_loop::Limits::default());
        assert!(sweep_output(&run).is_none());
        let issue = |k: &str| mn_loop::Issue { key: k.into(), finder: mn_loop::FinderKind::Todos, path: "src/a.rs".into(), line: 3, message: "TODO".into(), source: "todo".into(), privacy: mn_loop::Privacy::Shareable };
        let q = |n: u32| mn_loop::Quality { issues: n, ..Default::default() };
        let usage = mn_loop::sweep::TierUsage { tier: mn_loop::Tier::Tiny, model: "m".into(), calls: 1, prompt_tokens: 1, completion_tokens: 1, cost_micros: 0, ms: 1, fixes: 0 };
        let rep = mn_loop::SweepReport { scope: "src/**".into(), stop: mn_loop::SweepStop::OnlyHardLeft, stop_detail: String::new(), start: q(3), end: q(2), passes: vec![], fixes: vec![], hard: vec![mn_loop::sweep::HardIssue { issue: issue("a"), why: "no".into(), pass: 1 }], left: vec![issue("b")], skipped: vec![], cleanup: None, regressions: vec![], local: usage, paid: None };
        run.outcome.data = json!({ "sweep": rep });
        let out = sweep_output(&run).unwrap();
        assert_eq!(out["found"], 3);
        assert_eq!(out["fixed"], 0);
        assert_eq!(out["leftovers"].as_array().unwrap().len(), 2);
        assert_eq!(out["leftovers"][0]["file"], "src/a.rs");
        let lr = loop_result(&run, 0.0);
        assert!(!lr.ok && lr.output["found"] == 3);
    }

    #[test]
    fn ai_added_nodes_are_remembered_for_badges() {
        let d = tempfile::tempdir().unwrap();
        note_ai_nodes(d.path(), "f_1", &["sweep".into(), "notify".into()]);
        note_ai_nodes(d.path(), "f_1", &["sweep".into()]);
        let v: Value = serde_json::from_slice(&std::fs::read(d.path().join(".maker/flows/origin.json")).unwrap()).unwrap();
        assert_eq!(v["f_1"], json!(["sweep", "notify"]));
    }
}
