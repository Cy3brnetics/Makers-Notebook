//! `implement_small_feature`: decompose → per step: pick file → read → one
//! edit → apply → check (→ short fix loop) → step done.

use serde_json::Value;

use super::{fix, numbered, read_all, search_hits, step, write_change, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::model::Tier;
use crate::objective::{self, AcceptCtx, Inputs};
use crate::run::{Phase, ProgressKind, StopReason};
use crate::rubric;
use crate::strategy::{self, Strategy};
use crate::tools::Cap;
use crate::util::clip;

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, request: &str, check: Option<&str>, files: &[String]) -> Result<Finish, Halt> {
    k.enter(Phase::Plan);
    let mut corrections = String::new();
    if k.uses(|s| matches!(s, Strategy::RubberDuck)) {
        if let Some(c) = strategy::rubber_duck(k, request)? {
            corrections = c;
        }
    }
    let steps: Vec<String> = if k.tier() >= Tier::Large {
        k.decide("large model: one step for the whole request");
        vec![request.to_string()]
    } else {
        let v = k.solve(&step(job, "plan"), &Inputs::new().with("goal", request).with("corrections", &corrections), &SolveOpts::label("decompose"))?;
        v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };
    k.scratch("plan", &steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n"));

    let mut candidates: Vec<String> = files.to_vec();
    if candidates.is_empty() && k.map.has(Cap::Search) {
        k.enter(Phase::Observe);
        for t in rubric::search_terms(request).into_iter().take(3) {
            let out = k.tool(Cap::Search, &[("query", Value::String(t))])?;
            for (p, _, _) in search_hits(&out.output) {
                if !candidates.contains(&p) {
                    candidates.push(p);
                }
            }
        }
        candidates.truncate(5);
    }
    if candidates.is_empty() {
        let q = format!("Which file should I change to: {}?", clip(request, 100));
        k.out.questions.push(q.clone());
        return Ok(Finish::ask(q));
    }

    for (i, s) in steps.iter().enumerate() {
        k.enter(Phase::Observe);
        let path = if candidates.len() == 1 {
            candidates[0].clone()
        } else {
            let pick = k.solve(&step(job, "pick_file"), &Inputs::new().with("goal", s).with("options", candidates.join("\n")).with("context", request), &SolveOpts::label("pick_file"))?;
            pick.as_str().unwrap_or(&candidates[0]).to_string()
        };
        let Some(text) = read_all(k, &path)? else {
            return Err(Halt::stop(StopReason::MissingTool, format!("cannot read {path}")));
        };
        let mut feedback: Vec<String> = Vec::new();
        let mut applied = false;
        for _ in 0..2 {
            k.enter(Phase::Act);
            let mut ctx = AcceptCtx::default();
            ctx.files.insert(path.clone(), text.clone());
            ctx.default_path = Some(path.clone());
            let inputs = Inputs::new()
                .with("goal", request)
                .with("problem", format!("Step {} of {}: {s}{}", i + 1, steps.len(), if corrections.is_empty() { String::new() } else { format!("\n{corrections}") }))
                .with("file", &path)
                .with("code", numbered(&text, 1, 300));
            let v = k.solve(&step(job, "edit"), &inputs, &SolveOpts { strategy: "implement".into(), ctx: ctx.clone(), feedback: feedback.clone(), ..Default::default() })?;
            let m = match objective::apply_edits(&v, &ctx) {
                Ok(m) => m,
                Err(e) => {
                    feedback.push(e);
                    continue;
                }
            };
            let mut ok = true;
            for (p, nt) in &m {
                if let Err(msg) = write_change(k, p, &text, nt)? {
                    feedback.push(format!("the edit could not be written: {}", clip(&msg, 200)));
                    ok = false;
                }
            }
            if ok {
                applied = true;
                break;
            }
        }
        if !applied {
            return Err(Halt::stop(StopReason::ContractNotMet, format!("step {} ({s}): no edit could be applied: {}", i + 1, feedback.join("; "))));
        }
        if let Some(c) = check {
            k.enter(Phase::Check);
            let out = k.check(c)?;
            if !out.passed {
                if let Err(why) = fix::repair(k, job, c, out, 2)? {
                    return Err(Halt::stop(StopReason::CheckFailed, format!("step {} ({s}) broke `{c}`: {why}", i + 1)));
                }
            }
        }
        k.progress(ProgressKind::PlanStepDone, format!("step {}: {s}", i + 1));
        k.end_iteration()?;
    }
    Ok(Finish::done(format!("{} step(s) done; changed {}", steps.len(), k.out.files_changed.join(", "))))
}
