//! Who made each element: you, an AI model, or a tool (router, layout…).
//! Set by the actor applying an op; never inferred from content, and never
//! accepted from op arguments.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    Manual { who: String },
    Ai { agent_id: String, model: String },
    Tool { name: String },
}

impl Origin {
    pub fn manual(who: &str) -> Origin {
        Origin::Manual { who: who.into() }
    }
    pub fn ai(agent_id: &str, model: &str) -> Origin {
        Origin::Ai {
            agent_id: agent_id.into(),
            model: model.into(),
        }
    }
    pub fn tool(name: &str) -> Origin {
        Origin::Tool { name: name.into() }
    }
    /// Short label for badges and summaries: "you", "qwen3.5-9b", "router".
    pub fn label(&self) -> String {
        match self {
            Origin::Manual { who } => who.clone(),
            Origin::Ai { model, agent_id } => {
                if model.is_empty() {
                    agent_id.clone()
                } else {
                    model.clone()
                }
            }
            Origin::Tool { name } => name.clone(),
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Origin::Manual { .. } => "manual",
            Origin::Ai { .. } => "ai",
            Origin::Tool { .. } => "tool",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OriginSummary {
    /// "12 parts placed by you, 5 by qwen3.5-9b; 30 traces autorouted (tool), 4 hand-routed; …"
    pub text: String,
    /// element kind → origin label → count.
    pub counts: BTreeMap<String, BTreeMap<String, usize>>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "1 part placed by you, 2 by qwen3.5-9b".
fn clause(by: &[(String, usize)], one: &str, many: &str, verb: &str) -> Option<String> {
    let first = by.first()?;
    let mut s = format!("{} {verb} by {}", plural(first.1, one, many), first.0);
    for (who, n) in &by[1..] {
        s.push_str(&format!(", {n} by {who}"));
    }
    Some(s)
}

pub fn summarize(c: &crate::Circuit) -> OriginSummary {
    let mut counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut bump = |kind: &str, o: &Origin| {
        *counts
            .entry(kind.into())
            .or_default()
            .entry(o.label())
            .or_default() += 1;
    };
    for p in &c.parts {
        bump("parts", &p.origin);
        if let Some(s) = &p.sch {
            bump("symbols", &s.origin);
        }
        if let Some(s) = &p.pcb {
            bump("footprints", &s.origin);
        }
    }
    for w in &c.breadboard.wires {
        bump("breadboard wires", &w.origin);
    }
    for w in &c.schematic.wires {
        bump("schematic wires", &w.origin);
    }
    for l in &c.schematic.labels {
        bump("labels", &l.origin);
    }
    for t in &c.pcb.traces {
        bump("traces", &t.origin);
    }
    for v in &c.pcb.vias {
        bump("vias", &v.origin);
    }
    for l in &c.links {
        bump("connections", &l.origin);
    }
    // Ordered: you first, then models, then tools, each by count.
    let ordered =
        |kind: &str, of: &dyn Fn(&crate::Circuit) -> Vec<Origin>| -> Vec<(String, usize)> {
            let mut m: BTreeMap<Origin, usize> = BTreeMap::new();
            for o in of(c) {
                *m.entry(o).or_default() += 1;
            }
            let _ = kind;
            let mut v: Vec<(Origin, usize)> = m.into_iter().collect();
            v.sort_by(|a, b| {
                a.0.kind()
                    .cmp(b.0.kind())
                    .reverse()
                    .then(b.1.cmp(&a.1))
                    .then(a.0.cmp(&b.0))
            });
            // "manual" < "ai" < "tool" in display order.
            v.sort_by_key(|(o, _)| match o {
                Origin::Manual { .. } => 0,
                Origin::Ai { .. } => 1,
                Origin::Tool { .. } => 2,
            });
            v.into_iter()
                .map(|(o, n)| {
                    (
                        if matches!(o, Origin::Tool { .. }) {
                            format!("{} (tool)", o.label())
                        } else {
                            o.label()
                        },
                        n,
                    )
                })
                .collect()
        };
    let mut parts = Vec::new();
    if let Some(s) = clause(
        &ordered("parts", &|c| {
            c.parts.iter().map(|p| p.origin.clone()).collect()
        }),
        "part",
        "parts",
        "placed",
    ) {
        parts.push(s);
    }
    let tr: Vec<&crate::model::Trace> = c.pcb.traces.iter().collect();
    if !tr.is_empty() {
        let auto = tr
            .iter()
            .filter(|t| matches!(t.origin, Origin::Tool { .. }))
            .count();
        let hand = tr.len() - auto;
        let mut s = String::new();
        if auto > 0 {
            s.push_str(&format!(
                "{} autorouted (tool)",
                plural(auto, "trace", "traces")
            ));
        }
        if hand > 0 {
            if s.is_empty() {
                s.push_str(&format!("{} hand-routed", plural(hand, "trace", "traces")));
            } else {
                s.push_str(&format!(", {hand} hand-routed"));
            }
            let ai: usize = tr
                .iter()
                .filter(|t| matches!(t.origin, Origin::Ai { .. }))
                .count();
            if ai > 0 {
                s.push_str(&format!(" ({ai} by AI)"));
            }
        }
        parts.push(s);
    }
    for (kind, one, many, verb, list) in [
        (
            "vias",
            "via",
            "vias",
            "made",
            c.pcb
                .vias
                .iter()
                .map(|v| v.origin.clone())
                .collect::<Vec<_>>(),
        ),
        (
            "bb",
            "breadboard wire",
            "breadboard wires",
            "drawn",
            c.breadboard
                .wires
                .iter()
                .map(|w| w.origin.clone())
                .collect(),
        ),
        (
            "sch",
            "schematic wire or label",
            "schematic wires and labels",
            "drawn",
            c.schematic
                .wires
                .iter()
                .map(|w| w.origin.clone())
                .chain(c.schematic.labels.iter().map(|l| l.origin.clone()))
                .collect(),
        ),
        (
            "links",
            "unrouted connection",
            "unrouted connections",
            "made",
            c.links.iter().map(|l| l.origin.clone()).collect(),
        ),
    ] {
        let _ = kind;
        let v = list.clone();
        if let Some(s) = clause(&ordered("x", &move |_| v.clone()), one, many, verb) {
            parts.push(s);
        }
    }
    OriginSummary {
        text: parts.join("; "),
        counts,
    }
}
