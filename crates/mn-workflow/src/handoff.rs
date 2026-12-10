//! Deterministic briefings: everything one side needs to pick up a step.

use crate::model::*;
use crate::rules::strip_chips;
use crate::WorkflowError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriorResult {
    pub n: u32,
    pub title: String,
    pub who: Owner,
    pub state: String,
    pub result: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Handoff {
    pub plan: String,
    pub goal: String,
    pub step: u32,
    pub title: String,
    pub to: Owner,
    pub owner: Owner,
    /// One paragraph: where the plan stands and what this step is.
    pub summary: String,
    /// The step's own refs, plus `step:n` for each prerequisite with a result.
    pub context: Vec<CtxRef>,
    pub instructions: Vec<String>,
    /// What must be true (or reported) before the step counts as done.
    pub checklist: Vec<String>,
    pub prior: Vec<PriorResult>,
    /// Tools the AI may use; empty = any enabled tool.
    pub tools: Vec<String>,
    pub done_when: Option<String>,
    pub check: Option<String>,
    pub risk: Option<Risk>,
    pub needs: Vec<String>,
    pub notes: Vec<String>,
    pub open_questions: Vec<String>,
}

/// The result text of a step: its `result`, or the last log line about it.
fn result_of(plan: &Plan, s: &Step) -> String {
    if let Some(r) = s.result.as_deref().filter(|r| !r.trim().is_empty()) {
        return r.to_string();
    }
    let tag = format!("step {} ", s.n);
    let tag2 = format!("step {}:", s.n);
    plan.log.iter().rev().find(|e| e.text.to_lowercase().starts_with(&tag) || e.text.to_lowercase().starts_with(&tag2)).map(|e| e.text.clone()).unwrap_or_default()
}

/// Build the briefing for step `n`, addressed to `to` (`Both` briefs the human and names the AI's part).
pub fn handoff(plan: &Plan, n: u32, to: Owner) -> Result<Handoff, WorkflowError> {
    let s = plan.step(n).ok_or(WorkflowError::NoSuchStep(n))?;
    let title = strip_chips(&s.title);
    let mut prior_ns: Vec<u32> = s.after.clone();
    for c in &s.ctx {
        if let CtxRef::Step(k) = c {
            if !prior_ns.contains(k) {
                prior_ns.push(*k);
            }
        }
    }
    let prior: Vec<PriorResult> = prior_ns
        .iter()
        .filter_map(|k| plan.step(*k))
        .map(|p| PriorResult { n: p.n, title: strip_chips(&p.title), who: p.who, state: p.state.name().into(), result: result_of(plan, p) })
        .collect();
    let mut context = s.ctx.clone();
    for p in prior.iter().filter(|p| !p.result.is_empty()) {
        if !context.contains(&CtxRef::Step(p.n)) {
            context.push(CtxRef::Step(p.n));
        }
    }
    let done = plan.steps.iter().filter(|x| x.state.is_finished()).count();
    let summary = format!(
        "Plan \"{}\" — goal: {}. {done} of {} steps finished. Step {n} ({} step, {}): {title}.",
        plan.display_title(),
        if plan.goal.is_empty() { plan.display_title() } else { &plan.goal },
        plan.steps.len(),
        s.who,
        s.state.name()
    );
    let open_questions: Vec<String> = plan.questions.iter().filter(|q| q.is_open() && (q.step == Some(n) || q.step.is_none())).map(|q| format!("Q{} {}→{}: {}", q.id, q.from, q.to, q.text)).collect();
    let open_deps: Vec<u32> = s.after.iter().copied().filter(|a| plan.step(*a).is_some_and(|d| !d.state.is_finished())).collect();
    let mut instructions = Vec::new();
    let mut checklist = Vec::new();
    if !open_deps.is_empty() {
        instructions.push(format!("Not ready yet: wait for step {} to finish.", open_deps.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")));
    }
    if to == Owner::Ai {
        if s.who == Owner::Human {
            instructions.push("This is the human's step: prepare what they need (instructions, values, a checklist); do not mark it done.".into());
        } else if s.who == Owner::Both {
            instructions.push("Shared step: do the AI part, log what you did, then ask the human to confirm and close it.".into());
        } else {
            instructions.push(format!("Do step {n}: {title}."));
        }
        instructions.push(if s.tools.is_empty() { "Tools: any enabled tool.".into() } else { format!("Tools: use only {}.", s.tools.join(", ")) });
        if let Some(c) = &s.check {
            instructions.push(format!("Run the `{c}` check and fix failures before reporting done."));
            checklist.push(format!("`{c}` check passes"));
        }
        if let Some(r) = &s.risk {
            instructions.push(format!("@risk({}): stop before anything touches hardware, money or cannot be undone; hand that part to the human.", r.as_str()));
        }
        instructions.push("Report with set_state (done + a one-line result) or blocked + reason; ask the human with ask_question when you need them.".into());
    } else {
        instructions.push(format!("Do this yourself: {title}."));
        if !s.needs.is_empty() {
            instructions.push(format!("Have at hand: {}.", s.needs.join(", ")));
        }
        if let Some(r) = &s.risk {
            instructions.push(format!("Careful — @risk({}): double-check before you act.", r.as_str()));
        }
        if to == Owner::Both {
            instructions.push("The AI can help: ask it for values, wiring, a checklist or to read logs.".into());
        }
        instructions.push("When finished, tick the step and write what you saw (numbers, photos, what happened). If stuck, mark it blocked with the reason.".into());
        checklist.push("report the result back (a number, a yes/no, or what went wrong)".into());
    }
    if let Some(d) = &s.done_when {
        checklist.insert(0, format!("done when: {d}"));
    }
    Ok(Handoff {
        plan: plan.id.clone(),
        goal: plan.goal.clone(),
        step: n,
        title,
        to,
        owner: s.who,
        summary,
        context,
        instructions,
        checklist,
        prior,
        tools: s.tools.clone(),
        done_when: s.done_when.clone(),
        check: s.check.clone(),
        risk: s.risk.clone(),
        needs: s.needs.clone(),
        notes: s.notes.clone(),
        open_questions,
    })
}

/// Rough token count: 4 characters per token.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(4)
}

fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let cut: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{cut}…")
}

impl Handoff {
    /// Compact text for a model, kept within `budget_tokens`. Sections are dropped
    /// or shortened in this order: notes, open questions, prior results (shortened, then dropped),
    /// context refs (keeping the first few).
    pub fn render_for_model(&self, budget_tokens: u32) -> String {
        let mut levels = vec![(usize::MAX, usize::MAX, true, true), (200, 12, true, true), (120, 6, false, true), (60, 3, false, false), (0, 0, false, false)];
        let mut last = String::new();
        for (res_chars, ctx_max, notes, questions) in levels.drain(..) {
            last = self.model_text(res_chars, ctx_max, notes, questions);
            if estimate_tokens(&last) <= budget_tokens {
                return last;
            }
        }
        let max = (budget_tokens as usize).saturating_mul(4);
        clip(&last, max.max(1))
    }

    fn model_text(&self, res_chars: usize, ctx_max: usize, notes: bool, questions: bool) -> String {
        let mut o = String::new();
        o.push_str(&format!("GOAL: {}\n", if self.goal.is_empty() { &self.plan } else { &self.goal }));
        o.push_str(&format!("STEP {} ({} step, briefing for {}): {}\n", self.step, self.owner, self.to, self.title));
        if res_chars > 0 && !self.prior.is_empty() {
            o.push_str("BEFORE THIS:\n");
            for p in &self.prior {
                let r = if p.result.is_empty() { String::new() } else { format!(" → {}", clip(&p.result, res_chars)) };
                o.push_str(&format!("- step {} [{}] {}{r}\n", p.n, p.state, p.title));
            }
        }
        if ctx_max > 0 && !self.context.is_empty() {
            let refs: Vec<String> = self.context.iter().take(ctx_max).map(CtxRef::to_string).collect();
            let more = self.context.len().saturating_sub(ctx_max);
            o.push_str(&format!("CONTEXT: {}{}\n", refs.join(", "), if more > 0 { format!(" (+{more} more)") } else { String::new() }));
        }
        if !self.tools.is_empty() {
            o.push_str(&format!("TOOLS: {}\n", self.tools.join(", ")));
        }
        if let Some(d) = &self.done_when {
            o.push_str(&format!("DONE WHEN: {d}\n"));
        }
        if let Some(c) = &self.check {
            o.push_str(&format!("CHECK: {c}\n"));
        }
        if notes && !self.notes.is_empty() {
            o.push_str(&format!("NOTES: {}\n", self.notes.join(" | ")));
        }
        if questions && !self.open_questions.is_empty() {
            o.push_str(&format!("OPEN QUESTIONS: {}\n", self.open_questions.join(" | ")));
        }
        o.push_str("DO:\n");
        for i in &self.instructions {
            o.push_str(&format!("- {i}\n"));
        }
        o
    }

    /// Friendly text for the human.
    pub fn render_for_human(&self) -> String {
        let mut o = format!("## Step {}: {}\n\n{}\n", self.step, self.title, self.summary);
        if !self.prior.is_empty() {
            o.push_str("\n**Done so far**\n");
            for p in &self.prior {
                let r = if p.result.is_empty() { String::new() } else { format!(" — {}", p.result) };
                o.push_str(&format!("- Step {} ({}, {}): {}{r}\n", p.n, p.who, p.state, p.title));
            }
        }
        o.push_str("\n**What to do**\n");
        for i in &self.instructions {
            o.push_str(&format!("- {i}\n"));
        }
        if !self.context.is_empty() {
            o.push_str("\n**Look at**\n");
            for c in &self.context {
                o.push_str(&format!("- {c}\n"));
            }
        }
        if !self.checklist.is_empty() {
            o.push_str("\n**Before you tick it**\n");
            for c in &self.checklist {
                o.push_str(&format!("- [ ] {c}\n"));
            }
        }
        if !self.open_questions.is_empty() {
            o.push_str("\n**Open questions**\n");
            for q in &self.open_questions {
                o.push_str(&format!("- {q}\n"));
            }
        }
        o
    }
}
