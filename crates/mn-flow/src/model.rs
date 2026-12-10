//! The flow document: `flows/<name>.flow.json`.
//!
//! ```json
//! {
//!   "schema_version": 1,
//!   "id": "f_3b9c0e5a1d2f4c6b",
//!   "name": "Find one small thing and fix it",
//!   "capabilities": ["ai.local", "tools.code"],
//!   "limits": { "max_runtime_ms": 600000, ... },
//!   "triggers": [
//!     { "id": "on_save", "type": "trigger.file", "params": { "glob": "src/**" }, "position": [40, 80] }
//!   ],
//!   "nodes": [
//!     { "id": "sweep", "type": "ai.sweep", "params": { "checks": ["build"] }, "position": [300, 80] }
//!   ],
//!   "edges": [
//!     { "from": "on_save.out", "to": "sweep.in" }
//!   ]
//! }
//! ```
//!
//! Triggers are graph sources that share the id namespace with nodes.
//! Everything is sorted on save (nodes and triggers by id, edges by
//! endpoints, params by key) and printed with [`crate::json::pretty`], so
//! the same flow always gives the same bytes and git diffs stay small.

use crate::caps::{self, Capabilities};
use crate::names::is_ident;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

pub const FLOW_SCHEMA_VERSION: u32 = 1;
pub const FLOW_EXT: &str = ".flow.json";

/// Hard limits for one run. Enforced by the executor before every node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Wall time from start, including waits and backoff.
    pub max_runtime_ms: u64,
    /// Model calls across all AI nodes (loops count their inner calls).
    pub max_model_calls: u32,
    /// Prompt + completion tokens across all AI nodes.
    pub max_tokens: u64,
    /// Spend on paid models. 0 = paid steps cannot run until the user sets a budget.
    pub max_cost_usd: f64,
    /// Upper bound on any loop node's iterations (per loop instance).
    pub max_iterations: u32,
    /// Node executions per run (catches runaway graphs).
    pub max_node_runs: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_runtime_ms: 10 * 60 * 1000, max_model_calls: 40, max_tokens: 200_000, max_cost_usd: 0.0, max_iterations: 10, max_node_runs: 1000 }
    }
}

/// One node (or trigger) on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
    #[serde(default, with = "position")]
    pub position: [f64; 2],
    #[serde(default, skip_serializing_if = "is_false")]
    pub disabled: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Node {
    pub fn new(id: &str, ty: &str) -> Self {
        Node { id: id.into(), ty: ty.into(), label: String::new(), params: BTreeMap::new(), position: [0.0, 0.0], disabled: false }
    }

    pub fn with(mut self, param: &str, value: Value) -> Self {
        self.params.insert(param.into(), value);
        self
    }

    pub fn at(mut self, x: f64, y: f64) -> Self {
        self.position = [x, y];
        self
    }

    /// The param value, or the catalog default.
    pub fn param(&self, name: &str) -> Value {
        if let Some(v) = self.params.get(name) {
            return v.clone();
        }
        crate::catalog::spec(&self.ty).and_then(|s| s.param(name)).map(|p| p.default.clone()).unwrap_or(Value::Null)
    }

    pub fn param_str(&self, name: &str) -> String {
        match self.param(name) {
            Value::String(s) => s,
            Value::Null => String::new(),
            other => crate::json::to_text(&other),
        }
    }

    pub fn param_f64(&self, name: &str) -> f64 {
        let v = self.param(name);
        v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0.0)
    }

    pub fn param_u64(&self, name: &str) -> u64 {
        let f = self.param_f64(name);
        if f.is_finite() && f > 0.0 {
            f.round() as u64
        } else {
            0
        }
    }

    pub fn param_bool(&self, name: &str) -> bool {
        match self.param(name) {
            Value::Bool(b) => b,
            Value::String(s) => s == "true",
            _ => false,
        }
    }

    pub fn param_list(&self, name: &str) -> Vec<String> {
        match self.param(name) {
            Value::Array(a) => a.iter().map(crate::json::to_text).collect(),
            Value::String(s) if !s.is_empty() => vec![s],
            _ => vec![],
        }
    }
}

mod position {
    use super::*;

    pub fn serialize<S: Serializer>(p: &[f64; 2], s: S) -> Result<S::Ok, S::Error> {
        let r = |f: f64| if f.is_finite() { f.round() as i64 } else { 0 };
        [r(p[0]), r(p[1])].serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[f64; 2], D::Error> {
        <[f64; 2]>::deserialize(d)
    }
}

/// One end of an edge: `node.port`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortRef {
    pub node: String,
    pub port: String,
}

impl PortRef {
    pub fn new(node: &str, port: &str) -> Self {
        PortRef { node: node.into(), port: port.into() }
    }

    pub fn parse(s: &str) -> Result<PortRef, String> {
        let (node, port) = s.trim().split_once('.').ok_or_else(|| format!("'{s}' must be node.port, e.g. sweep.out"))?;
        if !is_ident(node) || !is_ident(port) {
            return Err(format!("'{s}': node and port ids are lower_snake_case (a-z, 0-9, _)"));
        }
        Ok(PortRef::new(node, port))
    }
}

impl fmt::Display for PortRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.node, self.port)
    }
}

/// A wire from an output port to an input port.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "EdgeRepr", into = "EdgeRepr")]
pub struct Edge {
    pub from: PortRef,
    pub to: PortRef,
}

#[derive(Serialize, Deserialize)]
struct EdgeRepr {
    from: String,
    to: String,
}

impl TryFrom<EdgeRepr> for Edge {
    type Error = String;
    fn try_from(r: EdgeRepr) -> Result<Self, String> {
        Edge::parse(&r.from, &r.to)
    }
}

impl From<Edge> for EdgeRepr {
    fn from(e: Edge) -> Self {
        EdgeRepr { from: e.from.to_string(), to: e.to.to_string() }
    }
}

impl Edge {
    pub fn parse(from: &str, to: &str) -> Result<Edge, String> {
        Ok(Edge { from: PortRef::parse(from)?, to: PortRef::parse(to)? })
    }

    pub fn new(from: PortRef, to: PortRef) -> Self {
        Edge { from, to }
    }

    /// `a.out->b.in`: the key for wire samples in run records and the UI.
    pub fn key(&self) -> String {
        format!("{}->{}", self.from, self.to)
    }
}

impl fmt::Display for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} -> {}", self.from, self.to)
    }
}

/// A reusable group of nodes, used through a `flow.subflow` node. Inside,
/// one `flow.input` node receives what the sub-flow node received and
/// what reaches a `flow.output` node leaves through the sub-flow node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubFlow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Granted by the user (see [`crate::grants`]); empty for new and imported flows.
    #[serde(default, deserialize_with = "caps::tolerant")]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub triggers: Vec<Node>,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subflows: Vec<SubFlow>,
}

pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..16])
}

impl Flow {
    /// A new, empty flow: fresh id, default limits, no capabilities.
    pub fn new(name: &str) -> Self {
        Flow {
            schema_version: FLOW_SCHEMA_VERSION,
            id: new_id("f_"),
            name: name.trim().to_string(),
            description: String::new(),
            capabilities: Capabilities::new(),
            limits: Limits::default(),
            triggers: vec![],
            nodes: vec![],
            edges: vec![],
            subflows: vec![],
        }
    }

    pub fn from_value(v: Value) -> Result<Flow, String> {
        let ver = v.get("schema_version").and_then(Value::as_u64).ok_or("not a flow file: schema_version is missing")?;
        if ver > FLOW_SCHEMA_VERSION as u64 {
            return Err(format!("this flow was written by a newer version of Maker's Notebook (schema {ver}, this build reads up to {FLOW_SCHEMA_VERSION})"));
        }
        let mut f: Flow = serde_json::from_value(v).map_err(|e| format!("not a valid flow: {e}"))?;
        f.schema_version = FLOW_SCHEMA_VERSION;
        f.normalize();
        Ok(f)
    }

    pub fn from_json(text: &str) -> Result<Flow, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        Flow::from_value(v)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Canonical text (normalised, sorted, diff-friendly).
    pub fn to_json(&self) -> String {
        let mut f = self.clone();
        f.normalize();
        crate::json::pretty(&f.to_value())
    }

    /// Sort everything into its canonical order and round positions.
    pub fn normalize(&mut self) {
        fn tidy(nodes: &mut [Node]) {
            nodes.sort_by(|a, b| a.id.cmp(&b.id));
            for n in nodes {
                n.position = [n.position[0].round(), n.position[1].round()];
                if !n.position[0].is_finite() || !n.position[1].is_finite() {
                    n.position = [0.0, 0.0];
                }
            }
        }
        tidy(&mut self.triggers);
        tidy(&mut self.nodes);
        self.edges.sort();
        self.edges.dedup();
        self.subflows.sort_by(|a, b| a.id.cmp(&b.id));
        for s in &mut self.subflows {
            tidy(&mut s.nodes);
            s.edges.sort();
            s.edges.dedup();
        }
    }

    /// Hash of what the flow does: triggers, node types and params, edges
    /// and sub-flows. Positions, labels, the description, limits and grants
    /// are left out. The grant ledger uses it to notice behaviour changes.
    pub fn fingerprint(&self) -> String {
        let strip = |nodes: &[Node]| -> Vec<Value> {
            let mut v: Vec<&Node> = nodes.iter().collect();
            v.sort_by(|a, b| a.id.cmp(&b.id));
            v.iter().map(|n| json!([n.id, n.ty, n.params, n.disabled])).collect()
        };
        let mut edges = self.edges.clone();
        edges.sort();
        let subs: Vec<Value> = {
            let mut s: Vec<&SubFlow> = self.subflows.iter().collect();
            s.sort_by(|a, b| a.id.cmp(&b.id));
            s.iter()
                .map(|s| {
                    let mut e = s.edges.clone();
                    e.sort();
                    json!([s.id, strip(&s.nodes), e])
                })
                .collect()
        };
        let v = json!([strip(&self.triggers), strip(&self.nodes), edges, subs]);
        let mut h = Sha256::new();
        h.update(v.to_string().as_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A node or trigger by id.
    pub fn find(&self, id: &str) -> Option<&Node> {
        self.triggers.iter().chain(self.nodes.iter()).find(|n| n.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.triggers.iter_mut().chain(self.nodes.iter_mut()).find(|n| n.id == id)
    }

    pub fn is_trigger(&self, id: &str) -> bool {
        self.triggers.iter().any(|n| n.id == id)
    }

    /// Triggers, then nodes.
    pub fn all_nodes(&self) -> impl Iterator<Item = &Node> {
        self.triggers.iter().chain(self.nodes.iter())
    }

    pub fn subflow(&self, id: &str) -> Option<&SubFlow> {
        self.subflows.iter().find(|s| s.id == id)
    }

    /// Triggers other than `trigger.manual`: the flow can start by itself.
    pub fn has_automatic_triggers(&self) -> bool {
        self.triggers.iter().any(|t| t.ty != "trigger.manual" && !t.disabled)
    }
}

/// Parse a flow someone shared (pasted, downloaded, a community recipe).
/// It starts with zero capabilities and gets a fresh id, so it can never
/// inherit the grants of a flow already on this machine; webhook token
/// hashes are dropped.
pub fn import_flow(text: &str) -> Result<Flow, String> {
    let mut f = Flow::from_json(text)?;
    f.capabilities.clear();
    f.id = new_id("f_");
    // a webhook token someone else knows must not come along
    for t in &mut f.triggers {
        t.params.remove("token_sha256");
    }
    Ok(f)
}

/// Shareable text: no capabilities and no webhook token hashes (the person
/// importing it grants and generates their own).
pub fn export_flow(flow: &Flow) -> String {
    let mut f = flow.clone();
    f.capabilities.clear();
    for t in &mut f.triggers {
        t.params.remove("token_sha256");
    }
    f.to_json()
}
