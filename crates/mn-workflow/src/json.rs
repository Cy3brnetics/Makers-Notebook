//! JSON for tools: a compact view of a plan for small models, and a forgiving op parser.

use crate::model::*;
use crate::ops::{Op, StateArg};
use crate::rules::{next_actions, readiness, strip_chips, Readiness};
use crate::WorkflowError;
use serde_json::{json, Map, Value};

/// A compact plan view: short keys, empty fields left out, plus what each side can do now.
///
/// ```json
/// {"plan":"servo-gripper","goal":"…","status":"active",
///  "steps":[{"n":2,"t":"Write PWM driver","who":"ai","s":"todo","after":[1],"ready":true,"tools":["edit_file"],"check":"build"}],
///  "ai_next":[2],"human_next":[1],"waiting_on_human":[3],"questions":[{"id":1,"to":"ai","q":"…"}]}
/// ```
pub fn tool_view(plan: &Plan) -> Value {
    let steps: Vec<Value> = plan
        .steps
        .iter()
        .map(|s| {
            let mut o = Map::new();
            o.insert("n".into(), json!(s.n));
            o.insert("t".into(), json!(strip_chips(&s.title)));
            o.insert("who".into(), json!(s.who.as_str()));
            o.insert("s".into(), json!(s.state.name()));
            if let State::Blocked { reason } = &s.state {
                if !reason.is_empty() {
                    o.insert("why".into(), json!(reason));
                }
            }
            if !s.after.is_empty() {
                o.insert("after".into(), json!(s.after));
            }
            if !s.state.is_finished() {
                let r = readiness(plan, s, Actor::Ai);
                let ready_any = matches!(readiness(plan, s, Actor::Human), Some(Readiness::Ready | Readiness::InProgress)) || matches!(r, Some(Readiness::Ready | Readiness::InProgress));
                o.insert("ready".into(), json!(ready_any));
            }
            if !s.tools.is_empty() {
                o.insert("tools".into(), json!(s.tools));
            }
            if !s.ctx.is_empty() {
                o.insert("ctx".into(), json!(s.ctx.iter().map(CtxRef::to_string).collect::<Vec<_>>()));
            }
            if let Some(c) = &s.check {
                o.insert("check".into(), json!(c));
            }
            if let Some(r) = &s.risk {
                o.insert("risk".into(), json!(r.as_str()));
            }
            if let Some(d) = &s.done_when {
                o.insert("done_when".into(), json!(d));
            }
            if let Some(r) = &s.result {
                o.insert("result".into(), json!(r));
            }
            Value::Object(o)
        })
        .collect();
    let mut o = Map::new();
    o.insert("plan".into(), json!(plan.id));
    o.insert("goal".into(), json!(if plan.goal.is_empty() { plan.display_title() } else { &plan.goal }));
    o.insert("status".into(), json!(plan.status.as_str()));
    o.insert("steps".into(), Value::Array(steps));
    match next_actions(plan, Actor::Ai) {
        Ok(acts) => {
            let pick = |f: &dyn Fn(&Readiness) -> bool| acts.iter().filter(|a| f(&a.readiness)).map(|a| a.n).collect::<Vec<_>>();
            o.insert("ai_next".into(), json!(pick(&|r| matches!(r, Readiness::Ready | Readiness::InProgress))));
            o.insert("waiting_on_human".into(), json!(pick(&|r| matches!(r, Readiness::OtherSide { .. }))));
            o.insert("blocked".into(), json!(pick(&|r| matches!(r, Readiness::Blocked { .. }))));
        }
        Err(e) => {
            o.insert("error".into(), json!(e.to_string()));
        }
    }
    o.insert("human_next".into(), json!(crate::rules::ready_for(plan, Actor::Human)));
    let qs: Vec<Value> = plan.questions.iter().filter(|q| q.is_open()).map(|q| json!({"id": q.id, "to": q.to.as_str(), "q": q.text})).collect();
    if !qs.is_empty() {
        o.insert("questions".into(), Value::Array(qs));
    }
    Value::Object(o)
}

const OP_NAMES: &[&str] = &["add_step", "edit_step", "set_state", "assign", "add_log", "ask_question", "answer", "attach_ctx", "reorder", "split_step", "remove_step", "set_plan", "link", "unlink"];

fn op_alias(name: &str) -> Option<(&'static str, Option<&'static str>)> {
    let n = name.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    if let Some(found) = OP_NAMES.iter().find(|o| **o == n) {
        return Some((found, None));
    }
    // Shortcuts that set a state.
    if let Some(st) = ["done", "complete", "finish", "start", "doing", "block", "blocked", "skip", "todo", "reopen"].iter().find(|s| **s == n) {
        let state = match *st {
            "done" | "complete" | "finish" => "done",
            "start" | "doing" => "doing",
            "block" | "blocked" => "blocked",
            "skip" => "skipped",
            _ => "todo",
        };
        return Some(("set_state", Some(state)));
    }
    Some((
        match n.as_str() {
            "add" | "new_step" | "create_step" | "step" => "add_step",
            "edit" | "update_step" | "update" | "change_step" => "edit_step",
            "state" | "set_status" | "status" | "mark" => "set_state",
            "reassign" | "owner" | "set_owner" => "assign",
            "log" | "note" | "add_note" => "add_log",
            "ask" | "question" => "ask_question",
            "reply" => "answer",
            "attach" | "add_ctx" | "add_context" | "context" => "attach_ctx",
            "move" => "reorder",
            "split" => "split_step",
            "remove" | "delete" | "delete_step" => "remove_step",
            _ => return None,
        },
        None,
    ))
}

fn as_list(v: Value) -> Value {
    match v {
        Value::String(s) => Value::Array(s.split(',').map(|x| Value::String(x.trim().to_string())).filter(|x| x.as_str() != Some("")).collect()),
        Value::Array(_) => v,
        Value::Null => Value::Array(vec![]),
        other => Value::Array(vec![other]),
    }
}

fn as_num_list(v: Value) -> Value {
    match v {
        Value::Number(_) => Value::Array(vec![v]),
        Value::String(s) => Value::Array(crate::format::numbers(&s).into_iter().map(|n| json!(n)).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| if let Value::String(s) = &x { s.trim().trim_start_matches(['s', '#']).parse::<u32>().map(|n| json!(n)).unwrap_or(x) } else { x }).collect()),
        other => other,
    }
}

fn as_num(v: Value) -> Value {
    match &v {
        Value::String(s) => s.trim().trim_start_matches(['s', 'S', 'Q', 'q', '#']).trim_start_matches("tep ").trim().parse::<u64>().map(|n| json!(n)).unwrap_or(v),
        _ => v,
    }
}

fn normalize(mut o: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let name = ["op", "type", "action", "kind_of_op", "name"].iter().find_map(|k| o.remove(*k)).and_then(|v| v.as_str().map(str::to_string)).ok_or_else(|| format!("missing \"op\"; use one of: {}", OP_NAMES.join(", ")))?;
    let (op, state) = op_alias(&name).ok_or_else(|| format!("unknown op \"{name}\"; use one of: {}", OP_NAMES.join(", ")))?;
    for (from, to) in [("step", "n"), ("id_step", "n"), ("number", "n"), ("step_n", "n"), ("status", "state"), ("owner", "who"), ("depends_on", "after"), ("deps", "after"), ("context", "ctx"), ("message", "text"), ("question", "text"), ("answer", "text"), ("parts", "titles"), ("index", "to_index"), ("position", "to_index")] {
        if (op == "add_log" || op == "ask_question") && from == "step" {
            continue;
        }
        if let Some(v) = o.remove(from) {
            o.entry(to.to_string()).or_insert(v);
        }
    }
    if op == "assign" {
        if let Some(v) = o.remove("who") {
            o.entry("to".to_string()).or_insert(v);
        }
    }
    if op == "answer" {
        if let Some(v) = o.remove("n") {
            o.entry("id".to_string()).or_insert(v);
        }
    }
    if op == "add_step" {
        if let Some(v) = o.remove("text") {
            o.entry("title".to_string()).or_insert(v);
        }
    }
    if let Some(st) = state {
        o.insert("state".into(), json!(st));
    }
    for k in ["n", "id", "to_index", "step", "parent", "before"] {
        if let Some(v) = o.remove(k) {
            o.insert(k.into(), as_num(v));
        }
    }
    if let Some(v) = o.remove("after") {
        o.insert("after".into(), as_num_list(v));
    }
    for k in ["tools", "ctx", "needs", "titles"] {
        if let Some(v) = o.remove(k) {
            o.insert(k.into(), as_list(v));
        }
    }
    if let Some(Value::String(s)) = o.get("state") {
        match StateArg::parse(s) {
            Some(st) => {
                o.insert("state".into(), serde_json::to_value(st).expect("serializable"));
            }
            None => return Err(format!("unknown state \"{s}\"; use todo, doing, blocked, done or skipped")),
        }
    }
    for k in ["who", "to"] {
        if k == "to" && op != "assign" && op != "ask_question" {
            continue;
        }
        if let Some(Value::String(s)) = o.get(k) {
            let ok = if k == "to" && op == "ask_question" { Actor::parse(s).map(|a| a.as_str()) } else { Owner::parse(s).map(|a| a.as_str()) };
            match ok {
                Some(v) => {
                    o.insert(k.into(), json!(v));
                }
                None => return Err(format!("\"{k}\": \"{s}\" is not ai, human or both")),
            }
        }
    }
    o.insert("op".into(), json!(op));
    Ok(o)
}

fn hint(op: &str) -> &'static str {
    match op {
        "add_step" => "{\"op\":\"add_step\",\"title\":\"…\",\"who\":\"ai|human|both\",\"after\":[1]}",
        "edit_step" => "{\"op\":\"edit_step\",\"n\":2,\"title\":\"…\"}",
        "set_state" => "{\"op\":\"set_state\",\"n\":2,\"state\":\"done\",\"result\":\"…\"}",
        "assign" => "{\"op\":\"assign\",\"n\":2,\"to\":\"human\"}",
        "add_log" => "{\"op\":\"add_log\",\"text\":\"…\",\"step\":2}",
        "ask_question" => "{\"op\":\"ask_question\",\"to\":\"human\",\"text\":\"…\",\"step\":3}",
        "answer" => "{\"op\":\"answer\",\"id\":1,\"text\":\"…\"}",
        "attach_ctx" => "{\"op\":\"attach_ctx\",\"n\":2,\"ctx\":[\"src/main.cpp#L10-60\"]}",
        "reorder" => "{\"op\":\"reorder\",\"n\":4,\"to_index\":0}",
        "split_step" => "{\"op\":\"split_step\",\"n\":2,\"titles\":[\"part one\",\"part two\"]}",
        "remove_step" => "{\"op\":\"remove_step\",\"n\":5}",
        _ => "",
    }
}

/// Parse ops from a tool call: a single object, an array, or `{"ops": [...]}`.
/// Lenient about key names (`step` for `n`, `status` for `state`), shortcuts
/// (`{"op":"done","n":2}`), and numbers written as strings. Errors name the op
/// and show an example of the right shape.
pub fn parse_ops(input: &Value) -> Result<Vec<Op>, WorkflowError> {
    let items: Vec<Value> = match input {
        Value::Array(a) => a.clone(),
        Value::Object(o) if o.contains_key("ops") => match &o["ops"] {
            Value::Array(a) => a.clone(),
            other => vec![other.clone()],
        },
        Value::Object(_) => vec![input.clone()],
        Value::String(s) => return parse_ops(&serde_json::from_str::<Value>(s).map_err(|e| WorkflowError::BadOps(format!("not JSON: {e}")))?),
        _ => return Err(WorkflowError::BadOps("expected an op object or a list of ops".into())),
    };
    if items.is_empty() {
        return Err(WorkflowError::BadOps("no ops given".into()));
    }
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.into_iter().enumerate() {
        let Value::Object(o) = item else {
            return Err(WorkflowError::BadOps(format!("op #{}: expected an object like {}", i + 1, hint("set_state"))));
        };
        let o = normalize(o).map_err(|e| WorkflowError::BadOps(format!("op #{}: {e}", i + 1)))?;
        let name = o["op"].as_str().unwrap_or_default().to_string();
        let op: Op = serde_json::from_value(Value::Object(o)).map_err(|e| WorkflowError::BadOps(format!("op #{} ({name}): {e}; example: {}", i + 1, hint(&name))))?;
        out.push(op);
    }
    Ok(out)
}

/// Same as [`parse_ops`] from text.
pub fn parse_ops_str(text: &str) -> Result<Vec<Op>, WorkflowError> {
    parse_ops(&Value::String(text.to_string()))
}
