//! The roster the UI shows: every agent CLI with its detection, and the
//! unified picker list (built-in models + agent CLIs) for the chat header.

use crate::backend::{external, AgentKind, AgentRef, BackendInfo, CostModel};
use crate::builtin::{Builtin, ModelInfo};
use crate::backend::AgentBackend;
use crate::detect::{Detection, Probe};
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub info: BackendInfo,
    pub detection: Option<Detection>,
}

/// Static info for every agent CLI (no process is started).
pub fn agents() -> Vec<BackendInfo> {
    AgentKind::EXTERNAL.iter().filter_map(|k| external(*k)).map(|b| b.info()).collect()
}

/// Detect one agent CLI (zero-cost commands only).
pub fn detect(kind: AgentKind, probe: &dyn Probe) -> Option<RosterEntry> {
    let b = external(kind)?;
    let mut info = b.info();
    let d = b.detect(probe);
    if !d.models.is_empty() {
        info.models = d.models.clone();
    }
    Some(RosterEntry { info, detection: Some(d) })
}

pub fn detect_all(probe: &dyn Probe) -> Vec<RosterEntry> {
    AgentKind::EXTERNAL.iter().filter_map(|k| detect(*k, probe)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerGroup {
    Local,
    Cluster,
    Api,
    Agents,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PickerEntry {
    pub agent: AgentRef,
    pub label: String,
    pub group: PickerGroup,
    pub cost: CostModel,
    pub class: AgentClass,
    pub usable: bool,
    pub problem: Option<String>,
    /// Can edit files / run commands (an agent, not just a chat model).
    pub acts: bool,
}

/// Picker entries: pool models grouped by class, then each agent CLI (one
/// entry per CLI, default model; the model can be set per thread).
pub fn picker(models: &[ModelInfo], detections: &BTreeMap<AgentKind, Detection>) -> Vec<PickerEntry> {
    let mut out: Vec<PickerEntry> = models
        .iter()
        .filter(|m| !m.embeddings)
        .map(|m| {
            let info = Builtin { model: m.clone() }.info();
            PickerEntry {
                agent: m.agent(),
                label: info.label,
                group: match m.class {
                    AgentClass::Local => PickerGroup::Local,
                    AgentClass::Cluster => PickerGroup::Cluster,
                    AgentClass::Cloud => PickerGroup::Api,
                },
                cost: info.caps.cost,
                class: m.class,
                usable: m.usable,
                problem: (!m.usable).then(|| "not usable right now".into()),
                acts: false,
            }
        })
        .collect();
    for info in agents() {
        let d = detections.get(&info.kind);
        out.push(PickerEntry {
            agent: AgentRef::external(info.kind, None),
            label: info.label.clone(),
            group: PickerGroup::Agents,
            cost: info.caps.cost,
            class: info.class,
            usable: d.is_none_or(Detection::usable),
            problem: d.and_then(|d| d.problem.clone()),
            acts: true,
        });
    }
    out.sort_by(|a, b| a.group.cmp(&b.group).then(b.usable.cmp(&a.usable)).then(a.label.cmp(&b.label)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::fake::FakeProbe;

    #[test]
    fn picker_groups_and_orders() {
        let m = |id: &str, class, usable| ModelInfo { id: id.into(), provider: "p".into(), tier: "small".into(), class, usable, autocomplete: false, vision: false, embeddings: false, context_tokens: None, metered: true };
        let mut emb = m("engine/nomic-embed", AgentClass::Local, true);
        emb.embeddings = true;
        let models = vec![m("anthropic/claude-sonnet-5-5", AgentClass::Cloud, true), m("engine/qwen", AgentClass::Local, false), m("engine/gemma", AgentClass::Local, true), m("node3/qwen-27b", AgentClass::Cluster, true), emb];
        let mut det = BTreeMap::new();
        det.insert(AgentKind::Codex, Detection::missing("codex", "install"));
        let p = picker(&models, &det);
        let labels: Vec<_> = p.iter().map(|e| (e.group, e.label.as_str())).collect();
        assert_eq!(
            labels,
            [
                (PickerGroup::Local, "gemma"),
                (PickerGroup::Local, "qwen"),
                (PickerGroup::Cluster, "qwen-27b"),
                (PickerGroup::Api, "claude-sonnet-5-5"),
                (PickerGroup::Agents, "Antigravity"),
                (PickerGroup::Agents, "Claude Code"),
                (PickerGroup::Agents, "Codex"),
            ]
        );
        assert!(!p.iter().find(|e| e.label == "Codex").unwrap().usable);
        assert_eq!(p[3].cost, CostModel::Api);
    }

    #[test]
    fn detect_all_with_nothing_installed() {
        let r = detect_all(&FakeProbe::default());
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|e| !e.detection.as_ref().unwrap().installed));
        assert_eq!(agents().len(), 3);
    }
}
