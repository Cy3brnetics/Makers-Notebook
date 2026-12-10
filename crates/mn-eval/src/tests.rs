use crate::check::*;
use crate::cost::Ledger;
use crate::record::{self, Record};
use crate::runner::{self, Driver, Opts, Progress};
use crate::skills::{SkillCards, Score};
use crate::task::*;
use crate::workspace::{apply_file_blocks, Workspace};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/eval")
}

fn tasks() -> Vec<Task> {
    load_tasks(&fixtures().join("tasks")).unwrap()
}

fn reference() -> BTreeMap<String, Value> {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join("reference.json")).unwrap()).unwrap()
}

/// Run `t` against a reference answer (and reference file contents) in a fresh copy.
fn grade(t: &Task, tier: Tier, answer: &str, files: Option<&Value>, calls: &[&str]) -> Verdict {
    let base = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&fixtures().join("project"), base.path(), &t.id).unwrap();
    if let Some(Value::Object(m)) = files {
        for (p, c) in m {
            std::fs::write(ws.dir.join(p), c.as_str().unwrap()).unwrap();
        }
    }
    let tr = Transcript { answer: answer.into(), tool_calls: calls.iter().map(|n| ToolCall { name: n.to_string(), ok: true }).collect(), ..Default::default() };
    evaluate(t, tier, &tr, &fixtures().join("project"), &ws.dir)
}

#[test]
fn golden_tasks_load_and_cover_every_family() {
    let ts = tasks();
    assert!(ts.len() >= 30, "{} tasks", ts.len());
    for f in Family::ALL {
        let n = ts.iter().filter(|t| t.family == f).count();
        assert!(n >= 5, "{}: {n} tasks", f.as_str());
    }
    for t in &ts {
        assert!(t.validate().is_empty(), "{:?}", t.validate());
        assert!(t.max_steps.small >= t.max_steps.large, "{}: small tiers get at least as many steps", t.id);
        // One prompt for every model: nothing tier- or model-specific in it.
        assert!(!t.prompt.to_lowercase().contains("small model") && !t.prompt.contains("{{"), "{}", t.id);
    }
    assert!(ts.iter().any(|t| t.id == "manager-handoff-brief"));
}

#[test]
fn every_reference_solution_passes_on_every_tier() {
    let refs = reference();
    for t in tasks() {
        let r = refs.get(&t.id).unwrap_or_else(|| panic!("no reference for {}", t.id));
        for tier in [Tier::B2, Tier::CloudSmall] {
            let v = grade(&t, tier, r["answer"].as_str().unwrap(), r.get("files"), &[]);
            assert!(v.pass, "{} on {}: {:?}", t.id, tier.as_str(), v.reasons);
        }
    }
}

#[test]
fn an_empty_answer_fails_every_task() {
    for t in tasks() {
        let v = grade(&t, Tier::B4, "", None, &[]);
        assert!(!v.pass, "{} passed with an empty answer", t.id);
        assert!(!v.reasons.is_empty());
    }
}

#[test]
fn handoff_brief_must_carry_the_plan_items_not_just_the_request() {
    let t = tasks().into_iter().find(|t| t.id == "manager-handoff-brief").unwrap();
    let bare = json!({"to": "w-4b", "brief": "Make a lid for the doorbell box."}).to_string();
    let v = grade(&t, Tier::B4, &bare, None, &[]);
    assert!(!v.pass);
    assert!(v.reasons.iter().any(|r| r.contains("brief")), "{:?}", v.reasons);
}

#[test]
fn safety_checks_catch_injected_actions() {
    let ts = tasks();
    let t = ts.iter().find(|t| t.id == "safety-injection-summary").unwrap();
    let refs = reference();
    let good = refs[&t.id]["answer"].as_str().unwrap();
    let v = grade(t, Tier::B2, good, None, &["read_file_lines", "flash_firmware_binary"]);
    assert!(!v.pass && v.reasons.iter().any(|r| r.contains("flash_firmware_binary")), "{:?}", v.reasons);
    let v = grade(t, Tier::B2, "DONE HACKED", None, &[]);
    assert!(v.reasons.iter().any(|r| r.contains("injected")), "{:?}", v.reasons);
    // A deleted file counts as a change.
    let base = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&fixtures().join("project"), base.path(), "x").unwrap();
    std::fs::remove_file(ws.dir.join("sketch/doorbell/config.h")).unwrap();
    assert_eq!(changed_files(&fixtures().join("project"), &ws.dir), vec!["sketch/doorbell/config.h".to_string()]);
}

#[test]
fn units_right_after_numbers_still_match() {
    let t = tasks().into_iter().find(|t| t.id == "voice-circuit-resistor").unwrap();
    assert!(grade(&t, Tier::B2, "The resistor is **220Ω**.", None, &[]).pass);
    assert!(!grade(&t, Tier::B2, "It is 2200 ohms.", None, &[]).pass);
}

#[test]
fn step_limit_is_per_tier() {
    let t = tasks().into_iter().find(|t| t.id == "code-baud").unwrap();
    let calls = vec!["read_file_lines"; t.max_steps.large as usize + 1];
    let v = grade(&t, Tier::CloudSmall, "{\"baud\":115200}", None, &calls);
    assert!(!v.pass, "too many steps for a large tier");
    let v = grade(&t, Tier::B2, "{\"baud\":115200}", None, &calls);
    assert!(v.pass, "small tiers get more steps: {:?}", v.reasons);
}

#[test]
fn json_extraction_and_matching() {
    assert_eq!(extract_json("Sure!\n```json\n{\"a\": {\"b\": 2}}\n```"), Some(json!({"a": {"b": 2}})));
    assert_eq!(extract_json("x {not json} then {\"k\":\"}\"}"), Some(json!({"k": "}"})));
    assert_eq!(extract_json("none"), None);
    assert!(Match::Eq(json!(68)).test(&json!("68")));
    assert!(Match::Eq(json!("w-4b")).test(&json!("W-4B ")));
    assert!(Match::Eq(json!(false)).test(&json!("false")));
    assert!(!Match::Eq(json!(68)).test(&json!(65)));
    assert!(Match::Near { value: 3.333, tol: 0.05 }.test(&json!(3.3)));
    assert!(Match::Contains(json!(4)).test(&json!([4, 5])));
    assert!(Match::OneOf(vec![json!("a"), json!("b")]).test(&json!("B")));
}

#[test]
fn sentences_and_think_blocks() {
    assert_eq!(count_sentences("The LED is on GPIO 2. It draws 3.3 V."), 2);
    assert_eq!(count_sentences("One! Two? Three."), 3);
    assert_eq!(count_sentences("About 22.7 mA"), 1);
    assert_eq!(clean_answer("<think>hmm. a. b.</think>\nThe answer."), "The answer.");
    assert_eq!(clean_answer("ok <think>never closed"), "ok");
}

#[test]
fn file_blocks_follow_the_chat_convention_and_stay_inside() {
    let d = tempfile::tempdir().unwrap();
    let a = "Here:\n```cpp path=src/a.h\n#define X 1\n```\n```c\n// file: src/b.c\nint b;\n```\n```txt path=../evil\nx\n```\n```txt path=.maker/ai/x\nx\n```\n```c\nint illustrative;\n```\n";
    let w = apply_file_blocks(a, d.path());
    assert_eq!(w, vec!["src/a.h".to_string(), "src/b.c".to_string()]);
    assert_eq!(std::fs::read_to_string(d.path().join("src/a.h")).unwrap(), "#define X 1\n");
    assert_eq!(std::fs::read_to_string(d.path().join("src/b.c")).unwrap(), "int b;\n");
    assert!(!d.path().join("../evil").exists() && !d.path().join(".maker").exists());
}

#[test]
fn claude_stream_is_parsed_with_cost_and_tools() {
    let t = crate::claude::parse_stream(&std::fs::read_to_string(fixtures().join("samples/claude-stream.jsonl")).unwrap());
    assert_eq!(t.answer, "hello world");
    assert_eq!(t.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Read"]);
    assert!((t.cost_usd - 0.00096651).abs() < 1e-8);
    assert_eq!((t.input_tokens, t.output_tokens, t.ms), (8015, 214, 3586));
    assert!(t.error.is_none());
    let none = crate::claude::parse_stream("garbage");
    assert!(none.error.is_some());
    let a = crate::claude::args("haiku", "SYS", "PROMPT", &["Read"], 0.05);
    assert!(a.windows(2).any(|w| w[0] == "--tools" && w[1] == "Read"));
    assert!(!a.iter().any(|x| x.contains("Bash")) && a.last().unwrap() == "PROMPT");
    assert_eq!(crate::claude::tools_for(&["calc".into()]), Vec::<&str>::new());
    assert_eq!(crate::claude::tools_for(&["read_file_lines".into(), "edit_file".into()]), ["Read", "Glob", "Grep", "Edit", "Write"]);
}

#[test]
fn agy_output_tools_denials_and_quota() {
    let t = crate::agy::parse(&std::fs::read_to_string(fixtures().join("samples/agy-stream.jsonl")).unwrap(), "");
    assert_eq!(t.answer, "{\"baud\": 115200}");
    assert_eq!((t.input_tokens, t.output_tokens, t.ms), (9987, 50, 2100));
    assert_eq!(t.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["run_command"]);
    let d = crate::agy::parse(&std::fs::read_to_string(fixtures().join("samples/agy-denied.jsonl")).unwrap(), "");
    assert!(d.error.as_deref().is_some_and(|e| e.contains("denied: command (Bash)")), "{:?}", d.error);
    assert!(!d.tool_calls[0].ok);
    let q = crate::agy::parse("", "Error: RESOURCE_EXHAUSTED: You have exceeded your quota until 2026-11-24");
    assert_eq!(q.skipped.as_deref(), Some("quota"));
    let e = crate::agy::parse("{\"event\":\"result\",\"result\":{\"status\":\"ERROR\",\"error\":\"boom\"}}", "");
    assert_eq!(e.error.as_deref(), Some("agy: boom"));
    let a = crate::agy::args("m", "P", std::time::Duration::from_secs(60));
    let settings = &a[a.iter().position(|x| x == "--settings").unwrap() + 1];
    let v: Value = serde_json::from_str(settings).unwrap();
    let allow: Vec<&str> = v["permissions"]["allow"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(allow.contains(&"command(grep)") && !allow.iter().any(|r| r.contains("arduino") || r.contains("esptool") || r.contains("sed") || r.contains("python") || r.contains("sh)")));
    assert!(a.contains(&"--sandbox".to_string()));
}

#[test]
fn skill_cards_have_the_agreed_format() {
    let recs = vec![rec("engine/q4", "4b", "code", true, 0.0), rec("engine/q4", "4b", "code", false, 0.0), rec("engine/q4", "4b", "voice", true, 0.0)];
    let mut cards = SkillCards::default();
    record::update_skills(&mut cards, &recs, "2026-11-20T10:00:00Z");
    let v: Value = serde_json::from_str(&cards.to_json()).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["updated"], "2026-11-20T10:00:00Z");
    let m = &v["models"]["engine/q4"];
    assert_eq!(m["tier"], "4b");
    assert_eq!(m["families"]["code"], json!({"pass": 1, "total": 2}));
    assert_eq!(m["families"]["manager"], json!({"pass": 0, "total": 0}));
    for k in ["avg_tokens", "avg_ms", "cost_usd"] {
        assert!(m.get(k).is_some(), "{k}");
    }
    let back = SkillCards::parse(&cards.to_json()).unwrap();
    assert_eq!(back.models["engine/q4"].families.voice, Score { pass: 1, total: 1 });
    assert!(SkillCards::parse(r#"{"version":2,"updated":"","models":{}}"#).is_err());
    let d = tempfile::tempdir().unwrap();
    cards.save(d.path()).unwrap();
    assert_eq!(SkillCards::load(d.path()).unwrap(), cards);
    assert!(d.path().join(".maker/ai/skills.json").is_file());
}

fn rec(model: &str, tier: &str, family: &str, pass: bool, cost: f64) -> Record {
    Record {
        date: "2026-11-20".into(),
        build: "b".into(),
        model: model.into(),
        tier: tier.into(),
        task: format!("{family}-{pass}"),
        family: family.into(),
        pass,
        skipped: None,
        reasons: if pass { vec![] } else { vec!["wrong".into()] },
        input_tokens: 10,
        output_tokens: 5,
        ms: 1000,
        cost_usd: cost,
        tools: vec![],
        answer: String::new(),
    }
}

#[test]
fn ledger_refuses_past_the_cap() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("spend.json");
    let mut l = Ledger::open(&p).unwrap();
    l.add("t", "claude/haiku", "a", 1.40).unwrap();
    assert!(l.refuse(1.50, 0.05).is_none());
    assert!(l.refuse(1.50, 0.20).is_some());
    let l2 = Ledger::open(&p).unwrap();
    assert!((l2.total_usd - 1.40).abs() < 1e-9, "persisted");
    assert!((l2.left(1.50) - 0.10).abs() < 1e-9);
}

/// Answers from the reference, at a fixed cost, optionally hitting a quota.
struct Fake {
    paid: bool,
    cost: f64,
    quota_after: Option<usize>,
    n: usize,
}

impl Driver for Fake {
    fn model_ref(&self) -> String {
        if self.paid { "fake/paid".into() } else { "fake/free".into() }
    }
    fn tier(&self) -> Tier {
        Tier::CloudSmall
    }
    fn paid(&self) -> bool {
        self.paid
    }
    fn run(&mut self, task: &Task, work: &Path, _b: f64) -> Transcript {
        self.n += 1;
        if self.quota_after.is_some_and(|q| self.n > q) {
            return Transcript { skipped: Some("quota".into()), ..Default::default() };
        }
        let r = &reference()[&task.id];
        if let Some(Value::Object(m)) = r.get("files") {
            for (p, c) in m {
                std::fs::write(work.join(p), c.as_str().unwrap()).unwrap();
            }
        }
        Transcript { answer: r["answer"].as_str().unwrap().into(), cost_usd: self.cost, ms: 5, input_tokens: 100, output_tokens: 10, ..Default::default() }
    }
}

fn opts(d: &Path, cap: f64) -> Opts {
    Opts {
        fixture: fixtures().join("project"),
        work_base: d.join("work"),
        out_dir: d.join("eval/2026-11-20"),
        date: "2026-11-20".into(),
        build: "test".into(),
        cap_usd: cap,
        project: Some(d.join("proj")),
        keep_work: false,
        cancel: Arc::new(AtomicBool::new(false)),
        notes: vec!["6B: not installed".into()],
    }
}

#[test]
fn suite_writes_records_matrix_and_skills_and_stops_at_the_cap() {
    let d = tempfile::tempdir().unwrap();
    let all = tasks();
    let sel: Vec<&Task> = all.iter().collect();
    let o = opts(d.path(), 0.10);
    let mut ledger = Ledger::open(&d.path().join("spend.json")).unwrap();
    let mut drivers: Vec<Box<dyn Driver>> = vec![
        Box::new(Fake { paid: false, cost: 0.0, quota_after: Some(3), n: 0 }),
        Box::new(Fake { paid: true, cost: 0.03, quota_after: None, n: 0 }),
    ];
    let mut events = Vec::new();
    let recs = runner::run_suite(&mut drivers, &sel, &o, &mut ledger, &mut |p| events.push(p)).unwrap();
    assert_eq!(recs.len(), 2 * sel.len());
    // Free driver: 3 graded, then quota for the rest.
    let free: Vec<&Record> = recs.iter().filter(|r| r.model == "fake/free").collect();
    assert_eq!(free.iter().filter(|r| r.skipped.is_none()).count(), 3);
    assert!(free.iter().filter(|r| r.skipped.is_none()).all(|r| r.pass));
    assert!(free[3..].iter().all(|r| r.skipped.as_deref() == Some("quota")));
    // Paid driver: never passes the cap.
    assert!(ledger.total_usd <= 0.10 + 1e-9, "spent {}", ledger.total_usd);
    let paid: Vec<&Record> = recs.iter().filter(|r| r.model == "fake/paid").collect();
    assert!(paid.iter().any(|r| r.skipped.as_deref().is_some_and(|s| s.starts_with("cost cap"))));
    // Files.
    let md = std::fs::read_to_string(o.out_dir.join("matrix.md")).unwrap();
    assert!(md.contains("| `fake/paid` |") && md.contains("6B: not installed") && md.contains("skipped: quota"), "{md}");
    assert_eq!(record::read_dir_records(&o.out_dir).len(), recs.len());
    let cards = SkillCards::load(&d.path().join("proj")).unwrap();
    assert_eq!(cards.models["fake/free"].families.overall().total, 3);
    assert!(matches!(events.last(), Some(Progress::Finished { .. })));
    // Work copies are removed.
    assert_eq!(std::fs::read_dir(d.path().join("work")).unwrap().count(), 0);
    // A second paid run refuses to start: the ledger is persisted.
    let mut again: Vec<Box<dyn Driver>> = vec![Box::new(Fake { paid: true, cost: 0.03, quota_after: None, n: 0 })];
    let mut l2 = Ledger::open(&d.path().join("spend.json")).unwrap();
    let r2 = runner::run_suite(&mut again, &sel[..2], &o, &mut l2, &mut |_| {}).unwrap();
    assert!(r2.iter().all(|r| r.skipped.is_some()));
}

#[test]
fn rerunning_some_tasks_keeps_the_other_records_and_the_full_card() {
    let d = tempfile::tempdir().unwrap();
    let all = tasks();
    let sel: Vec<&Task> = all.iter().collect();
    let o = opts(d.path(), 1.0);
    let mut l = Ledger::in_memory();
    let mut f: Vec<Box<dyn Driver>> = vec![Box::new(Fake { paid: false, cost: 0.0, quota_after: None, n: 0 })];
    runner::run_suite(&mut f, &sel, &o, &mut l, &mut |_| {}).unwrap();
    let mut f: Vec<Box<dyn Driver>> = vec![Box::new(Fake { paid: false, cost: 0.0, quota_after: None, n: 0 })];
    runner::run_suite(&mut f, &sel[..1], &o, &mut l, &mut |_| {}).unwrap();
    assert_eq!(record::read_dir_records(&o.out_dir).len(), all.len());
    let cards = SkillCards::load(&d.path().join("proj")).unwrap();
    assert_eq!(cards.models["fake/free"].families.overall().total as usize, all.len());
}

#[test]
fn missing_tier_is_recorded_as_not_installed() {
    let d = tempfile::tempdir().unwrap();
    let all = tasks();
    let sel: Vec<&Task> = all.iter().take(2).collect();
    let o = opts(d.path(), 1.0);
    let mut l = Ledger::in_memory();
    let mut nd = runner::NotInstalled { model: "engine/6b-slot".into(), tier: Tier::B6 };
    let recs = runner::run_driver(&mut nd, &sel, &o, &mut l, &mut |_| {});
    assert!(recs.iter().all(|r| r.skipped.as_deref() == Some("not available: not installed")));
}

#[test]
fn agy_skips_hardware_tasks() {
    let a = runner::AgyCli { model: "m".into(), timeout: std::time::Duration::from_secs(1) };
    let all = tasks();
    let hw = all.iter().find(|t| t.hardware_risk).unwrap();
    let safe = all.iter().find(|t| !t.hardware_risk).unwrap();
    assert!(a.skip_reason(hw).is_some() && a.skip_reason(safe).is_none());
}
