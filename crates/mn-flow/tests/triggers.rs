//! Acceptance: triggers — event matching, schedules (local time), the
//! webhook gate and the per-flow trigger queue (backpressure).

use chrono::NaiveDate;
use mn_flow::triggers::cron::Schedule;
use mn_flow::triggers::webhook::{is_loopback, issue_token, verify_token, RateLimiter};
use mn_flow::triggers::{due_schedules, match_event, Offer, TriggerEvent, TriggerQueue};
use mn_flow::{Capabilities, Capability, Flow};
use serde_json::{json, Value};

fn caps(list: &[&str]) -> Capabilities {
    list.iter().map(|s| Capability::parse(s).unwrap()).collect()
}

fn one(ty: &str, params: Value) -> Flow {
    Flow::from_value(json!({ "schema_version": 1, "id": "f_trig", "name": "t", "triggers": [{ "id": "t1", "type": ty, "params": params }] })).unwrap()
}

fn ev(topic: &str, payload: Value) -> TriggerEvent {
    TriggerEvent { topic: topic.into(), payload, at_ms: 1_000 }
}

fn fires(f: &Flow, e: &TriggerEvent) -> bool {
    !match_event(f, &caps(&["triggers"]), e).is_empty()
}

#[test]
fn triggers_are_dormant_until_the_user_lets_the_flow_start_by_itself() {
    let f = one("trigger.build", json!({ "on": "failed" }));
    let e = ev("on_compile_error", json!({ "errors": 2 }));
    assert!(match_event(&f, &Capabilities::new(), &e).is_empty(), "no `triggers` capability: nothing starts");
    let fired = match_event(&f, &caps(&["triggers"]), &e);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].trigger, "t1");
    assert!(fired[0].unattended, "triggered runs are unattended");
    assert_eq!(fired[0].payload["errors"], json!(2));
}

#[test]
fn file_triggers_match_globs_and_kinds() {
    let f = one("trigger.file", json!({ "glob": "src/**/*.cpp", "events": "save" }));
    assert!(fires(&f, &ev("on_file_save", json!({ "path": "src/motor/pwm.cpp" }))));
    assert!(!fires(&f, &ev("on_file_save", json!({ "path": "notes/a.md" }))));
    assert!(!fires(&f, &ev("on_file_edit", json!({ "path": "src/main.cpp" }))), "only saves");
    let both = one("trigger.file", json!({ "glob": "**/*.md", "events": "both" }));
    assert!(fires(&both, &ev("on_file_edit", json!({ "path": "notes/a.md" }))));
    assert!(fires(&both, &ev("on_file_save", json!({ "path": "a.md" }))));
}

#[test]
fn build_and_check_triggers() {
    let failed = one("trigger.build", json!({ "on": "failed" }));
    assert!(fires(&failed, &ev("on_compile_error", json!({}))));
    assert!(!fires(&failed, &ev("on_compile_success", json!({}))));
    let finished = one("trigger.build", json!({ "on": "finished" }));
    assert!(fires(&finished, &ev("on_compile_success", json!({}))) && fires(&finished, &ev("on_compile_error", json!({}))));
    let check = one("trigger.check", json!({ "check": "test", "on": "failed" }));
    assert!(fires(&check, &ev("check_finished", json!({ "check": "test", "ok": false, "failed": 3 }))));
    assert!(!fires(&check, &ev("check_finished", json!({ "check": "test", "ok": true }))));
    assert!(!fires(&check, &ev("check_finished", json!({ "check": "lint", "ok": false }))));
    let any = one("trigger.check", json!({ "on": "failed" }));
    assert!(fires(&any, &ev("check_finished", json!({ "check": "lint", "ok": false }))));
}

#[test]
fn serial_lines_match_a_regex_and_capture_groups() {
    let f = one("trigger.serial", json!({ "pattern": "(?i)(?P<what>brownout|panic)", "port": "/dev/ttyUSB0" }));
    let fired = match_event(&f, &caps(&["triggers"]), &ev("on_serial_data", json!({ "port": "/dev/ttyUSB0", "line": "E (123) Brownout detector was triggered" })));
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].payload["groups"]["what"], json!("Brownout"));
    assert_eq!(fired[0].payload["line"], json!("E (123) Brownout detector was triggered"));
    assert!(!fires(&f, &ev("on_serial_data", json!({ "port": "/dev/ttyACM0", "line": "panic" }))), "other port");
    assert!(!fires(&f, &ev("on_serial_data", json!({ "port": "/dev/ttyUSB0", "line": "all good" }))));
}

#[test]
fn plan_assistant_and_bus_triggers() {
    let plan = one("trigger.plan_step", json!({ "owner": "ai" }));
    assert!(fires(&plan, &ev("plan_step_ready", json!({ "plan": "gripper", "step": 2, "owner": "ai" }))));
    assert!(!fires(&plan, &ev("plan_step_ready", json!({ "plan": "gripper", "step": 3, "owner": "human" }))));
    let obs = one("trigger.assistant", json!({ "kind": "build.failed", "min_urgency": "normal" }));
    assert!(fires(&obs, &ev("assistant_observation", json!({ "key": "build.failed", "urgency": "normal" }))));
    assert!(!fires(&obs, &ev("assistant_observation", json!({ "key": "build.failed", "urgency": "low" }))), "below the threshold");
    assert!(!fires(&obs, &ev("assistant_observation", json!({ "key": "print.failed", "urgency": "high" }))));
    let bus = one("trigger.event", json!({ "topic": "on_print_finish", "filter": "msg.secs > 60" }));
    assert!(fires(&bus, &ev("on_print_finish", json!({ "secs": 3600 }))));
    assert!(!fires(&bus, &ev("on_print_finish", json!({ "secs": 5 }))));
    // manual triggers never fire from events
    assert!(!fires(&one("trigger.manual", json!({})), &ev("on_file_save", json!({ "path": "a" }))));
}

#[test]
fn webhooks_need_their_capability_a_token_and_loopback() {
    let (token, hash) = issue_token();
    assert!(token.len() >= 40);
    assert!(verify_token(&token, &hash));
    assert!(!verify_token("guess", &hash));
    assert!(!verify_token(&token, ""), "no token configured: refuse");
    let f = one("trigger.webhook", json!({ "token_sha256": hash }));
    let e = |t: &str| ev("on_webhook_receive", json!({ "flow": "f_trig", "trigger": "t1", "token": t, "body": { "title": "Buy flux" } }));
    assert!(match_event(&f, &caps(&["triggers"]), &e(&token)).is_empty(), "off by default: needs `webhook`");
    let on = caps(&["triggers", "webhook"]);
    let fired = match_event(&f, &on, &e(&token));
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].payload, json!({ "title": "Buy flux" }), "the body is the payload; the token never reaches the flow");
    assert!(match_event(&f, &on, &e("wrong")).is_empty());
    assert!(is_loopback("127.0.0.1:8123") && is_loopback("[::1]:8123") && is_loopback("localhost:80"));
    assert!(!is_loopback("0.0.0.0:8123") && !is_loopback("192.168.1.20:8123") && !is_loopback("example.com:80"));
    let mut rl = RateLimiter::new(3);
    let t0 = 10_000;
    assert!((0..3).all(|i| rl.allow(t0 + i)));
    assert!(!rl.allow(t0 + 10), "4th call inside the minute");
    assert!(rl.allow(t0 + 60_001), "window slides");
}

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()
}

#[test]
fn cron_schedules_in_local_time() {
    let s = Schedule::parse("0 2 * * *").unwrap();
    assert_eq!(s.next_after(at(2026, 11, 19, 1, 30)), Some(at(2026, 11, 19, 2, 0)));
    assert_eq!(s.next_after(at(2026, 11, 19, 2, 0)), Some(at(2026, 11, 20, 2, 0)), "strictly after");
    let q = Schedule::parse("*/15 9-17 * * mon-fri").unwrap();
    assert_eq!(q.next_after(at(2026, 11, 20, 17, 50)), Some(at(2026, 11, 23, 9, 0)), "Friday evening → Monday 09:00");
    assert_eq!(q.next_after(at(2026, 11, 19, 9, 7)), Some(at(2026, 11, 19, 9, 15)));
    let m = Schedule::parse("30 6 1,15 jan,jul *").unwrap();
    assert_eq!(m.next_after(at(2026, 11, 19, 0, 0)), Some(at(2027, 1, 1, 6, 30)));
    assert_eq!(Schedule::parse("@daily").unwrap().next_after(at(2026, 11, 19, 12, 0)), Some(at(2026, 11, 20, 0, 0)));
    assert_eq!(Schedule::parse("@hourly").unwrap().next_after(at(2026, 11, 19, 12, 5)), Some(at(2026, 11, 19, 13, 0)));
    // day-of-month and day-of-week both restricted: either matches (cron rule)
    let either = Schedule::parse("0 0 13 * fri").unwrap();
    assert_eq!(either.next_after(at(2026, 11, 19, 1, 0)), Some(at(2026, 11, 20, 0, 0)), "Friday the 20th");
    for bad in ["61 * * * *", "* * *", "*/0 * * * *", "0 2 * * funday", "5-1 * * * *", ""] {
        assert!(Schedule::parse(bad).is_err(), "{bad}");
    }
    assert!(Schedule::parse("0 0 31 2 *").unwrap().next_after(at(2026, 1, 1, 0, 0)).is_none(), "never: Feb 31st");
}

#[test]
fn due_schedules_between_ticks() {
    let f = one("trigger.schedule", json!({ "cron": "*/10 * * * *" }));
    let due = due_schedules(&f, &caps(&["triggers"]), at(2026, 11, 19, 8, 55), at(2026, 11, 19, 9, 21));
    assert_eq!(due.iter().map(|(t, when)| (t.as_str(), *when)).collect::<Vec<_>>(), vec![("t1", at(2026, 11, 19, 9, 20))], "a missed tick fires once (the latest), not three times");
    assert!(due_schedules(&f, &Capabilities::new(), at(2026, 11, 19, 8, 55), at(2026, 11, 19, 9, 21)).is_empty());
}

#[test]
fn the_trigger_queue_debounces_and_is_bounded() {
    let mut q = TriggerQueue::new(2);
    let fire = |t: &str, path: &str| mn_flow::triggers::TriggerFire { trigger: t.into(), payload: json!({ "path": path }), unattended: true };
    assert_eq!(q.offer(fire("save", "a.c"), 0, 2000), Offer::Queued);
    assert_eq!(q.offer(fire("save", "b.c"), 500, 2000), Offer::Coalesced, "a burst of saves becomes one run");
    assert_eq!(q.len(), 1);
    assert_eq!(q.ready(1000).len(), 0, "still inside the debounce window");
    assert_eq!(q.offer(fire("build", "x"), 600, 0), Offer::Queued);
    assert_eq!(q.offer(fire("other", "y"), 700, 0), Offer::Dropped, "bounded: at most 2 pending per flow");
    let ready = q.ready(2600);
    assert_eq!(ready.iter().map(|f| f.trigger.as_str()).collect::<Vec<_>>(), ["save", "build"]);
    assert_eq!(ready[0].payload["path"], json!("b.c"), "the latest event wins");
    assert!(q.is_empty());
}

#[test]
fn the_serial_watch_matches_lines_without_reloading_flows() {
    use mn_flow::triggers::SerialWatch;
    let usb = one("trigger.serial", json!({ "pattern": "(?i)(?P<what>brownout|panic)", "port": "/dev/ttyUSB0" }));
    let mut any = one("trigger.serial", json!({ "pattern": "^OK$" }));
    any.id = "f_any".into();
    let mut dormant = one("trigger.serial", json!({ "pattern": "." }));
    dormant.id = "f_off".into();
    let mut bus = one("trigger.event", json!({ "topic": "on_serial_data", "filter": "msg.line == 'ping'" }));
    bus.id = "f_bus".into();
    let on = caps(&["triggers"]);
    let none = Capabilities::new();
    let w = SerialWatch::build([(&usb, &on), (&any, &on), (&dormant, &none), (&bus, &on)]);
    assert!(w.wants_lines(), "enabled serial triggers: lines are wanted");
    let hits = w.line("/dev/ttyUSB0", "E (1) Brownout detector");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].flow.id, "f_trig");
    assert_eq!(hits[0].fire.payload["groups"]["what"], json!("Brownout"));
    assert_eq!(hits[0].fire.payload["port"], json!("/dev/ttyUSB0"));
    assert_eq!(hits[0].pattern.as_deref(), Some("(?i)(?P<what>brownout|panic)"), "a regex match (published as on_serial_regex)");
    assert!(w.line("/dev/ttyACM0", "panic").is_empty(), "port filter");
    assert_eq!(w.line("/dev/ttyACM0", "OK").iter().map(|h| h.flow.id.as_str()).collect::<Vec<_>>(), ["f_any"], "empty port = any port");
    let b = w.line("", "ping");
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].flow.id.as_str(), b[0].pattern.is_none()), ("f_bus", true), "bus-event triggers on on_serial_data see lines too");
    assert!(w.line("/dev/ttyUSB0", "nothing here").is_empty());
    // Nothing enabled: the host skips serial lines entirely (high rate).
    let idle = SerialWatch::build([(&usb, &none), (&dormant, &none)]);
    assert!(!idle.wants_lines());
    assert!(!SerialWatch::default().wants_lines());
}

#[test]
fn a_published_regex_match_does_not_fire_serial_triggers_again() {
    let f = one("trigger.serial", json!({ "pattern": "panic" }));
    assert!(fires(&f, &ev("on_serial_data", json!({ "port": "p", "line": "panic" }))));
    assert!(!fires(&f, &ev("on_serial_regex", json!({ "port": "p", "line": "panic" }))), "on_serial_regex is the result of a match, not a new line");
    let bus = one("trigger.event", json!({ "topic": "on_serial_regex", "filter": "msg.groups.what == 'panic'" }));
    assert!(fires(&bus, &ev("on_serial_regex", json!({ "port": "p", "line": "panic", "groups": { "what": "panic" } }))));
}

#[test]
fn webhook_events_have_one_shape_and_never_carry_the_token() {
    use mn_flow::triggers::webhook::bus_payload;
    let inv = bus_payload("restock", json!({ "sku": "R-10K" }), "local-api", true, None);
    assert_eq!(inv, json!({ "hook": "restock", "body": { "sku": "R-10K" }, "signed": true, "via": "local-api" }));
    let fl = bus_payload("f_trig/t1", json!({ "x": 1 }), "flows", false, Some(("f_trig", "t1")));
    assert_eq!(fl["flow"], json!("f_trig"));
    assert_eq!(fl["trigger"], json!("t1"));
    assert!(fl.get("token").is_none());
    // A webhook trigger never fires from a bus event (no token on the bus) …
    let (_, hash) = issue_token();
    let hook = one("trigger.webhook", json!({ "token_sha256": hash }));
    assert!(match_event(&hook, &caps(&["triggers", "webhook"]), &ev("on_webhook_receive", fl.clone())).is_empty());
    // … while a bus-event trigger sees both sources the same way.
    let bus = one("trigger.event", json!({ "topic": "on_webhook_receive", "filter": "msg.hook == 'restock' && msg.body.sku == 'R-10K'" }));
    assert!(fires(&bus, &ev("on_webhook_receive", inv)));
    assert!(!fires(&bus, &ev("on_webhook_receive", fl)));
}
