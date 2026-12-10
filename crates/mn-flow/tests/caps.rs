//! Acceptance: capabilities (roadmap §3.18.3a). Imported flows start with
//! none; grants come only from the user and are bound to this machine; the
//! tool policy enforces groups and the unattended rules.

use mn_flow::caps::{report, ToolPolicy};
use mn_flow::grants::Ledger;
use mn_flow::{import_flow, testing::standard_tools, Capabilities, Capability, Flow, Safety, ToolMeta};
use serde_json::json;

fn caps(list: &[&str]) -> Capabilities {
    list.iter().map(|s| Capability::parse(s).unwrap()).collect()
}

fn meta(name: &str, group: &str, safety: Safety) -> ToolMeta {
    ToolMeta { name: name.into(), group: group.into(), safety }
}

#[test]
fn imported_flows_start_with_zero_capabilities_and_a_new_id() {
    let mut f = Flow::new("shared");
    f.capabilities = caps(&["tools.project_write", "unattended.project_write", "triggers", "ai.paid"]);
    f.triggers.push(serde_json::from_value(json!({ "id": "hook", "type": "trigger.webhook", "params": { "token_sha256": "ab".repeat(32) } })).unwrap());
    let text = f.to_json();
    let imported = import_flow(&text).unwrap();
    assert!(imported.capabilities.is_empty(), "imported community flows start with none granted");
    assert_ne!(imported.id, f.id, "an imported flow can never inherit another flow's grants");
    assert!(!imported.triggers[0].params.contains_key("token_sha256"), "a token someone else knows never comes along");
    assert_eq!(imported.nodes, f.nodes);
    assert!(import_flow("{ not json").is_err());
}

#[test]
fn grants_are_bound_to_this_machine() {
    let mut f = Flow::new("mine");
    // A flow file that claims capabilities (pulled from git, copied in) gets
    // nothing until the user grants them here.
    f.capabilities = caps(&["tools.files", "ai.local"]);
    let mut ledger = Ledger::default();
    assert!(ledger.effective("/proj", &f).is_empty());
    ledger.grant("/proj", &f, Capability::Tools("files".into()), 1_000);
    let eff = ledger.effective("/proj", &f);
    assert_eq!(eff, caps(&["tools.files"]), "file ∩ ledger");
    // another project with the same flow id does not share grants
    assert!(ledger.effective("/other", &f).is_empty());
    // revoking in the ledger wins even if the file still lists it
    ledger.revoke("/proj", &f, &Capability::Tools("files".into()));
    assert!(ledger.effective("/proj", &f).is_empty());
    // the ledger notices behaviour changes since the grant
    ledger.grant("/proj", &f, Capability::AiLocal, 2_000);
    assert!(!ledger.changed_since_grant("/proj", &f));
    let mut edited = f.clone();
    edited.nodes.push(serde_json::from_value(json!({ "id": "x", "type": "logic.wait" })).unwrap());
    assert!(ledger.changed_since_grant("/proj", &edited));
    // serde round trip (the lead stores it in the app data dir)
    let back: Ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    assert_eq!(back.effective("/proj", &f), ledger.effective("/proj", &f));
}

#[test]
fn tool_policy_matrix() {
    let read = meta("read_file_lines", "files", Safety::ReadOnly);
    let edit = meta("edit_file", "project_write", Safety::StateChanging);
    let psu = meta("set_power_supply", "hardware", Safety::Actuating);
    let all = caps(&["tools.files", "tools.project_write", "tools.hardware", "unattended.project_write", "unattended.hardware"]);

    // attended (the user pressed Run): groups must be granted; approval stays with the gateway
    let p = ToolPolicy::from_caps(&all, false);
    assert!(p.check(&read).is_ok() && p.check(&edit).is_ok() && p.check(&psu).is_ok());
    let p = ToolPolicy::from_caps(&caps(&["tools.files"]), false);
    let e = p.check(&edit).unwrap_err();
    assert!(e.contains("tools.project_write"), "{e}");

    // unattended (a trigger started it)
    let p = ToolPolicy::from_caps(&all, true);
    assert!(p.check(&read).is_ok());
    assert!(p.check(&edit).is_ok(), "state-changing with the unattended scope granted");
    let e = p.check(&psu).unwrap_err();
    assert!(e.contains("never"), "actuating tools never run unattended, whatever was granted: {e}");
    let p = ToolPolicy::from_caps(&caps(&["tools.files", "tools.project_write"]), true);
    let e = p.check(&edit).unwrap_err();
    assert!(e.contains("unattended.project_write"), "{e}");
    assert!(p.check(&read).is_ok(), "read-only tools need only the group");
}

#[test]
fn unattended_scope_without_group_grants_nothing() {
    let p = ToolPolicy::from_caps(&caps(&["unattended.project_write"]), true);
    assert!(p.check(&meta("edit_file", "project_write", Safety::StateChanging)).is_err());
}

#[test]
fn report_says_plainly_what_runs_unattended() {
    let f = Flow::from_value(json!({
        "schema_version": 1, "id": "f", "name": "r",
        "triggers": [{ "id": "on_save", "type": "trigger.file", "params": { "glob": "src/**" } }],
        "nodes": [
            { "id": "read", "type": "tool.call", "params": { "tool": "read_file_lines" } },
            { "id": "edit", "type": "tool.call", "params": { "tool": "edit_file" } },
            { "id": "psu", "type": "tool.call", "params": { "tool": "set_power_supply" } },
            { "id": "think", "type": "ai.sweep" }
        ]
    }))
    .unwrap();
    let r = report(&f, &caps(&["triggers", "tools.files", "tools.project_write", "ai.local"]), &standard_tools());
    assert!(r.missing.iter().any(|n| n.capability == Capability::Unattended("project_write".into())), "{:?}", r.missing);
    assert!(r.unattended_can.iter().any(|l| l.contains("read_file_lines")), "{:?}", r.unattended_can);
    assert!(r.unattended_never.iter().any(|l| l.contains("set_power_supply")), "{:?}", r.unattended_never);
    assert!(r.unattended_never.iter().any(|l| l.contains("edit_file")), "edit_file needs the unattended scope: {:?}", r.unattended_never);
    assert!(r.summary.contains("starts by itself"), "{}", r.summary);
    let none = report(&f, &Capabilities::new(), &standard_tools());
    assert!(none.summary.contains("only when you press Run"), "{}", none.summary);
}

#[test]
fn exported_flows_carry_no_grants_or_token_hashes() {
    let mut f = Flow::from_value(json!({
        "schema_version": 1, "id": "f_x", "name": "share me",
        "triggers": [{ "id": "hook", "type": "trigger.webhook", "params": { "token_sha256": "ab".repeat(32), "rate_per_minute": 6 } }]
    }))
    .unwrap();
    f.capabilities = caps(&["triggers", "webhook"]);
    let text = mn_flow::export_flow(&f);
    assert!(!text.contains("token_sha256") && !text.contains(&"ab".repeat(32)), "{text}");
    let back = Flow::from_json(&text).unwrap();
    assert!(back.capabilities.is_empty());
    assert_eq!(back.triggers[0].params["rate_per_minute"], json!(6));
}

#[test]
fn the_view_the_ui_shows_combines_file_ledger_and_report() {
    let mut f = Flow::from_value(json!({
        "schema_version": 1, "id": "f_view", "name": "v",
        "triggers": [{ "id": "go", "type": "trigger.manual" }],
        "nodes": [{ "id": "read", "type": "tool.call", "params": { "tool": "read_file_lines" } }],
        "edges": [{ "from": "go.out", "to": "read.in" }]
    }))
    .unwrap();
    f.capabilities = caps(&["tools.files", "ai.paid"]);
    let mut ledger = Ledger::default();
    ledger.grant("/p", &f, Capability::Tools("files".into()), 1);
    let v = mn_flow::view::build("/p", "flows/v.flow.json", f, &ledger, &standard_tools());
    assert_eq!(v.path, "flows/v.flow.json");
    assert_eq!(v.effective, vec![Capability::Tools("files".into())]);
    assert_eq!(v.requested, vec![Capability::AiPaid], "in the file, never granted here");
    assert!(!v.changed_since_grant);
    assert!(v.report.missing.is_empty(), "{:?}", v.report.missing);
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(json["effective"], json!(["tools.files"]));
    assert!(json["problems"].is_array() && json["report"]["summary"].is_string());
}
