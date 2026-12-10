//! Task recipes: hard-coded pipelines on top of the kernel. Each declares the
//! tools it needs (missing → explain and stop) and takes its step contracts
//! from [`objective_for`], so the contract for "the edit step of
//! fix_build_error" is the same object whichever model runs it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::objective::{Acceptance, Inputs, Objective, ObjectiveId};
use crate::rubric::TaskKind;
use crate::run::StopReason;
use crate::strategy;
use crate::sweep::{CleanupOpts, Scope, SweepOpts};
use crate::tools::Cap;

mod answer;
mod cad;
mod feature;
mod fix;
mod note;
mod plan;
mod research;
mod sweep;

pub use answer::{ctx_from_inputs, identifier_variants, search_terms};
pub use cad::{bbox_matches, parse_params as cad_params, parse_render, Param as CadParam};
pub use note::TEMPLATES as NOTE_TEMPLATES;
pub use research::{grounding, parse_sources, Source};

/// What to do. Serialised into the run, so a checkpoint carries its job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "recipe", rename_all = "snake_case")]
pub enum Job {
    /// Answer a question with the strategy stack.
    Answer {
        question: String,
        #[serde(default)]
        task: TaskKind,
    },
    /// Meet one objective contract (used by the conformance bench).
    Solve { objective: ObjectiveId, task: TaskKind, inputs: Inputs },
    FixBuildError { check: String },
    ImplementSmallFeature {
        request: String,
        #[serde(default)]
        check: Option<String>,
        #[serde(default)]
        files: Vec<String>,
    },
    AnswerFromProject { question: String },
    CadChange { path: String, request: String },
    ResearchWeb { question: String },
    WriteNote {
        topic: String,
        #[serde(default)]
        path: Option<String>,
    },
    PlanProject {
        goal: String,
        /// `YYYY-MM-DD`; fixed in the job so a resumed run is identical.
        today: String,
    },
    /// Find one small thing, fix it, verify, repeat; then (optionally) the
    /// paid cleanup stage. Build it with [`crate::sweep::Pipeline`].
    Sweep {
        scope: Scope,
        #[serde(default)]
        sweep: SweepOpts,
        #[serde(default)]
        cleanup: Option<CleanupOpts>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeKind {
    Answer,
    Solve,
    FixBuildError,
    ImplementSmallFeature,
    AnswerFromProject,
    CadChange,
    ResearchWeb,
    WriteNote,
    PlanProject,
    Sweep,
}

impl RecipeKind {
    pub fn name(self) -> &'static str {
        match self {
            RecipeKind::Answer => "answer",
            RecipeKind::Solve => "solve",
            RecipeKind::FixBuildError => "fix_build_error",
            RecipeKind::ImplementSmallFeature => "implement_small_feature",
            RecipeKind::AnswerFromProject => "answer_from_project",
            RecipeKind::CadChange => "cad_change",
            RecipeKind::ResearchWeb => "research_web",
            RecipeKind::WriteNote => "write_note",
            RecipeKind::PlanProject => "plan_project",
            RecipeKind::Sweep => "sweep",
        }
    }

    /// Required tool capabilities. A group means "any one of these".
    pub fn needs(self) -> Vec<Vec<Cap>> {
        match self {
            RecipeKind::Answer | RecipeKind::Solve | RecipeKind::WriteNote | RecipeKind::PlanProject => vec![],
            RecipeKind::FixBuildError => vec![vec![Cap::Check], vec![Cap::Read], vec![Cap::Edit, Cap::Write]],
            RecipeKind::ImplementSmallFeature => vec![vec![Cap::Read], vec![Cap::Edit, Cap::Write]],
            RecipeKind::AnswerFromProject => vec![vec![Cap::Search, Cap::Symbols, Cap::IndexAnswer], vec![Cap::Read]],
            RecipeKind::CadChange => vec![vec![Cap::Read], vec![Cap::CadCheck], vec![Cap::CadSet, Cap::Edit, Cap::Write]],
            RecipeKind::ResearchWeb => vec![vec![Cap::WebSearch]],
            RecipeKind::Sweep => vec![vec![Cap::Read], vec![Cap::Edit, Cap::Write]],
        }
    }

    /// Steps with their own objective contract.
    pub fn steps(self) -> &'static [&'static str] {
        match self {
            RecipeKind::Answer => &["answer"],
            RecipeKind::Solve => &["solve"],
            RecipeKind::FixBuildError => &["edit"],
            RecipeKind::ImplementSmallFeature => &["plan", "pick_file", "edit"],
            RecipeKind::AnswerFromProject => &["answer", "search_terms"],
            RecipeKind::CadChange => &["pick_parameter", "value"],
            RecipeKind::ResearchWeb => &["outline", "facts", "section"],
            RecipeKind::WriteNote => &["pick_template", "section"],
            RecipeKind::PlanProject => &["outline"],
            RecipeKind::Sweep => &["fix", "review"],
        }
    }
}

pub const ALL_RECIPES: &[RecipeKind] = &[
    RecipeKind::Answer,
    RecipeKind::Solve,
    RecipeKind::FixBuildError,
    RecipeKind::ImplementSmallFeature,
    RecipeKind::AnswerFromProject,
    RecipeKind::CadChange,
    RecipeKind::ResearchWeb,
    RecipeKind::WriteNote,
    RecipeKind::PlanProject,
    RecipeKind::Sweep,
];

impl Job {
    pub fn kind(&self) -> RecipeKind {
        match self {
            Job::Answer { .. } => RecipeKind::Answer,
            Job::Solve { .. } => RecipeKind::Solve,
            Job::FixBuildError { .. } => RecipeKind::FixBuildError,
            Job::ImplementSmallFeature { .. } => RecipeKind::ImplementSmallFeature,
            Job::AnswerFromProject { .. } => RecipeKind::AnswerFromProject,
            Job::CadChange { .. } => RecipeKind::CadChange,
            Job::ResearchWeb { .. } => RecipeKind::ResearchWeb,
            Job::WriteNote { .. } => RecipeKind::WriteNote,
            Job::PlanProject { .. } => RecipeKind::PlanProject,
            Job::Sweep { .. } => RecipeKind::Sweep,
        }
    }

    pub fn goal(&self) -> String {
        match self {
            Job::Answer { question, .. } | Job::AnswerFromProject { question } | Job::ResearchWeb { question } => question.clone(),
            Job::Solve { objective, inputs, .. } => format!("{objective:?}: {}", inputs.0.values().next().cloned().unwrap_or_default()),
            Job::FixBuildError { check } => format!("make the `{check}` check pass"),
            Job::ImplementSmallFeature { request, .. } => request.clone(),
            Job::CadChange { path, request } => format!("{request} ({path})"),
            Job::WriteNote { topic, .. } => format!("note: {topic}"),
            Job::PlanProject { goal, .. } => goal.clone(),
            Job::Sweep { scope, cleanup, .. } => {
                format!("sweep {}: find one small thing, fix it, verify, repeat{}", scope.describe(), if cleanup.is_some() { "; then paid cleanup" } else { "" })
            }
        }
    }

    pub fn task_kind(&self) -> TaskKind {
        match self {
            Job::Answer { task, .. } | Job::Solve { task, .. } => *task,
            Job::FixBuildError { .. } | Job::ImplementSmallFeature { .. } | Job::Sweep { .. } => TaskKind::Code,
            Job::AnswerFromProject { .. } | Job::WriteNote { .. } => TaskKind::Notes,
            Job::CadChange { .. } => TaskKind::Cad,
            Job::ResearchWeb { .. } => TaskKind::Research,
            Job::PlanProject { .. } => TaskKind::Plan,
        }
    }

    /// A plan job dated today.
    pub fn plan_project(goal: impl Into<String>) -> Job {
        Job::PlanProject { goal: goal.into(), today: chrono::Local::now().date_naive().format("%Y-%m-%d").to_string() }
    }
}

/// The contract of `step` in `job`'s recipe. Strategy steps (`restate`,
/// `notes`, `critique`, `claims`, `objection`, `verdict`, `expressions`,
/// `plan_step`) exist for every recipe.
pub fn objective_for(job: &Job, step: &str) -> Option<Objective> {
    use ObjectiveId as O;
    let task = job.task_kind();
    let o = |id| Some(Objective::new(id, task));
    match step {
        "restate" => return Some(Objective::new(O::Restate, TaskKind::General)),
        "notes" => return Some(Objective::new(O::Notes, TaskKind::General)),
        "plan_step" => return Some(Objective::new(O::StepResult, TaskKind::General)),
        "critique" => return o(O::Critique),
        "claims" => return o(O::ExtractClaims),
        "objection" => return o(O::Objection),
        "verdict" => return o(O::Verdict),
        "expressions" => return Some(Objective::new(O::Expressions, TaskKind::Math)),
        _ => {}
    }
    match (job, step) {
        (Job::Answer { .. }, "answer") => o(O::Answer),
        (Job::Solve { objective, .. }, "solve") => o(*objective),
        (Job::FixBuildError { .. }, "edit") => Some(Objective::new(O::EditBlock, task).with(Acceptance::CheckPasses)),
        (Job::ImplementSmallFeature { .. }, "plan") => o(O::PlanOutline),
        (Job::ImplementSmallFeature { .. }, "pick_file") => o(O::PickOption),
        (Job::ImplementSmallFeature { check, .. }, "edit") => {
            let e = Objective::new(O::EditBlock, task);
            Some(if check.is_some() { e.with(Acceptance::CheckPasses) } else { e })
        }
        (Job::AnswerFromProject { .. }, "answer") => o(O::CitedAnswer),
        (Job::AnswerFromProject { .. }, "search_terms") => o(O::SearchTerms),
        (Job::CadChange { .. }, "pick_parameter") => o(O::PickOption),
        (Job::CadChange { .. }, "value") => Some(Objective::new(O::ParamValue, task).with(Acceptance::BboxMatches)),
        (Job::ResearchWeb { .. }, "outline") => o(O::PlanOutline),
        (Job::ResearchWeb { .. }, "facts") => o(O::Facts),
        (Job::ResearchWeb { .. }, "section") => o(O::SectionText),
        (Job::WriteNote { .. }, "pick_template") => o(O::PickOption),
        (Job::WriteNote { .. }, "section") => o(O::NoteSection),
        (Job::PlanProject { .. }, "outline") => o(O::PlanOutline),
        (Job::Sweep { .. }, "fix") => o(O::SweepFix),
        (Job::Sweep { .. }, "review") => o(O::CleanupReview),
        _ => None,
    }
}

/// The job's core step: the objective whose delivery decides the run's
/// default scaffolding (every step of a job shares the job's task kind).
pub fn core_objective(job: &Job) -> Objective {
    let core = match job {
        Job::Answer { .. } | Job::AnswerFromProject { .. } => "answer",
        Job::Solve { .. } => "solve",
        Job::FixBuildError { .. } | Job::ImplementSmallFeature { .. } => "edit",
        Job::CadChange { .. } => "value",
        Job::ResearchWeb { .. } | Job::WriteNote { .. } => "section",
        Job::PlanProject { .. } => "outline",
        Job::Sweep { .. } => "fix",
    };
    step(job, core)
}

pub(crate) fn step(job: &Job, s: &str) -> Objective {
    objective_for(job, s).unwrap_or_else(|| panic!("recipe {} has no step {s}", job.kind().name()))
}

/// How a recipe ended without a halt.
#[derive(Debug, Clone, PartialEq)]
pub struct Finish {
    pub reason: StopReason,
    pub summary: String,
}

impl Finish {
    pub fn done(summary: impl Into<String>) -> Self {
        Finish { reason: StopReason::Completed, summary: summary.into() }
    }
    pub fn ask(summary: impl Into<String>) -> Self {
        Finish { reason: StopReason::NeedsHuman, summary: summary.into() }
    }
}

/// Check tools, then run the job's recipe.
pub fn drive(k: &mut Kernel<'_>) -> Result<Finish, Halt> {
    let job = k.run.job.clone();
    let mut missing = Vec::new();
    for group in job.kind().needs() {
        if !group.iter().any(|c| k.map.has(*c)) {
            let names: Vec<&str> = group.iter().flat_map(|c| c.candidates().iter().copied()).collect();
            missing.push(format!("{} (one of: {})", group.iter().map(|c| c.describe()).collect::<Vec<_>>().join(" or "), names.join(", ")));
        }
    }
    if !missing.is_empty() {
        return Err(Halt::stop(StopReason::MissingTool, format!("{} needs tools that are not available: {}", job.kind().name(), missing.join("; "))));
    }
    match &job {
        Job::Answer { question, task } => answer::answer(k, &job, question, *task),
        Job::Solve { objective, task, inputs } => answer::solve(k, *objective, *task, inputs),
        Job::FixBuildError { check } => fix::run(k, &job, check),
        Job::ImplementSmallFeature { request, check, files } => feature::run(k, &job, request, check.as_deref(), files),
        Job::AnswerFromProject { question } => answer::from_project(k, &job, question),
        Job::CadChange { path, request } => cad::run(k, &job, path, request),
        Job::ResearchWeb { question } => research::run(k, &job, question),
        Job::WriteNote { topic, path } => note::run(k, &job, topic, path.as_deref()),
        Job::PlanProject { goal, today } => plan::run(k, &job, goal, today),
        Job::Sweep { scope, sweep: opts, cleanup } => sweep::run(k, &job, scope, opts, cleanup.as_ref()),
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Lines from a read tool: the app's `read_file_lines` JSON (`text` with
/// `"  12| code"` lines, `next_start`), bare `N| code` lines, or plain text
/// (numbered from `start`).
pub(crate) fn parse_read(output: &str, start: u32) -> (Vec<(u32, String)>, Option<u32>) {
    let (text, next) = match serde_json::from_str::<Value>(output) {
        Ok(v) if v.get("text").is_some() => (v["text"].as_str().unwrap_or("").to_string(), v.get("next_start").and_then(Value::as_u64).map(|n| n as u32)),
        _ => (output.to_string(), None),
    };
    let numbered = text.lines().filter(|l| !l.is_empty()).all(|l| l.split_once("| ").or_else(|| l.split_once('|')).is_some_and(|(n, _)| n.trim().parse::<u32>().is_ok()));
    let lines = if numbered && !text.trim().is_empty() {
        text.lines()
            .filter_map(|l| {
                let (n, rest) = l.split_once('|')?;
                Some((n.trim().parse().ok()?, rest.strip_prefix(' ').unwrap_or(rest).to_string()))
            })
            .collect()
    } else {
        text.lines().enumerate().map(|(i, l)| (start + i as u32, l.to_string())).collect()
    };
    (lines, next)
}

/// The whole file through the read tool (paged), or `None` when unreadable.
pub(crate) fn read_all(k: &mut Kernel<'_>, path: &str) -> Result<Option<String>, Halt> {
    let mut lines: Vec<String> = Vec::new();
    let mut start = 1u32;
    for _ in 0..10 {
        let out = k.tool(Cap::Read, &[("path", Value::String(path.to_string())), ("start", Value::from(start)), ("end", Value::from(start + 399))])?;
        if !out.ok {
            return Ok(if lines.is_empty() { None } else { Some(lines.join("\n") + "\n") });
        }
        let (got, next) = parse_read(&out.output, start);
        let n = got.len();
        lines.extend(got.into_iter().map(|(_, l)| l));
        match next {
            Some(s) if n > 0 => start = s,
            _ => break,
        }
    }
    Ok(Some(if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" }))
}

/// `N| line` for lines `from..=to` (1-based, clamped).
pub(crate) fn numbered(text: &str, from: usize, to: usize) -> String {
    text.lines().enumerate().filter(|(i, _)| *i + 1 >= from && *i < to).map(|(i, l)| format!("{:>4}| {l}", i + 1)).collect::<Vec<_>>().join("\n")
}

/// The smallest `old_text → new_text` pair that turns `old` into `new` and
/// whose `old_text` occurs exactly once in `old`.
pub fn minimal_unique_edit(old: &str, new: &str) -> (String, String) {
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let mut p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut s = a[p..].iter().rev().zip(b[p..].iter().rev()).take_while(|(x, y)| x == y).count();
    loop {
        let ot: String = a[p..a.len() - s].concat();
        let unique = !ot.is_empty() && old.matches(ot.as_str()).count() == 1;
        if unique || (p == 0 && s == 0) {
            return (ot, b[p..b.len() - s].concat());
        }
        if p > 0 && (s == 0 || p <= s) {
            p -= 1;
        } else {
            s -= 1;
        }
    }
}

/// Write `new` over `old` with the edit tool (minimal unique change) or the
/// write tool. `Err(msg)` when the tool refused or failed.
pub(crate) fn write_change(k: &mut Kernel<'_>, path: &str, old: &str, new: &str) -> Result<Result<(), String>, Halt> {
    write_change_opts(k, path, old, new, true)
}

/// `record: false` for reverts: a revert is not a new version of the file,
/// so it does not count towards oscillation.
pub(crate) fn write_change_opts(k: &mut Kernel<'_>, path: &str, old: &str, new: &str, record: bool) -> Result<Result<(), String>, Halt> {
    let out = if k.map.has(Cap::Edit) && !old.is_empty() {
        let (ot, nt) = minimal_unique_edit(old, new);
        k.tool(Cap::Edit, &[("path", Value::String(path.to_string())), ("old_text", Value::String(ot)), ("new_text", Value::String(nt))])?
    } else {
        k.tool(Cap::Write, &[("path", Value::String(path.to_string())), ("content", Value::String(new.to_string()))])?
    };
    if !out.ok {
        return Ok(Err(out.output));
    }
    if record {
        k.note_file(path, new)?;
    }
    if !k.out.files_changed.iter().any(|f| f == path) {
        k.out.files_changed.push(path.to_string());
    }
    Ok(Ok(()))
}

/// `(path, line, text)` hits from a search tool: the app's JSON
/// (`file`/`path`, `line`, `snippet`) or `path:line: text` lines.
pub(crate) fn search_hits(output: &str) -> Vec<(String, u32, String)> {
    fn walk(v: &Value, out: &mut Vec<(String, u32, String)>) {
        match v {
            Value::Object(m) => {
                let path = m.get("file").or(m.get("path")).and_then(Value::as_str);
                let line = m.get("line").and_then(Value::as_u64);
                if let (Some(p), Some(l)) = (path, line) {
                    let t = m.get("snippet").or(m.get("text")).and_then(Value::as_str).unwrap_or("");
                    out.push((p.to_string(), l as u32, t.to_string()));
                } else {
                    m.values().for_each(|x| walk(x, out));
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(output) {
        walk(&v, &mut out);
        return out;
    }
    let re = regex::Regex::new(r"^([^\s:]+\.[A-Za-z0-9]+):(\d+)[:|-]\s?(.*)$").expect("static regex");
    for l in output.lines() {
        if let Some(c) = re.captures(l.trim()) {
            out.push((c[1].to_string(), c[2].parse().unwrap_or(1), c[3].to_string()));
        }
    }
    out
}

/// Answer via the strategy stack with the given objective.
pub(crate) fn produce(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts) -> Result<Value, Halt> {
    strategy::produce(k, obj, inputs, opts)
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn minimal_edit_is_unique() {
        let old = "a\n}\nb\n}\nc\n";
        let new = "a\n}\nb\n};\nc\n";
        let (o, n) = minimal_unique_edit(old, new);
        assert_eq!(old.matches(&o).count(), 1, "{o:?}");
        assert_eq!(old.replacen(&o, &n, 1), new);
        let (o2, n2) = minimal_unique_edit("x = 1\ny = 2\n", "x = 1\ny = 3\n");
        assert_eq!((o2.as_str(), n2.as_str()), ("y = 2\n", "y = 3\n"));
    }

    #[test]
    fn parse_read_formats() {
        let j = r#"{"path":"a.c","start":1,"end":2,"total_lines":2,"text":"   1| int x\n   2| }\n"}"#;
        let (l, next) = parse_read(j, 1);
        assert_eq!(l, vec![(1, "int x".to_string()), (2, "}".to_string())]);
        assert_eq!(next, None);
        let (l2, _) = parse_read("hello\nworld", 5);
        assert_eq!(l2[1], (6, "world".to_string()));
    }

    #[test]
    fn search_hit_formats() {
        let j = r#"{"matches":[{"file":"src/a.ino","line":4,"snippet":"pinMode(13)"}]}"#;
        assert_eq!(search_hits(j), vec![("src/a.ino".into(), 4, "pinMode(13)".into())]);
        assert_eq!(search_hits("src/b.c:10: int x;").len(), 1);
    }

    #[test]
    fn every_recipe_step_has_a_contract() {
        let jobs = crate::testing::sample_jobs();
        for j in &jobs {
            for s in j.kind().steps() {
                assert!(objective_for(j, s).is_some(), "{:?} {s}", j.kind());
            }
        }
        assert_eq!(jobs.len(), ALL_RECIPES.len());
    }
}
