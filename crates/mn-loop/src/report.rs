//! Human-readable exports of a run: a compact Markdown transcript and a
//! one-paragraph explanation of what happened and why it stopped.

use crate::run::{usd, Event, Run};
use crate::sweep::{self, stage_name, verdict_name};
use crate::util::clip;

/// Compact Markdown transcript of every step.
pub fn transcript_markdown(run: &Run) -> String {
    let mut s = String::new();
    s.push_str(&format!("# Run {}\n\n", run.id));
    s.push_str(&format!("- **Recipe:** {}\n- **Goal:** {}\n- **Model:** {} ({:?})\n", run.job.kind().name(), run.goal(), run.profile.name, run.profile.tier));
    s.push_str(&format!("- **Assistant:** {} in BLADE (Balanced Linear Action Dev Env)\n", run.identity_name));
    s.push_str(&format!("- **Strategies:** {}\n", run.strategies.iter().map(|x| x.name()).collect::<Vec<_>>().join(", ")));
    let u = &run.usage;
    s.push_str(&format!("- **Used:** {} model calls ({} escalated), {} tool calls, {} tokens, {} ms\n\n", u.model_calls, u.escalated_calls, u.tool_calls, u.tokens(), u.wall_ms));
    // What each strategy plans around the job's core step (optional calls
    // are made only when an earlier result calls for them).
    let core = crate::recipes::core_objective(&run.job).id;
    let plan: Vec<String> = run
        .strategies
        .iter()
        .flat_map(|st| st.plan_calls(core).into_iter().map(move |c| format!("- {}: `{}` {:?} ({}{})", st.name(), c.role.as_str(), c.objective, c.purpose, if c.optional { ", if needed" } else { "" })))
        .collect();
    if !plan.is_empty() {
        s.push_str("## Plan\n\n");
        s.push_str(&plan.join("\n"));
        s.push_str("\n\n");
    }
    s.push_str("## Steps\n\n");
    for e in &run.events {
        let line = match e {
            Event::RunStarted { .. } | Event::Budget { .. } => continue,
            Event::Stage { name, detail } => format!("\n### Stage: {name}\n\n{detail}\n"),
            Event::SweepPass { pass: p } => format!(
                "   - pass {} ({}, {:?}): {} → {}{} · issues {} → {}",
                p.n,
                stage_name(p.stage),
                p.tier,
                clip(&p.issue, 140),
                verdict_name(p.verdict),
                if p.why.is_empty() { String::new() } else { format!(": {}", clip(&p.why, 200)) },
                p.before.issues,
                p.after.issues
            ),
            Event::PhaseChanged { to, .. } => format!("**→ {to:?}**"),
            Event::StepStarted { step, role, objective, strategy, attempt, grammar, prompt_tokens } => {
                format!("{step}. `{role}` · {objective:?} · {strategy}{}{} · ~{prompt_tokens} tok", if *attempt > 1 { format!(" · attempt {attempt}") } else { String::new() }, if *grammar { " · grammar" } else { "" })
            }
            Event::ModelReply { text, accepted, problems, .. } => {
                let mark = if *accepted { "accepted" } else { "rejected" };
                let mut l = format!("   - reply ({mark}): `{}`", clip(&text.replace('\n', " ⏎ ").replace('`', "'"), 160));
                if !problems.is_empty() {
                    l.push_str(&format!(" — {}", problems.join("; ")));
                }
                l
            }
            Event::ToolCalled { name, args, ok, output } => format!("   - tool `{name}` {} → {}: {}", clip(&args.to_string(), 100), if *ok { "ok" } else { "failed" }, clip(&output.replace('\n', " "), 120)),
            Event::CheckResult { name, passed, errors, summary } => format!("   - check `{name}`: {} ({errors} errors) {summary}", if *passed { "PASS" } else { "FAIL" }),
            Event::Decision { why } => format!("   - decision: {why}"),
            Event::Scratchpad { label, text } => format!("   - scratchpad ({label}): {}", clip(&text.replace('\n', " / "), 300)),
            Event::Progress { kind, detail } => format!("   - progress: {kind:?} {detail}"),
            Event::Escalated { tier, why } => format!("   - escalated to {tier:?}: {}", clip(why, 160)),
            Event::Done { summary } => format!("\n**Done:** {summary}"),
            Event::Ask { question } => format!("\n**Needs you:** {question}"),
            Event::GiveUp { reason, summary } => format!("\n**Gave up** ({}): {summary}", reason.describe()),
        };
        s.push_str(&line);
        s.push('\n');
    }
    if run.paused {
        s.push_str("\n*Paused; resume to continue.*\n");
    }
    if let Some(a) = &run.outcome.answer {
        s.push_str(&format!("\n## Result\n\n{a}\n"));
    }
    s
}

/// One paragraph: what ran, how much it cost, what the checks said, why it stopped.
pub fn explain(run: &Run) -> String {
    let u = &run.usage;
    let strategies = run.strategies.iter().map(|x| x.name()).collect::<Vec<_>>().join(", ");
    let rejected = run.events.iter().filter(|e| matches!(e, Event::ModelReply { accepted: false, .. })).count();
    let checks: Vec<String> = run.events.iter().filter_map(|e| if let Event::CheckResult { name, passed, .. } = e { Some(format!("{name} {}", if *passed { "passed" } else { "failed" })) } else { None }).collect();
    let mut p = format!(
        "Ran {} for \"{}\" on {} ({:?}) with {}. It made {} model call(s){}, {} tool call(s) and used about {} tokens; {} reply(ies) failed their checks and were re-asked.",
        run.job.kind().name(),
        clip(&run.goal(), 80),
        run.profile.name,
        run.profile.tier,
        if strategies.is_empty() { "no strategies".to_string() } else { strategies },
        u.model_calls,
        if u.escalated_calls > 0 { format!(" ({} escalated)", u.escalated_calls) } else { String::new() },
        u.tool_calls,
        u.tokens(),
        rejected
    );
    if !checks.is_empty() {
        let shown: Vec<String> = checks.iter().rev().take(4).rev().cloned().collect();
        p.push_str(&format!(" Checks: {}.", shown.join(", ")));
    }
    if !run.outcome.files_changed.is_empty() {
        p.push_str(&format!(" Changed {}.", run.outcome.files_changed.join(", ")));
    }
    if let Some(r) = sweep::report(run) {
        p.push_str(&format!(
            " The local model fixed {} issue(s) and the paid tier {}; {} left. Issues per pass: {}. The local sweep stopped because {}{}.",
            r.fixed_by(sweep::Stage::Local),
            r.fixed_by(sweep::Stage::Cleanup),
            r.left.len(),
            r.curve_text(),
            r.stop.describe(),
            if r.stop_detail.is_empty() { String::new() } else { format!(" ({})", clip(&r.stop_detail, 160)) }
        ));
        if let Some(c) = &r.cleanup {
            p.push_str(&format!(" Cleanup: {}.", clip(&c.detail, 160)));
        }
        if let Some(t) = &r.paid {
            p.push_str(&format!(" Paid tier: {} call(s), {} tokens, {}.", t.calls, t.tokens(), usd(t.cost_micros)));
        }
        if !r.skipped.is_empty() {
            p.push_str(&format!(" Skipped: {}.", r.skipped.iter().map(|k| format!("{} ({})", k.what, k.why)).collect::<Vec<_>>().join("; ")));
        }
    }
    match (&run.stop, run.paused) {
        (_, true) => p.push_str(" It is paused and can be resumed."),
        (Some(s), _) => p.push_str(&format!(" It stopped because it {}: {}", s.reason.describe(), clip(&s.summary, 240))),
        (None, _) => p.push_str(" It has not stopped."),
    }
    p
}
