//! Acceptance: the flow file format (`flows/<name>.flow.json`).

use mn_flow::{Capability, Edge, Flow, PortRef, FLOW_SCHEMA_VERSION};
use serde_json::json;

fn sample() -> Flow {
    Flow::from_value(json!({
        "schema_version": 1,
        "id": "f_test",
        "name": "Sample",
        "triggers": [
            { "id": "start", "type": "trigger.manual", "position": [0, 0] }
        ],
        "nodes": [
            { "id": "zeta", "type": "human.notify", "params": { "title": "done" }, "position": [400.4, 80] },
            { "id": "alpha", "type": "data.set", "params": { "fields": { "b": "2", "a": "1" } }, "position": [200, 80] }
        ],
        "edges": [
            { "from": "alpha.out", "to": "zeta.in" },
            { "from": "start.out", "to": "alpha.in" }
        ]
    }))
    .unwrap()
}

#[test]
fn new_flow_is_versioned_and_starts_with_no_capabilities() {
    let f = Flow::new("My flow");
    assert_eq!(f.schema_version, FLOW_SCHEMA_VERSION);
    assert!(f.capabilities.is_empty(), "new flows start with zero capabilities");
    assert!(!f.id.is_empty());
    assert_ne!(Flow::new("My flow").id, f.id, "every flow gets its own id");
    assert!(f.limits.max_cost_usd == 0.0, "no paid spend until the user sets a budget");
    assert!(f.limits.max_iterations > 0 && f.limits.max_runtime_ms > 0 && f.limits.max_model_calls > 0);
}

#[test]
fn json_round_trips_with_stable_ordering() {
    let f = sample();
    // normalised on load: nodes sorted by id, edges sorted
    assert_eq!(f.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["alpha", "zeta"]);
    assert_eq!(f.edges[0], Edge::parse("alpha.out", "zeta.in").unwrap());
    let text = f.to_json();
    let back = Flow::from_json(&text).unwrap();
    assert_eq!(back, f);
    assert_eq!(back.to_json(), text, "saving twice gives the same bytes");
    // the same flow built in a different order saves to the same bytes
    let mut shuffled = f.clone();
    shuffled.nodes.reverse();
    shuffled.edges.reverse();
    assert_eq!(shuffled.to_json(), text);
}

#[test]
fn json_is_human_diffable() {
    let text = sample().to_json();
    assert!(text.starts_with("{\n  \"schema_version\": 1,\n  \"id\": \"f_test\",\n  \"name\": \"Sample\""), "{text}");
    // one line per edge, written as node.port
    assert!(text.contains("\n    { \"from\": \"alpha.out\", \"to\": \"zeta.in\" },\n"), "{text}");
    // short nodes stay on one line, positions are whole numbers
    assert!(text.contains("{ \"id\": \"zeta\", \"type\": \"human.notify\", \"params\": { \"title\": \"done\" }, \"position\": [400, 80] }"), "{text}");
    // params keep sorted keys
    assert!(text.contains("{ \"a\": \"1\", \"b\": \"2\" }"), "{text}");
    assert!(text.ends_with("}\n"));
}

#[test]
fn edges_are_node_dot_port() {
    let e = Edge::parse("sweep.done", "notify.in").unwrap();
    assert_eq!(e.from, PortRef { node: "sweep".into(), port: "done".into() });
    assert_eq!(serde_json::to_value(&e).unwrap(), json!({ "from": "sweep.done", "to": "notify.in" }));
    assert!(Edge::parse("nodot", "x.in").is_err());
    assert!(Edge::parse("Bad-Id.out", "x.in").is_err());
}

#[test]
fn newer_schema_versions_are_refused() {
    let mut v = serde_json::to_value(sample()).unwrap();
    v["schema_version"] = json!(FLOW_SCHEMA_VERSION + 1);
    let e = Flow::from_value(v).unwrap_err();
    assert!(e.contains("newer"), "{e}");
}

#[test]
fn capabilities_are_sorted_strings() {
    let mut f = sample();
    f.capabilities.insert(Capability::parse("tools.files").unwrap());
    f.capabilities.insert(Capability::parse("ai.local").unwrap());
    f.capabilities.insert(Capability::parse("unattended.project_write").unwrap());
    let v = serde_json::to_value(&f).unwrap();
    let caps: Vec<String> = serde_json::from_value(v["capabilities"].clone()).unwrap();
    let mut sorted = caps.clone();
    sorted.sort();
    assert_eq!(caps, sorted, "stable, alphabetical");
    assert_eq!(caps, ["ai.local", "tools.files", "unattended.project_write"]);
    assert!(Capability::parse("tools.").is_err());
    assert!(Capability::parse("root").is_err());
    assert!(Capability::parse("unattended.Files").is_err());
}

#[test]
fn fingerprint_tracks_behaviour_not_layout() {
    let f = sample();
    let mut moved = f.clone();
    moved.nodes[0].position = [999.0, 999.0];
    moved.description = "notes".into();
    assert_eq!(f.fingerprint(), moved.fingerprint(), "moving a node or editing the description is not a behaviour change");
    let mut changed = f.clone();
    changed.nodes[1].params.insert("title".into(), json!("other"));
    assert_ne!(f.fingerprint(), changed.fingerprint());
    let mut granted = f.clone();
    granted.capabilities.insert(Capability::AiLocal);
    assert_eq!(f.fingerprint(), granted.fingerprint(), "grants are not part of the behaviour fingerprint");
}

#[test]
fn ids_are_shared_between_triggers_and_nodes() {
    let f = sample();
    assert!(f.find("start").is_some());
    assert!(f.find("alpha").is_some());
    assert!(f.find("nope").is_none());
    assert!(f.is_trigger("start") && !f.is_trigger("alpha"));
}
