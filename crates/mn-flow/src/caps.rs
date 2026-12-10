//! Capabilities (roadmap §3.18.3a): what a flow may do, granted by the user.
//!
//! | capability | lets the flow … |
//! |---|---|
//! | `tools.<group>` | call gateway tools of that group (attended runs still go through the gateway's approval) |
//! | `unattended.<group>` | call *state-changing* tools of that group when a trigger started the run |
//! | `triggers` | start by itself when its triggers fire (otherwise triggers are dormant) |
//! | `webhook` | listen for its webhook trigger on 127.0.0.1 (token + rate limit) |
//! | `ai.local` | call local models (model steps, loops, sweep) |
//! | `ai.paid` | call paid models, within `limits.max_cost_usd` |
//! | `delegate` | hand work to other agents |
//! | `script` | run sandboxed script nodes |
//!
//! Actuating tools (power, heat, motion, flashing) never run unattended:
//! there is no capability that allows it.

use crate::catalog::{self, Safety, ToolMeta};
use crate::model::{Flow, Node};
use crate::names::is_ident;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    AiLocal,
    AiPaid,
    Delegate,
    Script,
    Tools(String),
    Triggers,
    Unattended(String),
    Webhook,
}

/// Sorted, so the flow file lists them alphabetically.
pub type Capabilities = BTreeSet<Capability>;

pub const FORMS: &str = "tools.<group>, unattended.<group>, triggers, webhook, ai.local, ai.paid, delegate, script";

impl Capability {
    pub fn parse(s: &str) -> Result<Capability, String> {
        let s = s.trim();
        let group = |g: &str| -> Result<String, String> {
            if is_ident(g) {
                Ok(g.to_string())
            } else {
                Err(format!("capability '{s}': the group must be a lower_snake_case tool group such as files or project_write"))
            }
        };
        Ok(match s {
            "ai.local" => Capability::AiLocal,
            "ai.paid" => Capability::AiPaid,
            "delegate" => Capability::Delegate,
            "script" => Capability::Script,
            "triggers" => Capability::Triggers,
            "webhook" => Capability::Webhook,
            _ => {
                if let Some(g) = s.strip_prefix("tools.") {
                    Capability::Tools(group(g)?)
                } else if let Some(g) = s.strip_prefix("unattended.") {
                    Capability::Unattended(group(g)?)
                } else {
                    return Err(format!("unknown capability '{s}'; valid: {FORMS}"));
                }
            }
        })
    }

    /// What it allows, in plain words (for the grant panel).
    pub fn describe(&self) -> String {
        match self {
            Capability::Tools(g) => format!("use {} tools ({})", g, group_about(g)),
            Capability::Unattended(g) => format!("change things with {g} tools when it starts by itself"),
            Capability::Triggers => "start by itself when one of its triggers fires".into(),
            Capability::Webhook => "listen for its webhook on 127.0.0.1 (needs the token, rate-limited)".into(),
            Capability::AiLocal => "use local models".into(),
            Capability::AiPaid => "use paid models, up to the flow's cost limit per run".into(),
            Capability::Delegate => "hand work to other agents".into(),
            Capability::Script => "run sandboxed scripts (no network, no files beyond what they are given)".into(),
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Capability::AiLocal => f.write_str("ai.local"),
            Capability::AiPaid => f.write_str("ai.paid"),
            Capability::Delegate => f.write_str("delegate"),
            Capability::Script => f.write_str("script"),
            Capability::Triggers => f.write_str("triggers"),
            Capability::Webhook => f.write_str("webhook"),
            Capability::Tools(g) => write!(f, "tools.{g}"),
            Capability::Unattended(g) => write!(f, "unattended.{g}"),
        }
    }
}

impl std::str::FromStr for Capability {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Capability::parse(s)
    }
}

impl Serialize for Capability {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Capability::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Reading a file: unknown capability names are dropped (never more power).
pub fn tolerant<'de, D: Deserializer<'de>>(d: D) -> Result<Capabilities, D::Error> {
    let v: Vec<serde_json::Value> = Vec::deserialize(d)?;
    Ok(v.iter().filter_map(|x| x.as_str()).filter_map(|s| Capability::parse(s).ok()).collect())
}

/// What the tool groups of the gateway (mn-mcp) cover.
pub const TOOL_GROUPS: &[(&str, &str)] = &[
    ("files", "read project files"),
    ("project_write", "create and edit project files"),
    ("code", "run checks, read diagnostics and code outlines"),
    ("notes", "notes and tasks"),
    ("plans", "plans shared with the AI"),
    ("cad", "CAD models and parameters"),
    ("vcs", "version control"),
    ("web", "search and fetch the web"),
    ("lab", "read instruments and serial"),
    ("hardware", "power supplies and flashing boards"),
    ("inventory", "parts inventory"),
    ("wiki", "offline wiki"),
    ("ui", "the app's own interface"),
    ("plugins", "plugin tools"),
    ("external", "external MCP servers"),
    ("general", "general helpers such as the calculator"),
];

pub fn group_about(g: &str) -> &'static str {
    TOOL_GROUPS.iter().find(|(n, _)| *n == g).map(|(_, a)| *a).unwrap_or("tools of this group")
}

/// One capability a flow needs, with the nodes that need it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Need {
    pub capability: Capability,
    pub nodes: Vec<String>,
    pub why: String,
}

fn tier_cap(n: &Node) -> Capability {
    if n.param_str("tier") == "paid" {
        Capability::AiPaid
    } else {
        Capability::AiLocal
    }
}

fn add(out: &mut BTreeMap<Capability, (Vec<String>, String)>, prefix: &str, c: Capability, node: &str, why: String) {
    let e = out.entry(c).or_insert_with(|| (vec![], why));
    let id = format!("{prefix}{node}");
    if !e.0.contains(&id) {
        e.0.push(id);
    }
}

fn collect(flow: &Flow, nodes: &[Node], prefix: &str, tools: &[ToolMeta], triggered: bool, depth: usize, out: &mut BTreeMap<Capability, (Vec<String>, String)>) {
    for n in nodes.iter().filter(|n| !n.disabled) {
        let recipe_groups = |name: &str| catalog::recipe(name).map(|r| r.groups.clone()).unwrap_or_default();
        let mut groups: Vec<(&str, bool)> = vec![];
        match n.ty.as_str() {
            "tool.call" => {
                let name = n.param_str("tool");
                if let Some(m) = tools.iter().find(|t| t.name == name) {
                    add(out, prefix, Capability::Tools(m.group.clone()), &n.id, format!("calls {name}"));
                    if triggered && m.safety == Safety::StateChanging {
                        add(out, prefix, Capability::Unattended(m.group.clone()), &n.id, format!("{name} changes {} state when the flow starts by itself", m.group));
                    }
                }
            }
            "ai.model" => add(out, prefix, tier_cap(n), &n.id, "model step".into()),
            "ai.loop" => {
                add(out, prefix, tier_cap(n), &n.id, format!("{} loop", n.param_str("recipe")));
                groups = recipe_groups(&n.param_str("recipe"));
            }
            "ai.sweep" => {
                add(out, prefix, tier_cap(n), &n.id, "sweep loop".into());
                groups = recipe_groups("sweep");
            }
            "ai.cleanup" => {
                add(out, prefix, Capability::AiPaid, &n.id, "paid cleanup".into());
                groups = recipe_groups("cleanup");
            }
            "ai.delegate" => add(out, prefix, Capability::Delegate, &n.id, "delegates work".into()),
            "code.script" => add(out, prefix, Capability::Script, &n.id, format!("{} script", n.param_str("language"))),
            "flow.subflow" if depth < 4 => {
                if let Some(s) = flow.subflow(&n.param_str("subflow")) {
                    collect(flow, &s.nodes, &format!("{prefix}{}/", n.id), tools, triggered, depth + 1, out);
                }
            }
            t if t.starts_with("trigger.") && t != "trigger.manual" => {
                add(out, prefix, Capability::Triggers, &n.id, "starts by itself".into());
                if t == "trigger.webhook" {
                    add(out, prefix, Capability::Webhook, &n.id, "listens for a local webhook".into());
                }
            }
            _ => {}
        }
        for (g, changes) in groups {
            add(out, prefix, Capability::Tools(g.to_string()), &n.id, format!("the loop uses {g} tools"));
            if triggered && changes {
                add(out, prefix, Capability::Unattended(g.to_string()), &n.id, format!("the loop changes {g} state when the flow starts by itself"));
            }
        }
    }
}

/// Every capability the flow needs to run all its nodes, from its node
/// types, params and the gateway's tool catalog (group and safety).
pub fn needs(flow: &Flow, tools: &[ToolMeta]) -> Vec<Need> {
    let triggered = flow.has_automatic_triggers();
    let mut out = BTreeMap::new();
    collect(flow, &flow.triggers, "", tools, triggered, 0, &mut out);
    collect(flow, &flow.nodes, "", tools, triggered, 0, &mut out);
    out.into_iter().map(|(capability, (nodes, why))| Need { capability, nodes, why }).collect()
}

/// Needed and not granted.
pub fn missing(flow: &Flow, granted: &Capabilities, tools: &[ToolMeta]) -> Vec<Need> {
    needs(flow, tools).into_iter().filter(|n| !granted.contains(&n.capability)).collect()
}

/// The tool rules for one run. Built from the effective (granted)
/// capabilities and whether the run is unattended. The executor checks
/// every tool node with it, and loop/model runners receive it in
/// [`crate::exec::CallCtx`] to filter the tools a loop may use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPolicy {
    /// Groups with `tools.<group>`.
    pub groups: BTreeSet<String>,
    /// Started by a trigger: nobody is watching.
    pub unattended: bool,
    /// Groups with `unattended.<group>`.
    pub unattended_groups: BTreeSet<String>,
}

impl ToolPolicy {
    pub fn from_caps(caps: &Capabilities, unattended: bool) -> Self {
        let mut p = ToolPolicy { unattended, ..Default::default() };
        for c in caps {
            match c {
                Capability::Tools(g) => {
                    p.groups.insert(g.clone());
                }
                Capability::Unattended(g) => {
                    p.unattended_groups.insert(g.clone());
                }
                _ => {}
            }
        }
        p
    }

    /// May this run call the tool? `Err` says why not, in words a person
    /// (and a small model) can act on.
    pub fn check(&self, t: &ToolMeta) -> Result<(), String> {
        if !self.groups.contains(&t.group) {
            return Err(format!("{} needs capability tools.{}, which this flow was not granted", t.name, t.group));
        }
        if self.unattended {
            match t.safety {
                Safety::Actuating => {
                    return Err(format!("{} drives a physical output or cannot be undone: flows never run it when they start by themselves (unattended)", t.name));
                }
                Safety::StateChanging if !self.unattended_groups.contains(&t.group) => {
                    return Err(format!("{} changes {} state: when the flow starts by itself it needs capability unattended.{}", t.name, t.group, t.group));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn allows(&self, t: &ToolMeta) -> bool {
        self.check(t).is_ok()
    }
}

/// Everything the capability panel shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CapabilityReport {
    pub needs: Vec<Need>,
    pub granted: Vec<Capability>,
    pub missing: Vec<Need>,
    /// Granted but not needed by any node (could be revoked).
    pub extra: Vec<Capability>,
    /// What can run when a trigger starts the flow.
    pub unattended_can: Vec<String>,
    /// What will not run unattended, and why.
    pub unattended_never: Vec<String>,
    pub summary: String,
}

fn tool_nodes<'a>(flow: &'a Flow, nodes: &'a [Node], depth: usize, out: &mut Vec<&'a Node>) {
    for n in nodes.iter().filter(|n| !n.disabled) {
        out.push(n);
        if n.ty == "flow.subflow" && depth < 4 {
            if let Some(s) = flow.subflow(&n.param_str("subflow")) {
                tool_nodes(flow, &s.nodes, depth + 1, out);
            }
        }
    }
}

/// Plain-words report: what the flow needs, what is granted, and what it can
/// and cannot do when it starts by itself.
pub fn report(flow: &Flow, granted: &Capabilities, tools: &[ToolMeta]) -> CapabilityReport {
    let needs = needs(flow, tools);
    let needed: BTreeSet<&Capability> = needs.iter().map(|n| &n.capability).collect();
    let missing: Vec<Need> = needs.iter().filter(|n| !granted.contains(&n.capability)).cloned().collect();
    let extra: Vec<Capability> = granted.iter().filter(|c| !needed.contains(c)).cloned().collect();
    let policy = ToolPolicy::from_caps(granted, true);
    let mut can = vec![];
    let mut never = vec![];
    let mut nodes = vec![];
    tool_nodes(flow, &flow.nodes, 0, &mut nodes);
    let mut seen = BTreeSet::new();
    for n in nodes {
        let key = match n.ty.as_str() {
            "tool.call" => format!("tool:{}", n.param_str("tool")),
            t => t.to_string(),
        };
        if !seen.insert(key) {
            continue;
        }
        match n.ty.as_str() {
            "tool.call" => {
                let name = n.param_str("tool");
                match tools.iter().find(|t| t.name == name) {
                    Some(m) => match policy.check(m) {
                        Ok(()) => can.push(format!("{name} ({}, {})", m.group, m.safety.describe())),
                        Err(e) => never.push(format!("{name}: {e}")),
                    },
                    None => never.push(format!("{name}: not a known tool")),
                }
            }
            "ai.model" | "ai.loop" | "ai.sweep" | "ai.cleanup" => {
                let cap = if n.ty == "ai.cleanup" { Capability::AiPaid } else { tier_cap(n) };
                let what = if cap == Capability::AiPaid { "paid models" } else { "local models" };
                if !granted.contains(&cap) {
                    never.push(format!("{what} ({}): needs {cap}", n.ty));
                } else if cap == Capability::AiPaid && flow.limits.max_cost_usd <= 0.0 {
                    never.push(format!("{what} ({}): the cost limit is $0", n.ty));
                } else if cap == Capability::AiPaid {
                    can.push(format!("{what} ({}), up to ${:.2} per run", n.ty, flow.limits.max_cost_usd));
                } else {
                    can.push(format!("{what} ({})", n.ty));
                }
            }
            "human.approval" | "human.ask" => can.push("ask you, then wait (the run pauses until you answer)".into()),
            "ai.delegate" | "code.script" => {
                let cap = if n.ty == "ai.delegate" { Capability::Delegate } else { Capability::Script };
                if granted.contains(&cap) {
                    can.push(cap.describe());
                } else {
                    never.push(format!("{}: needs {cap}", n.ty));
                }
            }
            _ => {}
        }
    }
    let autos: Vec<String> = flow.triggers.iter().filter(|t| t.ty != "trigger.manual" && !t.disabled).map(catalog::describe_trigger).collect();
    let summary = if !autos.is_empty() && granted.contains(&Capability::Triggers) {
        let mut s = format!("This flow starts by itself on: {}.", autos.join("; "));
        if !can.is_empty() {
            s += &format!(" Unattended it can: {}.", can.join("; "));
        }
        if !never.is_empty() {
            s += &format!(" It will not: {}.", never.join("; "));
        }
        s += " Hardware is never actuated unattended.";
        s
    } else if !autos.is_empty() {
        "This flow runs only when you press Run. Its triggers stay off until you grant `triggers`.".to_string()
    } else {
        "This flow runs only when you press Run.".to_string()
    };
    CapabilityReport { needs, granted: granted.iter().cloned().collect(), missing, extra, unattended_can: can, unattended_never: never, summary }
}
