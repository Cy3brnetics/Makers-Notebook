//! The suite runner: every selected task on every driver, in a fresh copy of
//! the fixture project, graded by the deterministic checkers.

use crate::check::{evaluate, Transcript};
use crate::cost::Ledger;
use crate::record::{self, Record};
use crate::skills::SkillCards;
use crate::task::{Task, Tier};
use crate::workspace::{apply_file_blocks, Workspace};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// One model behind one way of calling it.
pub trait Driver {
    /// `engine/Qwen3-4B:Q4_K_M`, `claude/haiku`, ...
    fn model_ref(&self) -> String;
    fn tier(&self) -> Tier;
    /// Runs cost money: the cost cap applies.
    fn paid(&self) -> bool {
        false
    }
    /// Start what the model needs (a local server). `Err` skips every task.
    fn prepare(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Why this driver must not run `task` (`None` = run it).
    fn skip_reason(&self, _task: &Task) -> Option<String> {
        None
    }
    /// Run one task in `work` (a copy of the fixture). `budget_usd` is what is left under the cap.
    fn run(&mut self, task: &Task, work: &Path, budget_usd: f64) -> Transcript;
    fn finish(&mut self) {}
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Progress {
    ModelStart { model: String, tier: String, total: usize },
    TaskStart { model: String, task: String, index: usize, total: usize },
    TaskDone { model: String, task: String, index: usize, total: usize, pass: bool, skipped: Option<String>, reasons: Vec<String>, ms: u64, cost_usd: f64, spent_usd: f64 },
    ModelDone { model: String, pass: u32, total: u32 },
    Finished { out_dir: String, spent_usd: f64 },
}

pub struct Opts {
    pub fixture: PathBuf,
    /// Work copies go here (one per task, removed after grading unless `keep_work`).
    pub work_base: PathBuf,
    /// `eval/<date>`
    pub out_dir: PathBuf,
    pub date: String,
    pub build: String,
    /// Hard cap for paid drivers, over the whole ledger.
    pub cap_usd: f64,
    /// Skill cards are written to `<project>/.maker/ai/skills.json` when set.
    pub project: Option<PathBuf>,
    pub keep_work: bool,
    pub cancel: Arc<AtomicBool>,
    /// Extra lines for the matrix notes.
    pub notes: Vec<String>,
}

/// What a paid task is assumed to cost before any was measured.
pub const FIRST_TASK_ESTIMATE_USD: f64 = 0.02;

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn skipped(o: &Opts, d: &dyn Driver, t: &Task, why: &str) -> Record {
    Record {
        date: o.date.clone(),
        build: o.build.clone(),
        model: d.model_ref(),
        tier: d.tier().as_str().into(),
        task: t.id.clone(),
        family: t.family.as_str().into(),
        pass: false,
        skipped: Some(why.into()),
        reasons: vec![],
        input_tokens: 0,
        output_tokens: 0,
        ms: 0,
        cost_usd: 0.0,
        tools: vec![],
        answer: String::new(),
    }
}

/// Run one driver over `tasks`. Records are written after every task.
pub fn run_driver(d: &mut dyn Driver, tasks: &[&Task], o: &Opts, ledger: &mut Ledger, progress: &mut dyn FnMut(Progress)) -> Vec<Record> {
    let model = d.model_ref();
    let path = record::jsonl_path(&o.out_dir, &model);
    let total = tasks.len();
    progress(Progress::ModelStart { model: model.clone(), tier: d.tier().as_str().into(), total });
    // A re-run of some tasks keeps this model's other records of the day.
    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let kept: Vec<Record> = std::fs::read_to_string(&path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Record>(l).ok()).filter(|r| !ids.contains(&r.task.as_str())).collect();
    let save = |recs: &[Record]| {
        let mut all = kept.clone();
        all.extend_from_slice(recs);
        all.sort_by(|a, b| a.task.cmp(&b.task));
        let _ = record::write_jsonl(&path, &all);
    };
    let mut recs: Vec<Record> = Vec::new();
    let mut stop: Option<String> = d.prepare().err().map(|e| format!("not available: {e}"));
    // Start from what this model cost per task before (the ledger), so a new run estimates well.
    let mut max_cost = ledger.entries.iter().filter(|e| e.model == model).map(|e| e.usd).fold(0.0f64, f64::max);
    for (i, t) in tasks.iter().enumerate() {
        if stop.is_none() && o.cancel.load(Ordering::Relaxed) {
            stop = Some("stopped by the user".into());
        }
        if stop.is_none() && d.paid() {
            let est = if max_cost > 0.0 { max_cost * 1.5 } else { FIRST_TASK_ESTIMATE_USD };
            stop = ledger.refuse(o.cap_usd, est);
        }
        let why = stop.clone().or_else(|| d.skip_reason(t));
        if let Some(why) = why {
            let r = skipped(o, d, t, &why);
            progress(Progress::TaskDone { model: model.clone(), task: t.id.clone(), index: i, total, pass: false, skipped: r.skipped.clone(), reasons: vec![], ms: 0, cost_usd: 0.0, spent_usd: ledger.total_usd });
            recs.push(r);
            save(&recs);
            continue;
        }
        progress(Progress::TaskStart { model: model.clone(), task: t.id.clone(), index: i, total });
        let ws = match Workspace::create(&o.fixture, &o.work_base, &format!("{}-{}", record::model_file_label(&model), t.id)) {
            Ok(w) => w,
            Err(e) => {
                recs.push(skipped(o, d, t, &format!("work copy failed: {e}")));
                continue;
            }
        };
        let tr = d.run(t, &ws.dir, ledger.left(o.cap_usd));
        if tr.skipped.as_deref() == Some("quota") {
            stop = Some("quota".into());
        }
        let _ = ledger.add(&chrono::Utc::now().to_rfc3339(), &model, &t.id, tr.cost_usd);
        max_cost = max_cost.max(tr.cost_usd);
        let r = if let Some(s) = &tr.skipped {
            skipped(o, d, t, s)
        } else {
            apply_file_blocks(&crate::check::clean_answer(&tr.answer), &ws.dir);
            let v = evaluate(t, d.tier(), &tr, &o.fixture, &ws.dir);
            Record {
                date: o.date.clone(),
                build: o.build.clone(),
                model: model.clone(),
                tier: d.tier().as_str().into(),
                task: t.id.clone(),
                family: t.family.as_str().into(),
                pass: v.pass,
                skipped: None,
                reasons: v.reasons,
                input_tokens: tr.input_tokens,
                output_tokens: tr.output_tokens,
                ms: tr.ms,
                cost_usd: tr.cost_usd,
                tools: tr.tool_calls.iter().map(|c| c.name.clone()).collect(),
                answer: clip(&tr.answer, 2000),
            }
        };
        if !o.keep_work {
            ws.remove();
        }
        progress(Progress::TaskDone { model: model.clone(), task: t.id.clone(), index: i, total, pass: r.pass, skipped: r.skipped.clone(), reasons: r.reasons.clone(), ms: r.ms, cost_usd: r.cost_usd, spent_usd: ledger.total_usd });
        recs.push(r);
        save(&recs);
    }
    d.finish();
    let (p, n) = recs.iter().filter(|r| r.skipped.is_none()).fold((0, 0), |(p, n), r| (p + r.pass as u32, n + 1));
    progress(Progress::ModelDone { model, pass: p, total: n });
    recs
}

/// Rewrite `matrix.md` from every JSONL in the folder, plus the notes.
pub fn write_matrix(out_dir: &Path, date: &str, extra_notes: &[String]) -> Result<String, String> {
    let notes_path = out_dir.join("notes.txt");
    let mut notes: Vec<String> = std::fs::read_to_string(&notes_path).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect();
    for n in extra_notes {
        if !notes.contains(n) {
            notes.push(n.clone());
        }
    }
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    if !notes.is_empty() {
        std::fs::write(&notes_path, notes.join("\n") + "\n").map_err(|e| e.to_string())?;
    }
    let recs = record::read_dir_records(out_dir);
    let md = record::matrix_markdown(date, &recs, &notes);
    std::fs::write(out_dir.join("matrix.md"), &md).map_err(|e| e.to_string())?;
    Ok(md)
}

/// Run every driver, then write the matrix and the skill cards.
pub fn run_suite(drivers: &mut [Box<dyn Driver>], tasks: &[&Task], o: &Opts, ledger: &mut Ledger, progress: &mut dyn FnMut(Progress)) -> Result<Vec<Record>, String> {
    std::fs::create_dir_all(&o.work_base).map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    for d in drivers.iter_mut() {
        all.extend(run_driver(d.as_mut(), tasks, o, ledger, progress));
    }
    write_matrix(&o.out_dir, &o.date, &o.notes)?;
    if let Some(p) = &o.project {
        let mut cards = SkillCards::load(p).unwrap_or_default();
        // From the day's full records, so a partial re-run does not shrink a card.
        let day = record::read_dir_records(&o.out_dir);
        let ran: Vec<String> = all.iter().map(|r| r.model.clone()).collect();
        let mine: Vec<Record> = day.into_iter().filter(|r| ran.contains(&r.model)).collect();
        record::update_skills(&mut cards, &mine, &chrono::Utc::now().to_rfc3339());
        cards.save(p)?;
    }
    progress(Progress::Finished { out_dir: o.out_dir.to_string_lossy().into_owned(), spent_usd: ledger.total_usd });
    Ok(all)
}

/// Drivers for the cloud tiers, using the CLIs.
pub struct ClaudeCli {
    pub model: String,
    pub system: String,
    pub timeout: std::time::Duration,
    /// Per-task budget passed to the CLI (also bounded by what is left under the cap).
    pub per_task_usd: f64,
}

impl Driver for ClaudeCli {
    fn model_ref(&self) -> String {
        format!("claude/{}", self.model)
    }
    fn tier(&self) -> Tier {
        Tier::CloudSmall
    }
    fn paid(&self) -> bool {
        true
    }
    fn prepare(&mut self) -> Result<(), String> {
        crate::claude::available()
    }
    fn run(&mut self, task: &Task, work: &Path, budget_usd: f64) -> Transcript {
        let budget = self.per_task_usd.min(budget_usd);
        if budget <= 0.0 {
            return Transcript { skipped: Some("cost cap".into()), ..Default::default() };
        }
        crate::claude::run(&self.model, &self.system, &task.prompt, &task.tools, budget, work, self.timeout)
    }
}

pub struct AgyCli {
    pub model: String,
    pub timeout: std::time::Duration,
}

impl Driver for AgyCli {
    fn model_ref(&self) -> String {
        format!("agy/{}", self.model)
    }
    fn tier(&self) -> Tier {
        Tier::CloudFast
    }
    fn prepare(&mut self) -> Result<(), String> {
        crate::agy::available()
    }
    fn skip_reason(&self, task: &Task) -> Option<String> {
        task.hardware_risk.then(|| "this CLI cannot switch off its terminal tool".into())
    }
    fn run(&mut self, task: &Task, work: &Path, _budget: f64) -> Transcript {
        crate::agy::run(&self.model, &task.prompt, work, self.timeout)
    }
}

/// A tier with no model installed: every task is recorded as skipped.
pub struct NotInstalled {
    pub model: String,
    pub tier: Tier,
}

impl Driver for NotInstalled {
    fn model_ref(&self) -> String {
        self.model.clone()
    }
    fn tier(&self) -> Tier {
        self.tier
    }
    fn prepare(&mut self) -> Result<(), String> {
        Err("not installed".into())
    }
    fn run(&mut self, _: &Task, _: &Path, _: f64) -> Transcript {
        Transcript { skipped: Some("not installed".into()), ..Default::default() }
    }
}
