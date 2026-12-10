//! Test doubles: a [`ScriptedModel`] that replays canned replies (including
//! typical small-model failures), [`FakeTools`] with an in-memory project
//! that behaves like the app's tools, and a deterministic [`StepClock`].

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::kernel::Clock;
use crate::model::{Escalator, Model, StepReply, StepRequest, Tier};
use crate::objective::{Inputs, ObjectiveId};
use crate::recipes::Job;
use crate::rubric::TaskKind;
use crate::tools::{ToolBrief, ToolOutcome, Tools};

/// Replays canned replies. Each reply can be bound to an objective (served
/// to the first request for it) or to any request; unmatched requests get the
/// fallback or an error.
#[derive(Default)]
pub struct ScriptedModel {
    script: Mutex<VecDeque<(Option<ObjectiveId>, String)>>,
    fallback: Option<String>,
    pub requests: Mutex<Vec<StepRequest>>,
}

impl ScriptedModel {
    pub fn new() -> Self {
        ScriptedModel::default()
    }
    /// Next reply for a request working on `obj`.
    pub fn then(self, obj: ObjectiveId, text: impl Into<String>) -> Self {
        self.script.lock().expect("lock").push_back((Some(obj), text.into()));
        self
    }
    /// Next reply for any request.
    pub fn then_any(self, text: impl Into<String>) -> Self {
        self.script.lock().expect("lock").push_back((None, text.into()));
        self
    }
    pub fn fallback(mut self, text: impl Into<String>) -> Self {
        self.fallback = Some(text.into());
        self
    }
    pub fn calls(&self) -> usize {
        self.requests.lock().expect("lock").len()
    }
    pub fn remaining(&self) -> usize {
        self.script.lock().expect("lock").len()
    }
    pub fn objectives(&self) -> Vec<ObjectiveId> {
        self.requests.lock().expect("lock").iter().map(|r| r.objective).collect()
    }
}

impl Model for ScriptedModel {
    fn complete(&self, req: StepRequest) -> Result<StepReply, String> {
        let obj = req.objective;
        self.requests.lock().expect("lock").push(req);
        let mut s = self.script.lock().expect("lock");
        if let Some(i) = s.iter().position(|(o, _)| o.is_none_or(|o| o == obj)) {
            let (_, t) = s.remove(i).expect("index valid");
            return Ok(StepReply::text(t));
        }
        self.fallback.clone().map(StepReply::text).ok_or_else(|| format!("script exhausted at {obj:?}"))
    }
}

/// A model whose reply is computed from the request: simulates a model that
/// reacts to feedback and corrections (used by the benchmark).
pub struct FnModel<F: Fn(&StepRequest) -> String>(pub F);

impl<F: Fn(&StepRequest) -> String> Model for FnModel<F> {
    fn complete(&self, req: StepRequest) -> Result<StepReply, String> {
        Ok(StepReply::text((self.0)(&req)))
    }
}

/// An escalation target that is itself scripted.
pub struct ScriptedEscalator(pub ScriptedModel);

impl Escalator for ScriptedEscalator {
    fn complete(&self, _tier: Tier, req: StepRequest, _why: &str) -> Result<StepReply, String> {
        self.0.complete(req)
    }
}

/// An escalation target backed by any [`Model`] that records the tier, the
/// reason and the request of every call (the paid tier in tests and the
/// benchmark).
pub struct ModelEscalator<M: Model> {
    pub model: M,
    pub log: Mutex<Vec<(Tier, String, StepRequest)>>,
}

impl<M: Model> ModelEscalator<M> {
    pub fn new(model: M) -> Self {
        ModelEscalator { model, log: Mutex::new(Vec::new()) }
    }
    pub fn calls(&self) -> usize {
        self.log.lock().expect("lock").len()
    }
    pub fn requests(&self) -> Vec<StepRequest> {
        self.log.lock().expect("lock").iter().map(|(_, _, r)| r.clone()).collect()
    }
    pub fn tiers_and_reasons(&self) -> Vec<(Tier, String)> {
        self.log.lock().expect("lock").iter().map(|(t, w, _)| (*t, w.clone())).collect()
    }
}

impl<M: Model> Escalator for ModelEscalator<M> {
    fn complete(&self, tier: Tier, req: StepRequest, why: &str) -> Result<StepReply, String> {
        self.log.lock().expect("lock").push((tier, why.to_string(), req.clone()));
        self.model.complete(req)
    }
}

/// Typical small-model failures, for scripts.
pub mod faults {
    /// Valid JSON broken the way small models break it (unclosed, prose around).
    pub fn malformed_json() -> String {
        "Sure! Here is the answer: {criterion: none, problem: 'nothing".to_string()
    }
    /// An answer that repeats itself.
    pub fn degenerate(line: &str) -> String {
        format!("{line}\n").repeat(10)
    }
}

pub type Handler = Box<dyn Fn(&mut BTreeMap<String, String>, &Value) -> ToolOutcome + Send + Sync>;

/// In-memory project with app-like tools.
#[derive(Default)]
pub struct FakeTools {
    pub files: Mutex<BTreeMap<String, String>>,
    handlers: BTreeMap<String, (bool, Handler)>,
    pub log: Mutex<Vec<(String, Value)>>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

impl FakeTools {
    pub fn new() -> Self {
        FakeTools::default()
    }

    /// `read_file_lines`, `write_file`, `edit_file`, `search_project` over `files`.
    pub fn project(files: &[(&str, &str)]) -> Self {
        let t = FakeTools::new();
        {
            let mut f = t.files.lock().expect("lock");
            for (p, c) in files {
                f.insert(p.to_string(), c.to_string());
            }
        }
        t.with("read_file_lines", true, |files, a| {
            let path = s(a, "path");
            let Some(text) = files.get(&path) else { return ToolOutcome::err(format!("no such file: {path}")) };
            let lines: Vec<&str> = text.lines().collect();
            let total = lines.len();
            let start = a.get("start").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
            let end = a.get("end").and_then(Value::as_u64).map(|e| e as usize).unwrap_or(start + 199).min(total).min(start + 399);
            if start > total.max(1) {
                return ToolOutcome::err(format!("start {start} is past the end; {path} has {total} lines"));
            }
            let body: String = lines.iter().enumerate().skip(start - 1).take(end + 1 - start).map(|(i, l)| format!("{:>4}| {l}\n", i + 1)).collect();
            let mut out = json!({"path": path, "start": start, "end": end, "total_lines": total, "text": body});
            if end < total {
                out["next_start"] = json!(end + 1);
            }
            ToolOutcome::ok(out.to_string())
        })
        .with("write_file", false, |files, a| {
            let path = s(a, "path");
            files.insert(path.clone(), s(a, "content"));
            ToolOutcome::ok(format!("wrote {path}")).changed(path)
        })
        .with("edit_file", false, |files, a| {
            let path = s(a, "path");
            let Some(text) = files.get(&path).cloned() else { return ToolOutcome::err(format!("no such file: {path}")) };
            let old = s(a, "old_text");
            match text.matches(old.as_str()).count() {
                1 => {
                    files.insert(path.clone(), text.replacen(&old, &s(a, "new_text"), 1));
                    ToolOutcome::ok(format!("edited {path}")).changed(path)
                }
                0 => ToolOutcome::err("old_text not found"),
                n => ToolOutcome::err(format!("old_text matches {n} places")),
            }
        })
        .with("search_project", true, |files, a| {
            let q = s(a, "query").to_lowercase();
            let mut m = Vec::new();
            for (p, text) in files.iter() {
                for (i, l) in text.lines().enumerate() {
                    if l.to_lowercase().contains(&q) {
                        m.push(json!({"file": p, "line": i + 1, "snippet": l.trim()}));
                    }
                }
            }
            ToolOutcome::ok(json!({"matches": m}).to_string())
        })
    }

    pub fn with(mut self, name: &str, read_only: bool, h: impl Fn(&mut BTreeMap<String, String>, &Value) -> ToolOutcome + Send + Sync + 'static) -> Self {
        self.handlers.insert(name.to_string(), (read_only, Box::new(h)));
        self
    }

    /// The app's `calc` (op=eval), backed by the built-in calculator.
    pub fn with_calc(self) -> Self {
        self.with("calc", true, |_, a| match crate::util::calc_value(&s(a, "expr")) {
            Some(v) => ToolOutcome::ok(json!({"op": "eval", "expr": s(a, "expr"), "result": v}).to_string()),
            None => ToolOutcome::err("cannot evaluate"),
        })
    }

    /// The app's `list_project_files` (`glob` → `files`).
    pub fn with_list(self) -> Self {
        self.with("list_project_files", true, |files, a| {
            let glob = s(a, "glob");
            let out: Vec<&String> = files.keys().filter(|p| crate::sweep::glob_match(&glob, p)).collect();
            ToolOutcome::ok(json!({"files": out, "truncated": false}).to_string())
        })
    }

    pub fn without(mut self, name: &str) -> Self {
        self.handlers.remove(name);
        self
    }

    pub fn get(&self, path: &str) -> Option<String> {
        self.files.lock().expect("lock").get(path).cloned()
    }

    pub fn calls(&self, name: &str) -> usize {
        self.log.lock().expect("lock").iter().filter(|(n, _)| n == name).count()
    }
}

impl Tools for FakeTools {
    fn list(&self) -> Vec<ToolBrief> {
        self.handlers.iter().map(|(n, (ro, _))| ToolBrief::new(n.clone(), *ro)).collect()
    }
    fn call(&self, name: &str, args: &Value) -> ToolOutcome {
        self.log.lock().expect("lock").push((name.to_string(), args.clone()));
        match self.handlers.get(name) {
            Some((_, h)) => h(&mut self.files.lock().expect("lock"), args),
            None => ToolOutcome::err(format!("unknown tool {name}")),
        }
    }
}

/// Advances a fixed number of milliseconds per reading.
pub struct StepClock {
    now: AtomicU64,
    step: u64,
}

impl StepClock {
    pub fn new(step_ms: u64) -> Self {
        StepClock { now: AtomicU64::new(0), step: step_ms }
    }
}

impl Clock for StepClock {
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(self.step, Ordering::SeqCst)
    }
}

/// One job per recipe, for table tests.
pub fn sample_jobs() -> Vec<Job> {
    vec![
        Job::Answer { question: "What is 2+2?".into(), task: TaskKind::Math },
        Job::Solve { objective: ObjectiveId::PickOption, task: TaskKind::General, inputs: Inputs::new().with("goal", "x").with("options", "a\nb") },
        Job::FixBuildError { check: "build".into() },
        Job::ImplementSmallFeature { request: "add a button".into(), check: Some("build".into()), files: vec!["src/main.cpp".into()] },
        Job::AnswerFromProject { question: "Which pin is the LED on?".into() },
        Job::CadChange { path: "box.scad".into(), request: "make it wider".into() },
        Job::ResearchWeb { question: "ESP32-C3 cores".into() },
        Job::WriteNote { topic: "build log for the gripper".into(), path: None },
        Job::PlanProject { goal: "servo gripper".into(), today: "2026-11-19".into() },
        crate::sweep::Pipeline::local(crate::sweep::Scope::new(&["src/**"]).checks(&["build"])).job(),
    ]
}
