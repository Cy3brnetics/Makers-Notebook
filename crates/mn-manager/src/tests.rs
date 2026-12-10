//! The manager loop with fake workers, a fake plan store and fake checks.
//! Deterministic: no model, no process, no network, fixed clock.

use crate::manager::*;
use crate::order::{self, Artifact, DRAFT_MARK};
use crate::proposal::Proposal;
use crate::review::tests::FakeChecks;
use crate::skills::Tier;
use crate::worker::{CostClass, Worker, WorkerKind};
use chrono::NaiveDateTime;
use mn_workflow::{Actor, Op, Owner, Plan, State, Step};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

fn t0() -> NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap().and_hms_opt(9, 0, 0).unwrap()
}

// ------------------------------------------------------------------ fakes

#[derive(Default)]
struct FakePlans {
    plans: RefCell<BTreeMap<String, Plan>>,
    local_only: bool,
    files: BTreeMap<String, Artifact>,
}

impl FakePlans {
    fn with(plan: Plan) -> Self {
        let p = FakePlans::default();
        p.plans.borrow_mut().insert(plan.id.clone(), plan);
        p
    }
    fn get(&self, id: &str) -> Plan {
        self.plans.borrow()[id].clone()
    }
}

impl PlanStore for FakePlans {
    fn plans(&self) -> Vec<Plan> {
        self.plans.borrow().values().cloned().collect()
    }
    fn apply(&self, id: &str, ops: Vec<Op>) -> Result<(), String> {
        let mut g = self.plans.borrow_mut();
        let p = g.get_mut(id).ok_or("no plan")?;
        p.apply_all(ops, Actor::Ai, t0()).map(|_| ()).map_err(|e| e.to_string())
    }
    fn create(&self, proposal: &Proposal) -> Result<String, String> {
        // A user-driven fan-out: created as the human, like `plans_create`.
        let mut plan = Plan::new(&proposal.goal, t0().date());
        plan.apply_all(proposal.ops(), Actor::Human, t0()).map_err(|e| e.to_string())?;
        let id = plan.id.clone();
        self.plans.borrow_mut().insert(id.clone(), plan);
        Ok(id)
    }
    fn local_only(&self, _: &Plan, _: &Step) -> bool {
        self.local_only
    }
    fn artifact(&self, path: &str) -> Option<Artifact> {
        self.files.get(path).cloned()
    }
}

/// Starts are recorded; each run ends on the next `outcome` poll with the
/// next scripted result (or `default`).
struct FakeWorkers {
    list: Vec<Worker>,
    started: RefCell<Vec<StartReq>>,
    script: RefCell<VecDeque<RunResult>>,
    default: RunResult,
    busy: Option<String>,
    refuse_start: bool,
    runs: RefCell<BTreeMap<String, RunResult>>,
}

fn ok(text: &str) -> RunResult {
    RunResult { ok: true, text: text.into(), error: None, cost_usd: None }
}

fn failed(why: &str) -> RunResult {
    RunResult { ok: false, text: String::new(), error: Some(why.into()), cost_usd: None }
}

impl FakeWorkers {
    fn new(list: Vec<Worker>, default: RunResult) -> Self {
        FakeWorkers { list, started: RefCell::default(), script: RefCell::default(), default, busy: None, refuse_start: false, runs: RefCell::default() }
    }
    fn starts(&self) -> Vec<StartReq> {
        self.started.borrow().clone()
    }
}

impl Workers for FakeWorkers {
    fn list(&self, _: u64) -> Vec<Worker> {
        self.list.clone()
    }
    fn start(&self, req: &StartReq) -> Result<String, String> {
        if self.refuse_start {
            return Err("quota".into());
        }
        let mut s = self.started.borrow_mut();
        s.push(req.clone());
        let id = format!("run-{}", s.len());
        let r = self.script.borrow_mut().pop_front().unwrap_or_else(|| self.default.clone());
        self.runs.borrow_mut().insert(id.clone(), r);
        Ok(id)
    }
    fn outcome(&self, run_id: &str) -> Option<RunResult> {
        self.runs.borrow().get(run_id).cloned()
    }
    fn busy(&self) -> Option<String> {
        self.busy.clone()
    }
}

fn fleet() -> Vec<Worker> {
    vec![
        Worker::new("model:lmstudio/qwen3-4b", "Qwen3 4B", WorkerKind::LocalModel, Tier::T4b, CostClass::Local),
        Worker::new("model:node-rx580/qwen3.5-9b", "Qwen3.5 9B (node)", WorkerKind::ClusterNode, Tier::T9b, CostClass::Local),
        Worker::new("antigravity", "Antigravity", WorkerKind::AgentCli, Tier::CloudFast, CostClass::FreeTier),
    ]
}

fn plan_with(title: &str, done_when: &str) -> Plan {
    let mut p = Plan::new("CoreXY controller", t0().date());
    let mut s = Step::new(1, title, Owner::Ai);
    s.done_when = Some(done_when.into());
    p.steps.push(s);
    p
}

fn act() -> Manager {
    Manager::new(Settings { enabled: true, autonomy: Autonomy::Act, ..Default::default() })
}

fn checks() -> FakeChecks {
    FakeChecks { checks: BTreeMap::from([("build".into(), true), ("test".into(), false)]), files: BTreeMap::new() }
}

fn kinds(a: &[Action]) -> Vec<&'static str> {
    a.iter()
        .map(|a| match a {
            Action::Started { .. } => "started",
            Action::Proposed { .. } => "proposed",
            Action::NeedsApproval { .. } => "needs_approval",
            Action::Closed { .. } => "closed",
            Action::Reopened { .. } => "reopened",
            Action::Escalated { .. } => "escalated",
            Action::HandedToHuman { .. } => "to_human",
            Action::AskedHuman { .. } => "asked",
            Action::Waiting { .. } => "waiting",
            Action::Summary { .. } => "summary",
            Action::Error { .. } => "error",
        })
        .collect()
}

// ------------------------------------------------------------------ tests

#[test]
fn starts_through_the_hand_to_ai_path_then_closes_on_a_passing_check() {
    let plans = FakePlans::with(plan_with("Write the homing config", "check:build"));
    let w = FakeWorkers::new(fleet(), ok("config written"));
    let mut m = act();
    let a = m.tick(0, &w, &plans, &checks());
    assert_eq!(kinds(&a), vec!["started"]);
    let req = &w.starts()[0];
    assert_eq!(req.worker, "model:lmstudio/qwen3-4b", "cheapest adequate worker");
    assert!(req.task.starts_with("[[plan:corexy-controller#1]]\n"), "same marker as Hand to AI: {}", req.task);
    assert_eq!(marker_of(&req.task), Some(("corexy-controller".into(), 1)));
    assert!(req.task.contains("## Goal") && req.task.contains("## Do not") && req.task.contains("## Return"));
    assert!(!req.read_only, "a write step is an editing run");
    assert_eq!(plans.get("corexy-controller").steps[0].state, State::Doing);
    let a = m.tick(1, &w, &plans, &checks());
    assert_eq!(kinds(&a), vec!["closed"]);
    let p = plans.get("corexy-controller");
    assert_eq!(p.steps[0].state, State::Done);
    assert_eq!(p.steps[0].result.as_deref(), Some("config written"));
    assert!(m.tick(2, &w, &plans, &checks()).is_empty(), "nothing left");
    assert!(!m.decisions.is_empty());
}

#[test]
fn a_done_step_whose_check_fails_is_reopened_with_the_reason_logged() {
    let plans = FakePlans::with(plan_with("Write the tests", "check:test"));
    let w = FakeWorkers::new(fleet(), ok("tests written"));
    let mut m = act();
    m.tick(0, &w, &plans, &checks());
    // The worker marked the step done itself; review still runs.
    plans.apply("corexy-controller", vec![Op::set_state(1, mn_workflow::StateArg::Done)]).unwrap();
    let a = m.tick(1, &w, &plans, &checks());
    assert_eq!(kinds(&a)[0], "reopened");
    let p = plans.get("corexy-controller");
    assert!(p.log.iter().any(|e| e.text.contains("Reopened by the manager: check `test` failed")), "{:?}", p.log);
    // Reopened is ready again: the next start happens in the same tick.
    assert!(matches!(p.steps[0].state, State::Doing | State::Todo));
}

#[test]
fn unclear_done_when_asks_the_human_and_is_not_restarted() {
    let plans = FakePlans::with(plan_with("Write the README", "the README reads well"));
    let w = FakeWorkers::new(fleet(), ok("done"));
    let mut m = act();
    m.tick(0, &w, &plans, &checks());
    let a = m.tick(1, &w, &plans, &checks());
    assert_eq!(kinds(&a), vec!["asked"]);
    assert_eq!(plans.get("corexy-controller").open_questions(Actor::Human).len(), 1);
    for t in 2..10 {
        m.tick(t, &w, &plans, &checks());
    }
    assert_eq!(w.starts().len(), 1);
}

#[test]
fn three_failures_escalate_one_tier_and_the_top_tier_hands_to_the_human_without_looping() {
    let plans = FakePlans::with(plan_with("Write the driver", "check:build"));
    let w = FakeWorkers::new(fleet(), failed("crashed"));
    let mut m = act();
    let mut all = Vec::new();
    for t in 0..100 {
        all.extend(m.tick(t, &w, &plans, &checks()));
    }
    let tiers: Vec<String> = w.starts().iter().map(|s| s.worker.clone()).collect();
    assert_eq!(tiers.len(), 9, "{tiers:?}");
    assert!(tiers[..3].iter().all(|x| x.contains("qwen3-4b")));
    assert!(tiers[3..6].iter().all(|x| x.contains("9b")), "escalated one tier: {tiers:?}");
    assert!(tiers[6..].iter().all(|x| x == "antigravity"));
    assert_eq!(kinds(&all).iter().filter(|k| **k == "escalated").count(), 2);
    assert_eq!(kinds(&all).last(), Some(&"to_human"));
    assert_eq!(plans.get("corexy-controller").steps[0].who, Owner::Human);
}

#[test]
fn with_no_higher_tier_the_step_goes_to_the_human_after_three_tries() {
    let plans = FakePlans::with(plan_with("Write the driver", "check:build"));
    let w = FakeWorkers::new(fleet()[..1].to_vec(), ok("done"));
    let bad = FakeChecks { checks: BTreeMap::from([("build".into(), false)]), files: BTreeMap::new() };
    let mut m = act();
    let mut all = Vec::new();
    for t in 0..30 {
        all.extend(m.tick(t, &w, &plans, &bad));
    }
    assert_eq!(w.starts().len(), 3);
    assert!(matches!(all.last(), Some(Action::HandedToHuman { reason, .. }) if reason.contains("No worker meets the rules")), "{:?}", all.last());
}

#[test]
fn start_errors_count_as_attempts() {
    let plans = FakePlans::with(plan_with("Write the driver", "check:build"));
    let mut w = FakeWorkers::new(fleet(), ok("x"));
    w.refuse_start = true;
    let mut m = act();
    for t in 0..50 {
        m.tick(t, &w, &plans, &checks());
    }
    assert!(m.human.contains("corexy-controller#1"), "bounded: ends with the human");
}

#[test]
fn the_autonomy_dial_gates_starting_work() {
    for (autonomy, want) in [(Autonomy::Advise, "proposed"), (Autonomy::Ask, "needs_approval"), (Autonomy::Act, "started")] {
        let plans = FakePlans::with(plan_with("Write the config", "check:build"));
        let w = FakeWorkers::new(fleet(), ok("x"));
        let mut m = Manager::new(Settings { enabled: true, autonomy, ..Default::default() });
        assert_eq!(kinds(&m.tick(0, &w, &plans, &checks())), vec![want], "{autonomy:?}");
        assert!(m.tick(1, &w, &plans, &checks()).is_empty() || autonomy == Autonomy::Act, "reported once");
        if autonomy == Autonomy::Ask {
            assert!(w.starts().is_empty());
            m.approve("corexy-controller", 1);
            assert_eq!(kinds(&m.tick(2, &w, &plans, &checks())), vec!["started"]);
        }
        if autonomy == Autonomy::Advise {
            assert!(w.starts().is_empty(), "advise never starts");
        }
    }
    // Hardware, money and deletion always ask.
    use crate::step::Sensitive;
    for s in [Sensitive::Hardware, Sensitive::Money, Sensitive::Deletion] {
        assert_eq!(gate(Autonomy::Act, &[s], false), Gate::Ask);
    }
    assert_eq!(gate(Autonomy::Act, &[], false), Gate::Go);
}

#[test]
fn hands_on_steps_go_to_the_human_even_in_act_mode() {
    for title in ["Flash the controller", "Order the drivers", "Delete the old firmware"] {
        let plans = FakePlans::with(plan_with(title, "done"));
        let w = FakeWorkers::new(fleet(), ok("x"));
        let mut m = act();
        assert_eq!(kinds(&m.tick(0, &w, &plans, &checks())), vec!["to_human"], "{title}");
        assert!(w.starts().is_empty());
    }
}

#[test]
fn one_run_at_a_time_and_off_by_default() {
    let mut p = plan_with("Write A", "check:build");
    let mut s2 = Step::new(2, "Write B", Owner::Ai);
    s2.done_when = Some("check:build".into());
    p.steps.push(s2);
    let plans = FakePlans::with(p);
    // Off: nothing happens.
    let w = FakeWorkers::new(fleet(), ok("x"));
    let mut off = Manager::default();
    assert!(!off.settings.enabled);
    assert!(off.tick(0, &w, &plans, &checks()).is_empty());
    // Another editing run is live: wait.
    let mut busy = FakeWorkers::new(fleet(), ok("x"));
    busy.busy = Some("another agent's run is in progress".into());
    let mut m = act();
    assert_eq!(kinds(&m.tick(0, &busy, &plans, &checks())), vec!["waiting"]);
    // One start per tick, the second only after the first run ends.
    let mut m = act();
    assert_eq!(kinds(&m.tick(0, &w, &plans, &checks())), vec!["started"]);
    assert_eq!(w.starts().len(), 1);
    let a = m.tick(1, &w, &plans, &checks());
    assert_eq!(kinds(&a), vec!["closed", "started"]);
}

#[test]
fn local_only_steps_never_reach_a_cloud_worker() {
    let mut plans = FakePlans::with(plan_with("Write the config", "check:build"));
    plans.local_only = true;
    let w = FakeWorkers::new(fleet().into_iter().filter(|w| w.id == "antigravity").collect(), ok("x"));
    let mut m = act();
    assert_eq!(kinds(&m.tick(0, &w, &plans, &checks())), vec!["to_human"]);
    assert!(w.starts().is_empty());
}

#[test]
fn queue_preview_has_no_side_effects() {
    let plans = FakePlans::with(plan_with("Write the config", "check:build"));
    let w = FakeWorkers::new(fleet(), ok("x"));
    let m = Manager::new(Settings { enabled: true, ..Default::default() });
    let q = m.queue(0, &w, &plans);
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].worker.as_deref(), Some("Qwen3 4B"));
    assert!(q[0].why.contains("cheapest"));
    assert!(w.starts().is_empty());
    let json = serde_json::to_string(&m).unwrap();
    assert_eq!(serde_json::from_str::<Manager>(&json).unwrap(), m, "the state persists as JSON");
}

/// The acceptance test from the user's failure: a 4B model staged
/// `local-audit.md` (3 items) in the review area, then the user typed
/// "run the audit @gemini for sub agents".
#[test]
fn acceptance_run_the_audit_for_sub_agents_fans_out_the_staged_draft() {
    let request = "run the audit @gemini for sub agents";
    let draft = Artifact { path: "local-audit.md".into(), text: order::AUDIT.into(), draft: true };
    let mut plans = FakePlans::default();
    plans.files.insert("local-audit.md".into(), draft.clone());
    plans.files.insert("src/main.cpp".into(), Artifact { path: "src/main.cpp".into(), text: "void parse() { buf[i++] = c; }".into(), draft: false });
    plans.files.insert("src/config.h".into(), Artifact { path: "src/config.h".into(), text: "#define WIFI_PASS \"x\"".into(), draft: false });
    plans.files.insert("platformio.ini".into(), Artifact { path: "platformio.ini".into(), text: "[env]\nplatform = espressif32".into(), draft: false });

    // Hard-coded intent, not model guesswork.
    assert!(order::is_fan_out(request));
    let prefer = order::mention_worker(request);
    assert_eq!(prefer.as_deref(), Some("antigravity"));

    let w = FakeWorkers::new(fleet(), ok("unused"));
    for i in 1..=3 {
        w.script.borrow_mut().push_back(ok(&format!("Item {i}: found 1 issue.")));
    }
    let mut m = Manager::default(); // the manager is off: the user's request is the approval
    let id = crate::fan_out(&mut m, request, &draft, Some("thread-1".into()), prefer, &plans, 0).unwrap();
    let plan = plans.get(&id);
    assert_eq!(plan.steps.len(), 3, "one step per audit item");
    assert!(plan.steps.iter().all(|s| s.who == Owner::Ai && s.done_when.is_some()));

    let mut all = Vec::new();
    for t in 0..10 {
        all.extend(m.tick(t, &w, &plans, &checks()));
    }
    let starts = w.starts();
    assert_eq!(starts.len(), 3, "each step started once");
    let items = order::draft_items(order::AUDIT);
    for (i, s) in starts.iter().enumerate() {
        assert_eq!(s.worker, "antigravity", "the worker the user named");
        assert_eq!(s.step, i as u32 + 1);
        assert_ne!(s.task.trim(), request, "never just the raw sentence");
        assert!(!s.task.contains(&format!("## Goal\n{request}")));
        assert!(s.task.contains(&items[i].title), "the item's text: {}", s.task);
        let file = items[i].file.as_deref().unwrap();
        assert!(s.task.contains(&format!("### {file}\n")), "the file it refers to is attached: {file}");
        assert!(s.task.contains(&format!("### local-audit.md ({DRAFT_MARK})")), "the draft is marked as a draft");
        assert!(s.task.contains("## What to do") && s.task.contains("## Do not") && s.task.contains("## Return"));
        assert!(s.read_only, "audit steps are read-only");
        assert_eq!(s.thread.as_deref(), Some("thread-1"));
    }
    assert!(starts[0].task.contains("look at the serial parser"), "sub-lines of the item go along");
    let summaries: Vec<&Action> = all.iter().filter(|a| matches!(a, Action::Summary { .. })).collect();
    assert_eq!(summaries.len(), 1, "results come back as one summary");
    let Action::Summary { thread, text, .. } = summaries[0] else { unreachable!() };
    assert_eq!(thread.as_deref(), Some("thread-1"));
    for i in 1..=3 {
        assert!(text.contains(&format!("Item {i}: found 1 issue.")), "{text}");
    }
    assert!(plans.get(&id).steps.iter().all(|s| s.state == State::Done));
    assert!(m.batches.is_empty());
}
