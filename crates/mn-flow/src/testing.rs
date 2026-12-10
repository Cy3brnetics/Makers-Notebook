//! Fakes for every executor trait, a tool list that mirrors the app's
//! gateway, and a [`Harness`] that runs a flow with them. Used by the
//! crate's tests, the bench and the app's own tests.

use crate::caps::Capabilities;
use crate::catalog::{Safety, ToolMeta};
use crate::exec::{
    Advance, CallCtx, Clock, DelegateRequest, Delegator, Executor, FlowEvent, HumanReply, HumanRequest, LoopRequest, LoopResult, ModelRequest, ModelResult, ModelRunner, Notification, Notifier, Approver, RunOptions, RunRecord, RunState, ScriptRequest, ScriptRunner, Services, Status,
    ToolRunner, Usage,
};
use crate::model::Flow;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

/// The app's gateway tools as the flow engine sees them (name, group,
/// safety), mirroring `src-tauri` / `mn-mcp` registrations.
pub fn standard_tools() -> Vec<ToolMeta> {
    use Safety::*;
    let t = |name: &str, group: &str, safety: Safety| ToolMeta { name: name.into(), group: group.into(), safety };
    vec![
        t("read_project_file", "files", ReadOnly),
        t("list_project_files", "files", ReadOnly),
        t("project_overview", "files", ReadOnly),
        t("search_project", "files", ReadOnly),
        t("read_file_lines", "files", ReadOnly),
        t("history_list", "files", ReadOnly),
        t("write_file", "project_write", StateChanging),
        t("edit_file", "project_write", StateChanging),
        t("append_to_file", "project_write", StateChanging),
        t("insert_at_line", "project_write", StateChanging),
        t("restore_file_version", "project_write", StateChanging),
        t("move_file", "project_write", StateChanging),
        t("delete_file", "project_write", StateChanging),
        t("file_outline", "code", ReadOnly),
        t("library_find_snippet", "code", ReadOnly),
        t("list_checks", "code", ReadOnly),
        t("read_diagnostics", "code", ReadOnly),
        t("run_check", "code", StateChanging),
        t("run_toolchain_verify", "code", StateChanging),
        t("list_tasks", "notes", ReadOnly),
        t("list_notes", "notes", ReadOnly),
        t("note_backlinks", "notes", ReadOnly),
        t("create_note", "notes", StateChanging),
        t("add_task", "notes", StateChanging),
        t("complete_task", "notes", StateChanging),
        t("plan_list", "plans", ReadOnly),
        t("plan_view", "plans", ReadOnly),
        t("plan_next", "plans", ReadOnly),
        t("plan_handoff", "plans", ReadOnly),
        t("plan_create", "plans", StateChanging),
        t("plan_update", "plans", StateChanging),
        t("cad_info", "cad", ReadOnly),
        t("cad_check", "cad", ReadOnly),
        t("cad_set_parameter", "cad", StateChanging),
        t("vcs_status", "vcs", ReadOnly),
        t("vcs_log", "vcs", ReadOnly),
        t("get_vcs_diff", "vcs", ReadOnly),
        t("vcs_stage", "vcs", StateChanging),
        t("vcs_commit", "vcs", StateChanging),
        t("web_search", "web", ReadOnly),
        t("web_fetch", "web", ReadOnly),
        t("read_serial_stream", "lab", ReadOnly),
        t("scpi_measure", "lab", ReadOnly),
        t("read_ble_multimeter", "lab", ReadOnly),
        t("set_power_supply", "hardware", Actuating),
        t("flash_firmware_binary", "hardware", Actuating),
        t("calc", "general", ReadOnly),
    ]
}

type Responder = Rc<dyn Fn(&Value) -> Result<Value, String>>;

/// One recorded tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub args: Value,
    pub node: String,
    pub unattended: bool,
    pub deadline_ms: u64,
}

pub struct FakeTools {
    metas: RefCell<Vec<ToolMeta>>,
    responders: RefCell<BTreeMap<String, Responder>>,
    calls: RefCell<Vec<ToolCall>>,
}

impl FakeTools {
    pub fn new(metas: Vec<ToolMeta>) -> Self {
        FakeTools { metas: RefCell::new(metas), responders: RefCell::new(BTreeMap::new()), calls: RefCell::new(vec![]) }
    }

    pub fn add(&self, meta: ToolMeta) {
        self.metas.borrow_mut().push(meta);
    }

    /// Answer calls to `name` with `f` (default: `{ "ok": true, "tool": name }`).
    pub fn respond(&self, name: &str, f: impl Fn(&Value) -> Result<Value, String> + 'static) {
        self.responders.borrow_mut().insert(name.into(), Rc::new(f));
    }

    pub fn calls(&self) -> Vec<ToolCall> {
        self.calls.borrow().clone()
    }
}

impl ToolRunner for FakeTools {
    fn meta(&self, name: &str) -> Option<ToolMeta> {
        self.metas.borrow().iter().find(|m| m.name == name).cloned()
    }

    fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, String> {
        self.calls.borrow_mut().push(ToolCall { name: name.into(), args: args.clone(), node: ctx.node.clone(), unattended: ctx.unattended, deadline_ms: ctx.deadline_ms });
        let r = self.responders.borrow().get(name).cloned();
        match r {
            Some(f) => f(args),
            None => Ok(json!({ "ok": true, "tool": name })),
        }
    }
}

type StepFn = Rc<dyn Fn(&ModelRequest) -> Result<ModelResult, String>>;
type LoopFn = Rc<dyn Fn(&LoopRequest) -> Result<LoopResult, String>>;

#[derive(Default)]
pub struct FakeModels {
    step: RefCell<Option<StepFn>>,
    lp: RefCell<Option<LoopFn>>,
    steps: RefCell<Vec<(ModelRequest, CallCtx)>>,
    loops: RefCell<Vec<(LoopRequest, CallCtx)>>,
}

impl FakeModels {
    pub fn on_step(&self, f: impl Fn(&ModelRequest) -> Result<ModelResult, String> + 'static) {
        *self.step.borrow_mut() = Some(Rc::new(f));
    }

    pub fn on_loop(&self, f: impl Fn(&LoopRequest) -> Result<LoopResult, String> + 'static) {
        *self.lp.borrow_mut() = Some(Rc::new(f));
    }

    pub fn step_requests(&self) -> Vec<ModelRequest> {
        self.steps.borrow().iter().map(|(r, _)| r.clone()).collect()
    }

    pub fn loop_requests(&self) -> Vec<(LoopRequest, CallCtx)> {
        self.loops.borrow().clone()
    }
}

impl ModelRunner for FakeModels {
    fn step(&self, req: &ModelRequest, ctx: &CallCtx) -> Result<ModelResult, String> {
        self.steps.borrow_mut().push((req.clone(), ctx.clone()));
        let f = self.step.borrow().clone();
        match f {
            Some(f) => f(req),
            None => Ok(ModelResult { ok: true, text: "ok".into(), output: json!("ok"), usage: Usage { model_calls: 1, tokens: 100, ..Default::default() }, problems: vec![] }),
        }
    }

    fn run_loop(&self, req: &LoopRequest, ctx: &CallCtx) -> Result<LoopResult, String> {
        self.loops.borrow_mut().push((req.clone(), ctx.clone()));
        let f = self.lp.borrow().clone();
        match f {
            Some(f) => f(req),
            None => Ok(LoopResult { ok: true, stop: "completed".into(), summary: "done".into(), output: json!({}), usage: Usage { model_calls: 1, tokens: 200, ..Default::default() }, progress: true, changed_files: vec![] }),
        }
    }
}

/// A clock that only moves when told to (sleeping advances it).
#[derive(Clone)]
pub struct FakeClock(Rc<Cell<u64>>);

impl FakeClock {
    pub fn at(ms: u64) -> Self {
        FakeClock(Rc::new(Cell::new(ms)))
    }

    pub fn now(&self) -> u64 {
        self.0.get()
    }

    pub fn advance(&self, ms: u64) {
        self.0.set(self.0.get() + ms);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now()
    }

    fn sleep_ms(&self, ms: u64) {
        self.advance(ms);
    }
}

#[derive(Default)]
pub struct FakeNotifier {
    sent: RefCell<Vec<Notification>>,
}

impl FakeNotifier {
    pub fn all(&self) -> Vec<Notification> {
        self.sent.borrow().clone()
    }

    pub fn titles(&self) -> Vec<String> {
        self.sent.borrow().iter().map(|n| n.title.clone()).collect()
    }
}

impl Notifier for FakeNotifier {
    fn notify(&self, n: &Notification) {
        self.sent.borrow_mut().push(n.clone());
    }
}

/// Answers from a queue; when it is empty nobody is there ([`HumanReply::Pending`]).
#[derive(Default)]
pub struct FakeApprover {
    replies: RefCell<VecDeque<HumanReply>>,
    seen: RefCell<Vec<HumanRequest>>,
}

impl FakeApprover {
    pub fn push(&self, r: HumanReply) {
        self.replies.borrow_mut().push_back(r);
    }

    pub fn requests(&self) -> Vec<HumanRequest> {
        self.seen.borrow().clone()
    }
}

impl Approver for FakeApprover {
    fn request(&self, req: &HumanRequest) -> HumanReply {
        self.seen.borrow_mut().push(req.clone());
        self.replies.borrow_mut().pop_front().unwrap_or(HumanReply::Pending)
    }
}

type ScriptFn = Rc<dyn Fn(&ScriptRequest) -> Result<Value, String>>;

#[derive(Default)]
pub struct FakeScripts {
    f: RefCell<Option<ScriptFn>>,
}

impl FakeScripts {
    pub fn respond(&self, f: impl Fn(&ScriptRequest) -> Result<Value, String> + 'static) {
        *self.f.borrow_mut() = Some(Rc::new(f));
    }
}

impl ScriptRunner for FakeScripts {
    fn run(&self, req: &ScriptRequest, _: &CallCtx) -> Result<Value, String> {
        let f = self.f.borrow().clone();
        match f {
            Some(f) => f(req),
            None => Err("no script sandbox in this test".into()),
        }
    }
}

type DelegateFn = Rc<dyn Fn(&DelegateRequest) -> Result<Value, String>>;

#[derive(Default)]
pub struct FakeDelegate {
    f: RefCell<Option<DelegateFn>>,
}

impl FakeDelegate {
    pub fn respond(&self, f: impl Fn(&DelegateRequest) -> Result<Value, String> + 'static) {
        *self.f.borrow_mut() = Some(Rc::new(f));
    }
}

impl Delegator for FakeDelegate {
    fn delegate(&self, req: &DelegateRequest, _: &CallCtx) -> Result<Value, String> {
        let f = self.f.borrow().clone();
        match f {
            Some(f) => f(req),
            None => Err("no delegate in this test".into()),
        }
    }
}

/// All fakes together.
pub struct Harness {
    pub tools: FakeTools,
    pub models: FakeModels,
    pub clock: FakeClock,
    pub notifier: FakeNotifier,
    pub approver: FakeApprover,
    pub scripts: FakeScripts,
    pub delegate: FakeDelegate,
}

/// What [`Harness::run`] returns.
pub struct Outcome {
    pub status: Status,
    pub record: RunRecord,
    pub events: Vec<FlowEvent>,
    pub state: RunState,
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness {
    /// Standard tools; the clock starts at 1 000 000 ms.
    pub fn new() -> Self {
        Harness {
            tools: FakeTools::new(standard_tools()),
            models: FakeModels::default(),
            clock: FakeClock::at(1_000_000),
            notifier: FakeNotifier::default(),
            approver: FakeApprover::default(),
            scripts: FakeScripts::default(),
            delegate: FakeDelegate::default(),
        }
    }

    pub fn services(&self) -> Services<'_> {
        Services { tools: &self.tools, models: &self.models, clock: &self.clock, notifier: &self.notifier, approver: &self.approver, scripts: &self.scripts, delegator: &self.delegate }
    }

    /// Start and run until done, paused, waiting or stopped.
    pub fn run(&self, flow: &Flow, caps: &Capabilities, opts: RunOptions) -> Outcome {
        let mut ex = Executor::start(flow, caps, self.services(), opts).unwrap_or_else(|e| panic!("start: {e}"));
        let events = Rc::new(RefCell::new(vec![]));
        let sink = events.clone();
        ex.on_event(Box::new(move |e| sink.borrow_mut().push(e.clone())));
        let status = ex.advance(Advance::Run);
        let record = ex.record();
        let state = ex.state().clone();
        drop(ex);
        let events = events.borrow().clone();
        Outcome { status, record, events, state }
    }
}
