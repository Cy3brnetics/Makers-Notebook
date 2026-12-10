//! The manager loop. Each [`Manager::tick`]:
//!
//! 1. collects runs that ended and reviews each step against its "done
//!    when" ([`crate::review`]): pass → close, fail → reopen with the reason
//!    logged, unclear → a question for the human;
//! 2. reports a batch (a fan-out the human asked for) once all its steps
//!    are settled, as one summary for the thread;
//! 3. starts at most one step: batch steps first, then (when the manager is
//!    on) any ready AI step of an active plan, routed by the rule table
//!    ([`crate::route`]) and gated by the autonomy dial.
//!
//! One run at a time per project (the existing one-editing-run rule): while
//! a run is in flight, or the host says another agent run is live, nothing
//! new starts. Failures escalate one tier after `attempts_per_tier` tries and
//! go to the human after `max_attempts` or when no tier is left; a step
//! handed to the human is never restarted by the manager.
//!
//! The host (the app today, the daemon later) implements [`Workers`],
//! [`PlanStore`] and [`crate::review::Checks`].

use crate::order::{self, Artifact, WorkOrder};
use crate::proposal::{Proposal, ProposedStep};
use crate::review::{self, Checks, Verdict};
use crate::route::{self, Choice, RouteCx, Rules};
use crate::skills::Tier;
use crate::step::{Sensitive, StepNeed};
use crate::worker::Worker;
use mn_workflow::{Actor, Op, Owner, Plan, PlanStatus, Readiness, StateArg, Step};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// ------------------------------------------------------------------ traits

/// A start request for one plan step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartReq {
    /// The worker id (an agent ref for `agents_start`).
    pub worker: String,
    pub plan: String,
    pub step: u32,
    /// The whole task text: the `[[plan:<id>#<n>]]` marker line, then the work order.
    pub task: String,
    pub read_only: bool,
    /// The chat thread results go back to, for a batch the human started there.
    pub thread: Option<String>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    pub ok: bool,
    /// The worker's final report.
    pub text: String,
    pub error: Option<String>,
    pub cost_usd: Option<f64>,
}

/// Who can do the work. The app: pool models, cluster nodes, cloud models and
/// agent CLIs through `agents_start`; tests: fakes.
pub trait Workers {
    /// Every worker with its skill card, cost, privacy class and quota state.
    fn list(&self, now_ms: u64) -> Vec<Worker>;
    /// Start a run; returns its id.
    fn start(&self, req: &StartReq) -> Result<String, String>;
    /// `None` while the run is still going.
    fn outcome(&self, run_id: &str) -> Option<RunResult>;
    /// Why nothing may start now (another editing run is live in the project).
    fn busy(&self) -> Option<String> {
        None
    }
    /// USD the manager's runs spent today.
    fn spent_today_usd(&self) -> f64 {
        0.0
    }
}

/// The project's plans. All writes are made as the AI, so the plan's
/// permission rules (the AI never closes a human step) still hold.
pub trait PlanStore {
    fn plans(&self) -> Vec<Plan>;
    fn plan(&self, id: &str) -> Option<Plan> {
        self.plans().into_iter().find(|p| p.id == id)
    }
    fn apply(&self, id: &str, ops: Vec<Op>) -> Result<(), String>;
    /// Create a plan from a validated proposal; returns its id.
    fn create(&self, proposal: &Proposal) -> Result<String, String>;
    /// The step's data must stay private (privacy policy: cloud off for the
    /// project, or a context file is local-only).
    fn local_only(&self, plan: &Plan, step: &Step) -> bool;
    /// A file a step refers to: the staged draft when there is one, else the file on disk.
    fn artifact(&self, path: &str) -> Option<Artifact>;
    /// The AI briefing for a step (`plans_handoff` to the AI).
    fn handoff(&self, plan: &Plan, n: u32) -> Result<String, String> {
        mn_workflow::handoff(plan, n, Owner::Ai).map(|h| h.render_for_model(1500)).map_err(|e| e.to_string())
    }
}

// -------------------------------------------------------------- settings

/// The constitution's autonomy dial as the manager reads it
/// (Advise → Advise, Assist → Ask, Delegate → Act).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    /// Propose only; never start.
    Advise,
    /// Start only what the human approved.
    #[default]
    Ask,
    /// Start on its own, inside the rules.
    Act,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Go,
    Propose,
    Ask,
}

/// Starting work: Advise proposes, Ask asks (unless approved), Act goes.
/// Hardware, money and deletion always ask, whatever the dial says; a
/// batch the human started counts as their approval for everything else.
pub fn gate(autonomy: Autonomy, sensitive: &[Sensitive], approved: bool) -> Gate {
    if !sensitive.is_empty() {
        return if approved { Gate::Go } else { Gate::Ask };
    }
    if approved {
        return Gate::Go;
    }
    match autonomy {
        Autonomy::Advise => Gate::Propose,
        Autonomy::Ask => Gate::Ask,
        Autonomy::Act => Gate::Go,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Off by default: the manager starts nothing on its own until switched on.
    pub enabled: bool,
    pub autonomy: Autonomy,
    pub rules: Rules,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, autonomy: Autonomy::Ask, rules: Rules::default() }
    }
}

// ----------------------------------------------------------------- state

fn key(plan: &str, n: u32) -> String {
    format!("{plan}#{n}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flight {
    pub plan: String,
    pub step: u32,
    pub worker: String,
    pub label: String,
    pub tier: Tier,
    pub started_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Attempts {
    pub total: u32,
    /// Failures per tier rank.
    pub fails: BTreeMap<u8, u32>,
    /// Lowest tier rank allowed now.
    pub floor: u8,
}

/// A fan-out the human asked for: every AI step of `plan`, results gathered
/// into one summary for `thread`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub plan: String,
    pub thread: Option<String>,
    /// The worker the human named (`antigravity` for `@gemini`), tried first if the rules allow it.
    pub prefer: Option<String>,
    pub started_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub title: String,
    pub worker: String,
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub at_ms: u64,
    pub plan: Option<String>,
    pub step: Option<u32>,
    pub text: String,
}

/// What a tick did (or wants the human to do).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Started { plan: String, step: u32, worker: String, run: String, why: String },
    Proposed { plan: String, step: u32, worker: String, why: String },
    NeedsApproval { plan: String, step: u32, worker: String, why: String },
    Closed { plan: String, step: u32, evidence: Vec<String> },
    Reopened { plan: String, step: u32, reason: String },
    Escalated { plan: String, step: u32, from: Tier, reason: String },
    HandedToHuman { plan: String, step: u32, reason: String },
    AskedHuman { plan: String, step: u32, question: String },
    Waiting { reason: String },
    /// A batch finished: one summary for the thread.
    Summary { plan: String, thread: Option<String>, text: String },
    Error { plan: Option<String>, step: Option<u32>, message: String },
}

impl Action {
    /// One plain sentence for the decisions list.
    pub fn line(&self) -> String {
        match self {
            Action::Started { step, worker, why, .. } => format!("Started step {step} on {worker}. {why}"),
            Action::Proposed { step, worker, why, .. } => format!("Proposed step {step} for {worker}. {why}"),
            Action::NeedsApproval { step, worker, why, .. } => format!("Step {step} is ready for {worker}; waiting for your approval. {why}"),
            Action::Closed { step, evidence, .. } => format!("Closed step {step}: {}.", if evidence.is_empty() { "checked".into() } else { evidence.join(", ") }),
            Action::Reopened { step, reason, .. } => format!("Reopened step {step}: {reason}."),
            Action::Escalated { step, from, reason, .. } => format!("Step {step} failed on tier {from} too often; moving it up a tier ({reason})."),
            Action::HandedToHuman { step, reason, .. } => format!("Step {step} is yours: {reason}"),
            Action::AskedHuman { step, question, .. } => format!("Asked you about step {step}: {question}"),
            Action::Waiting { reason } => format!("Waiting: {reason}."),
            Action::Summary { plan, .. } => format!("All steps of {plan} are settled; summary sent."),
            Action::Error { message, .. } => format!("Problem: {message}"),
        }
    }
    fn at(&self) -> (Option<String>, Option<u32>) {
        match self {
            Action::Started { plan, step, .. } | Action::Proposed { plan, step, .. } | Action::NeedsApproval { plan, step, .. } | Action::Closed { plan, step, .. } | Action::Reopened { plan, step, .. } | Action::Escalated { plan, step, .. } | Action::HandedToHuman { plan, step, .. } | Action::AskedHuman { plan, step, .. } => (Some(plan.clone()), Some(*step)),
            Action::Summary { plan, .. } => (Some(plan.clone()), None),
            Action::Error { plan, step, .. } => (plan.clone(), *step),
            Action::Waiting { .. } => (None, None),
        }
    }
}

/// A queued step: what the manager would do with it now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub plan: String,
    pub step: u32,
    pub title: String,
    pub worker: Option<String>,
    pub why: String,
    pub state: String,
}

pub const MAX_DECISIONS: usize = 60;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Manager {
    pub settings: Settings,
    pub in_flight: BTreeMap<String, Flight>,
    pub attempts: BTreeMap<String, Attempts>,
    /// Steps given to the human (never restarted by the manager).
    pub human: BTreeSet<String>,
    /// Steps the human approved for a start.
    pub approved: BTreeSet<String>,
    /// Steps proposed or waiting for approval (so they are reported once).
    pub pending: BTreeMap<String, String>,
    pub batches: Vec<Batch>,
    pub results: BTreeMap<String, StepResult>,
    pub decisions: VecDeque<Decision>,
}

const CLIP_RESULT: usize = 600;

fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(n).collect::<String>())
    }
}

fn first_line(s: &str) -> String {
    clip(s.lines().find(|l| !l.trim().is_empty()).unwrap_or(""), 200)
}

impl Manager {
    pub fn new(settings: Settings) -> Self {
        Manager { settings, ..Default::default() }
    }

    fn note(&mut self, now: u64, a: &Action) {
        let (plan, step) = a.at();
        let text = a.line();
        if self.decisions.back().is_some_and(|d| d.text == text) {
            return;
        }
        self.decisions.push_back(Decision { at_ms: now, plan, step, text });
        while self.decisions.len() > MAX_DECISIONS {
            self.decisions.pop_front();
        }
    }

    /// The human approved starting this step (Ask mode).
    pub fn approve(&mut self, plan: &str, n: u32) {
        let k = key(plan, n);
        self.approved.insert(k.clone());
        self.pending.remove(&k);
    }

    /// The human took a step back from "yours" (e.g. after editing it): the manager may run it again.
    pub fn release(&mut self, plan: &str, n: u32) {
        let k = key(plan, n);
        self.human.remove(&k);
        self.attempts.remove(&k);
    }

    pub fn start_batch(&mut self, plan: &str, thread: Option<String>, prefer: Option<String>, now: u64) {
        self.batches.retain(|b| b.plan != plan);
        self.batches.push(Batch { plan: plan.into(), thread, prefer, started_ms: now });
    }

    fn batch(&self, plan: &str) -> Option<&Batch> {
        self.batches.iter().find(|b| b.plan == plan)
    }

    /// Something to do even when the manager is off (a batch is open or a run is in flight).
    pub fn has_work(&self) -> bool {
        !self.batches.is_empty() || !self.in_flight.is_empty()
    }

    /// One manager step. See the module docs.
    pub fn tick(&mut self, now: u64, workers: &dyn Workers, plans: &dyn PlanStore, checks: &dyn Checks) -> Vec<Action> {
        let mut out = Vec::new();
        // 1. Runs that ended.
        let flights: Vec<(String, Flight)> = self.in_flight.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (run, f) in flights {
            if let Some(r) = workers.outcome(&run) {
                self.in_flight.remove(&run);
                self.finish(&f, &r, plans, checks, workers, now, &mut out);
            }
        }
        // 2. Batches that are settled.
        self.summaries(plans, &mut out);
        // 3. At most one start.
        if self.in_flight.is_empty() {
            if let Some(reason) = workers.busy() {
                out.push(Action::Waiting { reason });
            } else {
                self.start_next(now, workers, plans, &mut out);
            }
        }
        for a in &out {
            self.note(now, a);
        }
        out
    }

    /// Ready AI steps, batch plans first, in plan order.
    fn candidates(&self, plans: &[Plan]) -> Vec<(Plan, Step)> {
        let mut ordered: Vec<&Plan> = plans.iter().filter(|p| p.status == PlanStatus::Active).filter(|p| self.batch(&p.id).is_some() || self.settings.enabled).collect();
        ordered.sort_by_key(|p| (self.batch(&p.id).is_none(), p.id.clone()));
        let mut out = Vec::new();
        for p in ordered {
            for r in mn_workflow::next_actions(p, Actor::Ai).unwrap_or_default() {
                if r.readiness != Readiness::Ready || r.who != Owner::Ai {
                    continue;
                }
                let k = key(&p.id, r.n);
                if self.human.contains(&k) || self.in_flight.values().any(|f| f.plan == p.id && f.step == r.n) {
                    continue;
                }
                if let Some(s) = p.step(r.n) {
                    out.push((p.clone(), s.clone()));
                }
            }
        }
        out
    }

    fn route_step(&self, now: u64, plan: &Plan, step: &Step, workers: &[Worker], plans: &dyn PlanStore, spent: f64) -> (StepNeed, route::Routed) {
        let need = StepNeed::of(step, plans.local_only(plan, step));
        let cx = RouteCx { now_ms: now, spent_today_usd: spent, floor_rank: self.attempts.get(&key(&plan.id, step.n)).map(|a| a.floor).unwrap_or(0), exclude: vec![] };
        let rules = &self.settings.rules;
        // The worker the human named wins when it passes every rule.
        if let Some(prefer) = self.batch(&plan.id).and_then(|b| b.prefer.clone()) {
            if need.sensitive.is_empty() {
                if let Some(w) = workers.iter().find(|w| w.id == prefer || w.id.starts_with(&format!("{prefer}:"))) {
                    match route::rule_out(w, &need, rules, &cx) {
                        None => {
                            let r = route::Routed { choice: Choice::Worker { id: w.id.clone(), label: w.label.clone(), tier: w.tier }, why: format!("You asked for {}.", w.label), skipped: vec![] };
                            return (need, r);
                        }
                        Some(why) => {
                            let mut r = route::route(&need, workers, rules, &cx);
                            r.why = format!("You asked for {}, but {why}. {}", w.label, r.why);
                            return (need, r);
                        }
                    }
                }
            }
        }
        let r = route::route(&need, workers, rules, &cx);
        (need, r)
    }

    /// What would happen to each ready step now (no side effects).
    pub fn queue(&self, now: u64, workers: &dyn Workers, plans: &dyn PlanStore) -> Vec<QueueItem> {
        let all = plans.plans();
        let ws = workers.list(now);
        let spent = workers.spent_today_usd();
        let mut out: Vec<QueueItem> = self
            .in_flight
            .values()
            .map(|f| QueueItem { plan: f.plan.clone(), step: f.step, title: all.iter().find(|p| p.id == f.plan).and_then(|p| p.step(f.step)).map(|s| s.plain_title()).unwrap_or_default(), worker: Some(f.label.clone()), why: "Running now.".into(), state: "running".into() })
            .collect();
        for (p, s) in self.candidates(&all) {
            let (_, r) = self.route_step(now, &p, &s, &ws, plans, spent);
            let k = key(&p.id, s.n);
            let state = if self.approved.contains(&k) { "approved" } else if self.pending.contains_key(&k) { "waiting" } else { "ready" };
            out.push(QueueItem { plan: p.id.clone(), step: s.n, title: s.plain_title(), worker: match &r.choice { Choice::Worker { label, .. } => Some(label.clone()), Choice::Human => None }, why: r.why, state: state.into() });
        }
        out
    }

    fn start_next(&mut self, now: u64, workers: &dyn Workers, plans: &dyn PlanStore, out: &mut Vec<Action>) {
        let all = plans.plans();
        let ws = workers.list(now);
        let spent = workers.spent_today_usd();
        for (plan, step) in self.candidates(&all) {
            let k = key(&plan.id, step.n);
            let (need, routed) = self.route_step(now, &plan, &step, &ws, plans, spent);
            let (wid, label, tier) = match &routed.choice {
                Choice::Human => {
                    self.hand_to_human(&plan.id, step.n, &routed.why, plans, out);
                    continue;
                }
                Choice::Worker { id, label, tier } => (id.clone(), label.clone(), *tier),
            };
            let in_batch = self.batch(&plan.id).is_some();
            match gate(self.settings.autonomy, &need.sensitive, in_batch || self.approved.contains(&k)) {
                Gate::Propose => {
                    if self.pending.insert(k, label.clone()).is_none() {
                        out.push(Action::Proposed { plan: plan.id.clone(), step: step.n, worker: label, why: routed.why });
                    }
                    continue;
                }
                Gate::Ask => {
                    if self.pending.insert(k, label.clone()).is_none() {
                        out.push(Action::NeedsApproval { plan: plan.id.clone(), step: step.n, worker: label, why: routed.why });
                    }
                    continue;
                }
                Gate::Go => {}
            }
            let thread = self.batch(&plan.id).and_then(|b| b.thread.clone());
            let task = match step_task(&plan, &step, plans) {
                Ok(t) => t,
                Err(e) => {
                    out.push(Action::Error { plan: Some(plan.id.clone()), step: Some(step.n), message: e });
                    continue;
                }
            };
            let req = StartReq { worker: wid.clone(), plan: plan.id.clone(), step: step.n, task, read_only: !need.edits, thread };
            match workers.start(&req) {
                Ok(run) => {
                    self.pending.remove(&k);
                    self.approved.remove(&k);
                    let ops = vec![Op::set_state(step.n, StateArg::Doing), Op::AddLog { text: format!("Handed to {label} by the manager (run {run}): {}", routed.why), step: Some(step.n) }];
                    if let Err(e) = plans.apply(&plan.id, ops) {
                        out.push(Action::Error { plan: Some(plan.id.clone()), step: Some(step.n), message: e });
                    }
                    self.in_flight.insert(run.clone(), Flight { plan: plan.id.clone(), step: step.n, worker: wid, label: label.clone(), tier, started_ms: now });
                    out.push(Action::Started { plan: plan.id.clone(), step: step.n, worker: label, run, why: routed.why });
                    return;
                }
                Err(e) => {
                    out.push(Action::Error { plan: Some(plan.id.clone()), step: Some(step.n), message: format!("{label} did not start: {e}") });
                    self.failure(&plan.id, step.n, tier, &format!("{label} did not start: {e}"), plans, out);
                    return;
                }
            }
        }
    }

    fn hand_to_human(&mut self, plan: &str, n: u32, why: &str, plans: &dyn PlanStore, out: &mut Vec<Action>) {
        let k = key(plan, n);
        if !self.human.insert(k.clone()) {
            return;
        }
        self.pending.remove(&k);
        let ops = vec![Op::Assign { n, to: Owner::Human, reason: Some(clip(why, 200)) }];
        if let Err(e) = plans.apply(plan, ops) {
            // Assigning may be refused; a log line still tells the human.
            let _ = plans.apply(plan, vec![Op::AddLog { text: format!("For the human: {why} ({e})"), step: Some(n) }]);
        }
        out.push(Action::HandedToHuman { plan: plan.into(), step: n, reason: why.into() });
    }

    /// Count a failure; escalate a tier or hand to the human. Never loops:
    /// every failure raises `total`, and `max_attempts` is a hard stop.
    fn failure(&mut self, plan: &str, n: u32, tier: Tier, reason: &str, plans: &dyn PlanStore, out: &mut Vec<Action>) {
        let rules = self.settings.rules.clone();
        let k = key(plan, n);
        let a = self.attempts.entry(k).or_default();
        a.total += 1;
        let f = a.fails.entry(tier.rank()).or_insert(0);
        *f += 1;
        let fails_here = *f;
        let total = a.total;
        if total >= rules.max_attempts {
            self.hand_to_human(plan, n, &format!("it failed {total} times (last: {reason})."), plans, out);
            return;
        }
        if fails_here >= rules.attempts_per_tier {
            if tier.rank() >= Tier::MAX_RANK {
                self.hand_to_human(plan, n, &format!("it failed {fails_here} times on the top tier (last: {reason})."), plans, out);
                return;
            }
            a.floor = a.floor.max(tier.rank() + 1);
            out.push(Action::Escalated { plan: plan.into(), step: n, from: tier, reason: reason.into() });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(&mut self, f: &Flight, r: &RunResult, plans: &dyn PlanStore, checks: &dyn Checks, _workers: &dyn Workers, _now: u64, out: &mut Vec<Action>) {
        let Some(plan) = plans.plan(&f.plan) else {
            out.push(Action::Error { plan: Some(f.plan.clone()), step: Some(f.step), message: "the plan is gone".into() });
            return;
        };
        let Some(step) = plan.step(f.step).cloned() else { return };
        let k = key(&f.plan, f.step);
        self.results.insert(k, StepResult { title: step.plain_title(), worker: f.label.clone(), ok: r.ok, text: clip(&r.text, CLIP_RESULT) });
        if !r.ok {
            let reason = r.error.clone().unwrap_or_else(|| "the run did not finish".into());
            if !step.state.is_finished() {
                let _ = plans.apply(&f.plan, vec![Op::SetState { n: f.step, state: StateArg::Todo, reason: None, result: None }, Op::AddLog { text: format!("Reopened by the manager: {} failed ({reason})", f.label), step: Some(f.step) }]);
            }
            out.push(Action::Reopened { plan: f.plan.clone(), step: f.step, reason: format!("{} failed: {reason}", f.label) });
            self.failure(&f.plan, f.step, f.tier, &reason, plans, out);
            return;
        }
        let other = |id: &str| plans.plan(id);
        match review::review(&plan, &step, checks, &other, Some(&r.text)) {
            Verdict::Pass { evidence } => {
                if !step.state.is_finished() {
                    let ops = vec![Op::SetState { n: f.step, state: StateArg::Done, reason: None, result: Some(first_line(&r.text)) }];
                    if let Err(e) = plans.apply(&f.plan, ops) {
                        let q = format!("{} finished step {} and its checks pass ({}). Please close it: {e}", f.label, f.step, evidence.join(", "));
                        let _ = plans.apply(&f.plan, vec![Op::AskQuestion { to: Actor::Human, text: q.clone(), step: Some(f.step) }]);
                        self.human.insert(key(&f.plan, f.step));
                        out.push(Action::AskedHuman { plan: f.plan.clone(), step: f.step, question: q });
                        return;
                    }
                }
                out.push(Action::Closed { plan: f.plan.clone(), step: f.step, evidence });
            }
            Verdict::Fail { reason } => {
                let ops = vec![Op::SetState { n: f.step, state: StateArg::Todo, reason: None, result: None }, Op::AddLog { text: format!("Reopened by the manager: {reason}"), step: Some(f.step) }];
                if let Err(e) = plans.apply(&f.plan, ops) {
                    out.push(Action::Error { plan: Some(f.plan.clone()), step: Some(f.step), message: e });
                }
                out.push(Action::Reopened { plan: f.plan.clone(), step: f.step, reason: reason.clone() });
                self.failure(&f.plan, f.step, f.tier, &reason, plans, out);
            }
            Verdict::AskHuman { question, .. } => {
                let _ = plans.apply(&f.plan, vec![Op::AskQuestion { to: Actor::Human, text: question.clone(), step: Some(f.step) }]);
                self.human.insert(key(&f.plan, f.step));
                out.push(Action::AskedHuman { plan: f.plan.clone(), step: f.step, question });
            }
        }
    }

    /// A batch is settled when none of its AI steps is open for the manager.
    fn summaries(&mut self, plans: &dyn PlanStore, out: &mut Vec<Action>) {
        let mut done = Vec::new();
        for b in &self.batches {
            let Some(plan) = plans.plan(&b.plan) else {
                done.push(b.plan.clone());
                continue;
            };
            if self.in_flight.values().any(|f| f.plan == b.plan) {
                continue;
            }
            let open = plan.steps.iter().any(|s| s.who == Owner::Ai && !s.state.is_finished() && !self.human.contains(&key(&plan.id, s.n)));
            if open {
                continue;
            }
            out.push(Action::Summary { plan: plan.id.clone(), thread: b.thread.clone(), text: summary_text(&plan, &self.results, &self.human) });
            done.push(b.plan.clone());
        }
        self.batches.retain(|b| !done.contains(&b.plan));
    }
}

/// The task for one step: marker line, then the work order (same template for every model).
pub fn step_task(plan: &Plan, step: &Step, plans: &dyn PlanStore) -> Result<String, String> {
    let briefing = plans.handoff(plan, step.n)?;
    let mut refs: Vec<Artifact> = Vec::new();
    for c in &step.ctx {
        if let mn_workflow::CtxRef::File { path, .. } = c {
            if let Some(a) = plans.artifact(path) {
                if !refs.iter().any(|r| r.path == a.path) {
                    refs.push(a);
                }
            }
        }
    }
    let item = std::iter::once(step.plain_title()).chain(step.notes.iter().cloned()).collect::<Vec<_>>().join("\n");
    let read_only = !crate::step::edits_files(step);
    let o = WorkOrder {
        goal: format!("{} (plan \"{}\"). You do step {} of it; other workers do the other steps.", plan.goal.trim(), plan.id, step.n),
        item: Some(item),
        refs,
        todo: vec![
            "Read your part and the referenced files.".into(),
            format!("Do your part only. The plan's briefing for this step:\n{}", briefing.trim()),
            format!("When you finish, record it on the plan: set step {} to done with a one-line result, or blocked with the reason. Ask the human (ask_question) if you need them.", step.n),
        ],
        do_not: order::standard_do_not(read_only),
        returns: order::STANDARD_RETURN.into(),
    };
    Ok(format!("{}\nYou are doing step {} of plan \"{}\" in this project.\n\n{}", marker(&plan.id, step.n), step.n, plan.id, order::render(&o)))
}

/// `[[plan:<id>#<n>]]`, the same marker as the Plans column's Hand to AI.
pub fn marker(plan: &str, n: u32) -> String {
    format!("[[plan:{plan}#{n}]]")
}

/// The marker in a task, if any.
pub fn marker_of(task: &str) -> Option<(String, u32)> {
    task.lines().find_map(|l| {
        let inner = l.trim().strip_prefix("[[plan:")?.strip_suffix("]]")?;
        let (id, n) = inner.rsplit_once('#')?;
        Some((id.to_string(), n.parse().ok()?))
    })
}

/// The batch summary: one line per step with who did it and what came back.
pub fn summary_text(plan: &Plan, results: &BTreeMap<String, StepResult>, human: &BTreeSet<String>) -> String {
    let mut s = format!("Results for \"{}\" ({} steps):\n", plan.goal.trim(), plan.steps.len());
    for st in &plan.steps {
        let k = key(&plan.id, st.n);
        let state = if human.contains(&k) && !st.state.is_finished() { "waiting on you".to_string() } else { st.state.name().to_string() };
        match results.get(&k) {
            Some(r) => s.push_str(&format!("\n{}. {} — {} by {}\n{}\n", st.n, st.plain_title(), state, r.worker, if r.text.is_empty() { "(no report)".into() } else { r.text.clone() })),
            None => s.push_str(&format!("\n{}. {} — {}\n", st.n, st.plain_title(), state)),
        }
    }
    s
}

/// The plan a fan-out request makes from a draft: one AI step per draft item,
/// each pointing at the draft and at the file the item names. Read-only work
/// (audits, reviews) is done when the worker reports back.
pub fn fan_out_proposal(request: &str, draft: &Artifact) -> Result<Proposal, String> {
    let items = order::draft_items(&draft.text);
    if items.is_empty() {
        return Err(format!("{} has no list items or sections to hand out", draft.path));
    }
    let ask = order::strip_request(request);
    let title = order::draft_title(&draft.text).unwrap_or_else(|| draft.path.clone());
    let goal = if ask.is_empty() { title.clone() } else { format!("{title}: {ask}") };
    let steps = items
        .into_iter()
        .map(|it| {
            let mut ctx = vec![draft.path.clone()];
            if let Some(f) = it.file.clone().filter(|f| *f != draft.path) {
                ctx.push(f);
            }
            let notes = if it.text.trim() != it.title.trim() { vec![it.text.clone()] } else { vec![] };
            ProposedStep { title: it.title, who: Owner::Ai, done_when: "result:reported".into(), after: vec![], tools: vec![], risk: None, check: None, ctx, notes }
        })
        .collect();
    Ok(Proposal { goal, steps })
}
