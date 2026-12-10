//! `resolve(role, cx)`: the first agent in the role's list that may run now.
//!
//! Hard rules, whatever the list says:
//! - a private or local-only role (or a turn whose context holds local-only
//!   items, or a project with cloud turned off) never resolves to a cloud agent;
//! - agent CLIs never fill roles they cannot (autocomplete, embeddings, vision, quick);
//! - an agent in its quota/rate-limit cooldown is skipped;
//! - a role's cost caps skip agents that would pass them;
//! - with "second opinion" the agent's vendor differs from the coder's.

use crate::backend::{AgentKind, AgentRef, CostModel, RunMode, Vendor};
use crate::builtin::ModelInfo;
use crate::detect::{Detection, QuotaState};
use crate::event::ErrorKind;
use crate::quota::{describe_wait, QuotaBook};
use crate::roles::{cost_rank, privacy_label, vendor_of, Condition, Privacy, Role, RoleAssignments, RoleBudget};
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Everything routing needs to know right now.
#[derive(Debug, Clone, Default)]
pub struct ResolveCx {
    /// Models in the app's pool.
    pub models: Vec<ModelInfo>,
    /// Last detect() of each agent CLI (missing = not checked yet, assumed usable).
    pub agents: BTreeMap<AgentKind, Detection>,
    pub quota: QuotaBook,
    pub now_ms: u64,
    /// No network (or the user said so).
    pub offline: bool,
    /// The project's privacy policy allows cloud models at all.
    pub cloud_allowed: bool,
    /// The turn's context includes local-only items.
    pub local_only_context: bool,
    /// Spent today per role (USD), for `max_usd_per_day`.
    pub spent_today: BTreeMap<Role, f64>,
    /// Estimated cost of this task on every metered agent, for
    /// `max_usd_per_run` (overrides the per-model estimate from `prices`).
    pub est_usd: Option<f64>,
    /// Estimated tokens of one run (brief plus a reply allowance), from
    /// [`ResolveCx::with_estimate`].
    pub est_tokens: Option<u64>,
    /// USD per million tokens (in, out) per pool model id, from the model
    /// registry; models without a price get no USD estimate.
    pub prices: BTreeMap<String, (f64, f64)>,
    /// The agent that produced the work under review (second-opinion rule).
    pub coder: Option<AgentRef>,
    /// Agents that already failed this turn.
    pub exclude: Vec<AgentRef>,
}

/// Tokens a reply is assumed to take when estimating a run before it starts.
/// A lower bound for agent CLIs (they take several turns): the caps are
/// checked again against the usage the run reports while it runs.
pub const REPLY_TOKENS: u64 = 2_000;

impl ResolveCx {
    /// Estimate a run from the size of what will be sent (about four
    /// characters per token) plus [`REPLY_TOKENS`].
    pub fn with_estimate(mut self, prompt_chars: usize) -> Self {
        self.est_tokens = Some(prompt_chars as u64 / 4 + REPLY_TOKENS);
        self
    }

    /// Estimated USD of one run on `agent`: the fixed estimate if set, else
    /// the model's registry price applied to the token estimate.
    pub fn est_usd_for(&self, agent: &AgentRef) -> Option<f64> {
        if self.est_usd.is_some() {
            return self.est_usd;
        }
        let tokens = self.est_tokens?;
        let (pin, pout) = *self.prices.get(agent.model.as_deref()?)?;
        let input = tokens.saturating_sub(REPLY_TOKENS);
        Some((input as f64 * pin + REPLY_TOKENS as f64 * pout) / 1e6)
    }
}

impl RoleBudget {
    /// A run's reported usage is over a per-run cap: why, for the stop notice.
    pub fn over_run(&self, tokens: u64, cost_usd: Option<f64>) -> Option<String> {
        if let (Some(cap), Some(c)) = (self.max_usd_per_run, cost_usd) {
            if c > cap {
                return Some(format!("${c:.2} used > ${cap:.2} per run"));
            }
        }
        match self.max_tokens_per_run {
            Some(cap) if tokens > cap => Some(format!("{tokens} tokens used > {cap} tokens per run")),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum SkipReason {
    Privacy { needed: Privacy },
    CloudDisabled,
    LocalOnlyContext,
    CannotFillRole,
    Unavailable { problem: String },
    Cooldown { kind: ErrorKind, until_ms: u64, message: String },
    Offline,
    Budget { cap: String },
    SameVendor { vendor: Vendor },
    Excluded,
    /// Its condition (on-limit / offline) did not hold.
    Condition,
    /// A symbolic model (`model:@local`) matched no usable model.
    NoSuchModel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skip {
    pub agent: AgentRef,
    #[serde(flatten)]
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    pub role: Role,
    /// Concrete agent (symbolic models replaced by the pool model).
    pub agent: AgentRef,
    /// As written in the role's list.
    pub listed: AgentRef,
    pub index: usize,
    pub class: AgentClass,
    pub vendor: Vendor,
    pub cost: CostModel,
    pub mode: RunMode,
    pub privacy: Privacy,
    pub budget: Option<RoleBudget>,
    pub skipped: Vec<Skip>,
    /// For the UI when it is not the first choice: "Claude Code is out of
    /// quota (resets in 2 h) — using Antigravity".
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoAgent {
    pub role: Role,
    pub skipped: Vec<Skip>,
    pub message: String,
}

/// Facts about one candidate agent.
#[derive(Debug, Clone, PartialEq)]
struct Facts {
    agent: AgentRef,
    class: AgentClass,
    vendor: Vendor,
    cost: CostModel,
    problem: Option<String>,
}

/// Symbolic built-in models: `@local`, `@local-small`, `@cluster`,
/// `@private`, `@cloud`, `@embed`, `@vision`, `@autocomplete`.
pub fn pick_model<'a>(slot: &str, models: &'a [ModelInfo]) -> Option<&'a ModelInfo> {
    let tier = |m: &ModelInfo| match m.tier.as_str() {
        "cloud" => 4,
        "large" => 3,
        "small" => 2,
        "tiny" => 1,
        _ => 2,
    };
    let usable = models.iter().filter(|m| m.usable);
    let chat = |m: &&ModelInfo| !m.embeddings;
    let private_first = |m: &ModelInfo| match m.class {
        AgentClass::Local => 0,
        AgentClass::Cluster => 1,
        AgentClass::Cloud => 2,
    };
    match slot {
        "@local" => usable.filter(chat).filter(|m| m.class == AgentClass::Local).max_by_key(|m| tier(m)),
        "@local-small" => usable.filter(chat).filter(|m| m.class == AgentClass::Local).min_by_key(|m| tier(m)),
        "@cluster" => usable.filter(chat).filter(|m| m.class == AgentClass::Cluster).max_by_key(|m| tier(m)),
        "@private" => usable.filter(chat).filter(|m| m.class != AgentClass::Cloud).max_by_key(|m| (tier(m), -private_first(m))),
        "@cloud" => usable.filter(chat).filter(|m| m.class == AgentClass::Cloud).max_by_key(|m| tier(m)),
        "@embed" => usable.filter(|m| m.embeddings).min_by_key(|m| private_first(m)),
        "@vision" => usable.filter(|m| m.vision).min_by_key(|m| (private_first(m), -tier(m))),
        "@autocomplete" => usable.clone().filter(|m| m.autocomplete).min_by_key(|m| (private_first(m), tier(m))).or_else(|| pick_model("@local-small", models)),
        _ => None,
    }
}

fn facts(agent: &AgentRef, cx: &ResolveCx) -> Result<Facts, SkipReason> {
    match agent.kind {
        AgentKind::Builtin => {
            let id = agent.model.as_deref().unwrap_or_default();
            let m = if id.starts_with('@') {
                pick_model(id, &cx.models).ok_or(SkipReason::NoSuchModel)?
            } else {
                match cx.models.iter().find(|m| m.id == id) {
                    Some(m) => m,
                    None => return Err(SkipReason::Unavailable { problem: format!("{id} is not in the model list") }),
                }
            };
            let cost = match (m.class, m.metered) {
                (AgentClass::Cloud, true) => CostModel::Api,
                (AgentClass::Cloud, false) => CostModel::Subscription,
                _ => CostModel::Local,
            };
            Ok(Facts { agent: m.agent(), class: m.class, vendor: m.vendor(), cost, problem: (!m.usable).then(|| format!("{} is not usable right now", m.id)) })
        }
        AgentKind::Custom => {
            // Not detected by the roster; the start checks its binary.
            let info = crate::custom::info(&label(agent), "");
            Ok(Facts { agent: agent.clone(), class: info.class, vendor: vendor_of(agent), cost: info.caps.cost, problem: None })
        }
        kind => {
            let info = crate::backend::external(kind).expect("external backend").info();
            let problem = cx.agents.get(&kind).and_then(|d| if d.usable() { None } else { Some(d.problem.clone().unwrap_or_else(|| format!("{} is not available", info.label))) });
            let problem = problem.or_else(|| match cx.agents.get(&kind).map(|d| &d.quota) {
                Some(QuotaState::Exhausted { message, .. }) => Some(message.clone()),
                _ => None,
            });
            Ok(Facts { agent: agent.clone(), class: AgentClass::Cloud, vendor: vendor_of(agent), cost: info.caps.cost, problem })
        }
    }
}

fn allowed(class: AgentClass, p: Privacy) -> bool {
    match p {
        Privacy::Any => true,
        Privacy::Private => class != AgentClass::Cloud,
        Privacy::LocalOnly => class == AgentClass::Local,
    }
}

/// The privacy a turn runs under: role/assignment, tightened by the
/// project's policy and the turn's context.
pub fn effective_privacy(role: Role, a: &RoleAssignments, cx: &ResolveCx) -> Privacy {
    let mut p = a.get(role).privacy(role);
    if !cx.cloud_allowed || cx.local_only_context {
        p = p.max(Privacy::Private);
    }
    p
}

pub fn resolve(role: Role, a: &RoleAssignments, cx: &ResolveCx) -> Result<Resolution, NoAgent> {
    let assignment = a.get(role);
    let spec = role.spec();
    let privacy = effective_privacy(role, a, cx);
    let mut skipped: Vec<Skip> = Vec::new();
    let coder_vendor = if assignment.second_opinion { cx.coder.as_ref().map(vendor_of) } else { None };
    let limit_seen = |s: &[Skip]| s.iter().any(|k| matches!(k.reason, SkipReason::Cooldown { kind: ErrorKind::Quota | ErrorKind::RateLimit, .. }));
    let net_seen = |s: &[Skip]| s.iter().any(|k| matches!(k.reason, SkipReason::Cooldown { kind: ErrorKind::Network, .. } | SkipReason::Offline));

    for (index, c) in assignment.candidates.iter().enumerate() {
        let skip = |reason: SkipReason, skipped: &mut Vec<Skip>| skipped.push(Skip { agent: c.agent.clone(), reason });
        let ok_condition = match c.when {
            Condition::Always => true,
            Condition::OnLimit => limit_seen(&skipped),
            Condition::Offline => cx.offline || net_seen(&skipped),
        };
        if !ok_condition {
            skip(SkipReason::Condition, &mut skipped);
            continue;
        }
        if c.agent.kind != AgentKind::Builtin && !spec.needs.agents_ok {
            skip(SkipReason::CannotFillRole, &mut skipped);
            continue;
        }
        let f = match facts(&c.agent, cx) {
            Ok(f) => f,
            Err(r) => {
                skip(r, &mut skipped);
                continue;
            }
        };
        if cx.exclude.iter().any(|x| *x == f.agent || *x == c.agent) {
            skip(SkipReason::Excluded, &mut skipped);
            continue;
        }
        // Privacy before anything else that might leak a reason to use it.
        if !allowed(f.class, privacy) {
            let reason = if !allowed(f.class, a.get(role).privacy(role)) {
                SkipReason::Privacy { needed: privacy }
            } else if cx.local_only_context {
                SkipReason::LocalOnlyContext
            } else {
                SkipReason::CloudDisabled
            };
            skip(reason, &mut skipped);
            continue;
        }
        if cx.offline && f.class == AgentClass::Cloud {
            skip(SkipReason::Offline, &mut skipped);
            continue;
        }
        if let Some(p) = f.problem {
            skip(SkipReason::Unavailable { problem: p }, &mut skipped);
            continue;
        }
        if let Some(cd) = cx.quota.blocked(&f.agent.quota_key(), cx.now_ms) {
            skip(SkipReason::Cooldown { kind: cd.kind, until_ms: cd.until_ms, message: cd.message.clone() }, &mut skipped);
            continue;
        }
        if let (Some(b), true) = (assignment.budget, f.cost != CostModel::Local) {
            if let Some(cap) = over_budget(&b, role, cx, cx.est_usd_for(&f.agent)) {
                skip(SkipReason::Budget { cap }, &mut skipped);
                continue;
            }
        }
        if let Some(v) = coder_vendor {
            if f.vendor == v && v != Vendor::Other {
                skip(SkipReason::SameVendor { vendor: v }, &mut skipped);
                continue;
            }
        }
        let note = (!skipped.is_empty()).then(|| fallback_note(&skipped, &f.agent));
        return Ok(Resolution { role, agent: f.agent, listed: c.agent.clone(), index, class: f.class, vendor: f.vendor, cost: f.cost, mode: spec.mode, privacy, budget: assignment.budget, skipped, note });
    }
    let message = if assignment.candidates.is_empty() {
        format!("No agent is assigned to {}. Pick one in Settings › Agents › Roles.", spec.label)
    } else {
        format!("No agent can take the {} role right now: {}", spec.label, skipped.iter().map(|s| format!("{} ({})", label(&s.agent), reason_text(&s.reason, cx.now_ms))).collect::<Vec<_>>().join("; "))
    };
    Err(NoAgent { role, skipped, message })
}

fn over_budget(b: &RoleBudget, role: Role, cx: &ResolveCx, est_usd: Option<f64>) -> Option<String> {
    if let (Some(cap), Some(est)) = (b.max_usd_per_run, est_usd) {
        if est > cap {
            return Some(format!("${est:.2} estimated > ${cap:.2} per run"));
        }
    }
    if let (Some(cap), Some(est)) = (b.max_tokens_per_run, cx.est_tokens) {
        if est > cap {
            return Some(format!("{est} tokens estimated > {cap} per run"));
        }
    }
    if let Some(cap) = b.max_usd_per_day {
        let spent = cx.spent_today.get(&role).copied().unwrap_or(0.0);
        if spent + est_usd.unwrap_or(0.0) > cap {
            return Some(format!("${spent:.2} spent today, cap ${cap:.2}"));
        }
    }
    None
}

/// Short human name for an agent.
pub fn label(a: &AgentRef) -> String {
    match (a.kind, a.model.as_deref()) {
        (AgentKind::Builtin, Some(m)) => m.rsplit('/').next().unwrap_or(m).to_string(),
        (k, m) if a.instance.is_some() => {
            let i = a.instance.as_deref().unwrap_or_default();
            match m {
                Some(m) => format!("{i} ({}, {m})", k.label()),
                None => format!("{i} ({})", k.label()),
            }
        }
        (k, Some(m)) => format!("{} ({m})", k.label()),
        (k, None) => k.label().to_string(),
    }
}

pub fn reason_text(r: &SkipReason, now_ms: u64) -> String {
    match r {
        SkipReason::Privacy { needed } => format!("role is {}", privacy_label(*needed)),
        SkipReason::CloudDisabled => "cloud models are off for this project".into(),
        SkipReason::LocalOnlyContext => "this conversation includes local-only items".into(),
        SkipReason::CannotFillRole => "agent CLIs cannot fill this role".into(),
        SkipReason::Unavailable { problem } => problem.clone(),
        SkipReason::Cooldown { kind, until_ms, .. } => {
            let what = match kind {
                ErrorKind::Quota => "out of quota",
                ErrorKind::RateLimit => "rate limited",
                ErrorKind::Auth => "not logged in",
                ErrorKind::Network => "unreachable",
                _ => "failing",
            };
            format!("{what}, retry {}", describe_wait(until_ms.saturating_sub(now_ms)))
        }
        SkipReason::Offline => "offline".into(),
        SkipReason::Budget { cap } => format!("over budget: {cap}"),
        SkipReason::SameVendor { .. } => "same vendor as the coder (second opinion)".into(),
        SkipReason::Excluded => "already failed this turn".into(),
        SkipReason::Condition => "only used as a conditional fallback".into(),
        SkipReason::NoSuchModel => "no matching model is set up".into(),
    }
}

fn fallback_note(skipped: &[Skip], chosen: &AgentRef) -> String {
    // The first real reason (not a conditional skip) explains the switch.
    let s = skipped.iter().find(|s| s.reason != SkipReason::Condition).unwrap_or(&skipped[0]);
    format!("{}: {} — using {}", label(&s.agent), reason_text(&s.reason, 0).split(", retry").next().unwrap_or(""), label(chosen))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub agent: AgentRef,
    /// "Antigravity is out of quota (retry in 2 h). Use Claude Code instead?"
    pub text: String,
}

/// After `failed` reported `kind`: note it in the quota book (caller
/// persists the book) and propose the next agent for the role.
pub fn after_failure(role: Role, a: &RoleAssignments, cx: &mut ResolveCx, failed: &AgentRef, kind: ErrorKind, retry_after_ms: Option<u64>, message: &str) -> Option<Suggestion> {
    cx.quota.note(&failed.quota_key(), kind, retry_after_ms, message, cx.now_ms);
    if !kind.falls_back() {
        return None;
    }
    cx.exclude.push(failed.clone());
    let r = resolve(role, a, cx).ok()?;
    let why = match kind {
        ErrorKind::Quota => "is out of quota",
        ErrorKind::RateLimit => "is rate limited",
        ErrorKind::Auth => "is not logged in",
        ErrorKind::Network => "cannot be reached",
        ErrorKind::Unsupported => "does not support this",
        _ => "failed",
    };
    let wait = cx.quota.blocked(&failed.quota_key(), cx.now_ms).map(|c| format!(" (retry {})", describe_wait(c.until_ms - cx.now_ms))).unwrap_or_default();
    Some(Suggestion { text: format!("{} {why}{wait}. Use {} instead?", label(failed), label(&r.agent)), agent: r.agent })
}

/// Agents ordered cheapest first (for the "Cheapest" preset and the picker).
pub fn by_cost(mut agents: Vec<(AgentRef, CostModel)>) -> Vec<AgentRef> {
    agents.sort_by_key(|(_, c)| cost_rank(*c));
    agents.into_iter().map(|(a, _)| a).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::{Candidate, RoleAssignment, VERSION};

    fn m(id: &str, class: AgentClass, tier: &str) -> ModelInfo {
        ModelInfo { id: id.into(), provider: id.split('/').next().unwrap().into(), tier: tier.into(), class, usable: true, autocomplete: false, vision: false, embeddings: false, context_tokens: None, metered: class == AgentClass::Cloud }
    }

    fn cx() -> ResolveCx {
        ResolveCx {
            models: vec![
                m("engine/qwen3.5-9b", AgentClass::Local, "small"),
                m("engine/qwen3.5-0.8b", AgentClass::Local, "tiny"),
                m("node3/qwen3.5-27b", AgentClass::Cluster, "large"),
                m("anthropic/claude-sonnet-5-5", AgentClass::Cloud, "cloud"),
            ],
            cloud_allowed: true,
            now_ms: 1_000_000,
            ..Default::default()
        }
    }

    fn roles(role: Role, a: RoleAssignment) -> RoleAssignments {
        let mut r = RoleAssignments { version: VERSION, preset: None, roles: Default::default() };
        r.roles.insert(role, a);
        r
    }

    fn coder_chain() -> RoleAssignments {
        roles(
            Role::Coder,
            RoleAssignment {
                candidates: vec![Candidate::new("claude-code"), Candidate::new("antigravity").when(Condition::OnLimit), Candidate::new("model:engine/qwen3.5-9b").when(Condition::Offline)],
                ..Default::default()
            },
        )
    }

    #[test]
    fn first_usable_wins() {
        let r = resolve(Role::Coder, &coder_chain(), &cx()).unwrap();
        assert_eq!(r.agent.to_string(), "claude-code");
        assert!(r.skipped.is_empty() && r.note.is_none());
        assert_eq!(r.mode, RunMode::Edit);
    }

    #[test]
    fn quota_falls_back_to_on_limit_candidate() {
        let mut c = cx();
        c.quota.note("claude-code", ErrorKind::Quota, Some(2 * 3_600_000), "usage limit", c.now_ms);
        let r = resolve(Role::Coder, &coder_chain(), &c).unwrap();
        assert_eq!(r.agent.to_string(), "antigravity");
        assert!(r.note.as_deref().unwrap().contains("out of quota"), "{:?}", r.note);
        // Not installed is not a quota problem: the on-limit candidate is not used.
        let mut c = cx();
        c.agents.insert(AgentKind::ClaudeCode, Detection::missing("claude", ""));
        let e = resolve(Role::Coder, &coder_chain(), &c).unwrap_err();
        assert!(e.skipped.iter().any(|s| s.reason == SkipReason::Condition));
        assert!(e.message.contains("No agent can take the Coder role"));
    }

    #[test]
    fn offline_goes_local() {
        let mut c = cx();
        c.offline = true;
        let r = resolve(Role::Coder, &coder_chain(), &c).unwrap();
        assert_eq!(r.agent.to_string(), "model:engine/qwen3.5-9b");
        assert_eq!(r.class, AgentClass::Local);
    }

    #[test]
    fn local_only_role_never_resolves_to_cloud() {
        let a = roles(Role::Chat, RoleAssignment { privacy: Some(Privacy::LocalOnly), ..RoleAssignment::of(&["claude-code", "model:anthropic/claude-sonnet-5-5", "model:node3/qwen3.5-27b", "model:@cloud", "model:engine/qwen3.5-9b"]) });
        let r = resolve(Role::Chat, &a, &cx()).unwrap();
        assert_eq!(r.agent.to_string(), "model:engine/qwen3.5-9b");
        assert_eq!(r.skipped.len(), 4);
        assert!(r.skipped.iter().all(|s| matches!(s.reason, SkipReason::Privacy { needed: Privacy::LocalOnly })));
        // Only cloud listed: no agent, never a cloud one.
        let a = roles(Role::Chat, RoleAssignment { privacy: Some(Privacy::LocalOnly), ..RoleAssignment::of(&["claude-code", "codex", "model:@cloud"]) });
        assert!(resolve(Role::Chat, &a, &cx()).is_err());
        // Private allows the cluster.
        let a = roles(Role::Chat, RoleAssignment { privacy: Some(Privacy::Private), ..RoleAssignment::of(&["antigravity", "model:@private"]) });
        assert_eq!(resolve(Role::Chat, &a, &cx()).unwrap().agent.to_string(), "model:node3/qwen3.5-27b");
    }

    #[test]
    fn project_policy_and_context_tighten_privacy() {
        let a = roles(Role::Coder, RoleAssignment::of(&["claude-code", "model:@local"]));
        let mut c = cx();
        c.cloud_allowed = false;
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert_eq!(r.skipped[0].reason, SkipReason::CloudDisabled);
        assert_eq!(r.agent.to_string(), "model:engine/qwen3.5-9b");
        let mut c = cx();
        c.local_only_context = true;
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert_eq!(r.skipped[0].reason, SkipReason::LocalOnlyContext);
        // Embeddings are private by default even if the assignment says any.
        let a = roles(Role::Embeddings, RoleAssignment { privacy: Some(Privacy::Any), ..RoleAssignment::of(&["model:anthropic/claude-sonnet-5-5"]) });
        assert!(resolve(Role::Embeddings, &a, &cx()).is_err());
    }

    #[test]
    fn agents_cannot_fill_streaming_roles() {
        let a = roles(Role::Autocomplete, RoleAssignment::of(&["claude-code", "model:@autocomplete"]));
        let r = resolve(Role::Autocomplete, &a, &cx()).unwrap();
        assert_eq!(r.skipped[0].reason, SkipReason::CannotFillRole);
        assert_eq!(r.agent.to_string(), "model:engine/qwen3.5-0.8b", "falls back to the smallest local model");
    }

    #[test]
    fn cost_caps() {
        let budget = RoleBudget { max_usd_per_run: Some(0.5), max_usd_per_day: Some(2.0), max_tokens_per_run: None };
        let a = roles(Role::Coder, RoleAssignment { budget: Some(budget), ..RoleAssignment::of(&["model:anthropic/claude-sonnet-5-5", "model:engine/qwen3.5-9b"]) });
        let mut c = cx();
        c.est_usd = Some(0.8);
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert!(matches!(r.skipped[0].reason, SkipReason::Budget { .. }));
        assert_eq!(r.class, AgentClass::Local, "local models are never over budget");
        let mut c = cx();
        c.est_usd = Some(0.1);
        c.spent_today.insert(Role::Coder, 1.95);
        assert!(matches!(resolve(Role::Coder, &a, &c).unwrap().skipped[0].reason, SkipReason::Budget { .. }));
        c.spent_today.insert(Role::Coder, 0.5);
        assert_eq!(resolve(Role::Coder, &a, &c).unwrap().class, AgentClass::Cloud);
    }

    #[test]
    fn estimates_from_prompt_size_and_prices_enforce_caps() {
        // ~40k characters of brief: about 10k tokens in, plus the reply allowance.
        let c = cx().with_estimate(40_000);
        assert_eq!(c.est_tokens, Some(10_000 + REPLY_TOKENS));
        // Token cap: a metered model whose brief alone is over the cap is skipped.
        let budget = RoleBudget { max_tokens_per_run: Some(8_000), ..Default::default() };
        let a = roles(Role::Coder, RoleAssignment { budget: Some(budget), ..RoleAssignment::of(&["model:anthropic/claude-sonnet-5-5", "model:engine/qwen3.5-9b"]) });
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert!(matches!(&r.skipped[0].reason, SkipReason::Budget { cap } if cap.contains("tokens")), "{:?}", r.skipped);
        assert_eq!(r.class, AgentClass::Local);
        // USD cap: priced from the registry ($3 in / $15 out per Mtok).
        let budget = RoleBudget { max_usd_per_run: Some(0.05), ..Default::default() };
        let a = roles(Role::Coder, RoleAssignment { budget: Some(budget), ..RoleAssignment::of(&["model:anthropic/claude-sonnet-5-5", "model:engine/qwen3.5-9b"]) });
        let mut c = cx().with_estimate(40_000);
        c.prices.insert("anthropic/claude-sonnet-5-5".into(), (3.0, 15.0));
        assert!((c.est_usd_for(&"model:anthropic/claude-sonnet-5-5".parse().unwrap()).unwrap() - (10_000.0 * 3.0 + REPLY_TOKENS as f64 * 15.0) / 1e6).abs() < 1e-9);
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert!(matches!(&r.skipped[0].reason, SkipReason::Budget { cap } if cap.contains("per run")), "{:?}", r.skipped);
        // A small prompt fits.
        let mut c = cx().with_estimate(400);
        c.prices.insert("anthropic/claude-sonnet-5-5".into(), (3.0, 15.0));
        assert_eq!(resolve(Role::Coder, &a, &c).unwrap().class, AgentClass::Cloud);
        // No price known: no USD estimate (the run's reported cost is checked while it runs).
        assert!(cx().with_estimate(400).est_usd_for(&"claude-code".parse().unwrap()).is_none());
    }

    #[test]
    fn running_usage_over_a_cap_stops_the_run() {
        let b = RoleBudget { max_usd_per_run: Some(1.0), max_tokens_per_run: Some(50_000), max_usd_per_day: None };
        assert_eq!(b.over_run(10_000, Some(0.5)), None);
        assert!(b.over_run(60_000, None).unwrap().contains("50000 tokens"));
        assert!(b.over_run(10_000, Some(1.2)).unwrap().contains("$1.00"));
        assert_eq!(RoleBudget::default().over_run(u64::MAX, Some(1e9)), None);
    }

    #[test]
    fn offline_skips_cloud_agents_with_a_reason() {
        let a = roles(Role::Coder, RoleAssignment::of(&["claude-code", "model:@local"]));
        let mut c = cx();
        c.offline = true;
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert_eq!(r.skipped[0].reason, SkipReason::Offline);
        assert!(r.note.as_deref().unwrap().contains("offline"));
    }

    #[test]
    fn reviewer_comes_from_a_different_vendor() {
        let a = roles(Role::Reviewer, RoleAssignment { second_opinion: true, ..RoleAssignment::of(&["claude-code", "antigravity:claude-sonnet-5-5-high", "antigravity", "codex"]) });
        let mut c = cx();
        c.coder = Some("claude-code:opus".parse().unwrap());
        let r = resolve(Role::Reviewer, &a, &c).unwrap();
        assert_eq!(r.agent.to_string(), "antigravity");
        assert_eq!(r.vendor, Vendor::Google);
        assert_eq!(r.skipped.len(), 2, "Claude Code and agy-running-Claude are both Anthropic");
        assert!(r.skipped.iter().all(|s| s.reason == SkipReason::SameVendor { vendor: Vendor::Anthropic }));
        // Without a known coder the rule has nothing to compare with.
        assert_eq!(resolve(Role::Reviewer, &a, &cx()).unwrap().agent.to_string(), "claude-code");
    }

    #[test]
    fn failure_suggests_next_agent_and_books_cooldown() {
        let a = roles(Role::Coder, RoleAssignment::of(&["antigravity", "claude-code", "model:@local"]));
        let mut c = cx();
        let s = after_failure(Role::Coder, &a, &mut c, &"antigravity".parse().unwrap(), ErrorKind::Quota, Some(3_600_000), "quota").unwrap();
        assert_eq!(s.agent.to_string(), "claude-code");
        assert!(s.text.starts_with("Antigravity is out of quota (retry in 1 h). Use Claude Code instead?"), "{}", s.text);
        // The book now skips agy for the next turn too.
        let mut next = cx();
        next.quota = c.quota.clone();
        assert_eq!(resolve(Role::Coder, &a, &next).unwrap().agent.to_string(), "claude-code");
        // A crash is not a reason to switch.
        let mut c = cx();
        assert!(after_failure(Role::Coder, &a, &mut c, &"antigravity".parse().unwrap(), ErrorKind::Other, None, "x").is_none());
    }

    #[test]
    fn symbolic_models() {
        let models = cx().models;
        assert_eq!(pick_model("@local", &models).unwrap().id, "engine/qwen3.5-9b");
        assert_eq!(pick_model("@local-small", &models).unwrap().id, "engine/qwen3.5-0.8b");
        assert_eq!(pick_model("@private", &models).unwrap().id, "node3/qwen3.5-27b");
        assert_eq!(pick_model("@cloud", &models).unwrap().id, "anthropic/claude-sonnet-5-5");
        assert!(pick_model("@embed", &models).is_none());
        assert!(pick_model("@nope", &models).is_none());
        let a = roles(Role::Embeddings, RoleAssignment::of(&["model:@embed"]));
        assert_eq!(resolve(Role::Embeddings, &a, &cx()).unwrap_err().skipped[0].reason, SkipReason::NoSuchModel);
    }

    #[test]
    fn excluded_and_unavailable() {
        let a = roles(Role::Coder, RoleAssignment::of(&["codex", "claude-code"]));
        let mut c = cx();
        let mut d = Detection::missing("codex", "");
        d.installed = true;
        d.version = Some("0.170.0".into());
        d.logged_in = Some(false);
        d.problem = Some("Codex is not logged in".into());
        c.agents.insert(AgentKind::Codex, d);
        let r = resolve(Role::Coder, &a, &c).unwrap();
        assert_eq!(r.skipped[0].reason, SkipReason::Unavailable { problem: "Codex is not logged in".into() });
        c.exclude.push("claude-code".parse().unwrap());
        assert!(resolve(Role::Coder, &a, &c).is_err());
        let empty = roles(Role::Cad, RoleAssignment::default());
        assert!(resolve(Role::Cad, &empty, &cx()).unwrap_err().message.contains("No agent is assigned"));
    }
}
