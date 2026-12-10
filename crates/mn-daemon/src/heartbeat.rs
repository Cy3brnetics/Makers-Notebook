//! The heartbeat: rule-based checks every few minutes. No model.
//!
//! Rules:
//! - the last run of a check (or build) failed;
//! - a cluster node or a device went offline;
//! - a plan step has been "doing" for longer than N hours;
//! - something is waiting for your approval.
//!
//! Each finding has a stable key. Only findings whose key is new since the
//! last beat are emitted, so a broken build is reported once, not every
//! five minutes; when it clears and breaks again it is reported again.

use mn_assistant::ambient::ObsKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckStatus {
    pub project: String,
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub ok: bool,
    #[serde(default)]
    pub errors: u32,
    #[serde(default)]
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeStatus {
    pub name: String,
    pub online: bool,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub port: String,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoingStep {
    pub project: String,
    pub plan: String,
    pub n: u32,
    pub title: String,
    pub since_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingItem {
    pub n: u32,
    pub summary: String,
    pub since_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inputs {
    pub checks: Vec<CheckStatus>,
    pub nodes: Vec<NodeStatus>,
    pub devices: Vec<DeviceStatus>,
    pub doing: Vec<DoingStep>,
    pub waiting: Vec<WaitingItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub key: String,
    pub kind: ObsKind,
    pub subject: String,
    /// One plain sentence for the phone and the status view.
    pub text: String,
}

pub const HOUR_MS: u64 = 3_600_000;

/// Every finding that holds now.
pub fn check(inp: &Inputs, now_ms: u64, stuck_hours: u64) -> Vec<Finding> {
    let mut out = vec![];
    for c in inp.checks.iter().filter(|c| !c.ok) {
        let name = if c.label.is_empty() { c.id.clone() } else { c.label.clone() };
        out.push(Finding {
            key: format!("check:{}:{}", c.project, c.id),
            kind: ObsKind::CheckResult { suite: name.clone(), passed: 0, failed: c.errors.max(1) },
            subject: c.project.clone(),
            text: format!("The last {name} run failed."),
        });
    }
    for n in inp.nodes.iter().filter(|n| !n.online) {
        out.push(Finding {
            key: format!("node:{}", n.name),
            kind: ObsKind::HostHealth { host: n.name.clone(), ok: false, detail: if n.detail.is_empty() { "offline".into() } else { n.detail.clone() } },
            subject: n.name.clone(),
            text: format!("Cluster node {} is offline.", n.name),
        });
    }
    for d in inp.devices.iter().filter(|d| !d.present) {
        out.push(Finding { key: format!("device:{}", d.port), kind: ObsKind::DeviceDisconnected { port: d.port.clone() }, subject: d.port.clone(), text: format!("Device {} is gone.", d.port) });
    }
    let limit = stuck_hours.max(1) * HOUR_MS;
    for s in inp.doing.iter().filter(|s| now_ms.saturating_sub(s.since_ms) > limit) {
        let hours = now_ms.saturating_sub(s.since_ms) / HOUR_MS;
        out.push(Finding {
            key: format!("stuck:{}:{}:{}", s.project, s.plan, s.n),
            kind: ObsKind::PlanStepWaiting { plan: s.plan.clone(), step: format!("step {} \"{}\" has been in progress for {hours} h", s.n, s.title) },
            subject: s.plan.clone(),
            text: format!("Step {} of {} has been in progress for {hours} hours.", s.n, s.plan),
        });
    }
    for w in &inp.waiting {
        out.push(Finding {
            key: format!("waiting:{}", w.n),
            kind: ObsKind::PlanStepWaiting { plan: "approvals".into(), step: format!("item {}: {}", w.n, w.summary) },
            subject: "approvals".into(),
            text: format!("Item {} waits for your approval: {}. Reply approve {} or deny {}.", w.n, w.summary, w.n, w.n),
        });
    }
    out
}

/// Remembers which findings were already reported.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
    seen: BTreeSet<String>,
    pub beats: u64,
    pub last: Vec<Finding>,
}

impl Heartbeat {
    /// Run the rules; returns only the findings that are new.
    pub fn beat(&mut self, inp: &Inputs, now_ms: u64, stuck_hours: u64) -> Vec<Finding> {
        self.beats += 1;
        let all = check(inp, now_ms, stuck_hours);
        let keys: BTreeSet<String> = all.iter().map(|f| f.key.clone()).collect();
        let new: Vec<Finding> = all.iter().filter(|f| !self.seen.contains(&f.key)).cloned().collect();
        self.seen = keys;
        self.last = all;
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> Inputs {
        Inputs {
            checks: vec![
                CheckStatus { project: "/p".into(), id: "build".into(), label: "Build".into(), ok: false, errors: 2, at_ms: 0 },
                CheckStatus { project: "/p".into(), id: "test".into(), label: "".into(), ok: true, errors: 0, at_ms: 0 },
            ],
            nodes: vec![NodeStatus { name: "rx580".into(), online: false, detail: "".into() }, NodeStatus { name: "pi".into(), online: true, detail: "".into() }],
            devices: vec![DeviceStatus { port: "esp32".into(), present: false }],
            doing: vec![
                DoingStep { project: "/p".into(), plan: "bench".into(), n: 3, title: "wire".into(), since_ms: 0 },
                DoingStep { project: "/p".into(), plan: "bench".into(), n: 4, title: "fresh".into(), since_ms: 9 * HOUR_MS },
            ],
            waiting: vec![WaitingItem { n: 1, summary: "edit src/main.cpp".into(), since_ms: 0 }],
        }
    }

    #[test]
    fn each_rule_fires() {
        let f = check(&inputs(), 10 * HOUR_MS, 6);
        let keys: Vec<&str> = f.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, ["check:/p:build", "node:rx580", "device:esp32", "stuck:/p:bench:3", "waiting:1"]);
        assert!(f[3].text.contains("10 hours"));
        assert!(matches!(f[1].kind, ObsKind::HostHealth { ok: false, .. }));
    }

    #[test]
    fn findings_are_reported_once_until_they_clear() {
        let mut h = Heartbeat::default();
        let inp = inputs();
        assert_eq!(h.beat(&inp, 10 * HOUR_MS, 6).len(), 5);
        assert!(h.beat(&inp, 10 * HOUR_MS + 1, 6).is_empty());
        let mut fixed = inp.clone();
        fixed.checks[0].ok = true;
        assert!(h.beat(&fixed, 10 * HOUR_MS + 2, 6).is_empty());
        let new = h.beat(&inp, 10 * HOUR_MS + 3, 6);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].key, "check:/p:build");
        assert_eq!(h.beats, 4);
    }

    #[test]
    fn quiet_when_all_is_well() {
        assert!(check(&Inputs::default(), 0, 6).is_empty());
    }
}
