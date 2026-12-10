//! Acceptance: the hard-coded node catalog.

use mn_flow::catalog::{self, BlockShape, Category, ParamKind, PortType};
use mn_flow::{caps, testing::standard_tools, Capability, Flow};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const REQUIRED: &[(&str, Category)] = &[
    // triggers
    ("trigger.manual", Category::Trigger),
    ("trigger.file", Category::Trigger),
    ("trigger.build", Category::Trigger),
    ("trigger.check", Category::Trigger),
    ("trigger.schedule", Category::Trigger),
    ("trigger.webhook", Category::Trigger),
    ("trigger.serial", Category::Trigger),
    ("trigger.plan_step", Category::Trigger),
    ("trigger.assistant", Category::Trigger),
    ("trigger.event", Category::Trigger),
    // AI
    ("ai.model", Category::Ai),
    ("ai.loop", Category::Ai),
    ("ai.sweep", Category::Ai),
    ("ai.cleanup", Category::Ai),
    ("ai.delegate", Category::Ai),
    ("ai.route", Category::Ai),
    // tools
    ("tool.call", Category::Tool),
    // logic
    ("logic.if", Category::Logic),
    ("logic.switch", Category::Logic),
    ("logic.for_each", Category::Logic),
    ("logic.loop_until", Category::Logic),
    ("logic.wait", Category::Logic),
    ("logic.merge", Category::Logic),
    ("logic.rate_limit", Category::Logic),
    ("logic.retry", Category::Logic),
    ("logic.try", Category::Logic),
    ("logic.stop", Category::Logic),
    // data
    ("data.set", Category::Data),
    ("data.template", Category::Data),
    ("data.pick", Category::Data),
    ("data.regex", Category::Data),
    ("data.compute", Category::Data),
    // human
    ("human.approval", Category::Human),
    ("human.ask", Category::Human),
    ("human.notify", Category::Human),
    // code
    ("code.script", Category::Code),
    ("flow.subflow", Category::Code),
];

#[test]
fn catalog_has_every_required_node_type() {
    for (ty, cat) in REQUIRED {
        let s = catalog::spec(ty).unwrap_or_else(|| panic!("missing node type {ty}"));
        assert_eq!(s.category, *cat, "{ty}");
        assert!(!s.title.is_empty() && !s.about.is_empty(), "{ty} needs a title and an about line");
    }
    assert!(catalog::spec("logic.nope").is_none());
}

#[test]
fn specs_are_well_formed() {
    let mut seen = BTreeSet::new();
    for s in catalog::catalog() {
        assert!(seen.insert(s.ty), "duplicate {}", s.ty);
        let mut ports = BTreeSet::new();
        for p in s.inputs.iter().chain(&s.outputs) {
            assert!(ports.insert((p.name, s.inputs.iter().any(|i| i.name == p.name))), "{}: duplicate port {}", s.ty, p.name);
        }
        let mut params = BTreeSet::new();
        for p in &s.params {
            assert!(params.insert(p.name), "{}: duplicate param {}", s.ty, p.name);
            // the default is valid for the kind
            assert!(catalog::check_param(p, &p.default).is_ok(), "{}.{} default {} does not fit {:?}", s.ty, p.name, p.default, p.kind);
            if p.kind == ParamKind::Enum {
                assert!(!p.options.is_empty(), "{}.{}: enum without options", s.ty, p.name);
            }
        }
        if s.category == Category::Trigger {
            assert!(s.inputs.is_empty(), "{} is a trigger: no inputs", s.ty);
            assert_eq!(s.outputs.len(), 1, "{}", s.ty);
            assert_eq!(s.outputs[0].ty, PortType::Event);
            assert_eq!(s.block, BlockShape::Hat);
            assert!(s.sample.is_object(), "{}: triggers carry a sample payload for test runs", s.ty);
        }
        if s.container {
            assert!(s.inputs.iter().any(|p| p.loop_back), "{}: a container needs a loop-back input", s.ty);
            assert!(s.outputs.iter().any(|p| p.name == "body"), "{}: a container needs a body output", s.ty);
            assert_eq!(s.block, BlockShape::C, "{}", s.ty);
        }
    }
    assert_eq!(catalog::spec("logic.if").unwrap().block, BlockShape::IfElse);
    assert_eq!(catalog::spec("logic.stop").unwrap().block, BlockShape::Cap);
    assert!(catalog::spec("logic.stop").unwrap().outputs.is_empty());
}

#[test]
fn param_checks_catch_wrong_types() {
    let s = catalog::spec("logic.loop_until").unwrap();
    let max = s.param("max_iterations").unwrap();
    assert!(catalog::check_param(max, &json!(5)).is_ok());
    assert!(catalog::check_param(max, &json!("five")).is_err());
    assert!(catalog::check_param(max, &json!(0)).is_err(), "below the minimum");
    let tier = catalog::spec("ai.model").unwrap().param("tier").unwrap();
    let e = catalog::check_param(tier, &json!("locl")).unwrap_err();
    assert!(e.contains("did you mean local"), "{e}");
    let e = catalog::check_param(tier, &json!("cloud")).unwrap_err();
    assert!(e.contains("local") && e.contains("paid"), "lists the valid values: {e}");
}

#[test]
fn switch_outputs_come_from_its_cases() {
    let s = catalog::spec("logic.switch").unwrap();
    let n: mn_flow::Node = serde_json::from_value(json!({ "id": "sw", "type": "logic.switch", "params": { "value": "msg.kind", "cases": ["warning", "error"] } })).unwrap();
    assert_eq!(s.output_ports(&n), ["warning", "error", "default"]);
}

#[test]
fn capability_needs_follow_node_params() {
    let tools = standard_tools();
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "needs",
        "triggers": [
            { "id": "on_save", "type": "trigger.file", "params": { "glob": "src/**" } },
            { "id": "hook", "type": "trigger.webhook" }
        ],
        "nodes": [
            { "id": "check", "type": "tool.call", "params": { "tool": "run_check", "args": { "id": "build" } } },
            { "id": "edit", "type": "tool.call", "params": { "tool": "edit_file" } },
            { "id": "think", "type": "ai.model", "params": { "objective": "explain", "tier": "local" } },
            { "id": "big", "type": "ai.model", "params": { "objective": "explain", "tier": "paid" } },
            { "id": "clean", "type": "ai.cleanup" },
            { "id": "js", "type": "code.script", "params": { "code": "return 1" } },
            { "id": "send", "type": "ai.delegate", "params": { "task": "x" } },
            { "id": "route", "type": "ai.route" }
        ]
    }))
    .unwrap();
    let needs: BTreeSet<String> = caps::needs(&f, &tools).into_iter().map(|n| n.capability.to_string()).collect();
    let want: BTreeSet<String> = [
        "triggers",
        "webhook",
        "tools.code",
        "tools.project_write",
        // the paid cleanup recipe reads and edits project files and runs checks
        "tools.files",
        "ai.local",
        "ai.paid",
        "script",
        "delegate",
        // triggered flows calling state-changing tools need the unattended scope too
        "unattended.code",
        "unattended.project_write",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(needs, want);
    // the deterministic router needs nothing
    let route_only = Flow::from_value(json!({ "schema_version": 1, "id": "g", "name": "r", "nodes": [{ "id": "route", "type": "ai.route" }] })).unwrap();
    assert!(caps::needs(&route_only, &tools).is_empty());
    let _ = Capability::Triggers;
}

#[test]
fn recipes_cover_mn_loop_plus_sweep_and_cleanup() {
    let names: Vec<&str> = catalog::recipes().iter().map(|r| r.name).collect();
    for want in ["answer", "fix_build_error", "implement_small_feature", "answer_from_project", "cad_change", "research_web", "write_note", "plan_project", "sweep", "cleanup"] {
        assert!(names.contains(&want), "missing recipe {want}");
    }
    let cleanup = catalog::recipes().iter().find(|r| r.name == "cleanup").unwrap();
    assert!(cleanup.paid, "cleanup is the paid tier");
    let rp = catalog::spec("ai.loop").unwrap().param("recipe").unwrap();
    assert!(rp.options.contains(&"sweep"), "the loop node offers every recipe");
}

#[test]
fn catalog_json_is_what_the_frontend_ships() {
    // The frontend imports a generated copy (palette, inspector, block colours
    // work with no backend). Regenerate with MN_FLOW_UPDATE_SNAPSHOTS=1.
    let v = catalog::catalog_json();
    assert!(v["nodes"].as_array().unwrap().len() >= REQUIRED.len());
    assert!(v["recipes"].is_array() && v["topics"].is_array() && v["categories"].is_array() && v["capabilities"].is_array());
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/lib/flow/catalog.generated.json");
    let text = mn_flow::json::pretty(&v);
    if std::env::var("MN_FLOW_UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, &text).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    let have: Value = serde_json::from_str(&have).unwrap_or(Value::Null);
    assert!(have == v, "src/lib/flow/catalog.generated.json is out of date: run MN_FLOW_UPDATE_SNAPSHOTS=1 cargo test -p mn-flow --test catalog");
}

#[test]
fn the_check_signal_and_trigger_document_the_same_fields() {
    // The app sends exactly these (src-tauri/src/flows.rs `check_signal`).
    let about = catalog::SIGNALS.iter().find(|(n, _)| *n == "check_finished").unwrap().1;
    for f in ["check", "ok", "passed", "failed", "status", "errors", "warnings", "duration_ms"] {
        assert!(about.contains(f), "check_finished doc misses {f}: {about}");
    }
    let sample = &catalog::spec("trigger.check").unwrap().sample;
    for f in ["check", "ok", "passed", "failed", "status", "errors", "warnings"] {
        assert!(sample.get(f).is_some(), "trigger.check sample misses {f}");
    }
}

#[test]
fn delegate_offers_only_targets_the_app_can_reach() {
    let to = catalog::spec("ai.delegate").unwrap().param("to").unwrap();
    assert_eq!(to.options, vec!["auto", "local", "cluster", "cloud"]);
    assert!(catalog::spec("ai.delegate").unwrap().param("model").is_some());
}

#[test]
fn every_topic_in_the_catalog_ships_and_is_produced() {
    let v = catalog::catalog_json();
    for t in v["topics"].as_array().unwrap() {
        assert_eq!(t["available"], json!(true), "{t}");
        assert_eq!(t["produced"], json!(true), "{t}");
    }
}
