//! Acceptance: typed ops for AI builders (and the editor), the compact
//! schema for small models, the flow summary.

use mn_flow::ops::{apply, apply_all, flow_summary, ops_schema, parse_ops, Actor, Op};
use mn_flow::validate::ValidateCtx;
use mn_flow::{testing::standard_tools, Capability, Flow};
use serde_json::json;

fn ops(v: serde_json::Value) -> Vec<Op> {
    parse_ops(v).unwrap()
}

#[test]
fn ai_builds_a_flow_from_ops() {
    let f = Flow::new("Fix on save");
    let r = apply_all(
        f,
        ops(json!([
            { "op": "set_trigger", "type": "trigger.file", "id": "on_save", "params": { "glob": "src/**/*.cpp" } },
            { "op": "add_node", "type": "ai.sweep", "params": { "checks": ["build"] } },
            { "op": "add_node", "type": "tool.call", "id": "verify", "params": { "tool": "run_check", "args": { "id": "build" } } },
            { "op": "connect", "from": "on_save", "to": "sweep_1" },
            { "op": "connect", "from": "sweep_1.out", "to": "verify.in" },
            { "op": "add_node", "type": "human.notify", "params": { "title": "Swept: {{ msg.summary }}" }, "after": "verify" }
        ])),
        Actor::Ai,
        &ValidateCtx::with_tools(standard_tools()),
    );
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let f = &r.flow;
    assert_eq!(f.triggers.len(), 1);
    assert_eq!(f.triggers[0].params["glob"], json!("src/**/*.cpp"));
    assert!(f.find("sweep_1").is_some(), "readable generated ids");
    assert_eq!(r.created, vec![(0, "on_save".to_string()), (1, "sweep_1".to_string()), (2, "verify".to_string()), (5, "notify_1".to_string())]);
    let edges: Vec<String> = f.edges.iter().map(|e| e.to_string()).collect();
    assert!(edges.contains(&"on_save.out -> sweep_1.in".to_string()), "default ports: {edges:?}");
    assert!(edges.contains(&"sweep_1.out -> verify.in".to_string()));
    assert!(edges.contains(&"verify.out -> notify_1.in".to_string()), "`after` wires the new node in");
    assert!(f.capabilities.is_empty(), "ops never grant anything");
    assert!(r.problems.iter().all(|p| p.severity != mn_flow::validate::Severity::Error), "{:?}", r.problems);
    // positions are laid out left to right when not given
    assert!(f.find("verify").unwrap().position[0] > f.find("sweep_1").unwrap().position[0]);
}

#[test]
fn granting_a_capability_is_user_only() {
    let mut f = Flow::new("x");
    let e = apply(&mut f, Op::GrantCapability { capability: "tools.files".into() }, Actor::Ai).unwrap_err();
    assert!(e.contains("only the user"), "{e}");
    assert!(f.capabilities.is_empty());
    apply(&mut f, Op::GrantCapability { capability: "tools.files".into() }, Actor::User).unwrap();
    assert!(f.capabilities.contains(&Capability::Tools("files".into())));
    // tightening is always allowed
    apply(&mut f, Op::RevokeCapability { capability: "tools.files".into() }, Actor::Ai).unwrap();
    assert!(f.capabilities.is_empty());
    // bad names are refused with the valid forms
    let e = apply(&mut f, Op::GrantCapability { capability: "tool.files".into() }, Actor::User).unwrap_err();
    assert!(e.contains("tools.<group>"), "{e}");
}

#[test]
fn ai_may_lower_limits_but_not_raise_them() {
    let mut f = Flow::new("x");
    let before = f.limits.clone();
    apply(&mut f, Op::SetLimits { max_iterations: Some(before.max_iterations - 1), max_runtime_ms: None, max_model_calls: None, max_tokens: None, max_cost_usd: None, max_node_runs: None }, Actor::Ai).unwrap();
    assert_eq!(f.limits.max_iterations, before.max_iterations - 1);
    let e = apply(&mut f, Op::SetLimits { max_cost_usd: Some(5.0), max_iterations: None, max_runtime_ms: None, max_model_calls: None, max_tokens: None, max_node_runs: None }, Actor::Ai).unwrap_err();
    assert!(e.contains("only the user can raise"), "{e}");
    assert_eq!(f.limits.max_cost_usd, 0.0);
    apply(&mut f, Op::SetLimits { max_cost_usd: Some(5.0), max_iterations: None, max_runtime_ms: None, max_model_calls: None, max_tokens: None, max_node_runs: None }, Actor::User).unwrap();
    assert_eq!(f.limits.max_cost_usd, 5.0);
}

#[test]
fn mistakes_come_back_with_nearest_names() {
    let mut f = Flow::new("x");
    let e = apply(&mut f, Op::AddNode { ty: "ai.swep".into(), id: None, params: Default::default(), position: None, label: None, after: None }, Actor::Ai).unwrap_err();
    assert!(e.contains("did you mean ai.sweep"), "{e}");
    apply(&mut f, Op::AddNode { ty: "logic.if".into(), id: Some("gate".into()), params: Default::default(), position: None, label: None, after: None }, Actor::Ai).unwrap();
    let e = apply(&mut f, Op::SetParam { id: "gate".into(), param: "conditon".into(), value: json!("msg.ok") }, Actor::Ai).unwrap_err();
    assert!(e.contains("did you mean condition"), "{e}");
    let e = apply(&mut f, Op::Connect { from: "gate.than".into(), to: "gate.in".into() }, Actor::Ai).unwrap_err();
    assert!(e.contains("did you mean then"), "{e}");
    let e = apply(&mut f, Op::SetParam { id: "gaet".into(), param: "condition".into(), value: json!("x") }, Actor::Ai).unwrap_err();
    assert!(e.contains("did you mean gate"), "{e}");
    let e = parse_ops(json!([{ "op": "add_nod", "type": "logic.if" }])).unwrap_err();
    assert!(e.contains("did you mean add_node"), "{e}");
    // a single op object is accepted too
    assert_eq!(parse_ops(json!({ "op": "remove", "id": "gate" })).unwrap().len(), 1);
}

#[test]
fn set_param_checks_types_and_null_resets() {
    let mut f = Flow::new("x");
    apply(&mut f, Op::AddNode { ty: "logic.loop_until".into(), id: Some("again".into()), params: Default::default(), position: None, label: None, after: None }, Actor::Ai).unwrap();
    let e = apply(&mut f, Op::SetParam { id: "again".into(), param: "max_iterations".into(), value: json!("lots") }, Actor::Ai).unwrap_err();
    assert!(e.contains("max_iterations"), "{e}");
    apply(&mut f, Op::SetParam { id: "again".into(), param: "max_iterations".into(), value: json!(3) }, Actor::Ai).unwrap();
    assert_eq!(f.find("again").unwrap().params["max_iterations"], json!(3));
    apply(&mut f, Op::SetParam { id: "again".into(), param: "max_iterations".into(), value: serde_json::Value::Null }, Actor::Ai).unwrap();
    assert!(!f.find("again").unwrap().params.contains_key("max_iterations"), "null resets to the default");
}

#[test]
fn remove_takes_its_edges_with_it() {
    let r = apply_all(
        Flow::new("x"),
        ops(json!([
            { "op": "set_trigger", "type": "trigger.manual", "id": "go" },
            { "op": "add_node", "type": "data.compute", "id": "calc", "params": { "expr": "1 + 1" }, "after": "go" },
            { "op": "add_node", "type": "human.notify", "id": "tell", "after": "calc" },
            { "op": "remove", "id": "calc" }
        ])),
        Actor::Ai,
        &ValidateCtx::default(),
    );
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert!(r.flow.find("calc").is_none());
    assert!(r.flow.edges.is_empty(), "{:?}", r.flow.edges);
}

#[test]
fn failed_ops_are_reported_and_skipped() {
    let r = apply_all(
        Flow::new("x"),
        ops(json!([
            { "op": "add_node", "type": "logic.if", "id": "a" },
            { "op": "grant_capability", "capability": "ai.paid" },
            { "op": "connect", "from": "a.then", "to": "missing.in" },
            { "op": "add_node", "type": "logic.wait", "id": "b" }
        ])),
        Actor::Ai,
        &ValidateCtx::default(),
    );
    assert_eq!(r.errors.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![1, 2]);
    assert!(r.flow.find("a").is_some() && r.flow.find("b").is_some());
    assert!(r.flow.capabilities.is_empty());
}

#[test]
fn ops_schema_is_compact_and_has_no_grant_op() {
    let s = ops_schema();
    let text = s.to_string();
    assert!(text.len() < 16_000, "small-model friendly: {} bytes", text.len());
    for op in ["add_node", "connect", "set_param", "remove", "set_trigger"] {
        assert!(s["ops"].get(op).is_some(), "schema lists {op}");
    }
    assert!(s["ops"].get("grant_capability").is_none(), "AI builders are not offered the grant op");
    assert!(s["nodes"]["ai.sweep"].is_string() || s["nodes"]["ai.sweep"].is_object());
    assert!(text.contains("logic.loop_until"));
    assert!(s["example"].is_array());
}

#[test]
fn summary_reads_like_a_listing() {
    let r = apply_all(
        Flow::new("Nightly"),
        ops(json!([
            { "op": "set_trigger", "type": "trigger.schedule", "id": "at_two", "params": { "cron": "0 2 * * *" } },
            { "op": "add_node", "type": "ai.sweep", "id": "sweep", "after": "at_two" },
            { "op": "add_node", "type": "human.notify", "id": "tell", "params": { "title": "done" }, "after": "sweep" }
        ])),
        Actor::Ai,
        &ValidateCtx::default(),
    );
    let s = flow_summary(&r.flow);
    assert!(s.starts_with("flow \"Nightly\""), "{s}");
    assert!(s.contains("trigger at_two trigger.schedule cron=\"0 2 * * *\""), "{s}");
    assert!(s.contains("node sweep ai.sweep"), "{s}");
    assert!(s.contains("at_two.out -> sweep.in"), "{s}");
    assert!(s.contains("capabilities: none granted"), "{s}");
}

#[test]
fn the_schema_example_applies_cleanly() {
    let s = ops_schema();
    let r = apply_all(Flow::new("example"), parse_ops(s["example"].clone()).unwrap(), Actor::Ai, &ValidateCtx::with_tools(standard_tools()));
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let errors: Vec<_> = r.problems.iter().filter(|p| p.severity == mn_flow::validate::Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn ai_cannot_set_webhook_tokens() {
    let mut f = Flow::new("hook");
    let hash = "ab".repeat(32);
    let e = apply(&mut f, Op::SetTrigger { ty: "trigger.webhook".into(), id: Some("hook".into()), params: [("token_sha256".to_string(), json!(hash))].into_iter().collect(), target: None }, Actor::Ai).unwrap_err();
    assert!(e.contains("only the user"), "{e}");
    apply(&mut f, Op::SetTrigger { ty: "trigger.webhook".into(), id: Some("hook".into()), params: Default::default(), target: None }, Actor::Ai).unwrap();
    let e = apply(&mut f, Op::SetParam { id: "hook".into(), param: "token_sha256".into(), value: json!(hash) }, Actor::Ai).unwrap_err();
    assert!(e.contains("only the user"), "{e}");
    let e = apply(&mut f, Op::AddNode { ty: "trigger.webhook".into(), id: Some("hook2".into()), params: [("token_sha256".to_string(), json!(hash))].into_iter().collect(), position: None, label: None, after: None }, Actor::Ai).unwrap_err();
    assert!(e.contains("only the user"), "{e}");
    // the user's own path (the inspector's New token) may
    apply(&mut f, Op::SetParam { id: "hook".into(), param: "token_sha256".into(), value: json!(hash) }, Actor::User).unwrap();
    // and anyone may clear it (that only switches the webhook off)
    apply(&mut f, Op::SetParam { id: "hook".into(), param: "token_sha256".into(), value: serde_json::Value::Null }, Actor::Ai).unwrap();
}
