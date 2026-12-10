//! The manager tick in the daemon (`mn-manager`).
//!
//! [`ManagerHook`] is the seam; [`MnManager`] is the built-in one. It runs
//! `mn_manager::Manager::tick` per project **only while the app is closed**
//! (the app runs its own ticker when open, on the same state file
//! `<project>/.maker/ai/manager.json`, so the two never tick at once).
//!
//! What the daemon can and cannot do here:
//! - plans: read from `<project>/.maker/plans.db`; writes are made as the AI
//!   and hold the project lock;
//! - reviews: file probes (`file_exists`, `file_matches`) and the project's
//!   named checks (`.maker/config.json`), run here with `mn-checks` in the
//!   same scrubbed environment the app uses;
//! - workers: agent CLIs the user listed in `closed_workers` (Claude Code,
//!   Antigravity, Codex), started headless through `mn-agents`' runner with
//!   a baseline, so their changes are reviewable in the app like any run,
//!   and recorded in the project's agent run history. Each start is a
//!   `CloudSend` the constitution reviews (refused while "send project data
//!   to the cloud" is off). Models from the app's pool (local engine,
//!   cluster, API models) need the app's chat service, so they do not work
//!   while the window is closed; the worker list says so;
//! - autonomy: the manager's dial is capped by the daemon's closed-window
//!   autonomy (Assist → Ask).
//! - actions become observations (one line each; "waiting" lines are not
//!   repeated).

use crate::{lock, now_ms, Inner};
use mn_assistant::ambient::ObsKind;
use mn_assistant::constitution::Autonomy as Dial;
use mn_manager::{Artifact, CheckOutcome, Checks, Manager, PlanStore, RunResult, StartReq, Worker, Workers};
use mn_workflow::{Actor, Op, Plan, PlanStatus, Step, Store};
use mn_agents::backend::{AgentKind, AgentRef, RunMode, RunRequest};
use mn_agents::history::{self, AgentRunRecord};
use mn_manager::worker::{CostClass, PrivacyClass, WorkerKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Observe { text: String, waiting: bool },
    ProposeEdit { project: PathBuf, path: String, content: String, append: bool },
}

pub struct TickContext {
    pub now_ms: u64,
    pub projects: Vec<PathBuf>,
    pub attached: bool,
    /// The daemon's autonomy now (capped while the window is closed).
    pub autonomy: Dial,
    /// The constitution settings in force (for cloud-send reviews).
    pub settings: mn_assistant::constitution::Settings,
    /// Agent CLIs the user allowed while the window is closed.
    pub closed_workers: Vec<String>,
}

pub trait ManagerHook: Send {
    fn tick(&mut self, cx: &TickContext) -> Vec<Action>;
}

/// The manager the daemon runs.
pub fn plugged_in() -> Option<Box<dyn ManagerHook>> {
    Some(Box::new(MnManager::default()))
}

/// The built-in manager hook. Runs it started stay here between ticks.
#[derive(Default)]
pub struct MnManager {
    runs: Arc<Mutex<HashMap<String, Live>>>,
}

/// A run the daemon started.
enum Live {
    Running(mn_agents::runner::RunHandle),
    Done(RunResult),
}

/// What the daemon can say about a closed-window worker id.
pub const NEEDS_APP: &str = "needs the app open: models from the app's pool run through its chat service";

/// The agent CLIs the daemon can run headless.
pub fn cli_kind(id: &str) -> Option<AgentKind> {
    match id.parse::<AgentRef>().ok()?.kind {
        k @ (AgentKind::ClaudeCode | AgentKind::Antigravity | AgentKind::Codex) => Some(k),
        _ => None,
    }
}

/// Worker list and lifecycle for the closed window.
pub struct DaemonWorkers<'a> {
    root: &'a Path,
    allowed: Vec<String>,
    settings: mn_assistant::constitution::Settings,
    runs: Arc<Mutex<HashMap<String, Live>>>,
    /// Detection, injectable for tests.
    detect: &'a dyn Fn(AgentKind) -> Option<(String, bool)>,
    /// The program override for tests (`None` = the CLI on PATH).
    exe: Option<PathBuf>,
}

/// The constitution's word on sending this project to a cloud agent CLI.
pub fn cloud_verdict(settings: &mn_assistant::constitution::Settings, label: &str) -> mn_assistant::constitution::Verdict {
    use mn_assistant::constitution::{review, Context, Origin, Proposal};
    let p = Proposal::CloudSend { destination: label.to_string(), summary: "a plan step and the project files it needs".into(), includes_project_data: true };
    review(&p, &Context::new(settings, mn_assistant::Now { unix: now_ms() / 1000, utc_offset_secs: 0 }, Origin::Proactive))
}

fn system_detect(kind: AgentKind) -> Option<(String, bool)> {
    let b = mn_agents::backend::external(kind)?;
    let d = b.detect(&mn_agents::detect::SystemProbe::default());
    Some((b.info().label, d.usable()))
}

/// `mn_history::backup::DEFAULT_EXCLUDES` (kept in step by hand; the daemon
/// does not link mn-history).
const BASELINE_EXCLUDES: &[&str] = &["target", "node_modules", "dist", "build", ".pio", ".cache", "__pycache__", ".venv", ".maker/cache"];

impl Workers for DaemonWorkers<'_> {
    fn list(&self, _: u64) -> Vec<Worker> {
        self.allowed
            .iter()
            .filter_map(|id| {
                let kind = cli_kind(id)?;
                let (label, usable) = (self.detect)(kind)?;
                let mut w = Worker::new(id, &label, WorkerKind::AgentCli, Worker::cli_tier(id), CostClass::Subscription);
                w.privacy = PrivacyClass::Cloud;
                w.usable = usable && !cloud_verdict(&self.settings, &label).is_refuse();
                Some(w)
            })
            .collect()
    }

    fn start(&self, req: &StartReq) -> Result<String, String> {
        let agent: AgentRef = req.worker.parse()?;
        if !self.allowed.iter().any(|a| a == &req.worker) {
            return Err(format!("{} is not allowed to run while the app is closed", req.worker));
        }
        let kind = cli_kind(&req.worker).ok_or_else(|| format!("{}: {NEEDS_APP}", req.worker))?;
        let backend = mn_agents::backend::external(kind).ok_or("no backend")?;
        // The manager asked the user already when its dial says Ask; a refusal
        // here is the constitution's (cloud sending off, surveillance).
        if let mn_assistant::constitution::Verdict::Refuse { why, .. } = cloud_verdict(&self.settings, &backend.info().label) {
            return Err(why);
        }
        let mut rr = RunRequest::new(req.task.clone(), self.root, if req.read_only { RunMode::ReadOnly } else { RunMode::Edit });
        rr.model = agent.model.clone();
        rr.timeout_secs = Some(3600);
        let n = self.runs.lock().unwrap().len() as u32;
        let id = mn_agents::runner::run_id(kind, now_ms(), n);
        let review = mn_agents::runner::ReviewCfg { excludes: BASELINE_EXCLUDES.iter().map(|s| s.to_string()).collect(), lock: None };
        let emit: mn_agents::runner::Emit = Arc::new(|_| {});
        let handle = match &self.exe {
            Some(exe) => {
                let parser = backend.parser(self.root);
                let invocation = match backend.launch(&rr)? {
                    mn_agents::backend::Launch::Process(inv) => inv,
                    _ => return Err(NEEDS_APP.into()),
                };
                mn_agents::runner::start(mn_agents::runner::RunSpec { id: id.clone(), kind, invocation, exe: exe.clone(), timeout: Some(std::time::Duration::from_secs(3600)), review: Some(review) }, parser, emit)?
            }
            None => mn_agents::runner::run(&*backend, &rr, &id, Some(std::time::Duration::from_secs(3600)), Some(review), emit)?.ok_or(NEEDS_APP)?,
        };
        // The app's run history shows it (and its review) when it reopens.
        let mut runs = history::load(self.root);
        history::upsert(&mut runs, AgentRunRecord::new(&id, agent, None, &req.task, now_ms()));
        let _ = lock::with_lock(self.root, "blade-daemon manager", || history::save(self.root, &runs).map_err(|e| e.to_string()));
        self.runs.lock().unwrap().insert(id.clone(), Live::Running(handle));
        Ok(id)
    }

    fn outcome(&self, run_id: &str) -> Option<RunResult> {
        let mut g = self.runs.lock().unwrap();
        let finished = match g.get(run_id) {
            Some(Live::Running(h)) => h.is_finished(),
            Some(Live::Done(r)) => return Some(r.clone()),
            // Started by the app: its record says how it ended.
            None => return history::load(self.root).into_iter().find(|r| r.id == run_id && r.finished_ms.is_some()).map(|r| RunResult { ok: r.status == history::RunStatus::Ok, text: r.summary.text.clone(), error: r.summary.error.as_ref().map(|e| e.1.clone()), cost_usd: r.summary.cost_usd }),
        };
        if !finished {
            return None;
        }
        let Some(Live::Running(h)) = g.remove(run_id) else { return None };
        let out = h.wait();
        let mut runs = history::load(self.root);
        if let Some(rec) = runs.iter_mut().find(|r| r.id == run_id) {
            rec.finish(&out, now_ms());
        }
        let _ = lock::with_lock(self.root, "blade-daemon manager", || history::save(self.root, &runs).map_err(|e| e.to_string()));
        let ok = out.exit_ok && !out.cancelled && !out.timed_out && out.summary.error.is_none();
        let r = RunResult {
            ok,
            text: out.summary.text.clone(),
            error: (!ok).then(|| out.summary.error.as_ref().map(|e| e.1.clone()).unwrap_or_else(|| if out.timed_out { "timed out".into() } else { crate::clip_tail(&out.stderr_tail) })),
            cost_usd: out.summary.cost_usd,
        };
        g.insert(run_id.to_string(), Live::Done(r.clone()));
        Some(r)
    }

    fn busy(&self) -> Option<String> {
        self.runs.lock().unwrap().values().any(|l| matches!(l, Live::Running(h) if !h.is_finished())).then(|| "a run the background service started is still going".to_string())
    }
}

/// What the status view shows about closed-window workers.
pub fn closed_workers_view(inner: &Inner) -> serde_json::Value {
    let allowed = inner.file.lock().unwrap().closed_workers.clone();
    let s = inner.settings();
    serde_json::Value::Array(
        allowed
            .iter()
            .map(|id| match cli_kind(id) {
                Some(k) => {
                    let label = mn_agents::backend::external(k).map(|b| b.info().label).unwrap_or_else(|| id.clone());
                    let v = cloud_verdict(&s, &label);
                    serde_json::json!({ "id": id, "label": label, "ok": !v.is_refuse(), "note": match v { mn_assistant::constitution::Verdict::Refuse { why, .. } => why, _ => String::new() } })
                }
                None => serde_json::json!({ "id": id, "label": id, "ok": false, "note": NEEDS_APP }),
            })
            .collect(),
    )
}

struct DiskPlans<'a> {
    root: &'a Path,
}

impl PlanStore for DiskPlans<'_> {
    fn plans(&self) -> Vec<Plan> {
        let Ok(s) = Store::open(self.root) else { return vec![] };
        s.list().unwrap_or_default().into_iter().filter(|p| p.status == PlanStatus::Active).filter_map(|p| s.load(&p.id).ok()).collect()
    }
    fn apply(&self, id: &str, ops: Vec<Op>) -> Result<(), String> {
        lock::with_lock(self.root, "blade-daemon manager", || {
            let mut s = Store::open(self.root).map_err(|e| e.to_string())?;
            s.apply_all(id, ops, Actor::Ai, chrono::Local::now().naive_local()).map(|_| ()).map_err(|e| e.to_string())
        })
    }
    fn create(&self, _: &mn_manager::proposal::Proposal) -> Result<String, String> {
        Err("new plans are made in the app".into())
    }
    /// The daemon has no privacy policy loaded: treat everything as local only.
    fn local_only(&self, _: &Plan, _: &Step) -> bool {
        true
    }
    fn artifact(&self, path: &str) -> Option<Artifact> {
        let full = crate::edits::resolve(self.root, path).ok()?;
        if std::fs::metadata(&full).ok()?.len() > 256 * 1024 {
            return None;
        }
        Some(Artifact { path: path.to_string(), text: std::fs::read_to_string(full).ok()?, draft: false })
    }
}

struct DiskChecks<'a> {
    root: &'a Path,
}

/// The project's named checks (`.maker/config.json`).
pub fn project_checks(root: &Path) -> Result<Vec<mn_checks::Check>, String> {
    mn_config::load(root).map(|c| c.config.checks).map_err(|e| e.to_string())
}

impl Checks for DiskChecks<'_> {
    fn run_check(&self, id: &str) -> CheckOutcome {
        let checks = match project_checks(self.root) {
            Ok(c) => c,
            Err(e) => return CheckOutcome::Failed { detail: format!("could not read the project's checks: {e}") },
        };
        let Some(check) = checks.into_iter().find(|c| c.id == id) else { return CheckOutcome::Missing };
        let env = mn_pty::env::scrubbed_env();
        match mn_checks::Runner::new().run(self.root, &check, &env, &|_| {}) {
            Ok(r) if r.status == mn_checks::Status::Passed => CheckOutcome::Passed,
            Ok(r) => CheckOutcome::Failed { detail: format!("{} errors, {} warnings{}", r.errors, r.warnings, r.error.map(|e| format!(" ({e})")).unwrap_or_default()) },
            Err(e) => CheckOutcome::Failed { detail: e.to_string() },
        }
    }
    fn file_exists(&self, path: &str) -> bool {
        crate::edits::resolve(self.root, path).map(|p| p.exists()).unwrap_or(false)
    }
    fn file_matches(&self, path: &str, pattern: &str) -> Result<bool, String> {
        let text = std::fs::read_to_string(crate::edits::resolve(self.root, path)?).map_err(|e| e.to_string())?;
        Ok(text.contains(pattern))
    }
}

fn cap(m: mn_manager::Autonomy, dial: Dial) -> mn_manager::Autonomy {
    use mn_manager::Autonomy as A;
    let max = match dial {
        Dial::Advise => A::Advise,
        Dial::Assist => A::Ask,
        Dial::Delegate => A::Act,
    };
    let rank = |a: A| match a {
        A::Advise => 0,
        A::Ask => 1,
        A::Act => 2,
    };
    if rank(m) > rank(max) {
        max
    } else {
        m
    }
}

pub fn state_path(root: &Path) -> PathBuf {
    root.join(".maker").join("ai").join("manager.json")
}

impl ManagerHook for MnManager {
    fn tick(&mut self, cx: &TickContext) -> Vec<Action> {
        if cx.attached {
            return vec![];
        }
        let mut out = vec![];
        for root in &cx.projects {
            let sp = state_path(root);
            if !crate::plans::has_plans(root) || !sp.is_file() {
                continue; // the user never set the manager up for this project
            }
            let Some(mut m) = std::fs::read(&sp).ok().and_then(|b| serde_json::from_slice::<Manager>(&b).ok()) else { continue };
            if !m.settings.enabled && !m.has_work() {
                continue;
            }
            let saved = m.settings.autonomy;
            m.settings.autonomy = cap(saved, cx.autonomy);
            let detect = system_detect;
            let workers = DaemonWorkers { root, allowed: cx.closed_workers.clone(), settings: cx.settings.clone(), runs: self.runs.clone(), detect: &detect, exe: None };
            let actions = m.tick(cx.now_ms, &workers, &DiskPlans { root }, &DiskChecks { root });
            m.settings.autonomy = saved;
            if let Ok(b) = serde_json::to_vec_pretty(&m) {
                let _ = lock::with_lock(root, "blade-daemon manager", || mn_channels::write_private(&sp, &b).map_err(|e| e.to_string()));
            }
            for a in actions {
                let waiting = matches!(a, mn_manager::Action::Waiting { .. } | mn_manager::Action::NeedsApproval { .. } | mn_manager::Action::Proposed { .. });
                out.push(Action::Observe { text: a.line(), waiting });
            }
        }
        out
    }
}

pub fn tick(inner: &Inner) {
    let settings = inner.settings();
    let cx = TickContext { now_ms: now_ms(), projects: inner.projects(), attached: inner.is_attached(), autonomy: settings.autonomy, closed_workers: inner.file.lock().unwrap().closed_workers.clone(), settings };
    let actions = match inner.manager.lock().unwrap().as_mut() {
        Some(m) => m.tick(&cx),
        None => return,
    };
    inner.manager_ticks.fetch_add(1, Ordering::Relaxed);
    for a in actions {
        match a {
            Action::Observe { text, waiting } => {
                let mut seen = inner.manager_seen.lock().unwrap();
                if waiting && seen.contains(&text) {
                    continue;
                }
                seen.insert(text.clone());
                if seen.len() > 500 {
                    seen.clear();
                }
                drop(seen);
                let kind = if waiting { ObsKind::PlanStepWaiting { plan: "manager".into(), step: text } } else { ObsKind::TaskDone { task: format!("manager: {text}"), secs: 0, ok: true } };
                inner.observe(kind, "manager");
            }
            Action::ProposeEdit { project, path, content, append } => {
                if let Err(e) = inner.propose_edit(&project, &path, &content, append, "manager") {
                    inner.observe(ObsKind::TaskDone { task: format!("manager edit refused: {e}"), secs: 0, ok: false }, "manager");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_workflow::Owner;

    #[test]
    fn autonomy_is_capped_by_the_closed_window_dial() {
        use mn_manager::Autonomy as A;
        assert_eq!(cap(A::Act, Dial::Assist), A::Ask);
        assert_eq!(cap(A::Advise, Dial::Delegate), A::Advise);
        assert_eq!(cap(A::Act, Dial::Delegate), A::Act);
    }

    #[test]
    fn ticks_only_when_closed_and_only_set_up_projects_and_starts_nothing() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(d.path()).unwrap();
        let mut plan = Plan::new("Bench supply", chrono::Local::now().date_naive());
        plan.steps.push(Step::new(1, "Write the README", Owner::Ai));
        s.create(&plan, Actor::Human, chrono::Local::now().naive_local()).unwrap();
        let mut hook = MnManager::default();
        let cx = |attached| TickContext { now_ms: 1, projects: vec![d.path().to_path_buf()], attached, autonomy: Dial::Delegate, settings: Default::default(), closed_workers: vec![] };
        assert!(hook.tick(&cx(false)).is_empty(), "no manager.json: not set up");
        let mut m = Manager::default();
        m.settings.enabled = true;
        m.settings.autonomy = mn_manager::Autonomy::Act;
        std::fs::create_dir_all(d.path().join(".maker/ai")).unwrap();
        std::fs::write(state_path(d.path()), serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(hook.tick(&cx(true)).is_empty(), "the app ticks while it is open");
        let _ = hook.tick(&cx(false));
        let after: Manager = serde_json::from_slice(&std::fs::read(state_path(d.path())).unwrap()).unwrap();
        assert!(after.in_flight.is_empty(), "no workers allowed: nothing started");
        assert_eq!(after.settings.autonomy, mn_manager::Autonomy::Act, "the user's dial is kept on disk");
    }

    #[test]
    fn named_checks_run_on_disk_and_missing_ones_say_so() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".maker")).unwrap();
        std::fs::write(
            d.path().join(".maker/config.json"),
            r#"{"name":"t","checks":[{"id":"ok","label":"OK","command":"true"},{"id":"bad","label":"Bad","command":"false"}]}"#,
        )
        .unwrap();
        let c = DiskChecks { root: d.path() };
        assert_eq!(project_checks(d.path()).map(|v| v.len()), Ok(2), "config parsed");
        assert_eq!(c.run_check("ok"), CheckOutcome::Passed);
        assert!(matches!(c.run_check("bad"), CheckOutcome::Failed { .. }));
        assert_eq!(c.run_check("nope"), CheckOutcome::Missing);
    }

    #[test]
    fn cli_workers_follow_the_allow_list_and_the_cloud_setting() {
        use mn_assistant::constitution::Settings;
        let d = tempfile::tempdir().unwrap();
        let detect = |k: AgentKind| Some((format!("{k:?}"), true));
        let runs = Arc::new(Mutex::new(HashMap::new()));
        let mk = |allowed: Vec<String>, cloud: bool| DaemonWorkers { root: d.path(), allowed, settings: Settings { cloud_send_allowed: cloud, ..Settings::default() }, runs: runs.clone(), detect: &detect, exe: None };
        assert!(mk(vec![], true).list(0).is_empty(), "nothing allowed: no workers");
        let w = mk(vec!["claude-code".into(), "model:engine/qwen".into()], true).list(0);
        assert_eq!(w.len(), 1, "pool models need the app");
        assert!(w[0].usable && w[0].privacy == PrivacyClass::Cloud);
        let off = mk(vec!["claude-code".into()], false);
        assert!(!off.list(0)[0].usable, "cloud sending off: not usable");
        let req = StartReq { worker: "claude-code".into(), plan: "p".into(), step: 1, task: "t".into(), read_only: true, thread: None };
        assert!(off.start(&req).unwrap_err().contains("cloud"), "the constitution refuses");
        let other = StartReq { worker: "codex".into(), ..req };
        assert!(mk(vec!["claude-code".into()], true).start(&other).unwrap_err().contains("not allowed"));
    }

    #[cfg(unix)]
    #[test]
    fn a_started_cli_run_is_recorded_and_its_outcome_read_back() {
        use mn_assistant::constitution::Settings;
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("fake-claude");
        // Prints one stream-json result line, like `claude -p --output-format stream-json`.
        std::fs::write(&exe, "#!/bin/sh\ncat >/dev/null\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done it\"}'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let detect = |k: AgentKind| Some((format!("{k:?}"), true));
        let w = DaemonWorkers { root: d.path(), allowed: vec!["claude-code".into()], settings: Settings { cloud_send_allowed: true, ..Settings::default() }, runs: Arc::new(Mutex::new(HashMap::new())), detect: &detect, exe: Some(exe) };
        let req = StartReq { worker: "claude-code".into(), plan: "p".into(), step: 1, task: "[[plan:p#1]]\nSay hi".into(), read_only: true, thread: None };
        let id = w.start(&req).unwrap();
        assert_eq!(history::load(d.path()).iter().filter(|r| r.id == id).count(), 1, "in the app's run history");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let r = loop {
            if let Some(r) = w.outcome(&id) {
                break r;
            }
            assert!(std::time::Instant::now() < deadline, "the run ends");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(r.ok, "{r:?}");
        assert_eq!(r.text, "done it");
        assert!(history::load(d.path()).iter().any(|x| x.id == id && x.finished_ms.is_some()));
        assert_eq!(w.outcome(&id), Some(r), "kept for the next tick");
    }
}
