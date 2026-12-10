//! Blade as manager (M3) in the app: the `mn-manager` loop over the app's
//! plans, workers and checks. Blade is the project manager; the human gives
//! ideas and tunes the results.
//!
//! - **Workers**: the agent picker's entries (pool models on this machine,
//!   cluster nodes, cloud API models, agent CLIs) with their skill cards
//!   (`<project>/.maker/ai/skills.json`), cost, privacy class and quota.
//!   Starts go through `agents::start_impl`, the same path as Hand to AI,
//!   with the `[[plan:<id>#<n>]]` marker; outcomes are read from the run history.
//! - **Plans**: the Plans store (`PlansState`), written as the AI; every write
//!   emits `plans://changed` like the plan tools.
//! - **Checks**: named checks (`checks::run_blocking`) and project files.
//! - **Ticks**: a thread every 20 s while the manager is on or has open
//!   work, and the `manager_tick` command. One tick at a time.
//! - **Fan-out from the chat**: "… for sub agents" / "split this up" /
//!   "hand out the steps" turns the thread's draft or file into plan steps
//!   and hands them out (hard-coded intent; see `mn_manager::order`).
//!
//! State: `<project>/.maker/ai/manager.json` (the `Manager`, serde).
//! Events: `manager://changed {actions}`, `manager://summary {thread, plan, text}`.

use crate::ai::service::{Attribution, ChatEvent};
use crate::{AppState, CmdResult};
use mn_agents::backend::{AgentKind, AgentRef, CostModel, RunMode};
use mn_agents::history::{self, RunStatus};
use mn_agents::roles::Role;
use mn_agents::roster::{self, PickerGroup};
use mn_manager::order::{self, Artifact};
use mn_manager::proposal::Proposal;
use mn_manager::review::{CheckOutcome, Checks};
use mn_manager::skills::{SkillCards, Tier};
use mn_manager::worker::{CostClass, Quota, Worker, WorkerKind};
use mn_manager::{Action, Autonomy, Manager, PlanStore, QueueItem, RunResult, StartReq, Workers};
use mn_workflow::{Actor, Op, Plan, PlanStatus, Step};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager as _, State};

const TICK_EVERY: Duration = Duration::from_secs(20);
/// Files larger than this are not attached to a brief.
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024;

#[derive(Default)]
pub struct ManagerState {
    /// The project the loaded manager belongs to.
    slot: Mutex<Option<(PathBuf, Manager)>>,
    /// Held for the whole of a tick (ticks never overlap).
    ticking: Mutex<()>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn state_path(root: &Path) -> PathBuf {
    root.join(".maker/ai/manager.json")
}

pub fn load(root: &Path) -> Manager {
    std::fs::read_to_string(state_path(root)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(root: &Path, m: &Manager) {
    let p = state_path(root);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(b) = serde_json::to_vec_pretty(m) {
        if let Err(e) = crate::atomic_write(&p, &b) {
            eprintln!("manager: cannot save {}: {e}", p.display());
        }
    }
}

impl ManagerState {
    fn with<R>(&self, root: &Path, f: impl FnOnce(&mut Manager) -> R) -> R {
        let mut g = self.slot.lock().unwrap();
        if g.as_ref().is_none_or(|(r, _)| r != root) {
            *g = Some((root.to_path_buf(), load(root)));
        }
        let m = &mut g.as_mut().expect("loaded").1;
        let r = f(m);
        save(root, m);
        r
    }
}

/// The constitution's dial as the manager reads it.
pub fn autonomy_of(a: mn_assistant::constitution::Autonomy) -> Autonomy {
    match a {
        mn_assistant::constitution::Autonomy::Advise => Autonomy::Advise,
        mn_assistant::constitution::Autonomy::Assist => Autonomy::Ask,
        mn_assistant::constitution::Autonomy::Delegate => Autonomy::Act,
    }
}

// ------------------------------------------------------------- workers

/// A picker entry as a manager worker (pure, tested).
pub fn worker_of(e: &roster::PickerEntry, cards: Option<&SkillCards>, blocked: Option<(u64, String)>) -> Worker {
    let kind = match e.group {
        PickerGroup::Local => WorkerKind::LocalModel,
        PickerGroup::Cluster => WorkerKind::ClusterNode,
        PickerGroup::Api => WorkerKind::CloudModel,
        PickerGroup::Agents => WorkerKind::AgentCli,
    };
    let id = e.agent.to_string();
    let model = e.agent.model.clone().unwrap_or_default();
    let tier = match kind {
        WorkerKind::AgentCli => Worker::cli_tier(&id),
        WorkerKind::CloudModel if model.to_ascii_lowercase().contains("flash") => Tier::CloudFast,
        WorkerKind::CloudModel => Tier::CloudSmall,
        _ => Tier::guess_local(&model),
    };
    let cost = match e.cost {
        CostModel::Local => CostClass::Local,
        CostModel::Subscription => CostClass::Subscription,
        CostModel::FreeTier => CostClass::FreeTier,
        CostModel::Api => CostClass::Metered,
    };
    let mut w = Worker::new(&id, &e.label, kind, tier, cost).with_card(cards);
    // The picker's class is authoritative for privacy (cluster = private).
    w.privacy = if e.class.is_private() { mn_manager::worker::PrivacyClass::Private } else { mn_manager::worker::PrivacyClass::Cloud };
    w.usable = e.usable;
    if let Some((until_ms, why)) = blocked {
        w.quota = Quota::CoolingUntil { until_ms, why };
    }
    w
}

struct AppWorkers<'a> {
    app: &'a AppHandle,
    root: PathBuf,
}

impl Workers for AppWorkers<'_> {
    fn list(&self, now: u64) -> Vec<Worker> {
        let Ok(svc) = self.app.state::<crate::ai::AiManager>().service(&self.app.state::<AppState>()) else { return Vec::new() };
        let models = crate::agents::model_infos(&svc.models());
        let cx = crate::agents::resolve_cx(self.app, models.clone(), Some(&self.root), None, None);
        let cards = mn_manager::skills::load(&self.root);
        roster::picker(&models, &cx.agents)
            .iter()
            .map(|e| {
                let blocked = cx.quota.blocked(&e.agent.quota_key(), now).map(|c| (c.until_ms, c.message.chars().take(80).collect()));
                worker_of(e, cards.as_ref(), blocked)
            })
            .collect()
    }

    fn start(&self, req: &StartReq) -> Result<String, String> {
        let agent: AgentRef = req.worker.parse()?;
        let mode = if req.read_only { RunMode::ReadOnly } else { RunMode::Edit };
        let role = if agent.kind != AgentKind::Builtin && !req.read_only { Role::Coder } else { Role::Chat };
        let sr = crate::agents::StartRequest { agent: Some(req.worker.clone()), role: Some(role), task: req.task.clone(), thread_id: None, focus: None, mode: Some(mode), model: None, unrestricted: false, resume: None, user_text: None };
        crate::agents::start_impl(self.app, sr, None).map(|s| s.record.id)
    }

    fn outcome(&self, run_id: &str) -> Option<RunResult> {
        if crate::agents::is_live(self.app, run_id) {
            return None;
        }
        let rec = history::load(&self.root).into_iter().find(|r| r.id == run_id);
        Some(match rec {
            Some(r) if r.status == RunStatus::Running => return None,
            Some(r) => RunResult { ok: r.status == RunStatus::Ok, text: r.summary.text.clone(), error: r.summary.error.as_ref().map(|e| e.1.clone()).or_else(|| (r.status != RunStatus::Ok).then(|| format!("{:?}", r.status).to_lowercase())), cost_usd: r.summary.cost_usd },
            None => RunResult { ok: false, text: String::new(), error: Some("the run record is missing".into()), cost_usd: None },
        })
    }

    fn busy(&self) -> Option<String> {
        (crate::claude::claude_live_in(self.app, &self.root) || crate::agents::run_live_in(self.app, &self.root)).then(|| "another agent's run is in progress in this project".to_string())
    }

    fn spent_today_usd(&self) -> f64 {
        let day = now_ms() / 86_400_000;
        history::load(&self.root).iter().filter(|r| r.started_ms / 86_400_000 == day && mn_manager::marker_of(&r.task).is_some()).filter_map(|r| r.summary.cost_usd).sum()
    }
}

// --------------------------------------------------------------- plans

struct AppPlans<'a> {
    app: &'a AppHandle,
    root: PathBuf,
    data_dir: PathBuf,
    policy: mn_privacy::Policy,
    cloud_allowed: bool,
}

fn now_local() -> chrono::NaiveDateTime {
    chrono::Local::now().naive_local()
}

impl PlanStore for AppPlans<'_> {
    fn plans(&self) -> Vec<Plan> {
        let ps = self.app.state::<crate::plans::PlansState>();
        ps.with(&self.root, |s| {
            let ids: Vec<String> = s.list().map_err(|e| e.to_string())?.into_iter().map(|p| p.id).collect();
            Ok(ids.iter().filter_map(|id| s.load(id).ok()).filter(|p| p.status == PlanStatus::Active).collect())
        })
        .unwrap_or_default()
    }
    fn plan(&self, id: &str) -> Option<Plan> {
        self.app.state::<crate::plans::PlansState>().with(&self.root, |s| s.load(id).map_err(|e| e.to_string())).ok()
    }
    fn apply(&self, id: &str, ops: Vec<Op>) -> Result<(), String> {
        self.app.state::<crate::plans::PlansState>().with(&self.root, |s| s.apply_all(id, ops, Actor::Ai, now_local()).map(|_| ()).map_err(|e| e.to_string()))?;
        crate::plans::changed(self.app, id);
        Ok(())
    }
    /// Only fan-outs the user asked for create plans here, so they are created as the human.
    fn create(&self, p: &Proposal) -> Result<String, String> {
        let now = now_local();
        let mut plan = Plan::new(&p.goal, now.date());
        plan.apply_all(p.ops(), Actor::Human, now).map_err(|e| e.to_string())?;
        let id = self.app.state::<crate::plans::PlansState>().with(&self.root, |s| s.create(&plan, Actor::Human, now).map_err(|e| e.to_string()))?;
        crate::plans::changed(self.app, &id);
        Ok(id)
    }
    fn local_only(&self, _plan: &Plan, step: &Step) -> bool {
        !self.cloud_allowed || step.ctx.iter().any(|c| matches!(c, mn_workflow::CtxRef::File { path, .. } if self.policy.is_local_only(path)))
    }
    fn artifact(&self, path: &str) -> Option<Artifact> {
        read_artifact(&self.root, &self.data_dir, &self.policy, path)
    }
}

/// A file for a brief: the staged draft when there is one, else the file on
/// disk, if the privacy policy lets it out of the project.
pub fn read_artifact(root: &Path, data_dir: &Path, policy: &mn_privacy::Policy, path: &str) -> Option<Artifact> {
    let rel = crate::ai::sandbox::safe_rel(path).ok()?;
    if !policy.verdict(root, &rel).allowed {
        return None;
    }
    let sb = crate::ai::sandbox::Sandbox::open(data_dir, root);
    if sb.list().iter().any(|e| e.path == rel) {
        if let Ok(text) = sb.read(&rel) {
            return Some(Artifact { path: rel, text, draft: true });
        }
    }
    let full = root.join(&rel);
    let meta = std::fs::metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > MAX_ARTIFACT_BYTES {
        return None;
    }
    Some(Artifact { path: rel, text: std::fs::read_to_string(&full).ok()?, draft: false })
}

/// The files a chat thread points at, most relevant first (pure, tested):
/// drafts staged from this thread (newest first), then staged or on-disk
/// files named in the thread's recent messages (newest message first).
pub fn pick_thread_refs(staged_from_thread: &[(String, u64)], recent_texts: &[String], max: usize) -> Vec<String> {
    let mut staged: Vec<&(String, u64)> = staged_from_thread.iter().collect();
    staged.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<String> = staged.into_iter().map(|(p, _)| p.clone()).collect();
    for t in recent_texts.iter().rev() {
        for p in order::find_paths(t) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out.truncate(max);
    out
}

/// The artifacts a thread refers to, read through the privacy policy.
pub fn thread_artifacts(app: &AppHandle, root: &Path, thread_id: &str, policy: &mn_privacy::Policy) -> Vec<Artifact> {
    let st = app.state::<AppState>();
    let sb = crate::ai::sandbox::Sandbox::open(&st.data_dir, root);
    let staged: Vec<(String, u64)> = sb.list().into_iter().filter(|e| sb.origin(&e.path).and_then(|o| o.thread).as_deref() == Some(thread_id)).map(|e| (e.path, e.staged_ms)).collect();
    let texts: Vec<String> = app
        .state::<crate::ai::AiManager>()
        .service(&st)
        .ok()
        .and_then(|s| s.thread_get(thread_id))
        .map(|t| t.messages.into_iter().rev().take(8).rev().map(|m| m.text).collect())
        .unwrap_or_default();
    pick_thread_refs(&staged, &texts, 4).into_iter().filter_map(|p| read_artifact(root, &st.data_dir, policy, &p)).collect()
}

// -------------------------------------------------------------- checks

struct AppChecks<'a> {
    app: &'a AppHandle,
    root: PathBuf,
}

impl Checks for AppChecks<'_> {
    fn run_check(&self, id: &str) -> CheckOutcome {
        match crate::checks::run_blocking(self.app, id, "tool") {
            Ok(r) if r.status == mn_checks::Status::Passed => CheckOutcome::Passed,
            Ok(r) => CheckOutcome::Failed { detail: format!("{} errors, {} warnings{}", r.errors, r.warnings, r.error.map(|e| format!(" ({e})")).unwrap_or_default()) },
            Err(e) if e.starts_with("no check with id") => CheckOutcome::Missing,
            Err(e) => CheckOutcome::Failed { detail: e },
        }
    }
    fn file_exists(&self, path: &str) -> bool {
        crate::ai::sandbox::safe_rel(path).is_ok_and(|r| self.root.join(r).is_file())
    }
    fn file_matches(&self, path: &str, pattern: &str) -> Result<bool, String> {
        let rel = crate::ai::sandbox::safe_rel(path)?;
        let text = std::fs::read_to_string(self.root.join(rel)).map_err(|e| e.to_string())?;
        Ok(match regex::Regex::new(pattern) {
            Ok(re) => re.is_match(&text),
            Err(_) => text.contains(pattern),
        })
    }
}

// ---------------------------------------------------------------- ticks

fn cloud_allowed(app: &AppHandle) -> bool {
    app.state::<AppState>().config().ok().and_then(|c| c.extra.get("ai").and_then(|a| a.get("cloud_allowed")).and_then(serde_json::Value::as_bool)).unwrap_or(true)
}

fn hosts(app: &AppHandle) -> CmdResult<(PathBuf, AppPlans<'_>, AppWorkers<'_>, AppChecks<'_>)> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let (_, policy) = crate::ai::policy_for(&st)?;
    let plans = AppPlans { app, root: root.clone(), data_dir: st.data_dir.clone(), policy, cloud_allowed: cloud_allowed(app) };
    Ok((root.clone(), plans, AppWorkers { app, root: root.clone() }, AppChecks { app, root }))
}

/// One tick (blocking: starts, checks). Never call it on an async worker.
pub fn tick(app: &AppHandle) -> CmdResult<Vec<Action>> {
    let ms = app.state::<ManagerState>();
    let _one = ms.ticking.lock().unwrap();
    let (root, plans, workers, checks) = hosts(app)?;
    let autonomy = autonomy_of(crate::assistant::autonomy(app));
    // Work on a copy so the panel can read the state while runs start.
    let mut m = ms.with(&root, |m| m.clone());
    m.settings.autonomy = autonomy;
    let actions = m.tick(now_ms(), &workers, &plans, &checks);
    ms.with(&root, |cur| {
        // Keep switches the user flipped during the tick.
        let (enabled, rules) = (cur.settings.enabled, cur.settings.rules.clone());
        let approved = cur.approved.clone();
        *cur = m;
        cur.settings.enabled = enabled;
        cur.settings.rules = rules;
        cur.approved.extend(approved);
    });
    report(app, &actions);
    Ok(actions)
}

fn blade_attribution() -> Attribution {
    Attribution { provider: "blade".into(), credential: "manager".into(), model: "manager".into(), class: "local".into(), ttft_ms: None, tokens_per_sec: None, input_tokens: 0, output_tokens: 0, total_ms: 0 }
}

fn report(app: &AppHandle, actions: &[Action]) {
    if actions.is_empty() {
        return;
    }
    let _ = app.emit("manager://changed", json!({ "actions": actions }));
    for a in actions {
        if let Action::Summary { plan, thread, text } = a {
            if let Some(t) = thread {
                if let Ok(s) = app.state::<crate::ai::AiManager>().service(&app.state::<AppState>()) {
                    s.append_exchange(t, "blade/manager", "(results of the steps I handed out)", text, None, Some(blade_attribution()));
                }
            }
            let _ = app.emit("manager://summary", json!({ "thread": thread, "plan": plan, "text": text }));
        }
    }
}

/// Tick every 20 s while the manager is on or has open work (a batch, a run).
pub fn spawn_ticker(app: AppHandle) {
    std::thread::Builder::new()
        .name("manager-tick".into())
        .spawn(move || loop {
            std::thread::sleep(TICK_EVERY);
            let Ok(root) = app.state::<AppState>().root() else { continue };
            let due = app.state::<ManagerState>().with(&root, |m| m.settings.enabled || m.has_work());
            if due {
                if let Err(e) = tick(&app) {
                    eprintln!("manager: tick failed: {e}");
                }
            }
        })
        .ok();
}

fn tick_soon(app: &AppHandle) {
    let a = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = tick(&a) {
            eprintln!("manager: tick failed: {e}");
        }
    });
}

// ----------------------------------------------------- chat fan-out

/// What the chat should do with a fan-out request (pure, tested).
#[derive(Debug, Clone, PartialEq)]
pub enum FanOut {
    /// Not a fan-out request.
    No,
    /// A fan-out request, but nothing in the thread to split up.
    Nothing(String),
    Draft(Artifact),
}

pub fn fan_out_target(prompt: &str, refs: &[Artifact]) -> FanOut {
    if !order::is_fan_out(prompt) {
        return FanOut::No;
    }
    match refs.iter().find(|a| a.draft && !order::draft_items(&a.text).is_empty()).or_else(|| refs.iter().find(|a| !order::draft_items(&a.text).is_empty())) {
        Some(a) => FanOut::Draft(a.clone()),
        None => FanOut::Nothing("I found no plan, draft or list in this conversation to split up. Point me at a file (for example `notes/plan.md`) or ask me to draft the plan first.".into()),
    }
}

/// The chat hook: a fan-out request ("… for sub agents") becomes plan steps
/// handed out by the manager. Returns `true` when it handled the turn.
pub fn chat_fan_out(app: &AppHandle, thread_id: &str, prompt: &str, emit: &dyn Fn(ChatEvent)) -> CmdResult<bool> {
    if !order::is_fan_out(prompt) {
        return Ok(false);
    }
    let st = app.state::<AppState>();
    let root = st.root()?;
    let (_, policy) = crate::ai::policy_for(&st)?;
    let refs = thread_artifacts(app, &root, thread_id, &policy);
    let reply = match fan_out_target(prompt, &refs) {
        FanOut::No => return Ok(false),
        FanOut::Nothing(t) => t,
        FanOut::Draft(draft) => {
            let (_, plans, _, _) = hosts(app)?;
            let prefer = order::mention_worker(prompt);
            let ms = app.state::<ManagerState>();
            // Not while a tick works on its copy of the state.
            let _one = ms.ticking.lock().unwrap();
            let id = ms.with(&root, |m| mn_manager::fan_out(m, prompt, &draft, Some(thread_id.to_string()), prefer.clone(), &plans, now_ms()))?;
            drop(_one);
            let n = plans.plan(&id).map(|p| p.steps.len()).unwrap_or(0);
            tick_soon(app);
            format!(
                "I split {}{} into {n} steps (plan `{id}`) and will hand them out one at a time{}. I'll post the results here when they are done. You can follow along in the Plans column.",
                draft.path,
                if draft.draft { " (your unreviewed draft)" } else { "" },
                prefer.map(|p| format!(", to {p} where the rules allow it")).unwrap_or_default()
            )
        }
    };
    emit(ChatEvent::Started { provider: "blade".into(), credential: "manager".into(), model: "manager".into(), class: "local".into() });
    emit(ChatEvent::Text { delta: reply.clone() });
    emit(ChatEvent::Done { attribution: blade_attribution() });
    if let Ok(s) = app.state::<crate::ai::AiManager>().service(&st) {
        s.append_exchange(thread_id, "blade/manager", prompt, &reply, None, Some(blade_attribution()));
    }
    Ok(true)
}

/// The work order for a direct hand-off (`@agent …`, the picker): the
/// thread's referenced files (drafts marked), filtered for a cloud agent.
/// `None` for tasks that are already plan-step briefs (marker line).
pub fn order_for_chat(app: &AppHandle, root: &Path, policy: &mn_privacy::Policy, thread_id: Option<&str>, task: &str, read_only: bool) -> Option<mn_manager::WorkOrder> {
    if mn_manager::marker_of(task).is_some() {
        return None;
    }
    let refs: Vec<Artifact> = thread_id.map(|t| thread_artifacts(app, root, t, policy)).unwrap_or_default().into_iter().filter(|a| !policy.is_local_only(&a.path)).collect();
    Some(order::for_request(task, &refs, read_only))
}

// -------------------------------------------------------------- standup

pub fn standup(app: &AppHandle) -> CmdResult<mn_manager::standup::Standup> {
    let (root, plans, workers, _) = hosts(app)?;
    let queue = app.state::<ManagerState>().with(&root, |m| m.clone()).queue(now_ms(), &workers, &plans);
    let since = now_local() - chrono::Duration::hours(24);
    let all: Vec<Plan> = app.state::<crate::plans::PlansState>().with(&root, |s| Ok(s.list().map_err(|e| e.to_string())?.into_iter().filter_map(|p| s.load(&p.id).ok()).collect())).unwrap_or_default();
    Ok(mn_manager::standup::build(&all, &queue, since))
}

/// The standup as a briefing section (morning briefing).
pub fn standup_section(app: &AppHandle) -> Option<mn_assistant::briefing::Section> {
    let s = standup(app).ok()?;
    if s.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    for (label, list) in [("Done", &s.done), ("Blocked", &s.blocked), ("Waiting on you", &s.waiting_on_you), ("Next", &s.next)] {
        for l in list.iter().take(mn_manager::standup::MAX_LINES) {
            items.push(mn_assistant::briefing::Item { text: format!("{label}: {l}"), link: None });
        }
    }
    Some(mn_assistant::briefing::Section { heading: "Standup".into(), items })
}

// ------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct ManagerView {
    enabled: bool,
    autonomy: Autonomy,
    rules: mn_manager::Rules,
    queue: Vec<QueueItem>,
    decisions: Vec<mn_manager::Decision>,
    in_flight: usize,
    batches: Vec<mn_manager::Batch>,
    workers: Vec<Worker>,
    skills_file: bool,
}

fn view(app: &AppHandle) -> CmdResult<ManagerView> {
    let (root, plans, workers, _) = hosts(app)?;
    let m = app.state::<ManagerState>().with(&root, |m| m.clone());
    let now = now_ms();
    Ok(ManagerView {
        enabled: m.settings.enabled,
        autonomy: autonomy_of(crate::assistant::autonomy(app)),
        rules: m.settings.rules.clone(),
        queue: m.queue(now, &workers, &plans),
        decisions: m.decisions.iter().rev().cloned().collect(),
        in_flight: m.in_flight.len(),
        batches: m.batches.clone(),
        workers: workers.list(now),
        skills_file: mn_manager::skills::load(&root).is_some(),
    })
}

#[tauri::command]
pub async fn manager_get(app: AppHandle) -> CmdResult<ManagerView> {
    tauri::async_runtime::spawn_blocking(move || view(&app)).await.map_err(|e| e.to_string())?
}

/// The on/off switch (off by default). Only the user calls this.
#[tauri::command]
pub async fn manager_set_enabled(enabled: bool, app: AppHandle) -> CmdResult<ManagerView> {
    let root = app.state::<AppState>().root()?;
    app.state::<ManagerState>().with(&root, |m| m.settings.enabled = enabled);
    tauri::async_runtime::spawn_blocking(move || view(&app)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn manager_set_rules(rules: mn_manager::Rules, app: AppHandle) -> CmdResult<ManagerView> {
    let root = app.state::<AppState>().root()?;
    app.state::<ManagerState>().with(&root, |m| m.settings.rules = rules);
    tauri::async_runtime::spawn_blocking(move || view(&app)).await.map_err(|e| e.to_string())?
}

/// "Run one tick".
#[tauri::command]
pub async fn manager_tick(app: AppHandle) -> CmdResult<Vec<Action>> {
    app.state::<AppState>().secure.touch();
    tauri::async_runtime::spawn_blocking(move || tick(&app)).await.map_err(|e| e.to_string())?
}

/// The user approves starting a step (Ask mode).
#[tauri::command]
pub fn manager_approve(plan: String, step: u32, state: State<'_, AppState>, ms: State<'_, ManagerState>) -> CmdResult<()> {
    let root = state.root()?;
    ms.with(&root, |m| m.approve(&plan, step));
    Ok(())
}

/// The user gives a step back to the manager after taking it.
#[tauri::command]
pub fn manager_release(plan: String, step: u32, state: State<'_, AppState>, ms: State<'_, ManagerState>) -> CmdResult<()> {
    let root = state.root()?;
    ms.with(&root, |m| m.release(&plan, step));
    Ok(())
}

#[derive(Serialize)]
pub struct StandupView {
    standup: mn_manager::standup::Standup,
    text: String,
    markdown: String,
}

/// "Standup now".
#[tauri::command]
pub async fn manager_standup(app: AppHandle) -> CmdResult<StandupView> {
    tauri::async_runtime::spawn_blocking(move || {
        let s = standup(&app)?;
        Ok(StandupView { text: s.render_text(), markdown: s.render_markdown(), standup: s })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_workflow::delegate::AgentClass;

    fn entry(agent: &str, label: &str, group: PickerGroup, cost: CostModel, class: AgentClass) -> roster::PickerEntry {
        roster::PickerEntry { agent: agent.parse().unwrap(), label: label.into(), group, cost, class, usable: true, problem: None, acts: group == PickerGroup::Agents }
    }

    #[test]
    fn picker_entries_become_workers() {
        let cards = SkillCards::parse(r#"{"version":1,"updated":"","models":{"engine/qwen3-4b":{"tier":"4b","families":{"code":{"pass":2,"total":10}}}}}"#).unwrap();
        let w = worker_of(&entry("model:engine/qwen3-4b", "Qwen3 4B", PickerGroup::Local, CostModel::Local, AgentClass::Local), Some(&cards), None);
        assert_eq!((w.kind, w.tier, w.privacy), (WorkerKind::LocalModel, Tier::T4b, mn_manager::worker::PrivacyClass::Private));
        assert!(w.card.is_some(), "the skill card is attached");
        let n = worker_of(&entry("model:node-rx580/qwen3.5-9b", "node", PickerGroup::Cluster, CostModel::Local, AgentClass::Cluster), None, None);
        assert_eq!((n.kind, n.tier, n.privacy), (WorkerKind::ClusterNode, Tier::T9b, mn_manager::worker::PrivacyClass::Private));
        let a = worker_of(&entry("antigravity", "Antigravity", PickerGroup::Agents, CostModel::FreeTier, AgentClass::Cloud), None, Some((99, "quota".into())));
        assert_eq!((a.tier, a.cost), (Tier::CloudFast, CostClass::FreeTier));
        assert!(!a.quota.left_at(50));
        let h = worker_of(&entry("model:anthropic/claude-haiku-4", "Haiku", PickerGroup::Api, CostModel::Api, AgentClass::Cloud), None, None);
        assert_eq!((h.tier, h.cost, h.privacy), (Tier::CloudSmall, CostClass::Metered, mn_manager::worker::PrivacyClass::Cloud));
    }

    #[test]
    fn autonomy_maps_onto_the_constitution_dial() {
        use mn_assistant::constitution::Autonomy as A;
        assert_eq!(autonomy_of(A::Advise), Autonomy::Advise);
        assert_eq!(autonomy_of(A::Assist), Autonomy::Ask);
        assert_eq!(autonomy_of(A::Delegate), Autonomy::Act);
    }

    #[test]
    fn thread_refs_put_this_threads_drafts_first() {
        let staged = vec![("old.md".to_string(), 1), ("local-audit.md".to_string(), 5)];
        let texts = vec!["I wrote `local-audit.md` with 3 items".to_string(), "see src/main.cpp".to_string()];
        assert_eq!(pick_thread_refs(&staged, &texts, 4), vec!["local-audit.md", "old.md", "src/main.cpp"]);
        assert_eq!(pick_thread_refs(&[], &texts, 1), vec!["src/main.cpp"], "newest message first");
    }

    #[test]
    fn fan_out_needs_the_intent_and_something_to_split() {
        let draft = Artifact { path: "local-audit.md".into(), text: "# Audit\n1. Check src/main.cpp\n2. Check src/config.h\n3. Check platformio.ini\n".into(), draft: true };
        let plain = Artifact { path: "README.md".into(), text: "Just prose.".into(), draft: false };
        assert_eq!(fan_out_target("run the audit @gemini", std::slice::from_ref(&draft)), FanOut::No);
        assert_eq!(fan_out_target("run the audit @gemini for sub agents", &[plain.clone(), draft.clone()]), FanOut::Draft(draft));
        assert!(matches!(fan_out_target("split this up", &[plain]), FanOut::Nothing(_)));
    }

    #[test]
    fn artifacts_prefer_the_staged_draft_and_obey_the_policy() {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::fs::write(proj.path().join("local-audit.md"), "old on disk").unwrap();
        std::fs::write(proj.path().join("main.cpp"), "int main(){}").unwrap();
        let sb = crate::ai::sandbox::Sandbox::open(data.path(), proj.path());
        sb.stage("local-audit.md", "# Audit\n1. a\n").unwrap();
        let policy = mn_privacy::Policy::from_ai_config(None).unwrap();
        let a = read_artifact(proj.path(), data.path(), &policy, "local-audit.md").unwrap();
        assert!(a.draft && a.text.starts_with("# Audit"), "the staged draft, not the disk copy");
        let b = read_artifact(proj.path(), data.path(), &policy, "main.cpp").unwrap();
        assert!(!b.draft);
        assert!(read_artifact(proj.path(), data.path(), &policy, "../etc/passwd").is_none());
        assert!(read_artifact(proj.path(), data.path(), &policy, "missing.txt").is_none());
    }
}
