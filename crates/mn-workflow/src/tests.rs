use crate::delegate::*;
use crate::ops::{Op, StateArg};
use crate::rules::*;
use crate::views::*;
use crate::*;
use chrono::{NaiveDate, NaiveDateTime};

const SAMPLE: &str = "---
plan: servo-gripper
goal: Gripper opens/closes from a button
status: active
created: 2026-11-19
---
# Servo gripper

## Steps
- [ ] 1. Pick a servo and check stall current @who(human) @needs(datasheet) @ctx(notes/servo.md, inventory:SG90)
  > done-when: stall current written in notes/servo.md
- [ ] 2. Write PWM driver @who(ai) @after(1) @tools(edit_file, run_check) @ctx(src/main.cpp#L10-60) @check(build)
- [ ] 3. Flash and test on the bench @who(human) @after(2) @risk(hardware)
- [ ] 4. Review jitter log, tune deadband @who(both) @after(3)

## Log
- 2026-11-19 14:02 ai: step 2 done — src/servo.cpp added (+48), build passed
- 2026-11-19 14:10 human: step 3 blocked — no 5V supply; question for ai: can it run from USB?

## Decisions / Open questions
…
";

fn t(h: u32, m: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 11, 19).unwrap().and_hms_opt(h, m, 0).unwrap()
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()
}

fn sample() -> Plan {
    import_markdown(SAMPLE).unwrap()
}

// ------------------------------------------------------------ format

#[test]
fn parses_the_sample() {
    let p = sample();
    assert_eq!(p.id, "servo-gripper");
    assert_eq!(p.title, "Servo gripper");
    assert_eq!(p.goal, "Gripper opens/closes from a button");
    assert_eq!(p.status, PlanStatus::Active);
    assert_eq!(p.created, Some(today()));
    assert_eq!(p.steps.len(), 4);
    let s1 = p.step(1).unwrap();
    assert_eq!(s1.title, "Pick a servo and check stall current");
    assert_eq!(s1.who, Owner::Human);
    assert_eq!(s1.needs, vec!["datasheet"]);
    assert_eq!(s1.ctx, vec![CtxRef::File { path: "notes/servo.md".into(), lines: None }, CtxRef::Inventory("SG90".into())]);
    assert_eq!(s1.done_when.as_deref(), Some("stall current written in notes/servo.md"));
    let s2 = p.step(2).unwrap();
    assert_eq!(s2.after, vec![1]);
    assert_eq!(s2.tools, vec!["edit_file", "run_check"]);
    assert_eq!(s2.ctx, vec![CtxRef::File { path: "src/main.cpp".into(), lines: Some((10, 60)) }]);
    assert_eq!(s2.check.as_deref(), Some("build"));
    assert_eq!(p.step(3).unwrap().risk, Some(Risk::Hardware));
    assert_eq!(p.step(4).unwrap().who, Owner::Both);
    assert_eq!(p.log.len(), 2);
    assert_eq!(p.log[0].actor, Actor::Ai);
    assert_eq!(p.log[1].at, t(14, 10));
    assert!(p.log[1].text.starts_with("step 3 blocked"));
}

#[test]
fn round_trip_is_byte_identical() {
    assert_eq!(export_markdown(&sample()), SAMPLE);
    let crlf = SAMPLE.replace('\n', "\r\n");
    assert_eq!(export_markdown(&import_markdown(&crlf).unwrap()), crlf);
}

const HAND: &str = "---
plan: lamp
goal: Desk lamp with dimmer
owner_note: Gabe's lamp   # unknown key kept
status: wip
---
# Desk lamp

Some intro text a human wrote.

## Steps

A paragraph before the first step.

- [ ] 1. Order LED strip #parts @due(2026-12-01) @priority(high) @2026-11-30 !high @who(human)
  > done-when: order confirmation in notes/orders.md
  random indented line the human typed
- [x] 2. Write dimmer code @who(ai) @after(1) @foo(bar)
  > result: PWM at 1 kHz
  > note: try gamma later
- [/] 3. Solder the strip @after(2)
- [ ] Measure current draw

```
- [ ] 99. not a step, inside a fence
```

## Log
- 2026-11-18 09:00 human: started
free text in the log section

## Ideas
- [ ] 7. not a step either (other section)

## Open questions
- [ ] Q1 ai->human: Which strip length? @step(1)
- [x] Q2 human->ai: PWM frequency?
  > answer: 1 kHz
";

#[test]
fn hand_edited_file_keeps_unknown_content_and_planner_chips() {
    let p = import_markdown(HAND).unwrap();
    assert_eq!(p.status, PlanStatus::Active, "wip is active");
    assert_eq!(p.steps.len(), 4, "fenced and other-section bullets are not steps");
    let s1 = p.step(1).unwrap();
    // mn-planner / mn-markdown chips stay in the title and are understood.
    assert_eq!(s1.due(), Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()));
    assert_eq!(s1.priority(), Some(1));
    assert_eq!(s1.tags(), vec!["parts"]);
    assert_eq!(s1.plain_title(), "Order LED strip");
    let s2 = p.step(2).unwrap();
    assert_eq!(s2.state, State::Done);
    assert_eq!(s2.result.as_deref(), Some("PWM at 1 kHz"));
    assert_eq!(s2.notes, vec!["try gamma later"]);
    assert!(s2.title.contains("@foo(bar)"), "unknown chips stay in the title");
    assert_eq!(p.step(3).unwrap().state, State::Doing);
    assert_eq!(p.step(3).unwrap().who, Owner::Human, "no @who means human");
    // The unnumbered step got the next number.
    assert_eq!(p.step(4).unwrap().title, "Measure current draw");
    assert_eq!(p.questions.len(), 2);
    assert_eq!(p.questions[0].to, Actor::Human);
    assert_eq!(p.questions[0].step, Some(1));
    assert_eq!(p.questions[1].answer.as_deref(), Some("1 kHz"));
    // Export: everything kept; only the unnumbered step is rewritten with its number.
    let out = export_markdown(&p);
    let expected = HAND.replace("- [ ] Measure current draw", "- [ ] 4. Measure current draw @who(human)");
    assert_eq!(out, expected);
    // And that is stable.
    assert_eq!(export_markdown(&import_markdown(&out).unwrap()), out);
}

#[test]
fn a_change_rewrites_only_the_changed_step() {
    let mut p = import_markdown(HAND).unwrap();
    p.apply(Op::SetState { n: 3, state: StateArg::Done, reason: None, result: Some("all pads good".into()) }, Actor::Human, t(10, 0)).unwrap();
    let out = export_markdown(&p);
    let before: Vec<&str> = HAND.lines().collect();
    let after: Vec<&str> = out.lines().collect();
    assert!(out.contains("- [x] 3. Solder the strip @who(human) @after(2)\n  > result: all pads good\n"));
    assert!(out.contains("- 2026-11-19 10:00 human: step 3 done — all pads good\nfree text in the log section"), "new entries follow the last entry, before unknown text that ends the section");
    assert!(after.contains(&"  random indented line the human typed"));
    assert!(after.contains(&"- [ ] 7. not a step either (other section)"));
    assert!(before.iter().filter(|l| !after.contains(l)).count() <= 2);
    assert_eq!(import_markdown(&out).unwrap(), p);
}

#[test]
fn duplicate_numbers_and_unclosed_front_matter_fail() {
    let bad = "## Steps\n- [ ] 1. a\n- [ ] 1. b\n";
    assert!(matches!(import_markdown(bad), Err(WorkflowError::Parse { line: 3, .. })));
    assert!(matches!(import_markdown("---\nplan: x\n# no end"), Err(WorkflowError::Parse { line: 1, .. })));
}

#[test]
fn new_plan_renders_a_full_file() {
    let mut p = Plan::new("Servo gripper", today());
    p.apply(Op::add("Write PWM driver"), Actor::Ai, t(9, 0)).unwrap();
    let md = export_markdown(&p);
    assert!(md.starts_with("---\nplan: servo-gripper\ngoal: Servo gripper\nstatus: active\ncreated: 2026-11-19\n---\n# Servo gripper\n\n## Steps\n- [ ] 1. Write PWM driver @who(ai)\n"));
    assert_eq!(import_markdown(&md).unwrap(), p);
}

#[test]
fn ctx_refs_parse_and_print() {
    for s in ["src/a.c#L3", "src/a.c#L3-9", "note:servo", "inventory:SG90", "https://x.y/z", "step:2", "stash:abc", "plain/path.md"] {
        assert_eq!(CtxRef::parse(s).to_string(), s);
    }
    assert_eq!(CtxRef::parse("[[servo]]"), CtxRef::Note("servo".into()));
}

// ------------------------------------------------------------ classification

#[test]
fn owner_classification_table() {
    let tb = Toolbox::standard();
    let human = ["Solder the header pins", "Flash and test on the bench", "flash firmware to the ESP32", "Measure the stall current", "Order 10 SG90 servos", "buy a 5V supply", "Print the bracket", "Cut the acrylic", "Glue the magnets", "Plug in the USB cable", "Press reset", "Connect power to the board", "Pay the invoice", "Sign the order form", "Publish the release", "git push to main", "Delete permanently the old backups", "Test the servo on the bench", "Wire the button to GPIO4", "Calibrate the load cell"];
    for h in human {
        assert_eq!(classify_owner(h, None, &tb).0, Owner::Human, "{h}");
    }
    let ai = ["Write flash-layout doc", "Write PWM driver", "Calculate the resistor for the LED", "Search for SG90 datasheet", "Refactor servo.cpp", "Review the jitter log", "Build the firmware", "Read serial output for errors", "Update the OpenSCAD bracket parameters", "Write a soldering guide", "Summarize the measurements"];
    for a in ai {
        assert_eq!(classify_owner(a, None, &tb).0, Owner::Ai, "{a}");
    }
    assert_eq!(classify_owner("Write the driver and flash it", None, &tb).0, Owner::Both);
    assert_eq!(classify_owner("Pick a servo", None, &tb).0, Owner::Both);
    assert_eq!(classify_owner("Frobnicate the widget", None, &tb).0, Owner::Both);
    // Risk wins over any verb.
    assert_eq!(classify_owner("Write config", Some(&Risk::Money), &tb).0, Owner::Human);
    // Without a tool the AI cannot edit: shared, with the reason.
    let (o, why) = classify_owner("Write PWM driver", None, &Toolbox::new(["web_search"]));
    assert_eq!(o, Owner::Both);
    assert!(why.contains("file-editing"), "{why}");
    assert_eq!(classify_owner("Write PWM driver", None, &Toolbox::standard().with("edit_file", ToolMode::Off).with("write_file", ToolMode::Off)).0, Owner::Both);
}

// ------------------------------------------------------------ order

#[test]
fn dependency_order_and_next_actions() {
    let p = sample();
    assert_eq!(topo_order(&p).unwrap(), vec![1, 2, 3, 4]);
    let human = next_actions(&p, Actor::Human).unwrap();
    assert_eq!(human[0].n, 1);
    assert_eq!(human[0].readiness, Readiness::Ready);
    assert!(human[0].line.starts_with("your turn: step 1"));
    let ai = next_actions(&p, Actor::Ai).unwrap();
    assert_eq!(ai[0].n, 1);
    assert_eq!(ai[0].readiness, Readiness::OtherSide { owner: Owner::Human });
    assert!(ai[0].line.starts_with("waiting on human: step 1"), "{}", ai[0].line);
    assert!(matches!(&ai[1].readiness, Readiness::WaitingOnSteps { steps, on } if steps == &vec![1] && on == &vec![Owner::Human]));
    let mut p2 = p.clone();
    p2.apply(Op::set_state(1, StateArg::Done), Actor::Human, t(9, 0)).unwrap();
    assert_eq!(ready_for(&p2, Actor::Ai), vec![2]);
    p2.apply(Op::set_state(2, StateArg::Done), Actor::Ai, t(9, 5)).unwrap();
    let h = next_actions(&p2, Actor::Human).unwrap();
    assert!(h[0].line.starts_with("your turn: step 3"));
}

#[test]
fn cycles_are_reported_clearly() {
    let mut p = sample();
    p.step_mut(1).unwrap().after = vec![4];
    let err = topo_order(&p).unwrap_err();
    assert_eq!(err, WorkflowError::Cycle(vec![1, 2, 3, 4]));
    assert_eq!(err.to_string(), "dependency cycle: step 1 → step 2 → step 3 → step 4 → step 1");
    assert!(next_actions(&p, Actor::Ai).is_err());
    assert!(validate(&p, &Toolbox::standard()).iter().any(|x| x.code == "cycle"));
    // Ops cannot create one.
    let mut q = sample();
    assert!(matches!(q.apply(Op::Link { from: NodeId::Step(1), to: NodeId::Step(4), kind: EdgeKind::DependsOn, label: String::new() }, Actor::Human, t(9, 0)), Err(WorkflowError::Cycle(_))));
    assert!(matches!(q.apply(Op::EditStep { n: 1, title: None, after: Some(vec![3]), tools: None, check: None, risk: None, done_when: None, needs: None, note: None }, Actor::Human, t(9, 0)), Err(WorkflowError::Cycle(_))));
}

// ------------------------------------------------------------ permissions

#[test]
fn ai_cannot_complete_human_steps_human_can_do_anything() {
    let mut p = sample();
    p.apply(Op::set_state(1, StateArg::Done), Actor::Human, t(9, 0)).unwrap();
    p.apply(Op::set_state(2, StateArg::Done), Actor::Ai, t(9, 1)).unwrap();
    let e = p.apply(Op::set_state(3, StateArg::Done), Actor::Ai, t(9, 2)).unwrap_err();
    assert!(matches!(e, WorkflowError::Permission(_)));
    assert!(matches!(p.apply(Op::set_state(3, StateArg::Skipped), Actor::Ai, t(9, 2)), Err(WorkflowError::Permission(_))));
    // Shared step: AI may work on it but not close it.
    p.apply(Op::set_state(3, StateArg::Done), Actor::Human, t(9, 3)).unwrap();
    p.apply(Op::set_state(4, StateArg::Doing), Actor::Ai, t(9, 4)).unwrap();
    assert!(matches!(p.apply(Op::set_state(4, StateArg::Done), Actor::Ai, t(9, 5)), Err(WorkflowError::Permission(_))));
    // No reassigning a risk step to the AI, nor human work.
    let mut q = sample();
    assert!(matches!(q.apply(Op::Assign { n: 3, to: Owner::Ai, reason: None }, Actor::Ai, t(9, 0)), Err(WorkflowError::Permission(_))));
    assert!(matches!(q.apply(Op::EditStep { n: 3, title: None, after: None, tools: None, check: None, risk: Some(String::new()), done_when: None, needs: None, note: None }, Actor::Ai, t(9, 0)), Err(WorkflowError::Permission(_))));
    q.apply(Op::Assign { n: 3, to: Owner::Ai, reason: Some("I trust it".into()) }, Actor::Human, t(9, 0)).unwrap();
    // AI handing work to the human is always fine.
    q.apply(Op::Assign { n: 2, to: Owner::Human, reason: None }, Actor::Ai, t(9, 1)).unwrap();
    // AI adding a physical step as its own gets it given to the human.
    q.apply(Op::AddStep { title: "Solder the servo leads".into(), who: Some(Owner::Ai), after: vec![], tools: vec![], ctx: vec![], check: None, risk: None, done_when: None, needs: vec![], parent: None, before: None }, Actor::Ai, t(9, 2)).unwrap();
    assert_eq!(q.step(5).unwrap().who, Owner::Human);
    assert!(matches!(q.apply(Op::ImportMarkdown { markdown: SAMPLE.into() }, Actor::Ai, t(9, 3)), Err(WorkflowError::Permission(_))));
    // Failed ops leave the plan untouched; batches are all-or-nothing.
    let before = q.clone();
    assert!(q.apply_all(vec![Op::AddLog { text: "x".into(), step: None }, Op::set_state(5, StateArg::Done)], Actor::Ai, t(9, 4)).is_err());
    assert_eq!(q, before);
}

#[test]
fn every_change_is_logged_with_actor_and_time() {
    let mut p = sample();
    let n = p.log.len();
    p.apply(Op::AskQuestion { to: Actor::Human, text: "Which supply?".into(), step: Some(3) }, Actor::Ai, t(11, 0)).unwrap();
    assert!(matches!(p.apply(Op::Answer { id: 1, text: "bench PSU".into() }, Actor::Ai, t(11, 1)), Err(WorkflowError::Permission(_))));
    p.apply(Op::Answer { id: 1, text: "bench PSU".into() }, Actor::Human, t(11, 2)).unwrap();
    p.apply(Op::AttachCtx { n: 2, ctx: vec![CtxRef::parse("src/servo.cpp")] }, Actor::Ai, t(11, 3)).unwrap();
    let ev = p.apply(Op::SplitStep { n: 2, titles: vec!["Write PWM driver".into(), "Add deadband config".into()] }, Actor::Ai, t(11, 4)).unwrap();
    assert_eq!(ev, vec![Event::Split { n: 2, into: vec![5] }]);
    assert_eq!(p.step(5).unwrap().after, vec![2]);
    assert_eq!(p.step(3).unwrap().after, vec![5], "dependants now wait for the last part");
    assert_eq!(p.log.len(), n + 4);
    assert_eq!(p.log.last().unwrap().actor, Actor::Ai);
    assert_eq!(p.log.last().unwrap().at, t(11, 4));
    assert_eq!(p.questions[0].answer.as_deref(), Some("bench PSU"));
}

// ------------------------------------------------------------ handoff

#[test]
fn handoff_briefs_each_side() {
    let mut p = sample();
    p.apply(Op::SetState { n: 1, state: StateArg::Done, reason: None, result: Some("SG90 stalls at 650 mA".into()) }, Actor::Human, t(9, 0)).unwrap();
    let h = handoff(&p, 2, Owner::Ai).unwrap();
    assert_eq!(h.prior[0].result, "SG90 stalls at 650 mA");
    assert!(h.context.contains(&CtxRef::Step(1)));
    assert_eq!(h.tools, vec!["edit_file", "run_check"]);
    let m = h.render_for_model(2000);
    assert!(m.contains("GOAL: Gripper opens/closes from a button"));
    assert!(m.contains("STEP 2"));
    assert!(m.contains("650 mA"));
    assert!(m.contains("CHECK: build"));
    assert!(m.contains("src/main.cpp#L10-60"));
    assert!(crate::handoff::estimate_tokens(&h.render_for_model(60)) <= 60);
    let hh = handoff(&p, 3, Owner::Human).unwrap();
    let txt = hh.render_for_human();
    assert!(txt.contains("Do this yourself: Flash and test on the bench"));
    assert!(txt.contains("@risk(hardware)"));
    assert!(txt.contains("Not ready yet: wait for step 2"));
    assert!(hh.checklist.iter().any(|c| c.contains("report the result")));
    // Human step handed to the AI: prepare only.
    assert!(handoff(&p, 3, Owner::Ai).unwrap().instructions[1].contains("do not mark it done"));
}

// ------------------------------------------------------------ validate / progress / guard

#[test]
fn validate_finds_problems() {
    let mut p = sample();
    p.step_mut(4).unwrap().after.push(9);
    p.step_mut(2).unwrap().tools.push("web_search".into());
    let tb = Toolbox::standard().with("web_search", ToolMode::Off);
    let probs = validate(&p, &tb);
    let codes: Vec<&str> = probs.iter().map(|x| x.code.as_str()).collect();
    assert!(codes.contains(&"dangling_after"));
    assert!(codes.contains(&"tool_off"));
    assert!(codes.contains(&"no_done_when"), "human step 3 has no done-when");
    assert_eq!(probs[0].level, Level::Error);
}

#[test]
fn progress_and_ai_guard() {
    let mut p = sample();
    let pr = progress(&p);
    assert_eq!(pr.all.todo, 4);
    assert_eq!(pr.bottleneck, Some(Owner::Human));
    assert_eq!(can_ai_continue(&p, &AiPolicy::default()).unwrap_err(), "waiting on you: step 1");
    p.apply(Op::set_state(1, StateArg::Done), Actor::Human, t(9, 0)).unwrap();
    assert!(can_ai_continue(&p, &AiPolicy::default()).is_ok());
    p.apply(Op::set_state(2, StateArg::Done), Actor::Ai, t(9, 1)).unwrap();
    assert!(can_ai_continue(&p, &AiPolicy::default()).unwrap_err().contains("step 3"));
    // N consecutive AI completions stop the run.
    let mut q = Plan::new("x", today());
    for i in 0..4 {
        q.apply(Op::AddStep { title: format!("Write module {i}"), who: Some(Owner::Ai), after: vec![], tools: vec![], ctx: vec![], check: None, risk: None, done_when: None, needs: vec![], parent: None, before: None }, Actor::Human, t(8, i)).unwrap();
    }
    let pol = AiPolicy { max_ai_steps_without_human: 2, ..Default::default() };
    q.apply(Op::set_state(1, StateArg::Done), Actor::Ai, t(9, 0)).unwrap();
    assert!(can_ai_continue(&q, &pol).is_ok());
    q.apply(Op::set_state(2, StateArg::Done), Actor::Ai, t(9, 1)).unwrap();
    assert!(can_ai_continue(&q, &pol).unwrap_err().contains("2 steps in a row"));
    q.apply(Op::AddLog { text: "looks good".into(), step: None }, Actor::Human, t(9, 2)).unwrap();
    assert!(can_ai_continue(&q, &pol).is_ok());
    q.apply(Op::AskQuestion { to: Actor::Human, text: "ok?".into(), step: None }, Actor::Ai, t(9, 3)).unwrap();
    assert!(can_ai_continue(&q, &pol).unwrap_err().contains("Q1"));
}

// ------------------------------------------------------------ outline

#[test]
fn draft_from_a_small_model_outline() {
    let lines: Vec<String> = ["1. Search for a servo with 2 kg·cm torque", "2. Order the servo", "3. Write the PWM driver", "4. Flash and test on the bench @after(2, 3)", "   - Measure jitter with the scope", "   - Read serial log", "5. Summarize results (in parallel)"].iter().map(|s| s.to_string()).collect();
    let p = draft_from_outline("Servo gripper", &lines, &Toolbox::standard(), today());
    assert_eq!(p.id, "servo-gripper");
    assert_eq!(p.steps.len(), 7);
    let who: Vec<Owner> = p.steps.iter().map(|s| s.who).collect();
    assert_eq!(who, vec![Owner::Ai, Owner::Human, Owner::Ai, Owner::Human, Owner::Human, Owner::Ai, Owner::Ai]);
    assert_eq!(p.step(2).unwrap().after, vec![1]);
    assert_eq!(p.step(3).unwrap().after, vec![2]);
    assert_eq!(p.step(5).unwrap().parent, Some(4));
    assert_eq!(p.step(5).unwrap().after, vec![2, 3], "first child inherits the parent's prerequisites");
    assert_eq!(p.step(6).unwrap().after, vec![5]);
    assert_eq!(p.step(4).unwrap().after, vec![6], "parent waits for its last child");
    assert_eq!(p.step(7).unwrap().after, vec![2, 3], "in parallel shares the previous sibling's prerequisites");
    assert!(topo_order(&p).is_ok());
    assert_eq!(p.step(4).unwrap().title, "Flash and test on the bench");
}

// ------------------------------------------------------------ JSON

#[test]
fn tool_view_and_lenient_ops() {
    let v = tool_view(&sample());
    assert_eq!(v["plan"], "servo-gripper");
    assert_eq!(v["steps"][1]["t"], "Write PWM driver");
    assert_eq!(v["steps"][1]["after"], serde_json::json!([1]));
    assert_eq!(v["human_next"], serde_json::json!([1]));
    assert_eq!(v["waiting_on_human"], serde_json::json!([1]));
    let ops = parse_ops(&serde_json::json!([{"op": "done", "step": "2", "result": "ok"}, {"type": "log", "message": "hi"}, {"op": "add", "title": "x", "after": 1, "tools": "edit_file, run_check"}, {"action": "set-state", "n": 3, "status": "in progress"}])).unwrap();
    assert_eq!(ops[0], Op::SetState { n: 2, state: StateArg::Done, reason: None, result: Some("ok".into()) });
    assert_eq!(ops[1], Op::AddLog { text: "hi".into(), step: None });
    assert!(matches!(&ops[2], Op::AddStep { after, tools, .. } if after == &vec![1] && tools.len() == 2));
    assert!(matches!(ops[3], Op::SetState { state: StateArg::Doing, .. }));
    let e = parse_ops(&serde_json::json!({"ops": [{"op": "set_state", "state": "done"}]})).unwrap_err().to_string();
    assert!(e.contains("op #1 (set_state)") && e.contains("`n`") && e.contains("example"), "{e}");
    assert!(parse_ops(&serde_json::json!({"op": "fly"})).unwrap_err().to_string().contains("unknown op \"fly\""));
    assert!(parse_ops(&serde_json::json!({"op": "set_state", "n": 1, "state": "maybe"})).unwrap_err().to_string().contains("unknown state"));
    // Round trip through JSON.
    let op = Op::Link { from: NodeId::Step(2), to: NodeId::Board(1), kind: EdgeKind::Relates, label: "see".into() };
    assert_eq!(parse_ops(&serde_json::to_value(&op).unwrap()).unwrap(), vec![op]);
}

// ------------------------------------------------------------ store

#[test]
fn store_round_trip_history_and_undo() {
    let mut st = Store::open_in_memory().unwrap();
    assert_eq!(st.schema_version().unwrap(), crate::store::SCHEMA_VERSION);
    let id = st.import(SAMPLE, Actor::Human, t(8, 0)).unwrap();
    assert_eq!(id, "servo-gripper");
    let loaded = st.load(&id).unwrap();
    assert_eq!(loaded, sample());
    assert_eq!(export_markdown(&loaded), SAMPLE, "db keeps the Markdown layout for export");
    assert_eq!(st.import(SAMPLE, Actor::Human, t(8, 0)).unwrap(), "servo-gripper-2");
    st.apply(&id, Op::set_state(1, StateArg::Done), Actor::Human, t(9, 0)).unwrap();
    st.apply(&id, Op::AddBoardItem { item: BoardItem { kind: BoardKind::Sticky, text: "buy spare".into(), rect: Rect::new(10.0, 10.0, 100.0, 80.0), ..Default::default() } }, Actor::Ai, t(9, 1)).unwrap();
    st.apply(&id, Op::Place { node: NodeId::Step(2), rect: Rect::new(5.0, 6.0, 220.0, 90.0) }, Actor::Ai, t(9, 2)).unwrap();
    let p = st.load(&id).unwrap();
    assert_eq!(p.board.len(), 1);
    assert_eq!(p.step(2).unwrap().pos, Some(Rect::new(5.0, 6.0, 220.0, 90.0)));
    let hist = st.history(&id, 0).unwrap();
    assert_eq!(hist.len(), 4);
    assert_eq!(hist[1].op["op"], "set_state");
    assert_eq!(hist[2].actor, Actor::Ai);
    // Permission errors write nothing.
    assert!(st.apply(&id, Op::set_state(3, StateArg::Done), Actor::Ai, t(9, 3)).is_err());
    assert_eq!(st.history(&id, 0).unwrap().len(), 4);
    // Undo own change.
    st.undo_last(&id, Actor::Ai, t(9, 4)).unwrap();
    assert_eq!(st.load(&id).unwrap().step(2).unwrap().pos, None);
    st.undo_last(&id, Actor::Ai, t(9, 5)).unwrap();
    assert!(st.load(&id).unwrap().board.is_empty());
    // The latest live change is the human's: the AI cannot undo it.
    assert!(matches!(st.undo_last(&id, Actor::Ai, t(9, 6)), Err(WorkflowError::Permission(_))));
    st.undo_last(&id, Actor::Human, t(9, 7)).unwrap();
    assert_eq!(st.load(&id).unwrap().step(1).unwrap().state, State::Todo);
    assert_eq!(st.list().unwrap().len(), 2);
    assert!(st.delete(&id, Actor::Ai, t(9, 8)).is_err());
}

#[test]
fn migrates_a_v1_database() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".maker")).unwrap();
    {
        let mut c = rusqlite::Connection::open(dir.path().join(".maker/plans.db")).unwrap();
        crate::store::migrate_to(&mut c, 1).unwrap();
        assert_eq!(crate::store::schema_version(&c).unwrap(), 1);
        c.execute("INSERT INTO plans(id, title, goal, status) VALUES ('old', 'Old', 'g', 'active')", []).unwrap();
        c.execute("INSERT INTO steps(plan_id, n, ord, title, owner, state) VALUES ('old', 1, 0, 'Write it', 'ai', 'done')", []).unwrap();
    }
    let st = Store::open(dir.path()).unwrap();
    assert_eq!(st.schema_version().unwrap(), 2);
    let p = st.load("old").unwrap();
    assert_eq!(p.step(1).unwrap().state, State::Done);
    assert_eq!(p.step(1).unwrap().pos, None);
}

#[test]
fn markdown_mirror_never_clobbers_hand_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mut st = Store::open(dir.path()).unwrap();
    st.set_mirror(true).unwrap();
    let id = st.import(SAMPLE, Actor::Human, t(8, 0)).unwrap();
    let path = dir.path().join("plans/servo-gripper.md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SAMPLE);
    // A hand edit, then an app change: the file is left alone.
    let edited = SAMPLE.replace("- [ ] 1. Pick", "- [x] 1. Pick");
    std::fs::write(&path, &edited).unwrap();
    let a = st.apply(&id, Op::AddLog { text: "note".into(), step: None }, Actor::Ai, t(9, 0)).unwrap();
    assert!(matches!(a.mirror, crate::store::MirrorStatus::Conflict { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    // Importing merges the edit and keeps the AI's log line.
    st.import_mirror(&id, t(9, 1)).unwrap().unwrap();
    let p = st.load(&id).unwrap();
    assert_eq!(p.step(1).unwrap().state, State::Done);
    assert!(p.log.iter().any(|e| e.text == "note"));
    let disk = std::fs::read_to_string(&path).unwrap();
    assert!(disk.contains("ai: note") && disk.contains("- [x] 1. Pick"));
    // A broken file is reported and changes nothing.
    std::fs::write(&path, "---\nplan: servo-gripper\n## Steps\n").unwrap();
    assert!(matches!(st.import_mirror(&id, t(9, 2)), Err(WorkflowError::Parse { .. })));
    assert_eq!(st.load(&id).unwrap(), p);
    assert_eq!(slugify("  Servo Gripper v2!! "), "servo-gripper-v2");
    assert_eq!(slugify("***"), "plan");
}

#[test]
fn mirror_can_be_switched_on_and_reports_hand_edits_without_writing() {
    use crate::store::MirrorStatus;
    let dir = tempfile::tempdir().unwrap();
    let mut st = Store::open(dir.path()).unwrap();
    let id = st.import(SAMPLE, Actor::Human, t(8, 0)).unwrap();
    let path = dir.path().join("plans/servo-gripper.md");
    assert_eq!(st.mirror_status(&id).unwrap(), MirrorStatus::Off);
    // Turning it on writes every plan's file straight away.
    let written = st.enable_mirror(true).unwrap();
    assert_eq!(written.len(), 1);
    assert!(matches!(&written[0].1, MirrorStatus::Written { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SAMPLE);
    assert_eq!(st.mirror_status(&id).unwrap(), MirrorStatus::Unchanged);
    // A hand edit shows as a conflict; checking never touches the file.
    let edited = SAMPLE.replace("- [ ] 1. Pick", "- [x] 1. Pick");
    std::fs::write(&path, &edited).unwrap();
    assert!(matches!(st.mirror_status(&id).unwrap(), MirrorStatus::Conflict { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    st.import_mirror(&id, t(9, 1)).unwrap().unwrap();
    assert_eq!(st.mirror_status(&id).unwrap(), MirrorStatus::Unchanged);
    // A deleted file is reported, and the next change writes it again.
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(st.mirror_status(&id).unwrap(), MirrorStatus::Missing { .. }));
    // Off again: nothing is written, files stay.
    assert!(st.enable_mirror(false).unwrap().is_empty());
    assert!(!st.mirror_enabled().unwrap());
    assert_eq!(st.mirror_status(&id).unwrap(), MirrorStatus::Off);
    // A throwaway store has nowhere to mirror to.
    assert!(Store::open_in_memory().unwrap().enable_mirror(true).is_err());
}

// ------------------------------------------------------------ views

#[test]
fn kanban_moves_are_permission_checked_ops() {
    let p = sample();
    let b = kanban(&p, GroupBy::State);
    assert_eq!(b.columns.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["todo", "doing", "blocked", "done", "skipped"]);
    assert_eq!(b.columns[0].cards.len(), 4);
    assert!(!b.columns[0].cards[1].ready);
    let ops = move_card(&p, GroupBy::State, &CardMove { n: 1, from: None, to: "done".into(), index: 0 }).unwrap();
    assert_eq!(ops, vec![Op::set_state(1, StateArg::Done)]);
    let mut q = p.clone();
    assert!(matches!(q.apply_all(ops.clone(), Actor::Ai, t(9, 0)), Err(WorkflowError::Permission(_))), "the AI cannot drag a human card to Done");
    q.apply_all(ops, Actor::Human, t(9, 0)).unwrap();
    assert_eq!(kanban(&q, GroupBy::State).columns[3].cards[0].n, 1);
    let by_owner = kanban(&p, GroupBy::Owner);
    assert_eq!(by_owner.columns[0].cards.len(), 2);
    let ops = move_card(&p, GroupBy::Owner, &CardMove { n: 4, from: None, to: "human".into(), index: 0 }).unwrap();
    assert_eq!(ops[0], Op::Assign { n: 4, to: Owner::Human, reason: Some("moved on the board".into()) });
    assert_eq!(ops[1], Op::Reorder { n: 4, to_index: 0 });
    let tags = kanban(&import_markdown(HAND).unwrap(), GroupBy::Tag);
    assert_eq!(tags.columns[0].id, "parts");
}

#[test]
fn mindmap_tree_and_edits() {
    let lines: Vec<String> = ["Order parts", "  Order servo", "  Order PSU", "Write firmware"].iter().map(|s| s.to_string()).collect();
    let mut p = draft_from_outline("Gripper", &lines, &Toolbox::standard(), today());
    let tree = mindmap(&p);
    assert_eq!(tree.root.title, "Gripper");
    assert_eq!(tree.root.children.len(), 2);
    assert_eq!(tree.root.children[0].children.len(), 2);
    assert_eq!(tree.root.children[1].side, Some(Side::Left));
    let ops = mindmap_ops(&p, &MindEdit::AddChild { parent: "s4".into(), title: "Write servo driver".into() }).unwrap();
    p.apply_all(ops, Actor::Ai, t(9, 0)).unwrap();
    assert_eq!(mindmap(&p).root.children[1].children[0].title, "Write servo driver");
    let ops = mindmap_ops(&p, &MindEdit::Move { id: "s3".into(), parent: "goal".into(), index: 0 }).unwrap();
    p.apply_all(ops, Actor::Human, t(9, 1)).unwrap();
    assert_eq!(mindmap(&p).root.children[0].id, "s3");
}

#[test]
fn whiteboard_layout_and_canvas_edits() {
    let p = sample();
    let c = whiteboard(&p);
    let rects: Vec<Rect> = c.nodes.iter().map(|n| n.rect).collect();
    assert_eq!(rects[0], Rect::new(0.0, 0.0, STEP_W, STEP_H));
    assert_eq!(rects[1].x, STEP_W + GAP_X, "step 2 one layer right of step 1");
    assert_eq!(rects[3].x, 3.0 * (STEP_W + GAP_X));
    assert!(c.nodes.iter().all(|n| n.auto));
    assert_eq!(whiteboard(&p), c, "deterministic");
    assert_eq!(c.edges.iter().filter(|e| e.kind == EdgeKind::DependsOn).count(), 3);
    let mut q = p.clone();
    q.apply_all(canvas_ops(&q, &CanvasEdit::AddSticky { x: 0.0, y: 300.0, text: "spare horn?".into(), color: None }).unwrap(), Actor::Human, t(9, 0)).unwrap();
    q.apply_all(canvas_ops(&q, &CanvasEdit::Draw { points: vec![[0.0, 0.0], [10.0, 20.0]], color: None, width: None }).unwrap(), Actor::Human, t(9, 1)).unwrap();
    q.apply_all(canvas_ops(&q, &CanvasEdit::Group { ids: vec![NodeId::Board(1), NodeId::Board(2)], title: "ideas".into() }).unwrap(), Actor::Human, t(9, 2)).unwrap();
    assert_eq!(q.board_item(1).unwrap().group, Some(3));
    assert_eq!(q.board_item(3).unwrap().kind, BoardKind::Frame);
    q.apply_all(canvas_ops(&q, &CanvasEdit::Move { id: NodeId::Step(1), x: 50.0, y: 60.0 }).unwrap(), Actor::Ai, t(9, 3)).unwrap();
    assert_eq!(q.step(1).unwrap().pos, Some(Rect::new(50.0, 60.0, STEP_W, STEP_H)));
    q.apply_all(canvas_ops(&q, &CanvasEdit::Connect { from: NodeId::Board(1), to: NodeId::Step(3), kind: None, label: String::new() }).unwrap(), Actor::Human, t(9, 4)).unwrap();
    assert_eq!(q.links.len(), 1);
    let cyc = canvas_ops(&q, &CanvasEdit::Connect { from: NodeId::Step(1), to: NodeId::Step(4), kind: None, label: String::new() }).unwrap();
    assert!(matches!(q.apply_all(cyc, Actor::Human, t(9, 5)), Err(WorkflowError::Cycle(_))));
}

// ------------------------------------------------------------ delegate

fn tgt(class: AgentClass, m: &str, tier: Tier, ctx: u32, cost: Option<f64>) -> AgentTarget {
    AgentTarget { class, model_ref: m.into(), tier, context_tokens: ctx, cost_per_mtok_in: cost, cost_per_mtok_out: cost.map(|c| c * 5.0) }
}

fn targets() -> Vec<AgentTarget> {
    vec![
        tgt(AgentClass::Local, "lmstudio/qwen2.5-3b", Tier::Tiny, 8_000, None),
        tgt(AgentClass::Local, "lmstudio/qwen2.5-14b", Tier::Large, 32_000, None),
        tgt(AgentClass::Cluster, "rx580/llama3.1-8b", Tier::Small, 16_000, None),
        tgt(AgentClass::Cloud, "claude-sonnet", Tier::Cloud, 200_000, Some(3.0)),
    ]
}

fn req(from: &AgentTarget, want: Want) -> DelegateRequest {
    DelegateRequest { from: from.clone(), task: "Explain PWM deadband".into(), want, context: vec![], tools: vec!["read_file".into(), "edit_file".into(), "delegate".into()], max_tokens_out: 1000, parent_depth: 0, plan_step: None, result_shape: ResultShape::Text }
}

fn open_policy() -> DelegatePolicy {
    DelegatePolicy { allow_local_to_cloud: true, cloud_needs_approval: Approval::Never, ..Default::default() }
}

#[test]
fn pick_target_table() {
    let ts = targets();
    let tiny = &ts[0];
    let pol = open_policy();
    assert_eq!(pick_target(Need::Harder, tiny, &ts, &pol).unwrap().0.model_ref, "rx580/llama3.1-8b", "next tier up, private first");
    assert_eq!(pick_target(Need::Harder, &ts[1], &ts, &pol).unwrap().0.model_ref, "claude-sonnet", "only cloud is stronger");
    assert!(pick_target(Need::Harder, &ts[1], &ts, &DelegatePolicy::default()).is_none(), "local→cloud off by default");
    assert_eq!(pick_target(Need::Cheaper, &ts[3], &ts, &pol).unwrap().0.model_ref, "lmstudio/qwen2.5-3b");
    assert_eq!(pick_target(Need::Parallel, tiny, &ts, &pol).unwrap().0.class, AgentClass::Cluster);
    assert_eq!(pick_target(Need::LongContext, tiny, &ts, &pol).unwrap().0.model_ref, "claude-sonnet");
    assert_eq!(pick_target(Need::SecondOpinion, &ts[1], &ts, &DelegatePolicy::default()).unwrap().0.model_ref, "rx580/llama3.1-8b", "different family");
}

#[test]
fn delegate_privacy_rules() {
    let ts = targets();
    let pol = open_policy();
    let mut r = req(&ts[1], Want::Model("claude-sonnet".into()));
    r.context = vec![
        CtxItem { source: "notes/keys.md".into(), text_tokens: 100, local_only: true, tainted: false, has_secret_redactions: false },
        CtxItem { source: "src/main.cpp".into(), text_tokens: 500, local_only: false, tainted: false, has_secret_redactions: true },
        CtxItem { source: "https://forum/post".into(), text_tokens: 300, local_only: false, tainted: true, has_secret_redactions: false },
    ];
    let Decision::Run(b) = decide(&r, &ts, &pol, &Ledger::new()) else { panic!("should run") };
    assert_eq!(b.context, vec!["src/main.cpp (redacted)"]);
    assert_eq!(b.withheld.len(), 2);
    assert!(b.withheld[0].1.contains("local-only"));
    assert!(b.withheld[1].1.contains("web"));
    assert_eq!(b.tools, vec!["read_file"], "read-only scope, never more than the parent");
    // Task that names the local-only source: refuse and suggest a private model.
    r.task = "Summarize notes/keys.md".into();
    let Decision::Refuse { reason } = decide(&r, &ts, &pol, &Ledger::new()) else { panic!() };
    assert!(reason.contains("local-only") && reason.contains("qwen2.5-14b"), "{reason}");
    // Tainted allowed when the policy says so.
    r.task = "Explain".into();
    let Decision::Run(b) = decide(&r, &ts, &DelegatePolicy { strip_tainted_for_cloud: false, ..pol.clone() }, &Ledger::new()) else { panic!() };
    assert_eq!(b.context.len(), 2);
    // Local → cloud off by default.
    assert!(matches!(decide(&req(&ts[1], Want::Model("claude-sonnet".into())), &ts, &DelegatePolicy::default(), &Ledger::new()), Decision::Refuse { .. }));
}

#[test]
fn delegate_cloud_to_local_and_approvals() {
    let ts = targets();
    let mut r = req(&ts[3], Want::Class(AgentClass::Local));
    r.context = vec![CtxItem { source: "notes/private.md".into(), text_tokens: 50, local_only: true, tainted: false, has_secret_redactions: false }];
    let Decision::NeedApproval { prompt, then } = decide(&r, &ts, &DelegatePolicy::default(), &Ledger::new()) else { panic!() };
    assert!(then.reads_local_only);
    assert!(prompt.text.contains("local-only"));
    assert_eq!(then.target.model_ref, "lmstudio/qwen2.5-14b");
    assert!(matches!(decide(&r, &ts, &DelegatePolicy { local_results_to_cloud: Approval::Deny, ..Default::default() }, &Ledger::new()), Decision::Refuse { .. }));
    let child = ChildResult { id: "c1".into(), target: then.target.clone(), task: r.task.clone(), depth: 1, ok: true, text: "x".repeat(4000), tokens_in: 100, tokens_out: 1000, usd: None, sources_read: vec!["notes/private.md".into()], read_local_only: true, result_shape: ResultShape::Text };
    let f = fold_result(&child, AgentClass::Cloud, 200);
    assert!(f.contains_local_only && f.truncated);
    assert!(f.text.starts_with("[sub-agent output"));
    assert!(f.text.contains("stash:c1"));
    assert!(crate::handoff::estimate_tokens(&f.text) <= 230);
    assert!(!fold_result(&child, AgentClass::Local, 5000).contains_local_only);
    // Cloud approval once per thread, with an estimate.
    let pol = DelegatePolicy { allow_local_to_cloud: true, ..Default::default() };
    let r2 = req(&ts[0], Want::Model("claude-sonnet".into()));
    let Decision::NeedApproval { prompt, .. } = decide(&r2, &ts, &pol, &Ledger::new()) else { panic!() };
    assert!(prompt.est_usd.unwrap() > 0.0 && prompt.text.contains("about $"));
    let mut l = Ledger::new();
    l.approve_cloud();
    assert!(matches!(decide(&r2, &ts, &pol, &l), Decision::Run(_)));
}

#[test]
fn delegate_limits_budgets_and_loops() {
    let ts = targets();
    let pol = open_policy();
    let mut r = req(&ts[0], Want::Auto { reason: Need::Harder });
    r.parent_depth = 2;
    assert!(matches!(decide(&r, &ts, &pol, &Ledger::new()), Decision::Refuse { reason } if reason.contains("too deep")));
    r.parent_depth = 1;
    let Decision::Run(b) = decide(&r, &ts, &pol, &Ledger::new()) else { panic!() };
    assert!(!b.tools.contains(&"delegate".to_string()) && b.system.contains("cannot delegate further"));
    // Loop: same model, same task.
    let mut l = Ledger::new();
    l.start(&b);
    l.record(&ChildResult { id: "1".into(), target: b.target.clone(), task: b.task.clone(), depth: 2, ok: true, text: "ok".into(), tokens_in: 10, tokens_out: 10, usd: None, sources_read: vec![], read_local_only: false, result_shape: ResultShape::Text });
    assert!(matches!(decide(&r, &ts, &pol, &l), Decision::Refuse { reason } if reason.contains("loop")));
    assert_eq!(l.summary().children, 1);
    // Fan-out and parallel limits.
    let mut l = Ledger { turn_started: 4, ..Default::default() };
    assert!(matches!(decide(&req(&ts[0], Want::Auto { reason: Need::Harder }), &ts, &pol, &l), Decision::Refuse { reason } if reason.contains("this turn")));
    l = Ledger { running: 2, ..Default::default() };
    assert!(matches!(decide(&req(&ts[0], Want::Auto { reason: Need::Harder }), &ts, &pol, &l), Decision::Refuse { reason } if reason.contains("still running")));
    // Budgets.
    let l = Ledger { cloud_usd: 0.999, ..Default::default() };
    assert!(matches!(decide(&req(&ts[0], Want::Model("claude-sonnet".into())), &ts, &pol, &l), Decision::Refuse { reason } if reason.contains("cloud budget")));
    let mut big = req(&ts[0], Want::Model("lmstudio/qwen2.5-3b".into()));
    big.context = vec![CtxItem { source: "dump.log".into(), text_tokens: 9_000, local_only: false, tainted: false, has_secret_redactions: false }];
    assert!(matches!(decide(&big, &ts, &pol, &Ledger::new()), Decision::Refuse { reason } if reason.contains("window")));
    // Allow-list.
    let pol2 = DelegatePolicy { cloud_models_allowed: vec!["gpt-x".into()], ..pol.clone() };
    assert!(matches!(decide(&req(&ts[0], Want::Model("claude-sonnet".into())), &ts, &pol2, &Ledger::new()), Decision::Refuse { reason } if reason.contains("allowed")));
}

#[test]
fn delegate_for_plan_steps_and_tool_args() {
    let ts = targets();
    let mut p = sample();
    p.apply(Op::set_state(1, StateArg::Done), Actor::Human, t(9, 0)).unwrap();
    let mut r = req(&ts[0], Want::Auto { reason: Need::Harder });
    r.plan_step = Some(("servo-gripper".into(), 2));
    r.tools = vec!["read_file".into(), "edit_file".into(), "run_check".into()];
    let Decision::Run(b) = decide_for_step(&r, &p, &ts, &DelegatePolicy { child_tools: ToolScope::SameAsParent, ..open_policy() }, &Ledger::new()) else { panic!() };
    assert!(b.task.contains("STEP 2") && b.task.contains("CHECK: build"));
    assert_eq!(b.tools, vec!["edit_file", "run_check"], "limited to the step's @tools");
    let child = ChildResult { id: "c9".into(), target: b.target.clone(), task: b.task.clone(), depth: 1, ok: true, text: "Driver written, build passed".into(), tokens_in: 1, tokens_out: 1, usd: None, sources_read: vec![], read_local_only: false, result_shape: ResultShape::Text };
    let ops = ops_from_child(&("servo-gripper".into(), 2), Owner::Ai, &child);
    p.apply_all(ops, Actor::Ai, t(9, 1)).unwrap();
    assert_eq!(p.step(2).unwrap().state, State::Done);
    // A child never closes a human step: only a log entry, and apply would refuse anyway.
    let ops = ops_from_child(&("servo-gripper".into(), 3), Owner::Human, &child);
    assert_eq!(ops.len(), 1);
    assert!(p.apply(Op::set_state(3, StateArg::Done), Actor::Ai, t(9, 2)).is_err());
    let schema = delegate_tool_schema(&ts);
    assert_eq!(schema["parameters"]["properties"]["model"]["enum"][3], "claude-sonnet");
    let a = parse_delegate_args(&serde_json::json!({"task": "check this", "want": "second-opinion", "context_sources": "a.c, b.c", "result_shape": "findings"})).unwrap();
    assert_eq!(a.want, Want::Auto { reason: Need::SecondOpinion });
    assert_eq!(a.context_sources, vec!["a.c", "b.c"]);
    assert_eq!(a.result_shape, ResultShape::Findings);
    assert_eq!(parse_delegate_args(&serde_json::json!({"task": "x", "model": "claude-sonnet"})).unwrap().want, Want::Model("claude-sonnet".into()));
    assert!(parse_delegate_args(&serde_json::json!({"want": "harder"})).unwrap_err().to_string().contains("task"));
    assert!(parse_delegate_args(&serde_json::json!({"task": "x", "want": "psychic"})).is_err());
}
