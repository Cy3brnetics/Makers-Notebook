//! `fix_build_error`: run the check → read the first error → locate file:line
//! → one edit block → apply → check again, with `mn_tune::retry::Loop`
//! deciding retry / escalate / give up.

use mn_tune::retry::{Check as RCheck, Loop, Next, Policy};
use serde_json::Value;

use super::{numbered, read_all, step, write_change, Finish, Job};
use crate::kernel::{CheckOut, Halt, Kernel, SolveOpts};
use crate::objective::{self, AcceptCtx, Inputs, ObjectiveId};
use crate::run::{Phase, StopReason};
use crate::strategy::Strategy;
use crate::util::clip;

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, check: &str) -> Result<Finish, Halt> {
    k.enter(Phase::Check);
    let first = k.check(check)?;
    if first.passed {
        return Ok(Finish::done(format!("`{check}` already passes; nothing to fix")));
    }
    let max = k.run.limits.max_iterations;
    match repair(k, job, check, first, max)? {
        Ok(s) => Ok(Finish::done(s)),
        Err(s) => Err(Halt::stop(StopReason::CheckFailed, s)),
    }
}

/// The fix loop, from a failed check result. `Ok(summary)` when the check
/// passes, `Err(summary)` when the retry policy gives up.
pub(super) fn repair(k: &mut Kernel<'_>, job: &Job, check: &str, first: CheckOut, max_fixes: u32) -> Result<Result<String, String>, Halt> {
    let mut lp = Loop::new(Policy::new(max_fixes + 1, vec![RCheck::new(check)]));
    let mut next = lp.on_check_result(&first.text, false);
    let mut cur = first;
    let mut fixes = 0u32;
    let mut apply_feedback: Vec<String> = Vec::new();
    let mut force_escalate = false;
    loop {
        let errors_text = match next.clone() {
            Next::Done => {
                return Ok(Ok(format!("`{check}` passes after {fixes} fix(es); changed {}", if k.out.files_changed.is_empty() { "nothing".into() } else { k.out.files_changed.join(", ") })));
            }
            Next::GiveUp { summary } => return Ok(Err(summary)),
            Next::RunCheck(_) => {
                cur = k.check(check)?;
                next = lp.on_check_result(&cur.text, cur.passed);
                continue;
            }
            Next::Retry { feedback, escalate } => {
                if escalate {
                    if k.has_escalator() {
                        k.decide("the same errors came back after an edit; handing the next edit step to a bigger tier");
                        force_escalate = true;
                    } else {
                        k.decide("the same errors came back after an edit; no bigger tier is configured");
                    }
                }
                feedback
            }
        };
        if fixes > 0 {
            k.enter(Phase::Reflect);
        }
        k.enter(Phase::Observe);
        let Some(diag) = cur.errors.iter().find(|d| d.file.is_some()).cloned() else {
            return Ok(Err(format!("`{check}` failed but its output names no file:line to fix:\n{}", clip(&cur.text, 400))));
        };
        let path = diag.file.clone().unwrap_or_default();
        let Some(text) = read_all(k, &path)? else {
            return Ok(Err(format!("cannot read {path}, where the first error is")));
        };
        let line = diag.line.unwrap_or(1) as usize;
        let window = numbered(&text, line.saturating_sub(15).max(1), line + 15);
        k.enter(Phase::Act);
        let obj = step(job, "edit");
        let mut ctx = AcceptCtx::default();
        ctx.files.insert(path.clone(), text.clone());
        ctx.default_path = Some(path.clone());
        let inputs = Inputs::new()
            .with("goal", format!("make the `{check}` check pass"))
            .with("problem", format!("{}{}\n\nAll errors:\n{}", crate::util::loc(&diag), diag.message, errors_text))
            .with("file", &path)
            .with("code", window);
        let opts = SolveOpts { strategy: "fix".into(), ctx: ctx.clone(), feedback: std::mem::take(&mut apply_feedback), force_escalate, ..Default::default() };
        force_escalate = false;
        let sc = k.run.strategies.iter().find_map(|s| if let Strategy::SelfConsistency { n, .. } = s { Some(*n) } else { None });
        let mut v = if let Some(n) = sc {
            match candidates(k, job, &obj, &inputs, &opts, check, &path, &text, n)? {
                Some(done) => {
                    lp.on_edit_applied(&[path.as_str()]);
                    fixes += 1;
                    cur = done;
                    next = lp.on_check_result(&cur.text, cur.passed);
                    k.end_iteration()?;
                    continue;
                }
                None => k.solve(&obj, &inputs, &opts)?,
            }
        } else {
            k.solve(&obj, &inputs, &opts)?
        };
        if let Some(rounds) = k.run.strategies.iter().find_map(|s| if let Strategy::Critic { rounds } = s { Some(*rounds) } else { None }) {
            v = review_edit(k, job, &inputs, &opts, v, rounds)?;
        }
        let new_texts = match objective::apply_edits(&v, &ctx) {
            Ok(m) => m,
            Err(e) => {
                apply_feedback.push(e);
                k.end_iteration()?;
                continue;
            }
        };
        let mut wrote = true;
        for (p, nt) in &new_texts {
            if let Err(msg) = write_change(k, p, &text, nt)? {
                apply_feedback.push(format!("the edit could not be written: {}", clip(&msg, 200)));
                wrote = false;
            }
        }
        if !wrote {
            k.end_iteration()?;
            continue;
        }
        lp.on_edit_applied(&[path.as_str()]);
        fixes += 1;
        k.enter(Phase::Check);
        cur = k.check(check)?;
        next = lp.on_check_result(&cur.text, cur.passed);
        k.end_iteration()?;
    }
}

/// Critic on an edit: one problem; a high-severity one triggers one re-solve.
fn review_edit(k: &mut Kernel<'_>, job: &Job, inputs: &Inputs, opts: &SolveOpts, v: Value, rounds: u8) -> Result<Value, Halt> {
    let crit = crate::objective::Objective::new(ObjectiveId::Critique, job.task_kind());
    let rub: Vec<String> = crate::rubric::rubric(job.task_kind()).iter().map(|c| format!("{}: {}", c.id, c.question)).collect();
    let blocks: Vec<String> = objective::edit_blocks(&v, opts.ctx.default_path.as_deref()).iter().map(|b| format!("SEARCH:\n{}\nREPLACE:\n{}", b.search, b.replace)).collect();
    let mut v = v;
    for _ in 0..rounds {
        let inp = Inputs::new().with("request", inputs.get("problem").unwrap_or("")).with("draft", blocks.join("\n---\n")).with("rubric", rub.join("\n"));
        let Ok(c) = k.try_solve(&crit, &inp, &SolveOpts { no_escalate: true, ..SolveOpts::label("critic") })? else { break };
        let g = |f: &str| c.get(f).and_then(Value::as_str).unwrap_or("").to_string();
        if g("criterion") == "none" || g("severity") != "high" {
            k.decide("critic: edit accepted");
            break;
        }
        k.scratch("critic", &format!("[{}] {} (fix: {})", g("criterion"), g("problem"), g("fix")));
        let mut o = opts.clone();
        o.strategy = "critic".into();
        o.allow_repeat = true;
        o.feedback.push(format!("A reviewer found a problem in your edit: {} Suggested fix: {}", g("problem"), g("fix")));
        match k.try_solve(&step(job, "edit"), inputs, &o)? {
            Ok(nv) => v = nv,
            Err(_) => k.decide("critic: the revised edit did not apply; keeping the first one"),
        }
    }
    Ok(v)
}

/// Self-consistency for code: sample edits and keep the first whose check
/// passes; failed candidates are reverted. `None` when none passed.
#[allow(clippy::too_many_arguments)]
fn candidates(k: &mut Kernel<'_>, job: &Job, obj: &crate::objective::Objective, inputs: &Inputs, opts: &SolveOpts, check: &str, path: &str, text: &str, n: u8) -> Result<Option<CheckOut>, Halt> {
    let _ = job;
    let mut seen: Vec<String> = Vec::new();
    for i in 0..n {
        let o = SolveOpts { strategy: "self_consistency".into(), temperature: Some(0.7), allow_repeat: true, retries: Some(1), no_escalate: true, ..opts.clone() };
        let Ok(v) = k.try_solve(obj, inputs, &o)? else { continue };
        let Ok(m) = objective::apply_edits(&v, &opts.ctx) else { continue };
        let Some(nt) = m.get(path) else { continue };
        if seen.contains(nt) {
            continue;
        }
        seen.push(nt.clone());
        if write_change(k, path, text, nt)?.is_err() {
            continue;
        }
        k.enter(Phase::Check);
        let out = k.check(check)?;
        if out.passed {
            k.decide(format!("self_consistency: candidate {} of {n} passes the check", i + 1));
            return Ok(Some(out));
        }
        k.decide(format!("self_consistency: candidate {} fails the check; reverting", i + 1));
        // Revert without recording a file version (a revert is not an oscillation).
        if k.map.has(crate::tools::Cap::Edit) {
            let back = super::minimal_unique_edit(nt, text);
            k.tool(crate::tools::Cap::Edit, &[("path", Value::String(path.into())), ("old_text", Value::String(back.0)), ("new_text", Value::String(back.1))])?;
        } else {
            k.tool(crate::tools::Cap::Write, &[("path", Value::String(path.into())), ("content", Value::String(text.into()))])?;
        }
        k.enter(Phase::Act);
    }
    Ok(None)
}
