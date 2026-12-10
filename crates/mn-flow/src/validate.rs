//! Validation: node types, params, ports, structure, sub-flows, triggers,
//! and the capability picture. Mistakes come back with the nearest valid
//! names so a small model (or a person) can fix them.

use crate::caps::{self, Capabilities};
use crate::catalog::{self, Category, ParamKind, Safety, ToolMeta};
use crate::expr;
use crate::model::{Edge, Flow, Node};
use crate::names::{is_ident, unknown};
use crate::triggers::cron::Schedule;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Problem {
    pub severity: Severity,
    /// Node, trigger or `subflow/node` id ("" = the flow).
    pub at: String,
    pub message: String,
}

/// What validation may know beyond the flow itself.
#[derive(Debug, Clone, Default)]
pub struct ValidateCtx {
    /// The gateway's tools (name, group, safety). Without it tool names and
    /// capability needs are not checked.
    pub tools: Option<Vec<ToolMeta>>,
    /// Effective grants (default: the flow file's list).
    pub granted: Option<Capabilities>,
    /// Topic names something publishes (default: [`mn_events::Topic::produced`]).
    pub produced: Option<Vec<String>>,
}

impl ValidateCtx {
    pub fn with_tools(tools: Vec<ToolMeta>) -> Self {
        ValidateCtx { tools: Some(tools), ..Default::default() }
    }

    pub fn granted(mut self, caps: Capabilities) -> Self {
        self.granted = Some(caps);
        self
    }
}

struct Out(Vec<Problem>);

impl Out {
    fn err(&mut self, at: &str, m: impl Into<String>) {
        self.0.push(Problem { severity: Severity::Error, at: at.into(), message: m.into() });
    }
    fn warn(&mut self, at: &str, m: impl Into<String>) {
        self.0.push(Problem { severity: Severity::Warning, at: at.into(), message: m.into() });
    }
}

fn check_node(flow: &Flow, n: &Node, at: &str, ctx: &ValidateCtx, out: &mut Out) {
    let Some(spec) = catalog::spec(&n.ty) else {
        out.err(at, unknown("node type", &n.ty, catalog::type_names()));
        return;
    };
    for (k, v) in &n.params {
        let Some(ps) = spec.param(k) else {
            out.err(at, unknown(&format!("param of {}", n.ty), k, spec.params.iter().map(|p| p.name)));
            continue;
        };
        if let Err(e) = catalog::check_param(ps, v) {
            out.err(at, e);
        }
    }
    for ps in &spec.params {
        let v = n.param(ps.name);
        let empty = v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        if ps.required && empty {
            out.err(at, format!("{} is required", ps.name));
            continue;
        }
        if empty {
            continue;
        }
        let r: Result<(), String> = match ps.kind {
            ParamKind::Expr => v.as_str().map(expr::check).unwrap_or(Ok(())),
            ParamKind::Template | ParamKind::LongText | ParamKind::Map => expr::check_template(&v),
            ParamKind::Regex => v.as_str().map(|s| regex::RegexBuilder::new(s).size_limit(1 << 20).build().map(|_| ()).map_err(|e| format!("bad regex: {}", e.to_string().lines().last().unwrap_or("")))).unwrap_or(Ok(())),
            ParamKind::Cron => v.as_str().map(|s| Schedule::parse(s).map(|_| ())).unwrap_or(Ok(())),
            ParamKind::Glob => v.as_str().map(|s| globset::Glob::new(s).map(|_| ()).map_err(|e| format!("bad glob: {e}"))).unwrap_or(Ok(())),
            ParamKind::Topic => {
                let t = v.as_str().unwrap_or("");
                match mn_events::Topic::from_name(t) {
                    None => Err(unknown("topic", t, mn_events::Topic::ALL.iter().map(|t| t.name()))),
                    Some(topic) if !topic.available() => {
                        out.warn(at, format!("topic {t} is not available in this build yet: the trigger will not fire"));
                        Ok(())
                    }
                    Some(topic) if !ctx.produced.as_ref().map_or_else(|| topic.produced(), |p| p.iter().any(|x| x == t)) => {
                        out.warn(at, format!("nothing publishes {t} in this build: the trigger will not fire"));
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
            ParamKind::Tool => match (&ctx.tools, v.as_str()) {
                (Some(tools), Some(name)) if !tools.iter().any(|t| t.name == name) => Err(unknown("tool", name, tools.iter().map(|t| t.name.as_str()))),
                _ => Ok(()),
            },
            ParamKind::Subflow => {
                let id = v.as_str().unwrap_or("");
                if flow.subflow(id).is_none() {
                    Err(if flow.subflows.is_empty() { format!("unknown sub-flow '{id}': this flow has no sub-flows") } else { unknown("sub-flow", id, flow.subflows.iter().map(|s| s.id.as_str())) })
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        };
        if let Err(e) = r {
            let e = if e.contains(ps.name) || e.starts_with("unknown") { e } else { format!("{}: {e}", ps.name) };
            out.err(at, e);
        }
    }
    match n.ty.as_str() {
        "data.pick" => {
            if let Err(e) = expr::check_path(&n.param_str("path")) {
                out.err(at, format!("path: {e}"));
            }
        }
        "trigger.assistant" => {
            let k = n.param_str("kind");
            if !k.is_empty() && !catalog::OBSERVATION_KEYS.contains(&k.as_str()) {
                out.err(at, unknown("observation", &k, catalog::OBSERVATION_KEYS.iter().copied()));
            }
        }
        "trigger.webhook" if n.param_str("token_sha256").is_empty() => {
            out.warn(at, "the webhook has no token yet: generate one in the inspector (it stays off until then)");
        }
        "logic.switch" => {
            let cases = n.param_list("cases");
            let ports: BTreeSet<String> = cases.iter().map(|c| catalog::case_port(c)).collect();
            if cases.is_empty() {
                out.warn(at, "no cases: everything goes to default");
            } else if ports.len() != cases.len() {
                out.err(at, "two cases map to the same output name");
            }
        }
        "ai.loop" => {
            let name = n.param_str("recipe");
            if let Some(r) = catalog::recipe(&name) {
                let job = n.param("job");
                let given: Vec<String> = job.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                for k in &given {
                    if k != "recipe" && !r.params.iter().any(|p| p.name == k) {
                        out.warn(at, unknown(&format!("input of the {name} recipe"), k, r.params.iter().map(|p| p.name)));
                    }
                }
                for p in r.params.iter().filter(|p| p.required) {
                    let present = given.contains(&p.name.to_string()) || !p.default.as_str().is_some_and(str::is_empty);
                    if !present {
                        out.err(at, format!("the {name} recipe needs job.{}", p.name));
                    }
                }
            }
        }
        _ => {}
    }
}

/// Nodes reachable from `start` following edges, never entering `stop`.
fn reach(edges: &[Edge], start: &str, stop: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<String> = edges.iter().filter(|e| e.from.node == stop && e.from.port == start).map(|e| e.to.node.clone()).collect();
    while let Some(n) = stack.pop() {
        if n == stop || !seen.insert(n.clone()) {
            continue;
        }
        stack.extend(edges.iter().filter(|e| e.from.node == n).map(|e| e.to.node.clone()));
    }
    seen
}

fn is_loop_back(nodes: &BTreeMap<&str, &Node>, e: &Edge) -> bool {
    nodes.get(e.to.node.as_str()).and_then(|n| catalog::spec(&n.ty)).and_then(|s| s.input(&e.to.port)).is_some_and(|p| p.loop_back)
}

fn check_graph(nodes: &[&Node], edges: &[Edge], prefix: &str, out: &mut Out) {
    let by_id: BTreeMap<&str, &Node> = nodes.iter().map(|n| (n.id.as_str(), *n)).collect();
    let ids: Vec<&str> = by_id.keys().copied().collect();
    for e in edges {
        let at_from = format!("{prefix}{}", e.from.node);
        let at_to = format!("{prefix}{}", e.to.node);
        let from = by_id.get(e.from.node.as_str());
        let to = by_id.get(e.to.node.as_str());
        match from {
            None => out.err(&at_to, format!("edge {e}: {}", unknown("node", &e.from.node, ids.iter().copied()))),
            Some(f) => {
                if let Some(s) = catalog::spec(&f.ty) {
                    let ports = s.output_ports(f);
                    if !ports.contains(&e.from.port) {
                        out.err(&at_from, if ports.is_empty() { format!("{} has no outputs", f.id) } else { unknown(&format!("output of {}", f.id), &e.from.port, ports.iter().map(String::as_str)) });
                    }
                }
            }
        }
        match to {
            None => out.err(&at_from, format!("edge {e}: {}", unknown("node", &e.to.node, ids.iter().copied()))),
            Some(t) => {
                if let Some(s) = catalog::spec(&t.ty) {
                    if s.category == Category::Trigger {
                        out.err(&at_to, format!("{} is a trigger: nothing can wire into it", t.id));
                    } else if s.input(&e.to.port).is_none() {
                        out.err(&at_to, if s.inputs.is_empty() { format!("{} has no inputs", t.id) } else { unknown(&format!("input of {}", t.id), &e.to.port, s.inputs.iter().map(|p| p.name)) });
                    }
                }
            }
        }
        if let (Some(f), Some(t)) = (from, to) {
            if let (Some(fs), Some(ts)) = (catalog::spec(&f.ty), catalog::spec(&t.ty)) {
                if let Some(ip) = ts.input(&e.to.port) {
                    let ot = fs.output_type(&e.from.port);
                    if !ot.fits(ip.ty) {
                        out.warn(&at_to, format!("edge {e}: {ot:?} output into a {:?} input", ip.ty).to_lowercase());
                    }
                    if ip.loop_back && !reach(edges, "body", &t.id).contains(&f.id) {
                        out.err(&at_to, format!("{}.{} is a loop-back port: only nodes inside {}'s body (wired from {}.body) may wire into it", t.id, ip.name, t.id, t.id));
                    }
                }
            }
        }
    }
    // cycles that do not go through a loop-back port
    let forward: Vec<&Edge> = edges.iter().filter(|e| !is_loop_back(&by_id, e)).collect();
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    fn dfs<'a>(n: &'a str, forward: &[&'a Edge], state: &mut BTreeMap<&'a str, u8>, path: &mut Vec<&'a str>, found: &mut Vec<Vec<&'a str>>) {
        state.insert(n, 1);
        path.push(n);
        for e in forward.iter().filter(|e| e.from.node == n) {
            let m = e.to.node.as_str();
            match state.get(m).copied().unwrap_or(0) {
                0 => dfs(m, forward, state, path, found),
                1 => {
                    let i = path.iter().position(|x| *x == m).unwrap_or(0);
                    let mut c: Vec<&str> = path[i..].to_vec();
                    c.push(m);
                    found.push(c);
                }
                _ => {}
            }
        }
        path.pop();
        state.insert(n, 2);
    }
    let mut found = vec![];
    for id in &ids {
        if state.get(id).copied().unwrap_or(0) == 0 {
            dfs(id, &forward, &mut state, &mut vec![], &mut found);
        }
    }
    for c in found {
        out.err(&format!("{prefix}{}", c[0]), format!("cycle without a loop node: {}. Use logic.loop_until and wire the end of its body into next", c.join(" → ")));
    }
    // containers whose body is empty
    for n in nodes {
        if catalog::spec(&n.ty).is_some_and(|s| s.container) && !edges.iter().any(|e| e.from.node == n.id && e.from.port == "body") {
            out.warn(&format!("{prefix}{}", n.id), "the body is empty: wire body into the steps to repeat");
        }
    }
}

/// Validate a flow. Errors stop it from running; warnings explain.
pub fn validate(flow: &Flow, ctx: &ValidateCtx) -> Vec<Problem> {
    let mut out = Out(vec![]);
    if flow.name.trim().is_empty() {
        out.err("", "the flow needs a name");
    }
    let mut seen = BTreeSet::new();
    for n in flow.all_nodes() {
        if !is_ident(&n.id) {
            out.err(&n.id, format!("id '{}' must be lower_snake_case (a-z, 0-9, _), starting with a letter", n.id));
        }
        if !seen.insert(n.id.clone()) {
            out.err(&n.id, format!("duplicate id '{}': triggers and nodes share one set of ids", n.id));
        }
    }
    for t in &flow.triggers {
        if catalog::spec(&t.ty).is_some_and(|s| s.category != Category::Trigger) {
            out.err(&t.id, format!("{} is not a trigger type; move it to nodes", t.ty));
            continue;
        }
        check_node(flow, t, &t.id, ctx, &mut out);
    }
    for n in &flow.nodes {
        if let Some(s) = catalog::spec(&n.ty) {
            if s.category == Category::Trigger {
                out.err(&n.id, format!("{} is a trigger: put it in triggers", n.ty));
                continue;
            }
            if matches!(n.ty.as_str(), "flow.input" | "flow.output") {
                out.err(&n.id, format!("{} belongs inside a sub-flow", n.ty));
                continue;
            }
        }
        check_node(flow, n, &n.id, ctx, &mut out);
    }
    let all: Vec<&Node> = flow.all_nodes().collect();
    check_graph(&all, &flow.edges, "", &mut out);
    if flow.triggers.is_empty() && !flow.nodes.is_empty() {
        out.warn("", "no trigger: add a Manual trigger (or another trigger) so the flow can start");
    }
    let wired: BTreeSet<&str> = flow.edges.iter().map(|e| e.to.node.as_str()).collect();
    if !flow.edges.is_empty() {
        for n in flow.nodes.iter().filter(|n| !wired.contains(n.id.as_str())) {
            out.warn(&n.id, "never runs: nothing is wired into it");
        }
    }

    // sub-flows
    let mut sub_ids = BTreeSet::new();
    let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in &flow.subflows {
        if !is_ident(&s.id) || !sub_ids.insert(s.id.clone()) {
            out.err(&s.id, format!("sub-flow id '{}' must be a unique lower_snake_case name", s.id));
        }
        let inputs = s.nodes.iter().filter(|n| n.ty == "flow.input").count();
        if inputs != 1 {
            out.err(&s.id, format!("sub-flow {} needs exactly one flow.input node (has {inputs})", s.id));
        }
        if !s.nodes.iter().any(|n| n.ty == "flow.output") {
            out.warn(&s.id, format!("sub-flow {} has no flow.output node: nothing comes out", s.id));
        }
        let mut ids = BTreeSet::new();
        for n in &s.nodes {
            let at = format!("{}/{}", s.id, n.id);
            if !is_ident(&n.id) || !ids.insert(n.id.clone()) {
                out.err(&at, format!("id '{}' must be a unique lower_snake_case name", n.id));
            }
            if catalog::spec(&n.ty).is_some_and(|x| x.category == Category::Trigger) {
                out.err(&at, "sub-flows cannot have triggers");
                continue;
            }
            check_node(flow, n, &at, ctx, &mut out);
            if n.ty == "flow.subflow" {
                refs.entry(s.id.clone()).or_default().push(n.param_str("subflow"));
            }
        }
        let nodes: Vec<&Node> = s.nodes.iter().collect();
        check_graph(&nodes, &s.edges, &format!("{}/", s.id), &mut out);
    }
    // recursion between sub-flows
    for s in &flow.subflows {
        let mut stack = vec![(s.id.clone(), vec![s.id.clone()])];
        let mut reported = false;
        while let Some((cur, path)) = stack.pop() {
            for next in refs.get(&cur).cloned().unwrap_or_default() {
                if next == s.id && !reported {
                    reported = true;
                    out.err(&s.id, format!("sub-flow '{}' is recursive ({} → {})", s.id, path.join(" → "), next));
                } else if !path.contains(&next) && path.len() < 8 {
                    let mut p = path.clone();
                    p.push(next.clone());
                    stack.push((next, p));
                }
            }
        }
    }

    // capabilities and unattended rules
    if let Some(tools) = &ctx.tools {
        let granted = ctx.granted.clone().unwrap_or_else(|| flow.capabilities.clone());
        for m in caps::missing(flow, &granted, tools) {
            out.warn(m.nodes.first().map(String::as_str).unwrap_or(""), format!("needs {} (not granted): {} [{}]", m.capability, m.why, m.nodes.join(", ")));
        }
        if flow.has_automatic_triggers() {
            for n in flow.nodes.iter().filter(|n| n.ty == "tool.call" && !n.disabled) {
                let name = n.param_str("tool");
                if tools.iter().any(|t| t.name == name && t.safety == Safety::Actuating) {
                    out.warn(&n.id, format!("{name} drives hardware: it never runs when the flow is triggered (only in runs you start, with your approval)"));
                }
            }
        }
    }
    if flow.nodes.iter().any(|n| n.ty == "ai.cleanup" || n.param("tier") == Value::String("paid".into())) && flow.limits.max_cost_usd <= 0.0 {
        out.warn("", "paid steps cannot run while limits.max_cost_usd is 0: set a budget");
    }
    out.0.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.at.cmp(&b.at)).then_with(|| a.message.cmp(&b.message)));
    out.0.dedup();
    out.0
}

/// Only the errors.
pub fn errors(flow: &Flow, ctx: &ValidateCtx) -> Vec<Problem> {
    validate(flow, ctx).into_iter().filter(|p| p.severity == Severity::Error).collect()
}
