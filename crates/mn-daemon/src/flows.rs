//! Scheduled flows while the window is closed.
//!
//! Same engine and rules as the app (`mn-flow`): the user's grants ledger
//! (`<data>/flows/grants.json`) decides what a flow may do, runs started by
//! a schedule are unattended (never actuating; state changes only with
//! `unattended.<group>`). The daemon's backends:
//!
//! - tools: read-only file reads inside the project; `write_file` and
//!   `append_to_file` go through [`Inner::propose_edit`] (autonomy dial,
//!   approval queue, project lock). Every other tool needs the app.
//! - models: not in the daemon yet (AI nodes fail with a plain message).
//! - approvals: the run is saved and waits as a pending item; approving it
//!   (app or phone) resumes the run.
//! - notifications: observations.

use crate::{now_ms, Inner};
use mn_assistant::ambient::ObsKind;
use mn_flow::catalog::ToolMeta;
use mn_flow::exec::{self, Advance, Approver, CallCtx, Executor, HumanReply, HumanRequest, LoopRequest, LoopResult, ModelRequest, ModelResult, ModelRunner, Notification, Notifier, RunOptions, Services, Status, ToolRunner};
use mn_flow::grants::Ledger;
use mn_flow::model::Flow;
use mn_flow::triggers;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub fn ledger(inner: &Inner) -> Ledger {
    Ledger::load(&inner.data().join("flows").join("grants.json"))
}

struct Backends<'a> {
    inner: &'a Inner,
    root: PathBuf,
    flow_path: String,
    flow_id: String,
    tools: Vec<ToolMeta>,
}

impl ToolRunner for Backends<'_> {
    fn meta(&self, name: &str) -> Option<ToolMeta> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, String> {
        let path = args["path"].as_str().unwrap_or("");
        match name {
            "write_file" | "append_to_file" => {
                let content = args["content"].as_str().or_else(|| args["text"].as_str()).ok_or("the tool needs content")?;
                let msg = self.inner.propose_edit(&self.root, path, content, name == "append_to_file", &format!("flow:{}", ctx.flow_id))?;
                Ok(json!({ "status": msg }))
            }
            "read_project_file" | "read_file_lines" => {
                let full = crate::edits::resolve(&self.root, path)?;
                let text = std::fs::read_to_string(&full).map_err(|e| format!("{path}: {e}"))?;
                Ok(json!({ "path": path, "text": text.chars().take(64_000).collect::<String>() }))
            }
            other => Err(format!("{other} runs only while the app is open")),
        }
    }
}

impl ModelRunner for Backends<'_> {
    fn step(&self, _: &ModelRequest, _: &CallCtx) -> Result<ModelResult, String> {
        Err("AI nodes run only while the app is open".into())
    }
    fn run_loop(&self, _: &LoopRequest, _: &CallCtx) -> Result<LoopResult, String> {
        Err("AI nodes run only while the app is open".into())
    }
}

impl Notifier for Backends<'_> {
    fn notify(&self, n: &Notification) {
        self.inner.observe(ObsKind::TaskDone { task: format!("{}: {}", n.flow_name, n.title), secs: 0, ok: n.level != "error" }, &n.flow_id);
    }
}

impl Approver for Backends<'_> {
    fn request(&self, _: &HumanRequest) -> HumanReply {
        HumanReply::Pending
    }
}

/// Drive a run until it ends or waits; save what is needed.
fn drive(inner: &Inner, b: &Backends<'_>, flow: &Flow, mut ex: Executor<'_>) -> Status {
    let status = ex.advance(Advance::Run);
    match &status {
        Status::Waiting { request } => {
            let _ = mn_flow::store::save_state(&b.root, ex.state());
            let n = inner.pending.lock().unwrap().add(
                &b.root.to_string_lossy(),
                crate::pending::What::FlowWait { flow_path: b.flow_path.clone(), flow_id: b.flow_id.clone(), run_id: request.run_id.clone() },
                &format!("flow {}: {}", flow.name, request.title),
                &format!("flow:{}", flow.id),
                now_ms(),
            );
            inner.observe(ObsKind::PlanStepWaiting { plan: "approvals".into(), step: format!("item {n}: flow {} waits: {}", flow.name, request.title) }, &flow.id);
        }
        s if s.is_terminal() => {
            let _ = mn_flow::store::save_run(&b.root, &ex.record());
            let _ = mn_flow::store::prune_runs(&b.root, &flow.id, 50);
            if let Status::Failed { error, .. } = s {
                inner.observe(ObsKind::TaskDone { task: format!("flow {} failed: {error}", flow.name), secs: 0, ok: false }, &flow.id);
            }
        }
        _ => {}
    }
    status
}

fn services<'a>(b: &'a Backends<'_>) -> Services<'a> {
    Services { tools: b, models: b, clock: &exec::SystemClock, notifier: b, approver: b, scripts: &exec::NoScripts, delegator: &exec::NoDelegate }
}

/// Start one triggered run on this thread.
pub fn run_now(inner: &Inner, root: &Path, flow_path: &str, flow: &Flow, trigger: &str, payload: Value) -> Status {
    let caps = ledger(inner).effective(&root.to_string_lossy(), flow);
    let b = Backends { inner, root: root.to_path_buf(), flow_path: flow_path.into(), flow_id: flow.id.clone(), tools: mn_flow::testing::standard_tools() };
    let run_id = format!("dr{}-{}", now_ms(), inner.flow_runs.load(Ordering::Relaxed));
    let opts = RunOptions::triggered(trigger, payload).with_run_id(&run_id);
    inner.flow_runs.fetch_add(1, Ordering::Relaxed);
    let status = match Executor::start(flow, &caps, services(&b), opts) {
        Ok(ex) => drive(inner, &b, flow, ex),
        Err(e) => {
            inner.observe(ObsKind::TaskDone { task: format!("flow {} could not start: {e}", flow.name), secs: 0, ok: false }, &flow.id);
            Status::Failed { node: None, error: e }
        }
    };
    status
}

/// Answer a waiting run (approve or deny) and let it continue.
pub fn answer(inner: &Inner, root: &Path, flow_path: &str, run_id: &str, approve: bool) -> Result<String, String> {
    let flow = mn_flow::store::load_flow(root, flow_path)?;
    let st = mn_flow::store::load_state(root, &flow.id, run_id)?;
    let caps = ledger(inner).effective(&root.to_string_lossy(), &flow);
    let b = Backends { inner, root: root.to_path_buf(), flow_path: flow_path.into(), flow_id: flow.id.clone(), tools: mn_flow::testing::standard_tools() };
    let mut ex = Executor::resume(&flow, &caps, services(&b), st)?;
    ex.answer(if approve { HumanReply::Approved } else { HumanReply::Denied })?;
    let _ = mn_flow::store::delete_state(root, &flow.id, run_id);
    Ok(match drive(inner, &b, &flow, ex) {
        Status::Done { .. } => format!("flow {} finished.", flow.name),
        Status::Waiting { .. } => format!("flow {} continued and waits again.", flow.name),
        Status::Failed { error, .. } => format!("flow {} failed: {error}", flow.name),
        _ => format!("flow {} stopped.", flow.name),
    })
}

/// Check schedules in every project; start due runs on their own threads
/// (one run per flow at a time).
pub fn tick(inner: &Arc<Inner>) {
    let now = chrono::Local::now().naive_local();
    let last = {
        let mut g = inner.flow_last_tick.lock().unwrap();
        let first = now - chrono::Duration::seconds(inner.cfg.schedule_catchup_secs as i64);
        g.replace(now).unwrap_or(first)
    };
    let ledger = ledger(inner);
    for root in inner.projects() {
        let Ok(entries) = mn_flow::store::list_flows(&root) else { continue };
        for e in entries.into_iter().filter(|e| e.error.is_none()) {
            let Ok(flow) = mn_flow::store::load_flow(&root, &e.path) else { continue };
            let caps = ledger.effective(&root.to_string_lossy(), &flow);
            let due = triggers::due_schedules(&flow, &caps, last, now);
            let Some((trigger, when)) = due.into_iter().last() else { continue };
            let key = format!("{}#{}", root.display(), flow.id);
            if !inner.flows_running.lock().unwrap().insert(key.clone()) {
                continue;
            }
            let (i2, root2, path) = (inner.clone(), root.clone(), e.path.clone());
            let payload = triggers::schedule_fire(&trigger, when).payload;
            std::thread::spawn(move || {
                run_now(&i2, &root2, &path, &flow, &trigger, payload);
                i2.flows_running.lock().unwrap().remove(&key);
            });
        }
    }
}
