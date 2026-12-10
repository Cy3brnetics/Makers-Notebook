//! Reading and (under the project lock) changing plans in
//! `<project>/.maker/plans.db`. A project without a plan database is
//! skipped: the daemon never creates one.

use crate::heartbeat::DoingStep;
use crate::lock;
use chrono::{Local, NaiveDateTime, TimeZone};
use mn_workflow::{Actor, Op, Owner, PlanStatus, State, StateArg, Store};
use std::path::{Path, PathBuf};

pub fn has_plans(project: &Path) -> bool {
    project.join(".maker").join("plans.db").is_file()
}

fn open(project: &Path) -> Option<Store> {
    has_plans(project).then(|| Store::open(project).ok()).flatten()
}

fn local_ms(t: NaiveDateTime) -> u64 {
    Local.from_local_datetime(&t).earliest().map(|d| d.timestamp_millis().max(0) as u64).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepLine {
    pub project: PathBuf,
    pub plan: String,
    pub goal: String,
    pub n: u32,
    pub title: String,
    pub who: Owner,
    pub state: String,
    pub reason: Option<String>,
}

/// Steps in progress, with when they entered "doing" (from the change log).
pub fn doing(projects: &[PathBuf]) -> Vec<DoingStep> {
    let mut out = vec![];
    for p in projects {
        let Some(store) = open(p) else { continue };
        for s in store.list().unwrap_or_default().into_iter().filter(|s| s.status == PlanStatus::Active) {
            let Ok(plan) = store.load(&s.id) else { continue };
            let hist = store.history(&s.id, 0).unwrap_or_default();
            for st in plan.steps.iter().filter(|st| st.state == State::Doing) {
                let since = hist
                    .iter()
                    .rev()
                    .filter(|c| !c.undone)
                    .find(|c| c.op["op"] == "set_state" && c.op["n"] == st.n && c.op["state"] == "doing")
                    .or_else(|| hist.first())
                    .map(|c| local_ms(c.at))
                    .unwrap_or(0);
                out.push(DoingStep { project: p.to_string_lossy().into(), plan: s.id.clone(), n: st.n, title: st.title.clone(), since_ms: since });
            }
        }
    }
    out
}

/// Every unfinished step of active plans, most recently updated plan first.
pub fn open_steps(projects: &[PathBuf]) -> Vec<StepLine> {
    let mut plans = vec![];
    for p in projects {
        let Some(store) = open(p) else { continue };
        for s in store.list().unwrap_or_default().into_iter().filter(|s| s.status == PlanStatus::Active) {
            if let Ok(plan) = store.load(&s.id) {
                plans.push((s.updated_at.clone().unwrap_or_default(), p.clone(), plan));
            }
        }
    }
    plans.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = vec![];
    for (_, p, plan) in plans {
        for st in &plan.steps {
            let reason = match &st.state {
                State::Blocked { reason } => Some(reason.clone()),
                State::Done | State::Skipped => continue,
                _ => None,
            };
            out.push(StepLine { project: p.clone(), plan: plan.id.clone(), goal: plan.goal.clone(), n: st.n, title: st.title.clone(), who: st.who, state: st.state.name().to_string(), reason });
        }
    }
    out
}

/// The plan "start step <n>" applies to: the most recently updated active plan.
pub fn current_plan(projects: &[PathBuf]) -> Option<(PathBuf, String, String)> {
    let mut best: Option<(String, PathBuf, String, String)> = None;
    for p in projects {
        let Some(store) = open(p) else { continue };
        for s in store.list().unwrap_or_default().into_iter().filter(|s| s.status == PlanStatus::Active) {
            let u = s.updated_at.clone().unwrap_or_default();
            if best.as_ref().is_none_or(|b| u > b.0) {
                best = Some((u, p.clone(), s.id.clone(), s.goal.clone()));
            }
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

pub fn describe_start(projects: &[PathBuf], n: u32) -> Result<String, String> {
    let (p, id, goal) = current_plan(projects).ok_or("There is no active plan.")?;
    let store = open(&p).ok_or("The plan could not be opened.")?;
    let plan = store.load(&id).map_err(|e| e.to_string())?;
    let st = plan.step(n).ok_or_else(|| format!("Plan {id} has no step {n}."))?;
    if matches!(st.state, State::Done | State::Skipped) {
        return Err(format!("Step {n} is already finished."));
    }
    Ok(format!("Start step {n} of {} (\"{}\").", if goal.is_empty() { id } else { goal }, st.title))
}

/// Set step `n` of the current plan to "doing", holding the project lock.
pub fn start_step(projects: &[PathBuf], n: u32, holder: &str) -> Result<String, String> {
    let (p, id, _) = current_plan(projects).ok_or("There is no active plan.")?;
    lock::with_lock(&p, holder, || {
        let mut store = Store::open(&p).map_err(|e| e.to_string())?;
        store.apply(&id, Op::SetState { n, state: StateArg::Doing, reason: None, result: None }, Actor::Human, Local::now().naive_local()).map_err(|e| e.to_string())?;
        Ok(format!("Step {n} of {id} is now in progress."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_workflow::{Plan, Step};

    fn project_with_plan() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(d.path()).unwrap();
        let plan = Plan { id: "bench".into(), title: "Bench".into(), goal: "Bench supply".into(), steps: vec![Step::new(1, "Draw schematic", Owner::Ai), Step::new(2, "Solder board", Owner::Human)], ..Default::default() };
        s.create(&plan, Actor::Human, Local::now().naive_local()).unwrap();
        d
    }

    #[test]
    fn start_step_takes_the_lock_and_shows_up_as_doing() {
        let d = project_with_plan();
        let ps = vec![d.path().to_path_buf()];
        assert!(describe_start(&ps, 2).unwrap().contains("Solder board"));
        assert!(describe_start(&ps, 9).is_err());
        // while the app holds the lock, the daemon waits and then gives up
        let held = lock::ProjectLock::try_acquire(d.path(), "app").unwrap().unwrap();
        let t = std::time::Instant::now();
        let r = std::thread::spawn({
            let ps = ps.clone();
            move || start_step(&ps, 2, "daemon")
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(held);
        assert!(r.join().unwrap().is_ok());
        assert!(t.elapsed().as_millis() >= 200, "it waited for the app");
        let doing = doing(&ps);
        assert_eq!(doing.len(), 1);
        assert_eq!(doing[0].n, 2);
        assert!(doing[0].since_ms > 0);
        assert_eq!(open_steps(&ps).len(), 2);
    }

    #[test]
    fn projects_without_plans_are_skipped_and_not_created() {
        let d = tempfile::tempdir().unwrap();
        assert!(open_steps(&[d.path().to_path_buf()]).is_empty());
        assert!(!d.path().join(".maker").exists());
    }
}
