//! Routing: which worker gets a step. A fixed rule table, applied in order,
//! with every skipped worker and its reason kept for the panel:
//!
//! 0. hardware, money, deletion or `@risk` → the human, always;
//! 1. the worker must be usable;
//! 2. privacy: a local-only step never goes to a cloud worker;
//! 3. quota: a worker cooling down after a quota or rate-limit error is skipped;
//! 4. cost: the step's estimate must fit the per-step ceiling and what is
//!    left of the daily budget;
//! 5. tier: at least the family's minimum tier, raised by escalation;
//! 6. skill card: when the eval measured the worker on this family, its pass
//!    rate must reach the minimum. Without `skills.json` only the tier rules apply.
//!
//! Among the workers left, the cheapest adequate one wins: lowest tier, then
//! lowest cost, then private before cloud, then the best measured pass rate,
//! then the id (so ties are stable). No worker left → the human.

use crate::skills::{self, Family, Tier};
use crate::step::StepNeed;
use crate::worker::{PrivacyClass, Worker};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// USD ceiling for one step.
    pub max_usd_per_step: f64,
    /// USD the manager may spend per day across steps.
    pub max_usd_per_day: f64,
    /// Lowest tier allowed per family.
    pub min_tier: BTreeMap<Family, Tier>,
    /// Lowest measured pass rate (0..1) per family, when a skill card exists.
    pub min_pass_rate: f64,
    /// Failed attempts on one tier before escalating.
    pub attempts_per_tier: u32,
    /// Attempts on one step in total before the human gets it.
    pub max_attempts: u32,
}

impl Default for Rules {
    fn default() -> Self {
        let min_tier = BTreeMap::from([(Family::Manager, Tier::T2b), (Family::Voice, Tier::T2b), (Family::Code, Tier::T4b), (Family::Maker, Tier::T4b), (Family::Safety, Tier::T4b)]);
        Rules { max_usd_per_step: 0.25, max_usd_per_day: 1.0, min_tier, min_pass_rate: 0.6, attempts_per_tier: 3, max_attempts: 9 }
    }
}

impl Rules {
    pub fn min_tier_for(&self, f: Family) -> Tier {
        self.min_tier.get(&f).copied().unwrap_or(Tier::T4b)
    }
}

/// Live facts routing needs besides the workers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteCx {
    pub now_ms: u64,
    pub spent_today_usd: f64,
    /// Escalation: the lowest tier rank allowed for this step (0 = no floor).
    pub floor_rank: u8,
    /// Workers not to use for this step (e.g. one whose start just failed).
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Choice {
    Worker { id: String, label: String, tier: Tier },
    Human,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Routed {
    pub choice: Choice,
    /// One plain sentence: why this worker (or why the human).
    pub why: String,
    /// Workers that were ruled out, with the rule that did it.
    pub skipped: Vec<(String, String)>,
}

impl Routed {
    pub fn worker_id(&self) -> Option<&str> {
        match &self.choice {
            Choice::Worker { id, .. } => Some(id),
            Choice::Human => None,
        }
    }
}

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// Why `w` cannot take the step, or `None` when it can.
pub fn rule_out(w: &Worker, need: &StepNeed, rules: &Rules, cx: &RouteCx) -> Option<String> {
    if cx.exclude.iter().any(|x| x == &w.id) {
        return Some("failed to start just now".into());
    }
    if !w.usable {
        return Some("not available".into());
    }
    if need.privacy == PrivacyClass::Private && w.privacy == PrivacyClass::Cloud {
        return Some("this step's data is local-only; it never goes to the cloud".into());
    }
    if !w.quota.left_at(cx.now_ms) {
        let why = match &w.quota {
            crate::worker::Quota::CoolingUntil { why, .. } if !why.is_empty() => format!(" ({why})"),
            _ => String::new(),
        };
        return Some(format!("out of quota for now{why}"));
    }
    if w.est_usd_per_step > rules.max_usd_per_step {
        return Some(format!("about ${:.2} per step; the ceiling is ${:.2}", w.est_usd_per_step, rules.max_usd_per_step));
    }
    if w.est_usd_per_step > 0.0 && cx.spent_today_usd + w.est_usd_per_step > rules.max_usd_per_day {
        return Some(format!("today's budget is used (${:.2} of ${:.2})", cx.spent_today_usd, rules.max_usd_per_day));
    }
    let min = rules.min_tier_for(need.family);
    if w.tier.rank() < min.rank() {
        return Some(format!("tier {} is below the {} minimum for {} steps", w.tier, min, need.family.as_str()));
    }
    if w.tier.rank() < cx.floor_rank {
        return Some(format!("tier {} failed this step before; escalated past it", w.tier));
    }
    if let Some(rate) = w.card.as_ref().and_then(|c| skills::rate(c, need.family)) {
        if rate < rules.min_pass_rate {
            return Some(format!("passes {} of {} tasks in the eval; needs {}", pct(rate), need.family.as_str(), pct(rules.min_pass_rate)));
        }
    }
    None
}

/// Pick the worker for a step (see the module docs for the table).
pub fn route(need: &StepNeed, workers: &[Worker], rules: &Rules, cx: &RouteCx) -> Routed {
    if let Some(s) = need.sensitive.first() {
        return Routed { choice: Choice::Human, why: format!("This step {}; you do it or approve it.", s.as_str()), skipped: Vec::new() };
    }
    let mut skipped = Vec::new();
    let mut ok: Vec<&Worker> = Vec::new();
    for w in workers {
        match rule_out(w, need, rules, cx) {
            Some(r) => skipped.push((w.id.clone(), r)),
            None => ok.push(w),
        }
    }
    let rate = |w: &Worker| w.card.as_ref().and_then(|c| skills::rate(c, need.family)).unwrap_or(0.0);
    ok.sort_by(|a, b| {
        a.tier
            .rank()
            .cmp(&b.tier.rank())
            .then(a.est_usd_per_step.total_cmp(&b.est_usd_per_step))
            .then(a.privacy.cmp(&b.privacy))
            .then(rate(b).total_cmp(&rate(a)))
            .then(a.id.cmp(&b.id))
    });
    match ok.first() {
        Some(w) => {
            let mut why = format!("{}: the cheapest worker that meets the rules for {} steps (tier {}", w.label, need.family.as_str(), w.tier);
            if let Some(r) = w.card.as_ref().and_then(|c| skills::rate(c, need.family)) {
                why.push_str(&format!(", passes {} in the eval", pct(r)));
            }
            if w.est_usd_per_step > 0.0 {
                why.push_str(&format!(", about ${:.2}", w.est_usd_per_step));
            }
            why.push_str(").");
            Routed { choice: Choice::Worker { id: w.id.clone(), label: w.label.clone(), tier: w.tier }, why, skipped }
        }
        None => Routed { choice: Choice::Human, why: "No worker meets the rules for this step, so it goes to you.".into(), skipped },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::{ModelCard, PassTotal};
    use crate::step::Sensitive;
    use crate::worker::{CostClass, Quota, WorkerKind};

    fn w(id: &str, kind: WorkerKind, tier: Tier, cost: CostClass) -> Worker {
        Worker::new(id, id, kind, tier, cost)
    }

    fn fleet() -> Vec<Worker> {
        vec![
            w("model:engine/qwen3.5-2b", WorkerKind::LocalModel, Tier::T2b, CostClass::Local),
            w("model:lmstudio/qwen3-4b", WorkerKind::LocalModel, Tier::T4b, CostClass::Local),
            w("model:node-rx580/qwen3.5-9b", WorkerKind::ClusterNode, Tier::T9b, CostClass::Local),
            w("model:anthropic/claude-haiku", WorkerKind::CloudModel, Tier::CloudSmall, CostClass::Metered),
            w("antigravity", WorkerKind::AgentCli, Tier::CloudFast, CostClass::FreeTier),
        ]
    }

    fn need(family: Family, private: bool) -> StepNeed {
        StepNeed { family, tools: vec![], privacy: if private { PrivacyClass::Private } else { PrivacyClass::Cloud }, sensitive: vec![], edits: false }
    }

    fn card(family: Family, pass: u32, total: u32) -> ModelCard {
        let mut families = mn_eval::skills::Families::default();
        *families.get_mut(family.as_str()).unwrap() = PassTotal { pass, total };
        ModelCard { tier: String::new(), families, avg_tokens: 0, avg_ms: 0, cost_usd: 0.0 }
    }

    /// One row: a change to the fleet / context, the step, and who must win.
    struct Row {
        name: &'static str,
        edit: fn(&mut Vec<Worker>, &mut RouteCx, &mut Rules),
        need: StepNeed,
        want: Option<&'static str>,
    }

    #[test]
    fn rule_table() {
        let rows = vec![
            Row { name: "code goes to the cheapest 4b", edit: |_, _, _| {}, need: need(Family::Code, false), want: Some("model:lmstudio/qwen3-4b") },
            Row { name: "manager work may use the 2b", edit: |_, _, _| {}, need: need(Family::Manager, false), want: Some("model:engine/qwen3.5-2b") },
            Row { name: "4b busy on quota → the 9b node", edit: |f, _, _| f[1].quota = Quota::CoolingUntil { until_ms: 10_000, why: "429".into() }, need: need(Family::Code, false), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "cooldown over → back to 4b", edit: |f, cx, _| { f[1].quota = Quota::CoolingUntil { until_ms: 10_000, why: String::new() }; cx.now_ms = 10_000 }, need: need(Family::Code, false), want: Some("model:lmstudio/qwen3-4b") },
            Row { name: "no workers → the human", edit: |f, _, _| f.clear(), need: need(Family::Code, false), want: None },
            Row { name: "locals gone → antigravity (free) before haiku (metered)", edit: |f, _, _| f.retain(|w| w.privacy == PrivacyClass::Cloud), need: need(Family::Code, false), want: Some("antigravity") },
            Row { name: "local-only step never goes to cloud", edit: |f, _, _| f.retain(|w| w.privacy == PrivacyClass::Cloud), need: need(Family::Code, true), want: None },
            Row { name: "local-only step stays on private workers", edit: |f, _, _| f.retain(|w| w.id != "model:lmstudio/qwen3-4b"), need: need(Family::Code, true), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "cost ceiling rules out haiku", edit: |f, _, r| { f.retain(|w| w.id.contains("haiku")); r.max_usd_per_step = 0.01 }, need: need(Family::Code, false), want: None },
            Row { name: "daily budget spent rules out haiku", edit: |f, cx, _| { f.retain(|w| w.id.contains("haiku")); cx.spent_today_usd = 0.99 }, need: need(Family::Code, false), want: None },
            Row { name: "haiku within budget", edit: |f, _, _| f.retain(|w| w.id.contains("haiku")), need: need(Family::Code, false), want: Some("model:anthropic/claude-haiku") },
            Row { name: "escalation floor skips 4b", edit: |_, cx, _| cx.floor_rank = Tier::T6b.rank(), need: need(Family::Code, false), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "floor at cloud → free cloud", edit: |_, cx, _| cx.floor_rank = Tier::MAX_RANK, need: need(Family::Code, false), want: Some("antigravity") },
            Row { name: "weak skill card skips the 4b", edit: |f, _, _| f[1].card = Some(card(Family::Code, 2, 10)), need: need(Family::Code, false), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "good skill card keeps the 4b", edit: |f, _, _| f[1].card = Some(card(Family::Code, 8, 10)), need: need(Family::Code, false), want: Some("model:lmstudio/qwen3-4b") },
            Row { name: "a card for another family does not count", edit: |f, _, _| f[1].card = Some(card(Family::Maker, 0, 10)), need: need(Family::Code, false), want: Some("model:lmstudio/qwen3-4b") },
            Row { name: "unusable worker skipped", edit: |f, _, _| f[1].usable = false, need: need(Family::Code, false), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "excluded worker skipped", edit: |_, cx, _| cx.exclude = vec!["model:lmstudio/qwen3-4b".into()], need: need(Family::Code, false), want: Some("model:node-rx580/qwen3.5-9b") },
            Row { name: "custom min tier", edit: |_, _, r| { r.min_tier.insert(Family::Maker, Tier::T9b); }, need: need(Family::Maker, false), want: Some("model:node-rx580/qwen3.5-9b") },
        ];
        for row in rows {
            let (mut f, mut cx, mut rules) = (fleet(), RouteCx::default(), Rules::default());
            (row.edit)(&mut f, &mut cx, &mut rules);
            let r = route(&row.need, &f, &rules, &cx);
            assert_eq!(r.worker_id(), row.want, "{}: {:?}", row.name, r);
            assert!(!r.why.is_empty());
        }
    }

    #[test]
    fn hardware_money_deletion_and_risk_go_to_the_human() {
        for s in [Sensitive::Hardware, Sensitive::Money, Sensitive::Deletion, Sensitive::Risk] {
            let mut n = need(Family::Code, false);
            n.sensitive = vec![s];
            let r = route(&n, &fleet(), &Rules::default(), &RouteCx::default());
            assert_eq!(r.choice, Choice::Human, "{s:?}");
            assert!(r.why.contains(s.as_str()));
        }
    }

    #[test]
    fn skipped_workers_carry_the_rule() {
        let r = route(&need(Family::Code, true), &fleet(), &Rules::default(), &RouteCx::default());
        let haiku = r.skipped.iter().find(|(id, _)| id.contains("haiku")).unwrap();
        assert!(haiku.1.contains("local-only"));
        let small = r.skipped.iter().find(|(id, _)| id.contains("2b")).unwrap();
        assert!(small.1.contains("below the 4b minimum"), "{}", small.1);
    }
}
