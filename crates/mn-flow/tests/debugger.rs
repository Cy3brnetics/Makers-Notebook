//! Acceptance: the flow debugger — wire peeking, latency/token badges,
//! breakpoints, step/continue, the event stream, run history and replay.

use mn_flow::exec::{Advance, Executor, FlowEvent, RunOptions, Status, StopReason};
use mn_flow::store;
use mn_flow::testing::Harness;
use mn_flow::{Capabilities, Capability, Flow};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

fn edges(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|s| s.split_once("->").unwrap()).map(|(a, b)| json!({ "from": a.trim(), "to": b.trim() })).collect())
}

fn flow(nodes: Value, e: &[&str]) -> Flow {
    Flow::from_value(json!({ "schema_version": 1, "id": "f_dbg", "name": "debug me", "triggers": [{ "id": "go", "type": "trigger.manual" }], "nodes": nodes, "edges": edges(e) })).unwrap()
}

fn go(payload: Value) -> RunOptions {
    RunOptions::manual("go").with_payload(payload).with_run_id("run_1")
}

fn caps(list: &[&str]) -> Capabilities {
    list.iter().map(|s| Capability::parse(s).unwrap()).collect()
}

#[test]
fn wires_keep_the_last_values_truncated() {
    let f = flow(
        json!([{ "id": "each", "type": "logic.for_each", "params": { "items": "msg" } }, { "id": "up", "type": "data.compute", "params": { "expr": "msg + 1" } }]),
        &["go.out -> each.in", "each.body -> up.in", "up.out -> each.next"],
    );
    let out = Harness::new().run(&f, &Capabilities::new(), go(Value::Array((1..=10).map(|i| json!(i)).collect())).with_samples_per_edge(5));
    let s = &out.record.edges["each.body->up.in"];
    assert_eq!(s.len(), 5, "last N per edge");
    assert_eq!(s.iter().map(|x| x.value.clone()).collect::<Vec<_>>(), vec![json!(6), json!(7), json!(8), json!(9), json!(10)]);

    let big = flow(json!([{ "id": "x", "type": "data.compute", "params": { "expr": "msg" } }]), &["go.out -> x.in"]);
    let out = Harness::new().run(&big, &Capabilities::new(), go(json!({ "log": "e".repeat(10_000), "list": (0..500).collect::<Vec<i32>>() })));
    let s = &out.record.edges["go.out->x.in"][0];
    assert!(s.truncated);
    assert!(s.value.to_string().len() < 4_000, "{}", s.value.to_string().len());
    assert!(out.record.outputs["x"]["log"].as_str().unwrap().len() < 3_000, "recorded outputs are cut too");
}

#[test]
fn nodes_get_latency_and_token_badges() {
    let f = flow(
        json!([{ "id": "read", "type": "tool.call", "params": { "tool": "read_file_lines" } }, { "id": "think", "type": "ai.model", "params": { "objective": "summarise" } }]),
        &["go.out -> read.in", "read.out -> think.in"],
    );
    let h = Harness::new();
    let clock = h.clock.clone();
    h.tools.respond("read_file_lines", move |_| {
        clock.advance(120);
        Ok(json!("text"))
    });
    let out = h.run(&f, &caps(&["tools.files", "ai.local"]), go(json!({})));
    assert_eq!(out.record.nodes["read"].last_ms, 120);
    assert_eq!(out.record.nodes["read"].total_ms, 120);
    assert_eq!(out.record.nodes["think"].tokens, 100, "default fake step reports 100 tokens");
    assert_eq!(out.record.nodes["think"].model_calls, 1);
    let badge = out.record.nodes["read"].badge();
    assert_eq!(badge, "120 ms");
    assert_eq!(out.record.nodes["think"].badge(), "0 ms · 100 tok");
}

#[test]
fn breakpoints_pause_before_a_node_and_step_runs_one() {
    let f = flow(
        json!([
            { "id": "a", "type": "data.compute", "params": { "expr": "1" } },
            { "id": "b", "type": "data.compute", "params": { "expr": "2" } },
            { "id": "tell", "type": "human.notify", "params": { "title": "end" } }
        ]),
        &["go.out -> a.in", "a.out -> b.in", "b.out -> tell.in"],
    );
    let h = Harness::new();
    let started = Rc::new(RefCell::new(Vec::<String>::new()));
    let s2 = started.clone();
    let mut ex = Executor::start(&f, &Capabilities::new(), h.services(), go(json!({})).with_breakpoints(["b"])).unwrap();
    ex.on_event(Box::new(move |e| {
        if let FlowEvent::NodeStarted { node, .. } = e {
            s2.borrow_mut().push(node.clone());
        }
    }));
    let st = ex.advance(Advance::Run);
    assert!(matches!(&st, Status::Paused { node } if node == "b"), "{st:?}");
    assert_eq!(*started.borrow(), ["go", "a"], "b has not run yet");
    let st = ex.advance(Advance::Step);
    assert!(matches!(st, Status::Running), "{st:?}");
    assert_eq!(*started.borrow(), ["go", "a", "b"], "step runs exactly one node");
    ex.set_breakpoints(BTreeSet::new());
    let st = ex.advance(Advance::Run);
    assert!(matches!(st, Status::Done { .. }), "{st:?}");
    assert_eq!(h.notifier.titles(), ["end"]);
}

#[test]
fn the_event_stream_drives_wire_pulses() {
    let f = flow(json!([{ "id": "a", "type": "data.compute", "params": { "expr": "msg + 1" } }]), &["go.out -> a.in"]);
    let out = Harness::new().run(&f, &Capabilities::new(), go(json!(1)));
    let kinds: Vec<&str> = out
        .events
        .iter()
        .map(|e| match e {
            FlowEvent::Started { .. } => "started",
            FlowEvent::Edge { .. } => "edge",
            FlowEvent::NodeStarted { .. } => "node_started",
            FlowEvent::NodeFinished { .. } => "node_finished",
            FlowEvent::Finished { .. } => "finished",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["started", "node_started", "node_finished", "edge", "node_started", "node_finished", "finished"]);
    let FlowEvent::Edge { edge, sample } = &out.events[3] else { panic!() };
    assert_eq!(edge, "go.out->a.in");
    assert_eq!(sample.value, json!(1));
    // events serialise for the UI channel
    let v = serde_json::to_value(&out.events[3]).unwrap();
    assert_eq!(v["kind"], json!("edge"));
}

#[test]
fn run_history_is_stored_and_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let f = flow(json!([{ "id": "a", "type": "data.compute", "params": { "expr": "msg" } }]), &["go.out -> a.in"]);
    let h = Harness::new();
    for i in 0..4 {
        let out = h.run(&f, &Capabilities::new(), RunOptions::manual("go").with_payload(json!(i)).with_run_id(&format!("run_{i}")));
        store::save_run(dir.path(), &out.record).unwrap();
        h.clock.advance(1000);
    }
    let p = store::run_path(dir.path(), &f.id, "run_2");
    assert!(p.ends_with(".maker/flows/runs/f_dbg/run_2.json"), "{}", p.display());
    let list = store::list_runs(dir.path(), &f.id).unwrap();
    assert_eq!(list.iter().map(|r| r.run_id.as_str()).collect::<Vec<_>>(), ["run_3", "run_2", "run_1", "run_0"], "newest first");
    assert!(list[0].status.starts_with("done"), "{}", list[0].status);
    let rec = store::load_run(dir.path(), &f.id, "run_1").unwrap();
    assert_eq!(rec.payload, json!(1));
    assert_eq!(store::prune_runs(dir.path(), &f.id, 2).unwrap(), 2);
    assert_eq!(store::list_runs(dir.path(), &f.id).unwrap().len(), 2);
    assert!(store::load_run(dir.path(), &f.id, "../../etc/passwd").is_err(), "ids are checked");
}

#[test]
fn replay_answers_effects_from_the_record() {
    let f = flow(
        json!([
            { "id": "read", "type": "tool.call", "params": { "tool": "read_file_lines" } },
            { "id": "think", "type": "ai.model", "params": { "objective": "summarise {{ msg }}" } },
            { "id": "tell", "type": "human.notify", "params": { "title": "{{ msg.text }}" } }
        ]),
        &["go.out -> read.in", "read.out -> think.in", "think.out -> tell.in"],
    );
    let granted = caps(&["tools.files", "ai.local"]);
    let live = Harness::new();
    live.tools.respond("read_file_lines", |_| Ok(json!("int main")));
    let first = live.run(&f, &granted, go(json!({})));
    assert!(matches!(first.status, Status::Done { .. }));
    assert_eq!(first.record.journal.len(), 2, "one tool call and one model call were recorded");

    // Replay: same inputs, effects answered from the journal; nothing real runs.
    let quiet = Harness::new();
    let replay = quiet.run(&f, &granted, RunOptions::replay(&first.record).with_run_id("run_r"));
    assert!(matches!(replay.status, Status::Done { .. }), "{:?}", replay.status);
    assert!(quiet.tools.calls().is_empty() && quiet.models.step_requests().is_empty());
    assert_eq!(replay.record.outputs, first.record.outputs);
    assert_eq!(replay.record.replay_of.as_deref(), Some("run_1"));
    assert!(!replay.record.unattended);

    // A changed flow no longer matches the record.
    let mut changed = f.clone();
    changed.nodes.iter_mut().find(|n| n.id == "read").unwrap().params.insert("tool".into(), json!("search_project"));
    let r = Harness::new().run(&changed, &caps(&["tools.files", "ai.local"]), RunOptions::replay(&first.record));
    assert!(matches!(r.status, Status::Stopped { reason: StopReason::Diverged, .. }), "{:?}", r.status);
}

#[test]
fn rerun_uses_the_recorded_trigger_payload() {
    let f = flow(json!([{ "id": "a", "type": "data.compute", "params": { "expr": "msg.n * 3" } }]), &["go.out -> a.in"]);
    let h = Harness::new();
    let first = h.run(&f, &Capabilities::new(), go(json!({ "n": 5 })));
    let again = h.run(&f, &Capabilities::new(), RunOptions::rerun(&first.record).with_run_id("run_2"));
    assert_eq!(again.record.outputs["a"], json!(15.0));
    assert_eq!(again.record.payload, json!({ "n": 5 }));
}

#[test]
fn pause_stops_before_the_next_node() {
    let f = flow(
        json!([{ "id": "read", "type": "tool.call", "params": { "tool": "read_file_lines" } }, { "id": "tell", "type": "human.notify", "params": { "title": "end" } }]),
        &["go.out -> read.in", "read.out -> tell.in"],
    );
    let h = Harness::new();
    let mut ex = Executor::start(&f, &caps(&["tools.files"]), h.services(), go(json!({}))).unwrap();
    let flag = ex.pause_flag();
    h.tools.respond("read_file_lines", move |_| {
        flag.store(true, std::sync::atomic::Ordering::SeqCst); // the user presses Pause
        Ok(json!("x"))
    });
    let st = ex.advance(Advance::Run);
    assert!(matches!(&st, Status::Paused { node } if node == "tell"), "{st:?}");
    assert!(h.notifier.all().is_empty());
    assert!(matches!(ex.advance(Advance::Run), Status::Done { .. }));
    assert_eq!(h.notifier.titles(), ["end"]);
}
