//! Acceptance: the executor. Pure and deterministic; every effect goes
//! through a trait (tools, models, clock, notifier, approver, scripts,
//! delegation), so these tests drive it with fakes.

use mn_flow::exec::{Advance, Executor, HumanReply, LoopResult, ModelResult, RunOptions, Status, StopReason, Tier, Usage};
use mn_flow::testing::Harness;
use mn_flow::{Capabilities, Capability, Flow, Safety, ToolMeta};
use serde_json::{json, Value};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

fn edges(list: &[&str]) -> Value {
    Value::Array(
        list.iter()
            .map(|s| {
                let (a, b) = s.split_once("->").unwrap();
                json!({ "from": a.trim(), "to": b.trim() })
            })
            .collect(),
    )
}

fn flow(nodes: Value, e: &[&str]) -> Flow {
    Flow::from_value(json!({ "schema_version": 1, "id": "f_exec", "name": "exec", "triggers": [{ "id": "go", "type": "trigger.manual" }], "nodes": nodes, "edges": edges(e) })).unwrap()
}

fn caps(list: &[&str]) -> Capabilities {
    list.iter().map(|s| Capability::parse(s).unwrap()).collect()
}

fn go(payload: Value) -> RunOptions {
    RunOptions::manual("go").with_payload(payload).with_run_id("run_1")
}

#[test]
fn a_linear_flow_runs_in_order() {
    let f = flow(
        json!([
            { "id": "set", "type": "data.set", "params": { "fields": { "greeting": "hi {{ msg.name }}" } } },
            { "id": "calc", "type": "data.compute", "params": { "expr": "len(msg.greeting)", "target": "n" } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg.greeting }}", "body": "{{ msg.n }} chars" } }
        ]),
        &["go.out -> set.in", "set.out -> calc.in", "calc.out -> tell.in"],
    );
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({ "name": "servo" })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let n = h.notifier.all();
    assert_eq!(n.len(), 1);
    assert_eq!((n[0].title.as_str(), n[0].body.as_str()), ("hi servo", "8 chars"));
    assert_eq!(out.record.outputs["calc"], json!({ "name": "servo", "greeting": "hi servo", "n": 8 }));
    for id in ["set", "calc", "tell"] {
        assert_eq!(out.record.nodes[id].runs, 1, "{id}");
    }
    assert_eq!(out.record.edges["set.out->calc.in"].len(), 1, "wire values are kept for peeking");
}

#[test]
fn if_and_switch_route_messages() {
    let f = flow(
        json!([
            { "id": "gate", "type": "logic.if", "params": { "condition": "msg.n > 2" } },
            { "id": "low", "type": "human.notify", "params": { "title": "low" } },
            { "id": "sw", "type": "logic.switch", "params": { "value": "msg.kind", "cases": ["warning", "error"] } },
            { "id": "w", "type": "human.notify", "params": { "title": "warn" } },
            { "id": "e", "type": "human.notify", "params": { "title": "err" } },
            { "id": "d", "type": "human.notify", "params": { "title": "other" } }
        ]),
        &["go.out -> gate.in", "gate.then -> sw.in", "gate.else -> low.in", "sw.warning -> w.in", "sw.error -> e.in", "sw.default -> d.in"],
    );
    let h = Harness::new();
    h.run(&f, &Capabilities::new(), go(json!({ "kind": "error", "n": 3 })));
    h.run(&f, &Capabilities::new(), go(json!({ "kind": "info", "n": 5 })));
    h.run(&f, &Capabilities::new(), go(json!({ "kind": "error", "n": 1 })));
    assert_eq!(h.notifier.titles(), ["err", "other", "low"]);
}

#[test]
fn for_each_runs_items_one_at_a_time_and_collects_results() {
    let f = flow(
        json!([
            { "id": "each", "type": "logic.for_each", "params": { "items": "msg.files" } },
            { "id": "up", "type": "data.compute", "params": { "expr": "upper(msg)" } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ join(msg, ',') }}" } }
        ]),
        &["go.out -> each.in", "each.body -> up.in", "up.out -> each.next", "each.done -> tell.in"],
    );
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({ "files": ["a.c", "b.c", "c.c"] })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    assert_eq!(h.notifier.titles(), ["A.C,B.C,C.C"]);
    assert_eq!(out.record.nodes["up"].runs, 3);
}

#[test]
fn for_each_refuses_more_than_max_items() {
    let f = flow(json!([{ "id": "each", "type": "logic.for_each", "params": { "items": "msg", "max_items": 2 } }]), &["go.out -> each.in"]);
    let out = Harness::new().run(&f, &Capabilities::new(), go(json!([1, 2, 3])));
    match out.status {
        Status::Failed { node, error } => {
            assert_eq!(node.as_deref(), Some("each"));
            assert!(error.contains("max_items"), "{error}");
        }
        s => panic!("{s:?}"),
    }
}

fn counter_loop(until: &str, max: u32, unchanged: u32, expr: &str) -> Flow {
    flow(
        json!([
            { "id": "again", "type": "logic.loop_until", "params": { "until": until, "max_iterations": max, "stop_when_unchanged": unchanged } },
            { "id": "inc", "type": "data.compute", "params": { "expr": expr, "target": "n" } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg.iterations }} {{ msg.stopped }} {{ msg.value.n }}" } }
        ]),
        &["go.out -> again.in", "again.body -> inc.in", "inc.out -> again.next", "again.done -> tell.in"],
    )
}

#[test]
fn loop_until_stops_when_its_condition_holds() {
    let h = Harness::new();
    h.run(&counter_loop("msg.n >= 3", 10, 0, "msg.n + 1"), &Capabilities::new(), go(json!({ "n": 0 })));
    assert_eq!(h.notifier.titles(), ["3 until 3"]);
}

#[test]
fn loop_until_is_bounded_by_its_max_and_the_flow_limit() {
    let h = Harness::new();
    h.run(&counter_loop("false", 5, 0, "msg.n + 1"), &Capabilities::new(), go(json!({ "n": 0 })));
    let mut capped = counter_loop("false", 50, 0, "msg.n + 1");
    capped.limits.max_iterations = 4;
    h.run(&capped, &Capabilities::new(), go(json!({ "n": 0 })));
    assert_eq!(h.notifier.titles(), ["5 max_iterations 5", "4 max_iterations 4"]);
}

#[test]
fn loop_until_detects_no_progress() {
    let h = Harness::new();
    // the body returns its input unchanged: stuck
    h.run(&counter_loop("false", 10, 2, "msg.n"), &Capabilities::new(), go(json!({ "n": 7 })));
    assert_eq!(h.notifier.titles(), ["2 no_progress 7"]);
}

#[test]
fn merge_all_joins_branches_and_any_passes_through() {
    let f = |mode: &str| {
        flow(
            json!([
                { "id": "a", "type": "data.compute", "params": { "expr": "msg.x * 10" } },
                { "id": "b", "type": "data.compute", "params": { "expr": "msg.x + 1" } },
                { "id": "join", "type": "logic.merge", "params": { "mode": mode } },
                { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg }}" } }
            ]),
            &["go.out -> a.in", "go.out -> b.in", "a.out -> join.in1", "b.out -> join.in2", "join.out -> tell.in"],
        )
    };
    let h = Harness::new();
    h.run(&f("all"), &Capabilities::new(), go(json!({ "x": 2 })));
    assert_eq!(h.notifier.titles(), ["{\"in1\":20.0,\"in2\":3.0}"]);
    let h = Harness::new();
    h.run(&f("any"), &Capabilities::new(), go(json!({ "x": 2 })));
    assert_eq!(h.notifier.titles(), ["20", "3"]);
}

#[test]
fn wait_and_rate_limit_use_the_clock() {
    let f = flow(json!([{ "id": "w", "type": "logic.wait", "params": { "ms": 5000 } }, { "id": "tell", "type": "human.notify", "params": { "title": "late" } }]), &["go.out -> w.in", "w.out -> tell.in"]);
    let h = Harness::new();
    let t0 = h.clock.now();
    h.run(&f, &Capabilities::new(), go(json!({})));
    assert!(h.clock.now() - t0 >= 5000);
    assert_eq!(h.notifier.titles(), ["late"]);

    let limited = |mode: &str| {
        flow(
            json!([
                { "id": "each", "type": "logic.for_each", "params": { "items": "msg" } },
                { "id": "rl", "type": "logic.rate_limit", "params": { "per_minute": 60, "mode": mode } },
                { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg }}" } }
            ]),
            &["go.out -> each.in", "each.body -> rl.in", "rl.out -> tell.in"],
        )
    };
    let h = Harness::new();
    let t0 = h.clock.now();
    h.run(&limited("delay"), &Capabilities::new(), go(json!([1, 2, 3])));
    assert_eq!(h.notifier.titles(), ["1", "2", "3"]);
    assert!(h.clock.now() - t0 >= 2000, "one per second");
    let h = Harness::new();
    h.run(&limited("drop"), &Capabilities::new(), go(json!([1, 2, 3])));
    assert_eq!(h.notifier.titles(), ["1"], "the rest arrive inside the window and are dropped");
}

#[test]
fn retry_backs_off_then_succeeds_or_gives_up() {
    let f = flow(
        json!([
            { "id": "r", "type": "logic.retry", "params": { "max_attempts": 3, "backoff_ms": 1000, "factor": 2.0 } },
            { "id": "flaky", "type": "tool.call", "params": { "tool": "flaky_tool" } },
            { "id": "ok", "type": "human.notify", "params": { "title": "ok {{ msg.attempt }}" } },
            { "id": "bad", "type": "human.notify", "params": { "title": "failed: {{ msg.error }}" } }
        ]),
        &["go.out -> r.in", "r.body -> flaky.in", "flaky.out -> r.next", "r.done -> ok.in", "r.failed -> bad.in"],
    );
    let run = |fail_times: u32| {
        let h = Harness::new();
        h.tools.add(ToolMeta { name: "flaky_tool".into(), group: "general".into(), safety: Safety::ReadOnly });
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        h.tools.respond("flaky_tool", move |_| {
            n2.set(n2.get() + 1);
            if n2.get() <= fail_times {
                Err(format!("boom {}", n2.get()))
            } else {
                Ok(json!({ "attempt": n2.get() }))
            }
        });
        let t0 = h.clock.now();
        let out = h.run(&f, &caps(&["tools.general"]), go(json!({})));
        (h.notifier.titles(), n.get(), h.clock.now() - t0, out.status)
    };
    let (titles, calls, waited, status) = run(2);
    assert_eq!((titles, calls), (vec!["ok 3".to_string()], 3));
    assert!(waited >= 3000, "1 s then 2 s of backoff, waited {waited}");
    assert!(matches!(status, Status::Done { .. }));
    let (titles, calls, _, status) = run(10);
    assert_eq!(calls, 3);
    assert_eq!(titles, ["failed: boom 3"]);
    assert!(matches!(status, Status::Done { .. }), "a handled failure is not a failed run");
}

#[test]
fn try_catches_errors_and_aborts_the_rest_of_its_body() {
    let f = flow(
        json!([
            { "id": "t", "type": "logic.try" },
            { "id": "boom", "type": "data.compute", "params": { "expr": "1 / 0" } },
            { "id": "after", "type": "human.notify", "params": { "title": "never" } },
            { "id": "c", "type": "human.notify", "params": { "title": "caught at {{ msg.node }}: {{ msg.error }}" } },
            { "id": "d", "type": "human.notify", "params": { "title": "done" } }
        ]),
        &["go.out -> t.in", "t.body -> boom.in", "boom.out -> after.in", "after.out -> t.next", "t.catch -> c.in", "t.done -> d.in"],
    );
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({})));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let t = h.notifier.titles();
    assert_eq!(t.len(), 1, "{t:?}");
    assert!(t[0].starts_with("caught at boom:") && t[0].contains("finite"), "{t:?}");
}

#[test]
fn an_unhandled_error_fails_the_run_at_that_node() {
    let f = flow(json!([{ "id": "boom", "type": "data.compute", "params": { "expr": "1 / 0" } }, { "id": "x", "type": "human.notify" }]), &["go.out -> boom.in", "boom.out -> x.in"]);
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({})));
    match out.status {
        Status::Failed { node, error } => {
            assert_eq!(node.as_deref(), Some("boom"));
            assert!(error.contains("finite"), "{error}");
        }
        s => panic!("{s:?}"),
    }
    assert!(h.notifier.all().is_empty());
}

// ---------------------------------------------------------------- capabilities

fn tool_flow(trigger: &str, tool: &str) -> Flow {
    Flow::from_value(json!({
        "schema_version": 1, "id": "f_caps", "name": "caps",
        "triggers": [{ "id": "go", "type": trigger, "params": if trigger == "trigger.schedule" { json!({ "cron": "0 2 * * *" }) } else { json!({}) } }],
        "nodes": [{ "id": "t", "type": "tool.call", "params": { "tool": tool, "args": { "path": "notes/x.md" } } }],
        "edges": [{ "from": "go.out", "to": "t.in" }]
    }))
    .unwrap()
}

fn failed_with(s: &Status, needle: &str) -> bool {
    matches!(s, Status::Failed { node: Some(n), error } if n == "t" && error.contains(needle))
}

#[test]
fn a_node_only_runs_tools_in_granted_groups() {
    let h = Harness::new();
    let out = h.run(&tool_flow("trigger.manual", "edit_file"), &caps(&["tools.files"]), go(json!({})));
    assert!(failed_with(&out.status, "tools.project_write"), "{:?}", out.status);
    assert!(h.tools.calls().is_empty(), "a refused tool is never called");
    let out = h.run(&tool_flow("trigger.manual", "edit_file"), &caps(&["tools.project_write"]), go(json!({})));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let calls = h.tools.calls();
    assert_eq!(calls.len(), 1);
    assert!(!calls[0].unattended, "a manual run is attended; the gateway still asks for approval");
    let out = h.run(&tool_flow("trigger.manual", "no_such_tool"), &caps(&["tools.general"]), go(json!({})));
    assert!(failed_with(&out.status, "unknown tool"), "{:?}", out.status);
}

#[test]
fn unattended_runs_never_actuate() {
    let h = Harness::new();
    let all = caps(&["triggers", "tools.hardware", "unattended.hardware"]);
    let opts = RunOptions::triggered("go", json!({})).with_run_id("run_u");
    let out = h.run(&tool_flow("trigger.schedule", "set_power_supply"), &all, opts);
    assert!(failed_with(&out.status, "never"), "{:?}", out.status);
    assert!(h.tools.calls().is_empty());
}

#[test]
fn unattended_state_changes_need_the_unattended_scope() {
    let h = Harness::new();
    let opts = || RunOptions::triggered("go", json!({})).with_run_id("run_u");
    let out = h.run(&tool_flow("trigger.schedule", "append_to_file"), &caps(&["triggers", "tools.project_write"]), opts());
    assert!(failed_with(&out.status, "unattended.project_write"), "{:?}", out.status);
    assert!(h.tools.calls().is_empty());
    let out = h.run(&tool_flow("trigger.schedule", "append_to_file"), &caps(&["triggers", "tools.project_write", "unattended.project_write"]), opts());
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    assert!(h.tools.calls()[0].unattended, "the runner is told the run is unattended (Session::unattended)");
    // read-only tools need only the group, even unattended
    let out = h.run(&tool_flow("trigger.schedule", "read_file_lines"), &caps(&["triggers", "tools.files"]), opts());
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
}

#[test]
fn ai_nodes_need_ai_capabilities() {
    let f = flow(json!([{ "id": "s", "type": "ai.sweep" }]), &["go.out -> s.in"]);
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({})));
    assert!(matches!(&out.status, Status::Failed { error, .. } if error.contains("ai.local")), "{:?}", out.status);
    let paid = flow(json!([{ "id": "c", "type": "ai.cleanup" }]), &["go.out -> c.in"]);
    let out = h.run(&paid, &caps(&["ai.local"]), go(json!({})));
    assert!(matches!(&out.status, Status::Failed { error, .. } if error.contains("ai.paid")), "{:?}", out.status);
    assert!(h.models.loop_requests().is_empty(), "nothing reached a model");
}

#[test]
fn loop_requests_carry_the_job_and_the_tool_policy() {
    let f = flow(
        json!([
            { "id": "fix", "type": "ai.loop", "params": { "recipe": "fix_build_error", "job": { "check": "{{ msg.check }}" } } },
            { "id": "sweep", "type": "ai.sweep", "params": { "checks": ["build"], "scope": ["src/**"], "look_for": "warnings" } }
        ]),
        &["go.out -> fix.in", "fix.out -> sweep.in"],
    );
    let h = Harness::new();
    h.models.on_loop(|req| {
        Ok(if req.recipe == "sweep" {
            LoopResult { ok: true, stop: "completed".into(), summary: "fixed a warning".into(), output: json!({ "found": true, "fixed": true, "leftovers": ["lib/a.h:3 unused"] }), usage: Usage { model_calls: 3, tokens: 900, ..Default::default() }, progress: true, changed_files: vec!["src/main.cpp".into()] }
        } else {
            LoopResult { ok: true, stop: "completed".into(), summary: "build passes".into(), output: json!({}), usage: Usage { model_calls: 2, tokens: 400, ..Default::default() }, progress: true, changed_files: vec![] }
        })
    });
    let granted = caps(&["ai.local", "tools.code", "tools.files", "tools.project_write"]);
    let out = h.run(&f, &granted, go(json!({ "check": "build" })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let reqs = h.models.loop_requests();
    assert_eq!(reqs.len(), 2);
    let (fix, ctx) = &reqs[0];
    assert_eq!(fix.recipe, "fix_build_error");
    assert_eq!(fix.job, json!({ "recipe": "fix_build_error", "check": "build" }), "mn_loop::Job's serde shape");
    assert_eq!(fix.tier, Tier::Local);
    assert!(ctx.policy.groups.contains("project_write") && !ctx.unattended);
    let (sweep, _) = &reqs[1];
    // mn_loop::Job::Sweep { scope, sweep, cleanup }
    assert_eq!(sweep.job["recipe"], json!("sweep"));
    assert_eq!(sweep.job["scope"]["paths"], json!(["src/**"]));
    assert_eq!(sweep.job["scope"]["checks"], json!(["build"]));
    assert_eq!(sweep.job["scope"]["finders"], json!(["warnings"]));
    assert_eq!(sweep.job["sweep"]["max_passes"], json!(1), "one small thing per round; the flow's loop repeats it");
    assert_eq!(sweep.job["cleanup"], Value::Null, "the paid stage is its own node, after an approval");
    // the sweep node flattens found/fixed/leftovers for the next node
    assert_eq!(out.record.outputs["sweep"]["found"], json!(true));
    assert_eq!(out.record.outputs["sweep"]["leftovers"], json!(["lib/a.h:3 unused"]));
    assert_eq!(out.record.usage.model_calls, 5);
    assert_eq!(out.record.usage.tokens, 1300);
}

#[test]
fn model_steps_render_their_contract() {
    let f = flow(
        json!([{ "id": "explain", "type": "ai.model", "params": { "role": "explainer", "objective": "Explain the first error", "inputs": { "log": "{{ msg.log }}" }, "output": "json", "schema": { "type": "object", "properties": { "cause": { "type": "string" } } } } }]),
        &["go.out -> explain.in"],
    );
    let h = Harness::new();
    h.models.on_step(|_| Ok(ModelResult { ok: true, text: "{\"cause\":\"missing ;\"}".into(), output: json!({ "cause": "missing ;" }), usage: Usage { model_calls: 1, tokens: 120, ..Default::default() }, problems: vec![] }));
    let out = h.run(&f, &caps(&["ai.local"]), go(json!({ "log": "main.cpp:3: error" })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let req = &h.models.step_requests()[0];
    assert_eq!(req.role, "explainer");
    assert_eq!(req.objective, "Explain the first error");
    assert_eq!(req.inputs["log"], "main.cpp:3: error");
    assert_eq!(req.output, "json");
    assert!(req.schema.is_some());
    assert_eq!(out.record.outputs["explain"]["output"], json!({ "cause": "missing ;" }));
    assert_eq!(out.record.nodes["explain"].tokens, 120, "token badge");
}

// ---------------------------------------------------------------- limits

#[test]
fn the_model_call_budget_is_hard() {
    let f = flow(
        json!([
            { "id": "again", "type": "logic.loop_until", "params": { "until": "false", "max_iterations": 10, "stop_when_unchanged": 0 } },
            { "id": "think", "type": "ai.model", "params": { "objective": "next idea" } }
        ]),
        &["go.out -> again.in", "again.body -> think.in", "think.out -> again.next"],
    );
    let mut f = f;
    f.limits.max_model_calls = 3;
    let h = Harness::new();
    let out = h.run(&f, &caps(&["ai.local"]), go(json!({})));
    assert!(matches!(out.status, Status::Stopped { reason: StopReason::MaxModelCalls, .. }), "{:?}", out.status);
    assert_eq!(h.models.step_requests().len(), 3);
    assert_eq!(h.models.step_requests()[2].budget.model_calls, 1, "the runner is told what is left");
}

#[test]
fn the_cost_cap_stops_paid_work() {
    let f = flow(
        json!([
            { "id": "again", "type": "logic.loop_until", "params": { "until": "false", "max_iterations": 10, "stop_when_unchanged": 0 } },
            { "id": "clean", "type": "ai.cleanup" }
        ]),
        &["go.out -> again.in", "again.body -> clean.in", "clean.out -> again.next"],
    );
    let mut f = f;
    f.limits.max_cost_usd = 0.5;
    let h = Harness::new();
    h.models.on_loop(|_| Ok(LoopResult { ok: true, stop: "completed".into(), summary: "cleaned".into(), output: json!({}), usage: Usage { model_calls: 1, tokens: 1000, cost_usd: 0.3, ..Default::default() }, progress: true, changed_files: vec![] }));
    let out = h.run(&f, &caps(&["ai.paid"]), go(json!({})));
    assert!(matches!(out.status, Status::Stopped { reason: StopReason::MaxCost, .. }), "{:?}", out.status);
    let reqs = h.models.loop_requests();
    assert_eq!(reqs.len(), 2);
    assert!((reqs[1].0.budget.cost_usd - 0.2).abs() < 1e-9, "{}", reqs[1].0.budget.cost_usd);
    assert_eq!(reqs[0].0.tier, Tier::Paid);
}

#[test]
fn paid_work_needs_a_budget() {
    let f = flow(json!([{ "id": "clean", "type": "ai.cleanup" }]), &["go.out -> clean.in"]);
    let h = Harness::new();
    let out = h.run(&f, &caps(&["ai.paid"]), go(json!({})));
    assert!(matches!(out.status, Status::Stopped { reason: StopReason::MaxCost, .. }), "max_cost_usd starts at 0: {:?}", out.status);
    assert!(h.models.loop_requests().is_empty());
}

#[test]
fn runtime_and_node_run_limits() {
    let mut f = flow(json!([{ "id": "w", "type": "logic.wait", "params": { "ms": 1_200_000 } }, { "id": "tell", "type": "human.notify" }]), &["go.out -> w.in", "w.out -> tell.in"]);
    f.limits.max_runtime_ms = 600_000;
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!({})));
    assert!(matches!(out.status, Status::Stopped { reason: StopReason::MaxRuntime, .. }), "{:?}", out.status);
    assert!(h.notifier.all().is_empty());

    let mut many = flow(
        json!([{ "id": "each", "type": "logic.for_each", "params": { "items": "msg", "max_items": 1000 } }, { "id": "x", "type": "data.compute", "params": { "expr": "msg" } }]),
        &["go.out -> each.in", "each.body -> x.in", "x.out -> each.next"],
    );
    many.limits.max_node_runs = 50;
    let out = Harness::new().run(&many, &Capabilities::new(), go(Value::Array((0..100).map(|i| json!(i)).collect())));
    assert!(matches!(out.status, Status::Stopped { reason: StopReason::MaxNodeRuns, .. }), "{:?}", out.status);
}

#[test]
fn stop_cancels_between_nodes() {
    let f = flow(
        json!([{ "id": "slow", "type": "tool.call", "params": { "tool": "read_file_lines" } }, { "id": "tell", "type": "human.notify" }]),
        &["go.out -> slow.in", "slow.out -> tell.in"],
    );
    let h = Harness::new();
    let mut ex = Executor::start(&f, &caps(&["tools.files"]), h.services(), go(json!({}))).unwrap();
    let flag = ex.cancel_flag();
    h.tools.respond("read_file_lines", move |_| {
        flag.store(true, Ordering::SeqCst); // the user presses Stop while the tool runs
        Ok(json!("lines"))
    });
    let st = ex.advance(Advance::Run);
    assert!(matches!(st, Status::Stopped { reason: StopReason::Cancelled, .. }), "{st:?}");
    assert!(h.notifier.all().is_empty());
}

#[test]
fn per_node_timeouts() {
    let f = flow(json!([{ "id": "slow", "type": "tool.call", "params": { "tool": "read_file_lines", "timeout_ms": 2000 } }]), &["go.out -> slow.in"]);
    let h = Harness::new();
    let clock = h.clock.clone();
    h.tools.respond("read_file_lines", move |_| {
        clock.advance(10_000);
        Ok(json!("late"))
    });
    let out = h.run(&f, &caps(&["tools.files"]), go(json!({})));
    assert!(matches!(&out.status, Status::Failed { error, .. } if error.contains("timed out after 2000 ms")), "{:?}", out.status);
    assert_eq!(h.tools.calls()[0].deadline_ms, 1_000_000 + 2000, "the runner gets the deadline");
}

// ---------------------------------------------------------------- humans

#[test]
fn approval_pauses_the_run_until_answered() {
    let f = flow(
        json!([
            { "id": "ask", "type": "human.approval", "params": { "title": "Spend {{ msg.usd }}?" } },
            { "id": "yes", "type": "human.notify", "params": { "title": "yes" } },
            { "id": "no", "type": "human.notify", "params": { "title": "no" } }
        ]),
        &["go.out -> ask.in", "ask.approved -> yes.in", "ask.denied -> no.in"],
    );
    let h = Harness::new();
    // nobody answers now (unattended overnight run): the run waits, persisted
    let out = h.run(&f, &Capabilities::new(), go(json!({ "usd": 0.5 })));
    let Status::Waiting { request } = &out.status else { panic!("{:?}", out.status) };
    assert_eq!(request.title, "Spend 0.5?");
    let saved = serde_json::to_string(&out.state).unwrap();
    // later, in the morning
    let state = serde_json::from_str(&saved).unwrap();
    let mut ex = Executor::resume(&f, &Capabilities::new(), h.services(), state).unwrap();
    ex.answer(HumanReply::Approved).unwrap();
    let st = ex.advance(Advance::Run);
    assert!(matches!(st, Status::Done { .. }), "{st:?}");
    assert_eq!(h.notifier.titles(), ["yes"]);
    // an approver that answers at once
    let h = Harness::new();
    h.approver.push(HumanReply::Denied);
    h.run(&f, &Capabilities::new(), go(json!({ "usd": 9 })));
    assert_eq!(h.notifier.titles(), ["no"]);
}

#[test]
fn ask_adds_the_answer_to_the_message() {
    let f = flow(
        json!([
            { "id": "q", "type": "human.ask", "params": { "question": "Which colour?", "choices": ["red", "blue"] } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg.answer }}" } }
        ]),
        &["go.out -> q.in", "q.answer -> tell.in"],
    );
    let h = Harness::new();
    h.approver.push(HumanReply::Answer(json!("blue")));
    h.run(&f, &Capabilities::new(), go(json!({})));
    assert_eq!(h.notifier.titles(), ["blue"]);
    assert_eq!(h.approver.requests()[0].choices, ["red", "blue"]);
}

// ---------------------------------------------------------------- code, sub-flows

#[test]
fn scripts_and_delegation_go_through_their_traits() {
    let f = flow(
        json!([
            { "id": "js", "type": "code.script", "params": { "language": "js", "code": "return input.n * 2" } },
            { "id": "hand", "type": "ai.delegate", "params": { "task": "review {{ msg }}", "to": "cloud" } }
        ]),
        &["go.out -> js.in", "js.out -> hand.in"],
    );
    let h = Harness::new();
    h.scripts.respond(|req| Ok(json!(req.input["n"].as_f64().unwrap() * 2.0)));
    h.delegate.respond(|req| Ok(json!({ "to": req.to, "task": req.task })));
    let out = h.run(&f, &caps(&["script", "delegate"]), go(json!({ "n": 21 })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    assert_eq!(out.record.outputs["hand"], json!({ "to": "cloud", "task": "review 42" }));
    let out = h.run(&f, &Capabilities::new(), go(json!({ "n": 1 })));
    assert!(matches!(&out.status, Status::Failed { error, .. } if error.contains("script")), "{:?}", out.status);
}

#[test]
fn sub_flows_run_inline() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f_sub", "name": "sub",
        "triggers": [{ "id": "go", "type": "trigger.manual" }],
        "nodes": [{ "id": "call", "type": "flow.subflow", "params": { "subflow": "double" } }, { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg }}" } }],
        "edges": [{ "from": "go.out", "to": "call.in" }, { "from": "call.out", "to": "tell.in" }],
        "subflows": [{ "id": "double", "name": "Double", "nodes": [
            { "id": "input", "type": "flow.input" }, { "id": "twice", "type": "data.compute", "params": { "expr": "msg * 2" } }, { "id": "output", "type": "flow.output" }
        ], "edges": [{ "from": "input.out", "to": "twice.in" }, { "from": "twice.out", "to": "output.in" }] }]
    }))
    .unwrap();
    let h = Harness::new();
    let out = h.run(&f, &Capabilities::new(), go(json!(21)));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    assert_eq!(h.notifier.titles(), ["42"]);
}

#[test]
fn disabled_nodes_pass_messages_through() {
    let f = flow(
        json!([{ "id": "boom", "type": "data.compute", "params": { "expr": "1 / 0" }, "disabled": true }, { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg.v }}" } }]),
        &["go.out -> boom.in", "boom.out -> tell.in"],
    );
    let h = Harness::new();
    h.run(&f, &Capabilities::new(), go(json!({ "v": "kept" })));
    assert_eq!(h.notifier.titles(), ["kept"]);
}

#[test]
fn logic_stop_ends_the_run_with_its_message() {
    let f = flow(
        json!([
            { "id": "gate", "type": "logic.if", "params": { "condition": "len(msg.todo) == 0" } },
            { "id": "stop", "type": "logic.stop", "params": { "message": "nothing to fix" } },
            { "id": "tell", "type": "human.notify" }
        ]),
        &["go.out -> gate.in", "gate.then -> stop.in", "gate.else -> tell.in"],
    );
    let out = Harness::new().run(&f, &Capabilities::new(), go(json!({ "todo": [] })));
    assert!(matches!(&out.status, Status::Done { summary } if summary == "nothing to fix"), "{:?}", out.status);
}

#[test]
fn route_sends_hard_asks_to_the_paid_tier_without_a_model() {
    let f = flow(
        json!([
            { "id": "route", "type": "ai.route", "params": { "text": "{{ msg.ask }}" } },
            { "id": "cheap", "type": "human.notify", "params": { "title": "local {{ msg.route.difficulty }}" } },
            { "id": "dear", "type": "human.notify", "params": { "title": "escalate {{ msg.route.difficulty }}" } }
        ]),
        &["go.out -> route.in", "route.local -> cheap.in", "route.escalate -> dear.in"],
    );
    let h = Harness::new();
    h.run(&f, &Capabilities::new(), go(json!({ "ask": "hi there" })));
    h.run(&f, &Capabilities::new(), go(json!({ "ask": "refactor src/main.cpp into a state machine and explain the tradeoffs" })));
    assert_eq!(h.notifier.titles(), ["local easy", "escalate hard"]);
    assert!(h.models.step_requests().is_empty());
}

#[test]
fn runs_are_deterministic() {
    let f = counter_loop("msg.n >= 4", 10, 0, "msg.n + 1");
    let a = Harness::new().run(&f, &Capabilities::new(), go(json!({ "n": 0 })));
    let b = Harness::new().run(&f, &Capabilities::new(), go(json!({ "n": 0 })));
    assert_eq!(serde_json::to_string(&a.record).unwrap(), serde_json::to_string(&b.record).unwrap());
    assert_eq!(a.events, b.events);
}

#[test]
fn templates_can_read_vars_trigger_and_earlier_nodes() {
    let f = flow(
        json!([
            { "id": "first", "type": "data.compute", "params": { "expr": "msg.a * 2" } },
            { "id": "remember", "type": "data.set", "params": { "vars": { "seen": "{{ msg }}" } } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ vars.seen }} {{ trigger.a }} {{ nodes.first }} {{ run.unattended }}" } }
        ]),
        &["go.out -> first.in", "first.out -> remember.in", "remember.out -> tell.in"],
    );
    let h = Harness::new();
    h.run(&f, &Capabilities::new(), go(json!({ "a": 4 })));
    assert_eq!(h.notifier.titles(), ["8 4 8 false"]);
}

#[test]
fn cleanup_hands_the_leftovers_to_the_paid_tier_as_findings() {
    let mut f = flow(json!([{ "id": "clean", "type": "ai.cleanup", "params": { "checks": ["build", "test"] } }]), &["go.out -> clean.in"]);
    f.limits.max_cost_usd = 1.0;
    let h = Harness::new();
    let out = h.run(&f, &caps(&["ai.paid"]), go(json!({ "leftovers": ["lib/a.h:3: unused variable `x`", { "path": "src/b.cpp", "line": 9, "rule": "shadow", "message": "shadowed name" }, "no location here"] })));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let (req, _) = &h.models.loop_requests()[0];
    assert_eq!(req.recipe, "cleanup");
    assert_eq!(req.tier, Tier::Paid);
    assert_eq!(req.job["recipe"], json!("sweep"), "an mn_loop sweep job, run on the paid tier");
    assert_eq!(req.job["scope"]["finders"], json!(["findings"]));
    assert_eq!(req.job["scope"]["checks"], json!(["build", "test"]));
    let findings = req.job["scope"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3);
    assert_eq!(findings[0], json!({ "path": "lib/a.h", "line": 3, "rule": "leftover", "message": "unused variable `x`" }));
    assert_eq!(findings[1]["rule"], json!("shadow"));
    assert_eq!(findings[2], json!({ "path": "", "line": 0, "rule": "leftover", "message": "no location here" }));
    assert!(req.budget.cost_usd > 0.0 && req.budget.cost_usd <= 0.5, "capped by the node's per-call limit");
}
