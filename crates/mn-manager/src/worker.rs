//! The worker registry: everyone the manager can hand a step to. Local models
//! (engine / LM Studio), cluster nodes, cloud models, agent CLIs, and the human.
//! Each worker carries its skill card, cost, privacy class and quota state;
//! the host builds the list ([`crate::Workers::list`]) and routing reads it.

use crate::skills::{self, ModelCard, SkillCards, Tier};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerKind {
    /// A model on this machine (`mn-engine`, LM Studio, Ollama).
    LocalModel,
    /// A model on one of the user's cluster nodes (`mn-cluster`): private.
    ClusterNode,
    /// A cloud model through an API key.
    CloudModel,
    /// Claude Code, Antigravity, Codex.
    AgentCli,
}

/// Where the work (and the project data in its brief) goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyClass {
    /// This machine or the user's own nodes.
    Private,
    /// Leaves the user's machines.
    Cloud,
}

/// How a worker is paid for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostClass {
    Local,
    Subscription,
    FreeTier,
    /// Billed per token.
    Metered,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Quota {
    #[default]
    Ok,
    /// Out of quota or rate limited until this time (unix ms).
    CoolingUntil { until_ms: u64, why: String },
}

impl Quota {
    pub fn left_at(&self, now_ms: u64) -> bool {
        match self {
            Quota::Ok => true,
            Quota::CoolingUntil { until_ms, .. } => now_ms >= *until_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worker {
    /// The agent ref `agents_start` understands: `model:engine/qwen3-4b`,
    /// `claude-code`, `antigravity:gemini-3.8-flash-low`.
    pub id: String,
    pub label: String,
    pub kind: WorkerKind,
    pub tier: Tier,
    pub privacy: PrivacyClass,
    pub cost: CostClass,
    /// Estimated USD for one step (0 for local, subscription and free tier).
    pub est_usd_per_step: f64,
    pub quota: Quota,
    pub usable: bool,
    /// The skill card for this worker, when the eval harness measured it.
    pub card: Option<ModelCard>,
}

/// Default USD estimate for one metered step when no skill card has a cost.
pub const DEFAULT_METERED_USD: f64 = 0.05;

impl Worker {
    /// A worker with defaults filled from its kind; the card (if any) wins for tier and cost.
    pub fn new(id: &str, label: &str, kind: WorkerKind, tier: Tier, cost: CostClass) -> Self {
        let privacy = match kind {
            WorkerKind::LocalModel | WorkerKind::ClusterNode => PrivacyClass::Private,
            WorkerKind::CloudModel | WorkerKind::AgentCli => PrivacyClass::Cloud,
        };
        let est = if cost == CostClass::Metered { DEFAULT_METERED_USD } else { 0.0 };
        Worker { id: id.into(), label: label.into(), kind, tier, privacy, cost, est_usd_per_step: est, quota: Quota::Ok, usable: true, card: None }
    }

    /// Attach the measured card: its tier replaces the guess, its cost the default.
    pub fn with_card(mut self, cards: Option<&SkillCards>) -> Self {
        if let Some(c) = cards.and_then(|c| skills::card(c, &self.id)).or_else(|| cards.and_then(|c| skills::card(c, self.id.trim_start_matches("model:")))) {
            if let Some(t) = skills::tier(c) {
                self.tier = t;
            }
            if self.cost == CostClass::Metered && c.cost_usd > 0.0 {
                self.est_usd_per_step = c.cost_usd;
            }
            self.card = Some(c.clone());
        }
        self
    }

    /// The default tier of an agent CLI (Claude Code and Codex are strong
    /// cloud agents; Antigravity's free tier runs Gemini Flash).
    pub fn cli_tier(id: &str) -> Tier {
        if id.starts_with("antigravity") || id.starts_with("agy") {
            Tier::CloudFast
        } else {
            Tier::CloudSmall
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_cards() {
        let w = Worker::new("model:engine/qwen3-4b", "Qwen3 4B", WorkerKind::LocalModel, Tier::T4b, CostClass::Local);
        assert_eq!((w.privacy, w.est_usd_per_step), (PrivacyClass::Private, 0.0));
        let n = Worker::new("model:node-rx580/qwen3.5-9b", "node", WorkerKind::ClusterNode, Tier::T9b, CostClass::Local);
        assert_eq!(n.privacy, PrivacyClass::Private, "cluster nodes are private");
        let c = Worker::new("model:anthropic/claude-haiku", "Haiku", WorkerKind::CloudModel, Tier::CloudSmall, CostClass::Metered);
        assert_eq!((c.privacy, c.est_usd_per_step), (PrivacyClass::Cloud, DEFAULT_METERED_USD));
        let cards = SkillCards::parse(r#"{"version":1,"updated":"","models":{"anthropic/claude-haiku":{"tier":"cloud-small","families":{},"cost_usd":0.012}}}"#).unwrap();
        let c = c.with_card(Some(&cards));
        assert_eq!(c.est_usd_per_step, 0.012);
        assert!(c.card.is_some());
        assert!(!Quota::CoolingUntil { until_ms: 100, why: "429".into() }.left_at(50));
        assert!(Quota::CoolingUntil { until_ms: 100, why: "429".into() }.left_at(100));
        assert_eq!(Worker::cli_tier("antigravity:gemini-3.8-flash"), Tier::CloudFast);
        assert_eq!(Worker::cli_tier("claude-code"), Tier::CloudSmall);
    }
}
