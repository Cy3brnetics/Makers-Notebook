//! Contract with mn-loop: every `LoopRequest.job` the executor sends is an
//! `mn_loop::Job` (so the app can `serde_json::from_value` it). Opt-in, so a
//! half-edited mn-loop never breaks the default test run:
//! `cargo test -p mn-flow --features mn-loop-contract`.
#![cfg(feature = "mn-loop-contract")]

use mn_flow::exec::{RunOptions, Status};
use mn_flow::testing::Harness;
use mn_flow::{Capabilities, Capability, Flow};
use serde_json::{json, Value};

fn caps() -> Capabilities {
    ["ai.local", "ai.paid", "tools.code", "tools.files", "tools.project_write", "tools.web", "tools.cad", "tools.plans"].iter().map(|s| Capability::parse(s).unwrap()).collect()
}

fn job_of(node: Value, payload: Value) -> (String, Value) {
    let mut f = Flow::from_value(json!({
        "schema_version": 1, "id": "f_contract", "name": "contract",
        "triggers": [{ "id": "go", "type": "trigger.manual" }],
        "nodes": [node],
        "edges": [{ "from": "go.out", "to": "step.in" }]
    }))
    .unwrap();
    f.limits.max_cost_usd = 1.0;
    let h = Harness::new();
    let out = h.run(&f, &caps(), RunOptions::manual("go").with_payload(payload).with_run_id("r"));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    let (req, _) = h.models.loop_requests().into_iter().next().expect("a loop request");
    (req.recipe, req.job)
}

#[test]
fn every_loop_job_is_an_mn_loop_job() {
    let cases = vec![
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "answer", "job": { "question": "{{ msg.q }}" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "fix_build_error", "job": { "check": "build" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "implement_small_feature", "job": { "request": "add a blink", "files": ["src/main.cpp"] } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "answer_from_project", "job": { "question": "{{ msg.q }}" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "cad_change", "job": { "path": "case.scad", "request": "1 mm wider" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "research_web", "job": { "question": "{{ msg.q }}" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "write_note", "job": { "topic": "servo" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "plan_project", "job": { "goal": "{{ msg.q }}" } } }),
        json!({ "id": "step", "type": "ai.loop", "params": { "recipe": "sweep", "job": { "scope": { "paths": ["src/**"], "checks": ["build"] }, "sweep": { "stale_passes": 2, "max_passes": 4, "window": 10 } } } }),
        json!({ "id": "step", "type": "ai.sweep", "params": { "scope": ["src/**"], "checks": ["build"], "look_for": "todos", "local_only": ["secrets/**"] } }),
        json!({ "id": "step", "type": "ai.cleanup", "params": { "checks": ["build"] } }),
    ];
    for node in cases {
        let (recipe, job) = job_of(node.clone(), json!({ "q": "why?", "leftovers": ["src/a.c:3: unused", { "path": "b.c", "line": 1, "rule": "todo", "message": "x" }] }));
        let parsed: mn_loop::Job = serde_json::from_value(job.clone()).unwrap_or_else(|e| panic!("{recipe}: {e}\n{job}"));
        if recipe == "sweep" || recipe == "cleanup" {
            assert!(matches!(parsed, mn_loop::Job::Sweep { .. }), "{recipe}");
        }
    }
}
