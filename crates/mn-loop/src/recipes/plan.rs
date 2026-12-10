//! `plan_project`: numbered outline → `mn_workflow::draft_from_outline`
//! (owners classified by its hard-coded rules) → validate → ask the human
//! for the human steps; brief the first AI step.

use chrono::NaiveDate;
use mn_workflow::{Actor, Owner, Readiness, Toolbox};
use serde_json::{json, Value};

use super::{step, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::objective::Inputs;
use crate::run::Phase;
use crate::strategy::{self, Strategy};
use crate::tools::Cap;

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, goal: &str, today: &str) -> Result<Finish, Halt> {
    k.enter(Phase::Plan);
    let mut corrections = String::new();
    if k.uses(|s| matches!(s, Strategy::RubberDuck)) {
        if let Some(c) = strategy::rubber_duck(k, goal)? {
            corrections = c;
        }
    }
    let v = k.solve(&step(job, "outline"), &Inputs::new().with("goal", goal).with("corrections", &corrections), &SolveOpts::label("plan_project"))?;
    let lines: Vec<String> = v.as_array().into_iter().flatten().filter_map(Value::as_str).enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect();
    // The AI's capabilities under mn-workflow's standard names.
    let mut names: Vec<String> = k.map.names.values().cloned().collect();
    for (cap, std) in [(Cap::Search, "search_files"), (Cap::Read, "read_file"), (Cap::Edit, "edit_file"), (Cap::Write, "write_file"), (Cap::Check, "run_check"), (Cap::WebSearch, "web_search")] {
        if k.map.has(cap) {
            names.push(std.to_string());
        }
    }
    let toolbox = Toolbox::new(names.iter().map(String::as_str));
    let date = NaiveDate::parse_from_str(today, "%Y-%m-%d").unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 1, 1).expect("valid date"));
    let plan = mn_workflow::draft_from_outline(goal, &lines, &toolbox, date);
    k.enter(Phase::Check);
    for p in mn_workflow::validate(&plan, &toolbox) {
        k.decide(format!("plan check: {}", p.message));
    }
    let md = mn_workflow::export_markdown(&plan);
    k.out.plan_markdown = Some(md.clone());
    k.out.answer = Some(md);
    for s in &plan.steps {
        match s.who {
            Owner::Human => k.out.questions.push(format!("Step {} \"{}\" is yours (hands-on). Tell me when it is done.", s.n, s.plain_title())),
            Owner::Both => k.out.questions.push(format!("Step {} \"{}\" is shared: I can help, you close it.", s.n, s.plain_title())),
            Owner::Ai => {}
        }
    }
    let next = mn_workflow::next_actions(&plan, Actor::Ai).ok().and_then(|v| v.into_iter().find(|r| matches!(r.readiness, Readiness::Ready)));
    if let Some(r) = next {
        if let Ok(h) = mn_workflow::handoff(&plan, r.n, Owner::Ai) {
            k.out.data = json!({"next_ai_step": r.n, "briefing": h.render_for_model(400)});
        }
    }
    let ai = plan.steps.iter().filter(|s| s.who == Owner::Ai).count();
    let summary = format!("{} steps: {} for the AI, {} need you", plan.steps.len(), ai, plan.steps.len() - ai);
    if k.out.questions.is_empty() {
        Ok(Finish::done(summary))
    } else {
        Ok(Finish::ask(summary))
    }
}
