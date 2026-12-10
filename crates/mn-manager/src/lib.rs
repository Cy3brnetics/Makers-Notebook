//! Blade as manager (blade-manager-roadmap.md, M3).
//!
//! Blade's model is the project manager: the human gives ideas and tunes the
//! output; Blade turns an idea into a plan, splits it into steps, hands each
//! step to the right worker with a proper brief, checks what comes back and
//! reports. Everything is built from existing pieces: plans (`mn-workflow`),
//! the Hand to AI path (`agents_start` with the `[[plan:<id>#<n>]]` marker),
//! named checks (`mn-checks`) and skill cards (`skills.json`). Routing and
//! review are hard-coded rule tables and deterministic checks, never a
//! model's free-text judgment, so the outcome is the same on any model.
//!
//! - [`proposal`]: goal → plan schema check (owner and "done when" on every step).
//! - [`step`]: a step's family, hands-on/money/deletion flags, edit or read.
//! - [`worker`] / [`skills`]: the worker registry and the skill cards.
//! - [`route`]: the routing rule table.
//! - [`review`]: "done when" → deterministic probes; the [`Checks`] trait.
//! - [`order`]: the one work-order template every hand-off uses, draft
//!   parsing, and the hard-coded fan-out intent ("for sub agents").
//! - [`manager`]: the loop ([`Manager::tick`]), autonomy gate, escalation, batches.
//! - [`standup`]: the daily standup text.
//!
//! # Hosting the loop (app today, daemon later)
//!
//! ```ignore
//! let mut m = Manager::new(Settings { enabled: true, autonomy: Autonomy::Ask, ..Default::default() });
//! loop {
//!     let actions: Vec<Action> = m.tick(now_ms, &workers, &plans, &checks);
//!     // show/announce actions; persist `m` (it is serde) between ticks
//! }
//! ```
//! The host implements three traits: [`Workers`] (list, start, outcome,
//! busy, spent today), [`PlanStore`] (plans, apply as the AI, create,
//! privacy, artifacts, handoff) and [`Checks`] (named check, file exists,
//! file matches). Nothing here blocks, spawns or talks to a network.

pub mod manager;
pub mod order;
pub mod proposal;
pub mod review;
pub mod route;
pub mod skills;
pub mod standup;
pub mod step;
pub mod worker;

pub use manager::{fan_out_proposal, gate, marker, marker_of, Action, Autonomy, Batch, Decision, Gate, Manager, PlanStore, QueueItem, RunResult, Settings, StartReq, Workers};
pub use order::{Artifact, WorkOrder};
pub use review::{CheckOutcome, Checks};
pub use route::Rules;
pub use skills::{Family, SkillCards, Tier};
pub use worker::Worker;

/// Fan a draft out as plan steps: validate, create the plan, open a batch.
/// Returns the new plan's id. The next [`Manager::tick`]s start the steps
/// one at a time and end with one [`Action::Summary`] for `thread`.
pub fn fan_out(m: &mut Manager, request: &str, draft: &Artifact, thread: Option<String>, prefer: Option<String>, plans: &dyn PlanStore, now_ms: u64) -> Result<String, String> {
    let p = fan_out_proposal(request, draft)?;
    let id = plans.create(&p)?;
    m.start_batch(&id, thread, prefer, now_ms);
    Ok(id)
}

#[cfg(test)]
mod tests;
