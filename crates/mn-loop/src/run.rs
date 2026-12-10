//! The run: its explicit phase machine, limits, usage, events, journal and
//! outcome. A [`Run`] is a complete serde snapshot: saved mid-way it resumes
//! by replaying its journal (see `Runner::resume`), and the UI can draw every
//! step from `events`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{ModelProfile, StepReply, Tier};
use crate::objective::ObjectiveId;
use crate::recipes::Job;
use crate::strategy::Strategy;
use crate::sweep::PassRecord;
use crate::tools::ToolOutcome;

/// Kernel states.
///
/// `Plan → Act → Observe → Check → (Reflect → Revise)* → Done | Ask | GiveUp`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Plan,
    Act,
    Observe,
    Check,
    Reflect,
    Revise,
    Done,
    Ask,
    GiveUp,
}

impl Phase {
    pub fn is_terminal(self) -> bool {
        matches!(self, Phase::Done | Phase::Ask | Phase::GiveUp)
    }

    /// The transition table. Any live phase may stop (Done/Ask/GiveUp).
    pub fn can_go(self, to: Phase) -> bool {
        use Phase::*;
        if self.is_terminal() {
            return false;
        }
        if to.is_terminal() || to == self {
            return true;
        }
        matches!(
            (self, to),
            (Plan, Act | Observe)
                | (Act, Observe | Check | Reflect)
                | (Observe, Act | Check | Plan | Reflect)
                | (Check, Reflect | Act | Observe | Plan)
                | (Reflect, Revise | Act | Check | Plan | Observe)
                | (Revise, Act | Check | Observe | Reflect)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Completed,
    NeedsHuman,
    MaxSteps,
    MaxTokens,
    MaxToolCalls,
    WallTime,
    NoProgress,
    Looping,
    MissingTool,
    ModelError,
    /// A step's output never met its contract (and escalation did not help).
    ContractNotMet,
    /// The project check kept failing.
    CheckFailed,
    /// The answer could not be backed by citations or checks; refused.
    Unverified,
    Cancelled,
    /// The paid tier's own budget (calls, tokens or cost) is used up. The
    /// cleanup stage catches it and finishes; it never ends a sweep early.
    PaidBudget,
    /// An unverified edit could not be undone (the file needs restoring
    /// from history by hand).
    RevertFailed,
}

impl StopReason {
    pub fn phase(self) -> Phase {
        match self {
            StopReason::Completed => Phase::Done,
            StopReason::NeedsHuman => Phase::Ask,
            _ => Phase::GiveUp,
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            StopReason::Completed => "finished",
            StopReason::NeedsHuman => "needs you",
            StopReason::MaxSteps => "hit the model-call limit",
            StopReason::MaxTokens => "hit the token budget",
            StopReason::MaxToolCalls => "hit the tool-call limit",
            StopReason::WallTime => "ran out of time",
            StopReason::NoProgress => "made no progress",
            StopReason::Looping => "was going round in circles",
            StopReason::MissingTool => "is missing a tool",
            StopReason::ModelError => "the model kept failing",
            StopReason::ContractNotMet => "could not produce an output that passes its checks",
            StopReason::CheckFailed => "the check kept failing",
            StopReason::Unverified => "could not back the answer with evidence",
            StopReason::Cancelled => "was cancelled",
            StopReason::PaidBudget => "used up the paid-tier budget",
            StopReason::RevertFailed => "could not undo one of its own edits",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub reason: StopReason,
    pub summary: String,
}

/// Hard limits. Every one is enforced by the kernel before a call is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Model calls (including escalated ones).
    pub max_steps: u32,
    /// Prompt + completion tokens.
    pub max_tokens: u32,
    pub max_tool_calls: u32,
    /// Time spent in model and tool calls.
    pub max_wall_ms: u64,
    /// Consecutive iterations without any progress signal.
    pub max_no_progress: u32,
    /// Fix/retry rounds a recipe may run.
    pub max_iterations: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_steps: 40, max_tokens: 80_000, max_tool_calls: 60, max_wall_ms: 15 * 60 * 1000, max_no_progress: 3, max_iterations: 4 }
    }
}

impl Limits {
    /// Scaled to the tier: small models get more (cheaper, shorter) steps.
    pub fn for_tier(tier: Tier) -> Self {
        let mut l = Limits::default();
        match tier {
            Tier::Tiny => {
                l.max_steps = 60;
                l.max_iterations = 5;
            }
            Tier::Small => l.max_steps = 48,
            Tier::Large | Tier::Cloud => {
                l.max_steps = 24;
                l.max_iterations = 3;
            }
        }
        l
    }

    /// The tier's limits, widened for jobs that need it: a sweep re-runs the
    /// scope's checks after every fix (many tool calls) and adds the paid
    /// tier's own caps on top of the local share.
    pub fn for_job(job: &Job, tier: Tier) -> Self {
        let mut l = Limits::for_tier(tier);
        if let Job::Sweep { sweep, cleanup, .. } = job {
            let paid = cleanup.as_ref().map(|c| &c.budget);
            l.max_tool_calls = 400;
            l.max_steps = l.max_steps.max(sweep.max_passes * 3 + 4) + paid.map_or(0, |b| b.max_calls);
            l.max_tokens += paid.map_or(0, |b| b.max_tokens);
            l.max_wall_ms = 30 * 60 * 1000;
        }
        l
    }
}

/// Price of a tier, in micro-dollars per million tokens (integers, so a
/// snapshot compares exactly). `$3/Mtok` is `3_000_000`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pricing {
    pub input_micros_per_mtok: u64,
    pub output_micros_per_mtok: u64,
}

impl Pricing {
    pub fn per_mtok(input_usd: f64, output_usd: f64) -> Self {
        Pricing { input_micros_per_mtok: (input_usd * 1e6).round() as u64, output_micros_per_mtok: (output_usd * 1e6).round() as u64 }
    }
    /// Cost of a call in micro-dollars.
    pub fn cost_micros(&self, prompt_tokens: u32, completion_tokens: u32) -> u64 {
        (u64::from(prompt_tokens) * self.input_micros_per_mtok + u64::from(completion_tokens) * self.output_micros_per_mtok) / 1_000_000
    }
}

/// Micro-dollars as `$0.0123`.
pub fn usd(micros: u64) -> String {
    let d = micros as f64 / 1e6;
    if micros == 0 || d >= 0.01 {
        format!("${d:.4}")
    } else {
        format!("${d:.6}")
    }
}

/// The paid tier's own caps, separate from the run's [`Limits`]. Enforced by
/// the kernel before every escalated call while it is set (the cleanup
/// stage); the worst case of the next call (prompt estimate + its token cap)
/// must fit, so a cap is never exceeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidBudget {
    pub max_calls: u32,
    /// Prompt + completion tokens.
    pub max_tokens: u32,
    /// Micro-dollars; 0 means no cost cap.
    pub max_cost_micros: u64,
    pub pricing: Pricing,
}

impl Default for PaidBudget {
    fn default() -> Self {
        PaidBudget { max_calls: 8, max_tokens: 40_000, max_cost_micros: 0, pricing: Pricing::default() }
    }
}

impl PaidBudget {
    /// Why the next escalated call (about `prompt` tokens in, at most
    /// `max_completion` out) does not fit, or `None` when it does.
    pub fn refuse(&self, used: &Usage, prompt: u32, max_completion: u32) -> Option<String> {
        if used.escalated_calls >= self.max_calls {
            return Some(format!("{} of {} paid calls used", used.escalated_calls, self.max_calls));
        }
        let (have, need) = (used.escalated_tokens(), prompt + max_completion);
        if have + need > self.max_tokens {
            return Some(format!("the next paid call may need {need} tokens and {} of {} tokens are left", self.max_tokens.saturating_sub(have), self.max_tokens));
        }
        if self.max_cost_micros > 0 {
            let spent = self.spent_micros(used);
            let worst = self.pricing.cost_micros(used.escalated_prompt_tokens + prompt, used.escalated_completion_tokens + max_completion);
            if worst > self.max_cost_micros {
                return Some(format!("the next paid call may cost up to {} and {} of {} is left", usd(worst - spent), usd(self.max_cost_micros.saturating_sub(spent)), usd(self.max_cost_micros)));
            }
        }
        None
    }
    /// Cost so far in micro-dollars.
    pub fn spent_micros(&self, used: &Usage) -> u64 {
        self.pricing.cost_micros(used.escalated_prompt_tokens, used.escalated_completion_tokens)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub model_calls: u32,
    pub escalated_calls: u32,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub tool_calls: u32,
    pub wall_ms: u64,
    pub iterations: u32,
    pub no_progress_streak: u32,
    /// Tokens of escalated calls (the paid tier in a sweep's cleanup stage).
    #[serde(default)]
    pub escalated_prompt_tokens: u32,
    #[serde(default)]
    pub escalated_completion_tokens: u32,
}

impl Usage {
    pub fn tokens(&self) -> u32 {
        self.prompt_tokens + self.completion_tokens
    }
    pub fn escalated_tokens(&self) -> u32 {
        self.escalated_prompt_tokens + self.escalated_completion_tokens
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub model_calls: u32,
    pub tokens: u32,
    pub tool_calls: u32,
    pub wall_ms: u64,
}

impl Left {
    pub fn of(l: &Limits, u: &Usage) -> Left {
        Left {
            model_calls: l.max_steps.saturating_sub(u.model_calls),
            tokens: l.max_tokens.saturating_sub(u.tokens()),
            tool_calls: l.max_tool_calls.saturating_sub(u.tool_calls),
            wall_ms: l.max_wall_ms.saturating_sub(u.wall_ms),
        }
    }
}

/// One recorded side effect; replayed on resume instead of calling again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    Model { key: u64, reply: Result<StepReply, String>, ms: u64, escalated: Option<Tier> },
    Tool { key: u64, outcome: ToolOutcome, ms: u64 },
}

/// What a finished run produced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub answer: Option<String>,
    /// `path:line` or `[n] url` strings backing the answer.
    pub citations: Vec<String>,
    pub files_changed: Vec<String>,
    /// For plan_project: the plan as Markdown.
    pub plan_markdown: Option<String>,
    /// Questions for the human (Ask).
    pub questions: Vec<String>,
    /// Everything shown as scratchpad, in order.
    pub scratchpad: Vec<String>,
    /// Recipe-specific extras (bbox before/after, accepted objective output, ...).
    pub data: Value,
}

/// Progress signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressKind {
    NewInformation,
    FileChanged,
    CheckFixed,
    FewerErrors,
    PlanStepDone,
    Accepted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    RunStarted { recipe: String, goal: String, model: String, tier: Tier, strategies: Vec<String> },
    PhaseChanged { from: Phase, to: Phase },
    StepStarted { step: u32, role: String, objective: ObjectiveId, strategy: String, prompt_tokens: u32, attempt: u32, grammar: bool },
    ModelReply { step: u32, text: String, parsed: Option<Value>, accepted: bool, problems: Vec<String> },
    ToolCalled { name: String, args: Value, ok: bool, output: String },
    CheckResult { name: String, passed: bool, errors: usize, summary: String },
    Decision { why: String },
    Scratchpad { label: String, text: String },
    Progress { kind: ProgressKind, detail: String },
    Escalated { tier: Tier, why: String },
    Budget { used: Usage, left: Left },
    /// A pipeline stage begins (sweep: `local sweep`, `cleanup`, `final verification`).
    Stage { name: String, detail: String },
    /// One sweep pass: the issue, the verdict and the quality before/after.
    SweepPass { pass: PassRecord },
    Done { summary: String },
    Ask { question: String },
    GiveUp { reason: StopReason, summary: String },
}

/// A whole run, serialisable at any point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub job: Job,
    pub profile: ModelProfile,
    pub strategies: Vec<Strategy>,
    pub limits: Limits,
    pub phase: Phase,
    pub usage: Usage,
    pub events: Vec<Event>,
    pub journal: Vec<Entry>,
    pub outcome: Outcome,
    pub stop: Option<Stop>,
    /// Paused mid-way (not terminal): resume with `Runner::resume`.
    pub paused: bool,
    /// The assistant's name in the identity line of every prompt (the user
    /// may rename it). The same for every model and size class.
    #[serde(default = "default_identity")]
    pub identity_name: String,
}

fn default_identity() -> String {
    crate::objective::DEFAULT_IDENTITY.to_string()
}

impl Run {
    pub fn new(id: impl Into<String>, job: Job, profile: ModelProfile, strategies: Vec<Strategy>, limits: Limits) -> Run {
        Run {
            id: id.into(),
            job,
            profile,
            strategies,
            limits,
            phase: Phase::Plan,
            usage: Usage::default(),
            events: vec![],
            journal: vec![],
            outcome: Outcome::default(),
            stop: None,
            paused: false,
            identity_name: default_identity(),
        }
    }

    pub fn goal(&self) -> String {
        self.job.goal()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("run serialises")
    }

    pub fn from_json(s: &str) -> Result<Run, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }

    pub fn stop_reason(&self) -> Option<StopReason> {
        self.stop.as_ref().map(|s| s.reason)
    }
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn phase_table() {
        assert!(Phase::Plan.can_go(Phase::Act));
        assert!(Phase::Check.can_go(Phase::Reflect));
        assert!(Phase::Reflect.can_go(Phase::Revise));
        assert!(Phase::Revise.can_go(Phase::Check));
        assert!(Phase::Act.can_go(Phase::GiveUp));
        assert!(!Phase::Plan.can_go(Phase::Revise));
        assert!(!Phase::Done.can_go(Phase::Act));
    }
}
