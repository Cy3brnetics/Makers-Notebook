//! Acceptance: validation with nearest-name suggestions.

use mn_flow::validate::{validate, Problem, Severity, ValidateCtx};
use mn_flow::{testing::standard_tools, Flow};
use serde_json::{json, Value};

fn flow(nodes: Value, edges: Value) -> Flow {
    Flow::from_value(json!({ "schema_version": 1, "id": "f", "name": "v", "triggers": [{ "id": "go", "type": "trigger.manual" }], "nodes": nodes, "edges": edges })).unwrap()
}

fn errors(f: &Flow) -> Vec<Problem> {
    validate(f, &ValidateCtx::with_tools(standard_tools())).into_iter().filter(|p| p.severity == Severity::Error).collect()
}

fn has(ps: &[Problem], at: &str, needle: &str) -> bool {
    ps.iter().any(|p| p.at == at && p.message.contains(needle))
}

#[test]
fn a_good_flow_has_no_errors() {
    let f = flow(json!([{ "id": "a", "type": "data.compute", "params": { "expr": "1 + 2" } }, { "id": "b", "type": "human.notify", "params": { "title": "{{ msg }}" } }]), json!([{ "from": "go.out", "to": "a.in" }, { "from": "a.out", "to": "b.in" }]));
    assert!(errors(&f).is_empty(), "{:?}", errors(&f));
}

#[test]
fn unknown_types_params_and_ports_suggest_names() {
    let f = flow(
        json!([
            { "id": "a", "type": "logic.iff" },
            { "id": "b", "type": "logic.wait", "params": { "msec": 5 } },
            { "id": "c", "type": "logic.if", "params": { "condition": "msg.ok" } }
        ]),
        json!([{ "from": "go.out", "to": "c.inn" }, { "from": "c.than", "to": "b.in" }]),
    );
    let e = errors(&f);
    assert!(has(&e, "a", "did you mean logic.if"), "{e:?}");
    assert!(has(&e, "b", "did you mean ms"), "{e:?}");
    assert!(has(&e, "c", "did you mean in"), "{e:?}");
    assert!(has(&e, "c", "did you mean then"), "{e:?}");
}

#[test]
fn param_values_are_checked() {
    let f = flow(
        json!([
            { "id": "a", "type": "logic.loop_until", "params": { "max_iterations": "many", "until": "msg.done &&" } },
            { "id": "b", "type": "data.regex", "params": { "pattern": "(unclosed" } },
            { "id": "c", "type": "tool.call", "params": { "tool": "run_chek" } },
            { "id": "d", "type": "ai.loop", "params": { "recipe": "fix_build_eror" } },
            { "id": "e", "type": "data.template" }
        ]),
        json!([]),
    );
    let e = errors(&f);
    assert!(has(&e, "a", "max_iterations"), "{e:?}");
    assert!(has(&e, "a", "until"), "{e:?}");
    assert!(has(&e, "b", "pattern"), "{e:?}");
    assert!(has(&e, "c", "did you mean run_check"), "{e:?}");
    assert!(has(&e, "d", "did you mean fix_build_error"), "{e:?}");
    assert!(has(&e, "e", "template is required"), "{e:?}");
}

#[test]
fn triggers_are_checked() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "t",
        "triggers": [
            { "id": "nightly", "type": "trigger.schedule", "params": { "cron": "61 2 * * *" } },
            { "id": "serial", "type": "trigger.serial", "params": { "pattern": "[" } },
            { "id": "bus", "type": "trigger.event", "params": { "topic": "on_file_sav" } },
            { "id": "obs", "type": "trigger.assistant", "params": { "kind": "build.faild" } }
        ]
    }))
    .unwrap();
    let e = errors(&f);
    assert!(has(&e, "nightly", "cron"), "{e:?}");
    assert!(has(&e, "serial", "pattern"), "{e:?}");
    assert!(has(&e, "bus", "did you mean on_file_save"), "{e:?}");
    assert!(has(&e, "obs", "did you mean build.failed"), "{e:?}");
}

#[test]
fn a_bus_topic_nothing_publishes_is_a_warning() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "t",
        "triggers": [
            { "id": "a", "type": "trigger.event", "params": { "topic": "on_print_finish" } },
            { "id": "b", "type": "trigger.event", "params": { "topic": "on_file_save" } }
        ]
    }))
    .unwrap();
    let mut ctx = ValidateCtx::default();
    ctx.produced = Some(vec!["on_file_save".into()]);
    let p = validate(&f, &ctx);
    assert!(p.iter().any(|x| x.at == "a" && x.severity == Severity::Warning && x.message.contains("nothing publishes on_print_finish")), "{p:?}");
    assert!(!p.iter().any(|x| x.at == "b" && x.message.contains("nothing publishes")), "{p:?}");
    // The default is this build's producers: every available topic has one.
    assert!(!validate(&f, &ValidateCtx::default()).iter().any(|x| x.message.contains("nothing publishes")));
}

#[test]
fn structure_is_checked() {
    // duplicate ids across triggers and nodes, edges to nowhere, cycles
    let f = flow(
        json!([
            { "id": "go", "type": "logic.wait" },
            { "id": "x", "type": "data.compute", "params": { "expr": "1" } },
            { "id": "y", "type": "data.compute", "params": { "expr": "2" } }
        ]),
        json!([{ "from": "x.out", "to": "y.in" }, { "from": "y.out", "to": "x.in" }, { "from": "x.out", "to": "ghost.in" }]),
    );
    let e = errors(&f);
    assert!(has(&e, "go", "duplicate id"), "{e:?}");
    assert!(has(&e, "x", "cycle") || has(&e, "y", "cycle"), "{e:?}");
    assert!(e.iter().any(|p| p.message.contains("ghost")), "{e:?}");
}

#[test]
fn loop_back_edges_are_the_only_allowed_cycles() {
    let f = flow(
        json!([
            { "id": "again", "type": "logic.loop_until", "params": { "until": "msg.n > 3", "max_iterations": 5 } },
            { "id": "inc", "type": "data.compute", "params": { "expr": "msg + 1" } }
        ]),
        json!([{ "from": "go.out", "to": "again.in" }, { "from": "again.body", "to": "inc.in" }, { "from": "inc.out", "to": "again.next" }]),
    );
    assert!(errors(&f).is_empty(), "{:?}", errors(&f));
}

#[test]
fn port_types_must_fit() {
    let f = flow(
        json!([
            { "id": "each", "type": "logic.for_each", "params": { "items": "msg" } },
            { "id": "wait", "type": "logic.wait", "params": { "ms": 10 } }
        ]),
        json!([{ "from": "go.out", "to": "each.in" }, { "from": "each.done", "to": "wait.in" }, { "from": "go.out", "to": "each.next" }]),
    );
    let e = errors(&f);
    assert!(has(&e, "each", "loop-back"), "a trigger cannot feed a loop-back port: {e:?}");
}

#[test]
fn warnings_explain_what_will_not_run_unattended() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "w",
        "triggers": [{ "id": "nightly", "type": "trigger.schedule", "params": { "cron": "0 2 * * *" } }, { "id": "hook", "type": "trigger.webhook" }],
        "nodes": [{ "id": "psu", "type": "tool.call", "params": { "tool": "set_power_supply", "args": {} } }],
        "edges": [{ "from": "nightly.out", "to": "psu.in" }]
    }))
    .unwrap();
    let all = validate(&f, &ValidateCtx::with_tools(standard_tools()));
    let warn: Vec<&Problem> = all.iter().filter(|p| p.severity == Severity::Warning).collect();
    assert!(warn.iter().any(|p| p.at == "psu" && p.message.contains("never runs when the flow is triggered")), "{warn:?}");
    assert!(warn.iter().any(|p| p.message.contains("not granted")), "missing capabilities are listed: {warn:?}");
    assert!(warn.iter().any(|p| p.at == "hook" && p.message.contains("token")), "{warn:?}");
}

#[test]
fn subflows_are_checked() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "s",
        "nodes": [{ "id": "call", "type": "flow.subflow", "params": { "subflow": "nope" } }, { "id": "rec", "type": "flow.subflow", "params": { "subflow": "loopy" } }],
        "subflows": [{ "id": "loopy", "name": "Loopy", "nodes": [
            { "id": "input", "type": "flow.input" }, { "id": "again", "type": "flow.subflow", "params": { "subflow": "loopy" } }, { "id": "output", "type": "flow.output" }
        ], "edges": [{ "from": "input.out", "to": "again.in" }, { "from": "again.out", "to": "output.in" }] }]
    }))
    .unwrap();
    let e = errors(&f);
    assert!(has(&e, "call", "unknown sub-flow"), "{e:?}");
    assert!(e.iter().any(|p| p.message.contains("recursive")), "{e:?}");
}
