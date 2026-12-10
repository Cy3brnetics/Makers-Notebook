//! Typed operations on a flow: what AI builders (and tools) use to change
//! it. Every op is checked against the catalog; mistakes come back with
//! the nearest valid names. Two rules no AI actor can get around:
//!
//! - `grant_capability` is applied only for [`Actor::User`] (and is not in
//!   the schema offered to models);
//! - `set_limits` from an AI may only lower limits;
//! - webhook tokens (`token_sha256`) are set only by the user.

use crate::caps::Capability;
use crate::catalog::{self, Category};
use crate::model::{Edge, Flow, Node, PortRef};
use crate::names::{is_ident, unknown};
use crate::validate::{validate, Problem, ValidateCtx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    /// A UI path the user drove (never model output).
    User,
    /// A model, an agent, a tool call.
    Ai,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Add a node (a trigger type goes to triggers). `after`: wire that
    /// node's first output into the new node's first input.
    AddNode {
        #[serde(rename = "type")]
        ty: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        params: BTreeMap<String, Value>,
        #[serde(default)]
        position: Option<[f64; 2]>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        after: Option<String>,
    },
    /// `node.port`, or just `node` for its first output / input.
    Connect { from: String, to: String },
    Disconnect { from: String, to: String },
    /// `value: null` resets the param to its default.
    SetParam { id: String, param: String, value: Value },
    /// Remove a node or trigger and its edges.
    Remove { id: String },
    /// Add a trigger, or change the type/params of an existing one; `target`
    /// wires it into that node.
    SetTrigger {
        #[serde(rename = "type")]
        ty: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        params: BTreeMap<String, Value>,
        #[serde(default)]
        target: Option<String>,
    },
    SetLimits {
        #[serde(default)]
        max_runtime_ms: Option<u64>,
        #[serde(default)]
        max_model_calls: Option<u32>,
        #[serde(default)]
        max_tokens: Option<u64>,
        #[serde(default)]
        max_cost_usd: Option<f64>,
        #[serde(default)]
        max_iterations: Option<u32>,
        #[serde(default)]
        max_node_runs: Option<u32>,
    },
    SetInfo {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        description: Option<String>,
    },
    SetDisabled { id: String, disabled: bool },
    /// User only.
    GrantCapability { capability: String },
    /// Anyone may tighten.
    RevokeCapability { capability: String },
}

/// Op names with their argument shapes (the schema for models leaves out
/// `grant_capability`).
pub const OP_NAMES: &[(&str, &str)] = &[
    ("add_node", "{type, id?, params?, after?: id of the node to wire from, position?: [x, y], label?}"),
    ("connect", "{from: 'node.port' (or 'node' = its first output), to: 'node.port' (or 'node' = its first input)}"),
    ("disconnect", "{from, to}"),
    ("set_param", "{id, param, value} (value null = default)"),
    ("remove", "{id} (node or trigger, with its edges)"),
    ("set_trigger", "{type: trigger.*, id?, params?, target?: node id to wire into}"),
    ("set_limits", "{max_runtime_ms?, max_model_calls?, max_tokens?, max_cost_usd?, max_iterations?, max_node_runs?} (you may only lower them)"),
    ("set_info", "{name?, description?}"),
    ("set_disabled", "{id, disabled}"),
    ("revoke_capability", "{capability}"),
    ("grant_capability", "{capability} (only the user can apply this)"),
];

fn ids(f: &Flow) -> Vec<&str> {
    f.all_nodes().map(|n| n.id.as_str()).collect()
}

fn find<'a>(f: &'a Flow, id: &str) -> Result<&'a Node, String> {
    f.find(id).ok_or_else(|| unknown("node", id, ids(f)))
}

fn short_type(ty: &str) -> &str {
    ty.rsplit('.').next().unwrap_or(ty)
}

fn fresh_id(f: &Flow, ty: &str) -> String {
    let base: String = short_type(ty).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let base = if base.is_empty() || !base.starts_with(|c: char| c.is_ascii_lowercase()) { "node".to_string() } else { base };
    (1..).map(|i| format!("{base}_{i}")).find(|id| f.find(id).is_none()).unwrap_or_else(|| "node_x".into())
}

fn free_spot(f: &Flow, mut x: f64, mut y: f64) -> [f64; 2] {
    for _ in 0..50 {
        if !f.all_nodes().any(|n| (n.position[0] - x).abs() < 60.0 && (n.position[1] - y).abs() < 60.0) {
            break;
        }
        y += 110.0;
        if y > 2000.0 {
            y = 80.0;
            x += 240.0;
        }
    }
    [x, y]
}

const SECRET_RULE: &str = "only the user can set a webhook token (New token in the inspector)";

fn checked_params(ty: &str, params: &BTreeMap<String, Value>, actor: Actor) -> Result<BTreeMap<String, Value>, String> {
    let spec = catalog::spec(ty).ok_or_else(|| unknown("node type", ty, catalog::type_names()))?;
    let mut out = BTreeMap::new();
    for (k, v) in params {
        let ps = spec.param(k).ok_or_else(|| unknown(&format!("param of {ty}"), k, spec.params.iter().map(|p| p.name)))?;
        if !v.is_null() {
            if ps.kind == catalog::ParamKind::Secret && actor != Actor::User {
                return Err(SECRET_RULE.into());
            }
            out.insert(k.clone(), catalog::check_param(ps, v)?);
        }
    }
    Ok(out)
}

/// Resolve `node.port` / `node` for the given side.
fn endpoint(f: &Flow, s: &str, output: bool) -> Result<PortRef, String> {
    let (node, port) = match s.trim().split_once('.') {
        Some((n, p)) => (n.to_string(), Some(p.to_string())),
        None => (s.trim().to_string(), None),
    };
    let n = find(f, &node)?;
    let spec = catalog::spec(&n.ty).ok_or_else(|| format!("{} has an unknown type {}", n.id, n.ty))?;
    let ports: Vec<String> = if output { spec.output_ports(n) } else { spec.inputs.iter().map(|p| p.name.to_string()).collect() };
    let side = if output { "output" } else { "input" };
    let port = match port {
        Some(p) => {
            if !ports.contains(&p) {
                return Err(if ports.is_empty() { format!("{} has no {side}s", n.id) } else { unknown(&format!("{side} of {}", n.id), &p, ports.iter().map(String::as_str)) });
            }
            p
        }
        None => ports.first().cloned().ok_or_else(|| format!("{} has no {side}s", n.id))?,
    };
    Ok(PortRef::new(&node, &port))
}

/// Apply one op. Returns the id it created, if any.
pub fn apply(f: &mut Flow, op: Op, actor: Actor) -> Result<Option<String>, String> {
    match op {
        Op::AddNode { ty, id, params, position, label, after } => {
            let spec = catalog::spec(&ty).ok_or_else(|| unknown("node type", &ty, catalog::type_names()))?;
            if spec.hidden {
                return Err(format!("{ty} only exists inside sub-flows"));
            }
            let id = match id {
                Some(id) => {
                    if !is_ident(&id) {
                        return Err(format!("id '{id}' must be lower_snake_case (a-z, 0-9, _), starting with a letter"));
                    }
                    if f.find(&id).is_some() {
                        return Err(format!("id '{id}' is already used"));
                    }
                    id
                }
                None => fresh_id(f, &ty),
            };
            let params = checked_params(&ty, &params, actor)?;
            let from = match &after {
                Some(a) => Some(endpoint(f, a, true)?),
                None => None,
            };
            let trigger = spec.category == Category::Trigger;
            let pos = match position {
                Some(p) => p,
                None if trigger => free_spot(f, 40.0, 80.0),
                None => match after.as_deref().and_then(|a| f.find(a)) {
                    Some(a) => free_spot(f, a.position[0] + 240.0, a.position[1]),
                    None => free_spot(f, f.all_nodes().map(|n| n.position[0]).fold(-200.0, f64::max) + 240.0, 80.0),
                },
            };
            let mut n = Node::new(&id, &ty).at(pos[0], pos[1]);
            n.params = params;
            n.label = label.unwrap_or_default();
            if trigger {
                f.triggers.push(n);
            } else {
                f.nodes.push(n);
            }
            if let Some(from) = from {
                let to = endpoint(f, &id, false)?;
                f.edges.push(Edge::new(from, to));
            }
            f.normalize();
            Ok(Some(id))
        }
        Op::Connect { from, to } => {
            let a = endpoint(f, &from, true)?;
            let b = endpoint(f, &to, false)?;
            if f.is_trigger(&b.node) {
                return Err(format!("{} is a trigger: nothing can wire into it", b.node));
            }
            let e = Edge::new(a, b);
            if !f.edges.contains(&e) {
                f.edges.push(e);
                f.normalize();
            }
            Ok(None)
        }
        Op::Disconnect { from, to } => {
            let a = endpoint(f, &from, true)?;
            let b = endpoint(f, &to, false)?;
            let before = f.edges.len();
            f.edges.retain(|e| !(e.from == a && e.to == b));
            if f.edges.len() == before {
                return Err(format!("there is no edge {a} -> {b}"));
            }
            Ok(None)
        }
        Op::SetParam { id, param, value } => {
            let ty = find(f, &id)?.ty.clone();
            let spec = catalog::spec(&ty).ok_or_else(|| format!("{id} has an unknown type {ty}"))?;
            let ps = spec.param(&param).ok_or_else(|| unknown(&format!("param of {ty}"), &param, spec.params.iter().map(|p| p.name)))?;
            if ps.kind == catalog::ParamKind::Secret && actor != Actor::User && !value.is_null() {
                return Err(SECRET_RULE.into());
            }
            let v = if value.is_null() { None } else { Some(catalog::check_param(ps, &value)?) };
            let n = f.find_mut(&id).ok_or("vanished")?;
            match v {
                Some(v) => {
                    n.params.insert(param, v);
                }
                None => {
                    n.params.remove(&param);
                }
            }
            // switch cases changed: drop edges from ports that no longer exist
            if spec.dynamic_outputs == Some(ps.name) {
                let n = f.find(&id).cloned().ok_or("vanished")?;
                let ports = spec.output_ports(&n);
                f.edges.retain(|e| e.from.node != id || ports.contains(&e.from.port));
            }
            Ok(None)
        }
        Op::Remove { id } => {
            find(f, &id)?;
            f.triggers.retain(|n| n.id != id);
            f.nodes.retain(|n| n.id != id);
            f.edges.retain(|e| e.from.node != id && e.to.node != id);
            Ok(None)
        }
        Op::SetTrigger { ty, id, params, target } => {
            let spec = catalog::spec(&ty).filter(|s| s.category == Category::Trigger).ok_or_else(|| unknown("trigger type", &ty, catalog::catalog().iter().filter(|s| s.category == Category::Trigger).map(|s| s.ty)))?;
            let params = checked_params(spec.ty, &params, actor)?;
            if let Some(t) = &target {
                endpoint(f, t, false)?;
            }
            let existing = id.as_deref().and_then(|i| f.find(i)).map(|n| (n.id.clone(), f.is_trigger(&n.id)));
            let (tid, created) = match existing {
                Some((tid, true)) => {
                    let t = f.find_mut(&tid).ok_or("vanished")?;
                    let keep = if t.ty == ty { t.params.get("token_sha256").cloned() } else { None };
                    t.ty = ty.clone();
                    t.params = params;
                    if let Some(k) = keep.filter(|_| !t.params.contains_key("token_sha256")) {
                        t.params.insert("token_sha256".into(), k);
                    }
                    (tid, false)
                }
                Some((tid, false)) => return Err(format!("{tid} is a node, not a trigger")),
                None => {
                    let tid = match id {
                        Some(i) if is_ident(&i) => i,
                        Some(i) => return Err(format!("id '{i}' must be lower_snake_case (a-z, 0-9, _), starting with a letter")),
                        None => fresh_id(f, &ty),
                    };
                    let pos = free_spot(f, 40.0, 80.0);
                    let mut n = Node::new(&tid, &ty).at(pos[0], pos[1]);
                    n.params = params;
                    f.triggers.push(n);
                    (tid, true)
                }
            };
            if let Some(t) = target {
                let e = Edge::new(PortRef::new(&tid, "out"), endpoint(f, &t, false)?);
                if !f.edges.contains(&e) {
                    f.edges.push(e);
                }
            }
            f.normalize();
            Ok(if created { Some(tid) } else { None })
        }
        Op::SetLimits { max_runtime_ms, max_model_calls, max_tokens, max_cost_usd, max_iterations, max_node_runs } => {
            let l = &f.limits;
            let raises: Vec<String> = [
                ("max_runtime_ms", max_runtime_ms.map(|v| v as f64), l.max_runtime_ms as f64),
                ("max_model_calls", max_model_calls.map(|v| v as f64), l.max_model_calls as f64),
                ("max_tokens", max_tokens.map(|v| v as f64), l.max_tokens as f64),
                ("max_cost_usd", max_cost_usd, l.max_cost_usd),
                ("max_iterations", max_iterations.map(|v| v as f64), l.max_iterations as f64),
                ("max_node_runs", max_node_runs.map(|v| v as f64), l.max_node_runs as f64),
            ]
            .iter()
            .filter_map(|(k, new, old)| new.filter(|n| *n > *old).map(|n| format!("{k} {} → {}", crate::json::fmt_f64(*old), crate::json::fmt_f64(n))))
            .collect();
            if actor == Actor::Ai && !raises.is_empty() {
                return Err(format!("only the user can raise limits ({}); ask them to change it in the flow settings", raises.join(", ")));
            }
            if max_cost_usd.is_some_and(|c| !c.is_finite() || c < 0.0) {
                return Err("max_cost_usd must be 0 or more".into());
            }
            let l = &mut f.limits;
            if let Some(v) = max_runtime_ms {
                l.max_runtime_ms = v.max(1000);
            }
            if let Some(v) = max_model_calls {
                l.max_model_calls = v;
            }
            if let Some(v) = max_tokens {
                l.max_tokens = v;
            }
            if let Some(v) = max_cost_usd {
                l.max_cost_usd = v;
            }
            if let Some(v) = max_iterations {
                l.max_iterations = v.max(1);
            }
            if let Some(v) = max_node_runs {
                l.max_node_runs = v.max(1);
            }
            Ok(None)
        }
        Op::SetInfo { name, description } => {
            if let Some(n) = name {
                if n.trim().is_empty() {
                    return Err("the name cannot be empty".into());
                }
                f.name = n.trim().to_string();
            }
            if let Some(d) = description {
                f.description = d;
            }
            Ok(None)
        }
        Op::SetDisabled { id, disabled } => {
            find(f, &id)?;
            f.find_mut(&id).ok_or("vanished")?.disabled = disabled;
            Ok(None)
        }
        Op::GrantCapability { capability } => {
            if actor != Actor::User {
                return Err("only the user can grant capabilities: ask them to open the flow's Capabilities panel".into());
            }
            f.capabilities.insert(Capability::parse(&capability)?);
            Ok(None)
        }
        Op::RevokeCapability { capability } => {
            f.capabilities.remove(&Capability::parse(&capability)?);
            Ok(None)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApplyReport {
    pub flow: Flow,
    /// Ops that failed, by index, with the reason; the others were applied in order.
    pub errors: Vec<(usize, String)>,
    /// Ids created, by op index.
    pub created: Vec<(usize, String)>,
    pub problems: Vec<Problem>,
}

/// Apply a batch, skipping failed ops (each reported), then validate.
pub fn apply_all(mut f: Flow, ops: Vec<Op>, actor: Actor, ctx: &ValidateCtx) -> ApplyReport {
    let mut errors = vec![];
    let mut created = vec![];
    for (i, op) in ops.into_iter().enumerate() {
        let before = f.clone();
        match apply(&mut f, op, actor) {
            Ok(Some(id)) => created.push((i, id)),
            Ok(None) => {}
            Err(e) => {
                f = before;
                errors.push((i, e));
            }
        }
    }
    f.normalize();
    let problems = validate(&f, ctx);
    ApplyReport { flow: f, errors, created, problems }
}

/// Parse ops leniently: a JSON array or a single op object.
pub fn parse_ops(v: Value) -> Result<Vec<Op>, String> {
    let list = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        Value::String(s) => match serde_json::from_str::<Value>(&s) {
            Ok(inner @ (Value::Array(_) | Value::Object(_))) => return parse_ops(inner),
            _ => return Err("ops must be a JSON array of objects with an \"op\" field".into()),
        },
        _ => return Err("ops must be a JSON array of objects with an \"op\" field".into()),
    };
    list.into_iter()
        .enumerate()
        .map(|(i, o)| {
            let name = o.get("op").and_then(Value::as_str).unwrap_or_default().to_string();
            serde_json::from_value::<Op>(o).map_err(|e| {
                let names: Vec<&str> = OP_NAMES.iter().map(|(n, _)| *n).collect();
                if names.contains(&name.as_str()) {
                    format!("op {i} ({name}): {e}")
                } else {
                    format!("op {i}: {}", unknown("op", &name, names))
                }
            })
        })
        .collect()
}

fn first_sentence(s: &str) -> &str {
    match s.find(". ") {
        Some(i) => &s[..=i],
        None => s,
    }
}

/// A compact description of the ops, node types, recipes and expression
/// language, for model prompts (small-model friendly).
pub fn ops_schema() -> Value {
    let ops: Map<String, Value> = OP_NAMES.iter().filter(|(n, _)| *n != "grant_capability").map(|(n, s)| (n.to_string(), json!(s))).collect();
    let mut nodes = Map::new();
    for s in catalog::catalog().iter().filter(|s| !s.hidden) {
        let params: Vec<String> = s
            .params
            .iter()
            .map(|p| {
                let kind = if p.options.is_empty() { format!("{:?}", p.kind).to_lowercase() } else { p.options.join("|") };
                let def = match &p.default {
                    Value::String(x) if x.is_empty() => String::new(),
                    Value::String(x) => format!("={x}"),
                    Value::Object(o) if o.is_empty() => String::new(),
                    Value::Array(a) if a.is_empty() => String::new(),
                    other => format!("={}", crate::json::one_line(other)),
                };
                format!("{}{}:{kind}{def}", p.name, if p.required { "!" } else { "" })
            })
            .collect();
        let ins: Vec<&str> = s.inputs.iter().map(|p| p.name).collect();
        let mut outs: Vec<String> = s.outputs.iter().map(|p| p.name.to_string()).collect();
        if let Some(d) = s.dynamic_outputs {
            outs.insert(0, format!("<each {d}>"));
        }
        let mut line = first_sentence(s.about).to_string();
        if !params.is_empty() {
            line += &format!(" params: {}.", params.join(", "));
        }
        if !ins.is_empty() {
            line += &format!(" in: {}.", ins.join(","));
        }
        line += &format!(" out: {}.", if outs.is_empty() { "none".to_string() } else { outs.join(",") });
        nodes.insert(s.ty.to_string(), json!(line));
    }
    let recipes: Map<String, Value> = catalog::recipes()
        .iter()
        .map(|r| {
            let params: Vec<String> = r.params.iter().map(|p| format!("{}{}", p.name, if p.required { "!" } else { "" })).collect();
            (r.name.to_string(), json!(format!("{} job: {}", first_sentence(r.about), params.join(", "))))
        })
        .collect();
    json!({
        "ops": ops,
        "nodes": nodes,
        "recipes": recipes,
        "expressions": "msg (the incoming message), vars, trigger, run, nodes.<id> (last output), loop.index. Operators: + - * / % == != < <= > >= && || ! and or not. Functions: len contains starts_with ends_with lower upper trim replace matches split join min max sum abs round floor ceil num str bool json default keys values first last map slug",
        "templates": "Text params are templates: \"Fix {{ msg.file }}\". A param that is only {{ expr }} keeps the value's type.",
        "rules": [
            "Ids are lower_snake_case. Triggers and nodes share ids.",
            "Loops (logic.for_each, logic.loop_until, logic.retry, logic.try): wire body into the steps and the last step into <loop>.next.",
            "Capabilities are granted by the user; you cannot grant them. A flow without them will not run those nodes.",
            "Put human.approval before paid (ai.cleanup) or risky steps."
        ],
        "example": [
            { "op": "set_trigger", "type": "trigger.build", "id": "on_fail", "params": { "on": "failed" } },
            { "op": "add_node", "type": "logic.loop_until", "id": "again", "params": { "until": "!msg.found", "max_iterations": 5 }, "after": "on_fail" },
            { "op": "add_node", "type": "ai.sweep", "id": "sweep", "params": { "checks": ["build"] }, "after": "again.body" },
            { "op": "connect", "from": "sweep.out", "to": "again.next" },
            { "op": "add_node", "type": "human.notify", "id": "tell", "params": { "title": "Swept: {{ msg.iterations }} rounds" }, "after": "again.done" }
        ]
    })
}

fn short(v: &Value) -> String {
    let s = match v {
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        other => crate::json::one_line(other),
    };
    if s.chars().count() > 48 {
        format!("{}…", s.chars().take(45).collect::<String>())
    } else {
        s
    }
}

/// The flow as a compact listing, for model context.
pub fn flow_summary(f: &Flow) -> String {
    let l = &f.limits;
    let mut s = format!("flow {:?} ({})\n", f.name, f.id);
    if !f.description.is_empty() {
        s += &format!("about: {}\n", f.description);
    }
    s += &format!(
        "limits: runtime {}s, model calls {}, tokens {}, cost ${:.2}, iterations {}, node runs {}\n",
        l.max_runtime_ms / 1000,
        l.max_model_calls,
        l.max_tokens,
        l.max_cost_usd,
        l.max_iterations,
        l.max_node_runs
    );
    let line = |kind: &str, n: &Node| {
        let mut x = format!("{kind} {} {}", n.id, n.ty);
        if !n.label.is_empty() {
            x += &format!(" {:?}", n.label);
        }
        for (k, v) in &n.params {
            if k == "token_sha256" {
                continue;
            }
            x += &format!(" {k}={}", short(v));
        }
        if n.disabled {
            x += " (disabled)";
        }
        x + "\n"
    };
    for t in &f.triggers {
        s += &line("trigger", t);
    }
    for n in &f.nodes {
        s += &line("node", n);
    }
    for e in &f.edges {
        s += &format!("  {e}\n");
    }
    for sub in &f.subflows {
        s += &format!("subflow {} {:?}: {} nodes\n", sub.id, sub.name, sub.nodes.len());
        for n in &sub.nodes {
            s += &format!("  {}", line("node", n));
        }
        for e in &sub.edges {
            s += &format!("    {e}\n");
        }
    }
    if f.capabilities.is_empty() {
        s += "capabilities: none granted\n";
    } else {
        s += &format!("capabilities: {}\n", f.capabilities.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", "));
    }
    s
}
