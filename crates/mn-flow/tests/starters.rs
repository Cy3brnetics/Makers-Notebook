//! Acceptance: the hard-coded starter flows.

use mn_flow::exec::{HumanReply, LoopResult, RunOptions, Status, Usage};
use mn_flow::starters::{instantiate, starters};
use mn_flow::testing::{standard_tools, Harness};
use mn_flow::validate::{validate, Severity, ValidateCtx};
use mn_flow::{caps, Capabilities, Capability, Flow};
use serde_json::{json, Value};
use std::cell::Cell;
use std::rc::Rc;

const IDS: &[&str] = &["find_one_fix_one", "nightly_sweep_cleanup", "build_failed_explain", "serial_error_log", "webhook_plan_step", "research_note"];

fn needs(f: &Flow) -> Capabilities {
    caps::needs(f, &standard_tools()).into_iter().map(|n| n.capability).collect()
}

/// The path from `from` to `to` passes through a node of type `via`.
fn every_path_passes(f: &Flow, from: &str, to: &str, via: &str) -> bool {
    fn walk(f: &Flow, at: &str, to: &str, via: &str, seen_via: bool, depth: usize) -> bool {
        if depth > 64 {
            return true;
        }
        let here_via = seen_via || f.find(at).is_some_and(|n| n.ty == via);
        if at == to {
            return here_via;
        }
        f.edges.iter().filter(|e| e.from.node == at && !f.find(&e.to.node).is_some_and(|n| n.ty.starts_with("logic.") && e.to.port == "next")).all(|e| walk(f, &e.to.node, to, via, here_via, depth + 1))
    }
    walk(f, from, to, via, false, 0)
}

#[test]
fn six_starters_validate_and_start_with_nothing_granted() {
    let all = starters();
    assert_eq!(all.iter().map(|s| s.id).collect::<Vec<_>>(), IDS);
    for s in &all {
        assert!(!s.title.is_empty() && !s.about.is_empty());
        let f = instantiate(s.id, None).unwrap();
        assert!(f.capabilities.is_empty(), "{}: starters are new flows", s.id);
        assert_ne!(f.id, instantiate(s.id, None).unwrap().id, "fresh id each time");
        let problems = validate(&f, &ValidateCtx::with_tools(standard_tools()));
        let errors: Vec<_> = problems.iter().filter(|p| p.severity == Severity::Error).collect();
        assert!(errors.is_empty(), "{}: {errors:?}", s.id);
        assert!(!needs(&f).is_empty() || s.id == "research_note", "{} declares what it needs", s.id);
        assert_eq!(f.to_json(), Flow::from_json(&f.to_json()).unwrap().to_json(), "{} round-trips", s.id);
    }
    assert_eq!(instantiate("find_one_fix_one", Some("My sweep")).unwrap().name, "My sweep");
    assert!(instantiate("nope", None).is_err());
}

#[test]
fn nightly_cleanup_has_a_budget_and_asks_before_paying() {
    let f = instantiate("nightly_sweep_cleanup", None).unwrap();
    assert!(f.limits.max_cost_usd > 0.0 && f.limits.max_cost_usd <= 1.0, "{}", f.limits.max_cost_usd);
    let trig = &f.triggers[0];
    assert_eq!(trig.ty, "trigger.schedule");
    let cleanup = f.nodes.iter().find(|n| n.ty == "ai.cleanup").expect("a paid cleanup step");
    assert!(every_path_passes(&f, &trig.id, &cleanup.id, "human.approval"), "approval before the paid step");
    let n = needs(&f);
    assert!(n.contains(&Capability::AiPaid) && n.contains(&Capability::AiLocal) && n.contains(&Capability::Triggers));
}

#[test]
fn build_failed_flow_asks_before_fixing() {
    let f = instantiate("build_failed_explain", None).unwrap();
    assert_eq!(f.triggers[0].ty, "trigger.build");
    let fix = f.nodes.iter().find(|n| n.ty == "ai.loop").expect("a fix loop");
    assert!(every_path_passes(&f, &f.triggers[0].id, &fix.id, "human.approval"));
}

#[test]
fn webhook_starter_stays_off_until_granted() {
    let f = instantiate("webhook_plan_step", None).unwrap();
    assert_eq!(f.triggers[0].ty, "trigger.webhook");
    let n = needs(&f);
    assert!(n.contains(&Capability::Webhook) && n.contains(&Capability::Tools("plans".into())));
}

fn sweep_result(found: bool) -> LoopResult {
    LoopResult {
        ok: true,
        stop: "completed".into(),
        summary: if found { "fixed one warning".into() } else { "nothing left".into() },
        output: json!({ "found": found, "fixed": found, "leftovers": [] }),
        usage: Usage { model_calls: 2, tokens: 600, ..Default::default() },
        progress: found,
        changed_files: if found { vec!["src/main.cpp".into()] } else { vec![] },
    }
}

#[test]
fn find_one_fix_one_stops_on_diminishing_returns() {
    let f = instantiate("find_one_fix_one", None).unwrap();
    let granted: Capabilities = needs(&f);
    let h = Harness::new();
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    h.models.on_loop(move |req| {
        assert_eq!(req.recipe, "sweep");
        n2.set(n2.get() + 1);
        Ok(sweep_result(n2.get() <= 2))
    });
    h.tools.respond("run_check", |_| Ok(json!({ "id": "build", "status": "passed", "exit_code": 0 })));
    let trig = f.triggers.iter().find(|t| t.ty == "trigger.file").unwrap();
    let out = h.run(&f, &granted, RunOptions::triggered(&trig.id, json!({ "path": "src/main.cpp" })).with_run_id("r"));
    assert!(matches!(out.status, Status::Done { .. }), "{:?}", out.status);
    assert_eq!(n.get(), 3, "two fixes, then a round that finds nothing ends the loop");
    assert_eq!(h.notifier.all().len(), 1);
}

#[test]
fn nightly_runs_locally_then_waits_for_approval_before_paying() {
    let mut f = instantiate("nightly_sweep_cleanup", None).unwrap();
    f.limits.max_cost_usd = 0.5;
    let granted = needs(&f);
    let h = Harness::new();
    h.models.on_loop(|req| {
        Ok(if req.recipe == "sweep" {
            LoopResult { output: json!({ "found": false, "fixed": false, "leftovers": ["lib/a.h:3 unused variable", "src/b.cpp:9 shadowed name"] }), ..sweep_result(false) }
        } else {
            LoopResult { summary: "cleaned 2".into(), usage: Usage { model_calls: 1, tokens: 2000, cost_usd: 0.12, ..Default::default() }, ..sweep_result(true) }
        })
    });
    let trig = &f.triggers[0];
    let out = h.run(&f, &granted, RunOptions::triggered(&trig.id, json!({})).with_run_id("r"));
    let Status::Waiting { request } = &out.status else { panic!("{:?}", out.status) };
    assert!(request.title.contains('2') || request.detail.contains('2'), "the approval says how many leftovers: {request:?}");
    assert!(h.models.loop_requests().iter().all(|(r, _)| r.recipe == "sweep"), "nothing paid before approval");
    let mut ex = mn_flow::exec::Executor::resume(&f, &granted, h.services(), out.state).unwrap();
    ex.answer(HumanReply::Approved).unwrap();
    let st = ex.advance(mn_flow::exec::Advance::Run);
    assert!(matches!(st, Status::Done { .. }), "{st:?}");
    assert!(h.models.loop_requests().iter().any(|(r, _)| r.recipe == "cleanup"));
}

#[test]
fn starters_json_is_what_the_frontend_ships() {
    let v: Value = mn_flow::starters::starters_json();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/lib/flow/starters.generated.json");
    if std::env::var("MN_FLOW_UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, mn_flow::json::pretty(&v)).unwrap();
    }
    let have: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default()).unwrap_or(Value::Null);
    assert!(have == v, "src/lib/flow/starters.generated.json is out of date: run MN_FLOW_UPDATE_SNAPSHOTS=1 cargo test -p mn-flow --test starters");
}
