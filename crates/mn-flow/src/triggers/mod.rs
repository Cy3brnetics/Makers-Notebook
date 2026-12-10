//! Triggers: which flows an app event starts, which schedules are due, and
//! the per-flow queue that keeps bursts of events from piling up runs.
//!
//! The app feeds events with their topic name: event-bus topics
//! (`on_file_save`, `on_compile_error`, `on_serial_data`,
//! `on_webhook_receive`, any `mn_events::Topic`) and the app signals in
//! [`crate::catalog::SIGNALS`] (`check_finished`, `plan_step_ready`,
//! `assistant_observation`). Nothing fires unless the flow was granted
//! `triggers`; a webhook also needs `webhook` and the token. Every run a
//! trigger starts is unattended.
//!
//! Serial lines go through [`SerialWatch`] (compiled once, per line cheap).
//! A webhook fires only from the host's flows listener, which passes the
//! token in the event it builds itself; bus `on_webhook_receive` events
//! never carry a token (see [`webhook::bus_payload`]).

pub mod cron;
pub mod webhook;

use crate::caps::{Capabilities, Capability};
use crate::expr::{self, Scope};
use crate::model::{Flow, Node};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;

/// Something happened in the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerEvent {
    pub topic: String,
    pub payload: Value,
    pub at_ms: u64,
}

/// Start this flow from this trigger with this payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerFire {
    pub trigger: String,
    pub payload: Value,
    /// Always true for fires from events and schedules.
    pub unattended: bool,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn norm_path(p: &str) -> String {
    p.replace('\\', "/").trim_start_matches("./").to_string()
}

fn urgency_rank(u: &str) -> u8 {
    match u {
        "critical" => 3,
        "high" => 2,
        "normal" => 1,
        _ => 0,
    }
}

fn glob_match(glob: &str, path: &str) -> bool {
    globset::GlobBuilder::new(glob).literal_separator(true).build().map(|g| g.compile_matcher().is_match(norm_path(path))).unwrap_or(false)
}

/// Does trigger `t` of `flow` fire on `ev`? Returns the payload for the run.
fn fires(flow: &Flow, t: &Node, caps: &Capabilities, ev: &TriggerEvent) -> Option<Value> {
    let p = &ev.payload;
    let with = |extra: &[(&str, Value)]| {
        let mut m = p.as_object().cloned().unwrap_or_default();
        for (k, v) in extra {
            m.insert(k.to_string(), v.clone());
        }
        Value::Object(m)
    };
    match t.ty.as_str() {
        "trigger.file" => {
            let events = t.param_str("events");
            let kind = match ev.topic.as_str() {
                "on_file_save" if events != "change" => "save",
                "on_file_edit" if events != "save" => "change",
                _ => return None,
            };
            glob_match(&t.param_str("glob"), s(p, "path")).then(|| with(&[("event", json!(kind))]))
        }
        "trigger.build" => {
            let on = t.param_str("on");
            let ok = match ev.topic.as_str() {
                "on_compile_success" => true,
                "on_compile_error" => false,
                _ => return None,
            };
            (on == "finished" || (on == "failed") != ok).then(|| with(&[("ok", json!(ok))]))
        }
        "trigger.check" => {
            if ev.topic != "check_finished" {
                return None;
            }
            let want = t.param_str("check");
            if !want.is_empty() && s(p, "check") != want {
                return None;
            }
            let ok = p.get("ok").and_then(Value::as_bool).unwrap_or(false);
            match t.param_str("on").as_str() {
                "failed" if ok => None,
                "passed" if !ok => None,
                _ => Some(p.clone()),
            }
        }
        "trigger.webhook" => {
            if ev.topic != "on_webhook_receive" || !caps.contains(&Capability::Webhook) || s(p, "flow") != flow.id || s(p, "trigger") != t.id {
                return None;
            }
            webhook::verify_token(s(p, "token"), &t.param_str("token_sha256")).then(|| p.get("body").cloned().unwrap_or_else(|| json!({})))
        }
        "trigger.serial" => {
            // Lines only: `on_serial_regex` is what a match publishes, not a new line.
            if ev.topic != "on_serial_data" {
                return None;
            }
            let re = serial_regex(&t.param_str("pattern"))?;
            serial_payload(&re, &t.param_str("port"), s(p, "port"), s(p, "line"))
        }
        "trigger.plan_step" => {
            if ev.topic != "plan_step_ready" {
                return None;
            }
            let plan = t.param_str("plan");
            let owner = t.param_str("owner");
            ((plan.is_empty() || s(p, "plan") == plan) && (owner == "any" || s(p, "owner") == owner)).then(|| p.clone())
        }
        "trigger.assistant" => {
            if ev.topic != "assistant_observation" {
                return None;
            }
            let kind = t.param_str("kind");
            ((kind.is_empty() || s(p, "key") == kind) && urgency_rank(s(p, "urgency")) >= urgency_rank(&t.param_str("min_urgency"))).then(|| p.clone())
        }
        "trigger.event" => {
            if ev.topic != t.param_str("topic") {
                return None;
            }
            let filter = t.param_str("filter");
            if !filter.trim().is_empty() {
                let scope = Scope::new().with("msg", p.clone()).with("trigger", p.clone());
                if !expr::eval_bool(&filter, &scope).unwrap_or(false) {
                    return None;
                }
            }
            Some(p.clone())
        }
        _ => None,
    }
}

fn serial_regex(pattern: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(pattern).size_limit(1 << 20).build().ok()
}

/// A serial trigger's payload `{ port, line, groups }` when `line` from `port`
/// matches (`want_port` empty = any port).
fn serial_payload(re: &regex::Regex, want_port: &str, port: &str, line: &str) -> Option<Value> {
    if !want_port.is_empty() && port != want_port {
        return None;
    }
    let caps = re.captures(line)?;
    let mut groups = Map::new();
    for name in re.capture_names().flatten() {
        if let Some(m) = caps.name(name) {
            groups.insert(name.to_string(), json!(m.as_str()));
        }
    }
    Some(json!({ "port": port, "line": line, "groups": groups }))
}

struct SerialItem {
    flow: usize,
    trigger: String,
    port: String,
    pattern: String,
    re: regex::Regex,
}

/// The serial side of the triggers, built once from the enabled flows:
/// serial triggers with their regexes compiled, and the flows with a
/// bus-event trigger on `on_serial_data`. Serial data is high-rate, so the
/// host builds this when flows change and asks it per line (no disk reads,
/// no regex compiles); when [`SerialWatch::wants_lines`] is false the host
/// skips serial lines altogether.
#[derive(Default)]
pub struct SerialWatch {
    flows: Vec<Flow>,
    items: Vec<SerialItem>,
    /// Indexes of flows with `trigger.event` on `on_serial_data` (and their grants).
    events: Vec<(usize, Capabilities)>,
}

/// A serial line started a trigger. `pattern` is set for a serial-trigger
/// regex match (the host publishes it as `on_serial_regex`).
pub struct SerialHit<'a> {
    pub flow: &'a Flow,
    pub fire: TriggerFire,
    pub pattern: Option<String>,
}

impl SerialWatch {
    /// From flows and their effective grants; flows without `triggers` and
    /// disabled triggers are left out.
    pub fn build<'a>(flows: impl IntoIterator<Item = (&'a Flow, &'a Capabilities)>) -> Self {
        let mut w = SerialWatch::default();
        for (flow, caps) in flows {
            if !caps.contains(&Capability::Triggers) {
                continue;
            }
            let live = || flow.triggers.iter().filter(|t| !t.disabled);
            let serial: Vec<&Node> = live().filter(|t| t.ty == "trigger.serial").collect();
            let bus = live().any(|t| t.ty == "trigger.event" && t.param_str("topic") == "on_serial_data");
            if serial.is_empty() && !bus {
                continue;
            }
            let i = w.flows.len();
            w.flows.push(flow.clone());
            for t in serial {
                let pattern = t.param_str("pattern");
                if let Some(re) = serial_regex(&pattern) {
                    w.items.push(SerialItem { flow: i, trigger: t.id.clone(), port: t.param_str("port"), pattern, re });
                }
            }
            if bus {
                w.events.push((i, caps.clone()));
            }
        }
        w
    }

    /// Does any enabled flow listen to serial lines?
    pub fn wants_lines(&self) -> bool {
        !self.items.is_empty() || !self.events.is_empty()
    }

    /// The triggers one serial line starts.
    pub fn line(&self, port: &str, line: &str) -> Vec<SerialHit<'_>> {
        let mut out: Vec<SerialHit<'_>> = self
            .items
            .iter()
            .filter_map(|it| {
                serial_payload(&it.re, &it.port, port, line).map(|payload| SerialHit { flow: &self.flows[it.flow], fire: TriggerFire { trigger: it.trigger.clone(), payload, unattended: true }, pattern: Some(it.pattern.clone()) })
            })
            .collect();
        if !self.events.is_empty() {
            let ev = TriggerEvent { topic: "on_serial_data".into(), payload: json!({ "port": port, "line": line, "parsed_json": { "line": line } }), at_ms: 0 };
            for (i, caps) in &self.events {
                let flow = &self.flows[*i];
                for fire in match_event(flow, caps, &ev).into_iter().filter(|f| flow.triggers.iter().any(|t| t.id == f.trigger && t.ty == "trigger.event")) {
                    out.push(SerialHit { flow, fire, pattern: None });
                }
            }
        }
        out
    }
}

/// Every trigger of `flow` that `ev` fires. Empty unless `caps` (the
/// effective grants) include `triggers`.
pub fn match_event(flow: &Flow, caps: &Capabilities, ev: &TriggerEvent) -> Vec<TriggerFire> {
    if !caps.contains(&Capability::Triggers) {
        return vec![];
    }
    flow.triggers
        .iter()
        .filter(|t| !t.disabled)
        .filter_map(|t| fires(flow, t, caps, ev).map(|payload| TriggerFire { trigger: t.id.clone(), payload, unattended: true }))
        .collect()
}

/// Schedule triggers due in `(from, to]` (local time), each at most once
/// (the latest due time) so a sleeping laptop does not fire a backlog.
pub fn due_schedules(flow: &Flow, caps: &Capabilities, from: NaiveDateTime, to: NaiveDateTime) -> Vec<(String, NaiveDateTime)> {
    if !caps.contains(&Capability::Triggers) {
        return vec![];
    }
    flow.triggers
        .iter()
        .filter(|t| t.ty == "trigger.schedule" && !t.disabled)
        .filter_map(|t| cron::Schedule::parse(&t.param_str("cron")).ok().and_then(|s| s.latest_in(from, to)).map(|when| (t.id.clone(), when)))
        .collect()
}

/// A schedule fire as a [`TriggerFire`].
pub fn schedule_fire(trigger: &str, when: NaiveDateTime) -> TriggerFire {
    TriggerFire { trigger: trigger.into(), payload: json!({ "at": when.format("%Y-%m-%dT%H:%M:%S").to_string() }), unattended: true }
}

/// The debounce window a trigger asks for.
pub fn debounce_ms(t: &Node) -> u64 {
    match t.ty.as_str() {
        "trigger.file" | "trigger.serial" => t.param_u64("debounce_ms"),
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    Queued,
    /// Merged into a pending fire of the same trigger (its payload replaced).
    Coalesced,
    /// The queue is full.
    Dropped,
}

#[derive(Debug, Clone)]
struct Pending {
    fire: TriggerFire,
    ready_at: u64,
}

/// Backpressure for one flow: fires wait here while a run is active or a
/// debounce window is open. Bounded; a burst from the same trigger becomes
/// one fire with the latest payload.
#[derive(Debug, Clone)]
pub struct TriggerQueue {
    max: usize,
    items: VecDeque<Pending>,
}

impl TriggerQueue {
    pub fn new(max_pending: usize) -> Self {
        TriggerQueue { max: max_pending.max(1), items: VecDeque::new() }
    }

    pub fn offer(&mut self, fire: TriggerFire, now_ms: u64, debounce_ms: u64) -> Offer {
        if let Some(p) = self.items.iter_mut().find(|p| p.fire.trigger == fire.trigger && now_ms < p.ready_at) {
            p.fire = fire;
            p.ready_at = now_ms + debounce_ms;
            return Offer::Coalesced;
        }
        if self.items.len() >= self.max {
            return Offer::Dropped;
        }
        self.items.push_back(Pending { fire, ready_at: now_ms + debounce_ms });
        Offer::Queued
    }

    /// Remove and return the fires whose debounce window has closed, in order.
    pub fn ready(&mut self, now_ms: u64) -> Vec<TriggerFire> {
        let mut out = vec![];
        let mut keep = VecDeque::new();
        for p in self.items.drain(..) {
            if p.ready_at <= now_ms {
                out.push(p.fire);
            } else {
                keep.push_back(p);
            }
        }
        self.items = keep;
        out
    }

    /// When the next pending fire becomes ready.
    pub fn next_ready_at(&self) -> Option<u64> {
        self.items.iter().map(|p| p.ready_at).min()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
