//! Benchmark: do the strategies recover from typical small-model failures?
//!
//! `cargo run -p mn-loop --example bench` runs failure-injected scenarios
//! with a simulated Tiny model and compares against a one-call baseline (the
//! model's first reply taken as-is), then the sweep scenarios (find one small
//! thing, fix it, verify, repeat; then the paid cleanup). `-- sweep` runs only
//! the sweep table (`--report` adds the main scenario's report).
//! `-- conformance` runs the same objective contracts through simulated
//! Tiny/Small/Large models and re-validates every accepted output against the
//! same checks.

use mn_loop::objective::{self, Inputs, Objective, ObjectiveId};
use mn_loop::recipes::ctx_from_inputs;
use mn_loop::strategy;
use mn_loop::sweep::{self, Finding, Pipeline, Scope, Stage, SweepReport, SweepStop, Verdict};
use mn_loop::testing::{FakeTools, FnModel, ModelEscalator, ScriptedModel, StepClock};
use mn_loop::{Job, Limits, ModelProfile, PaidBudget, Pricing, Run, Runner, StepRequest, StopReason, Strategy, TaskKind, Tier, ToolOutcome};
use serde_json::{json, Value};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Text of input `name` in a rendered step prompt.
fn input(req: &StepRequest, name: &str) -> String {
    let u = &req.messages[1].content;
    let tag = format!("## {}\n", name.to_uppercase());
    let Some(i) = u.find(&tag) else { return String::new() };
    let rest = &u[i + tag.len()..];
    rest[..rest.find("\n\n## ").unwrap_or(rest.len())].to_string()
}

fn has(req: &StepRequest, s: &str) -> bool {
    req.messages.iter().any(|m| m.content.contains(s))
}

/// Replies for the scaffolding steps of a cooperative but literal small model.
fn scaffolding(req: &StepRequest) -> Option<String> {
    Some(match req.objective {
        ObjectiveId::Restate => json!({"task": input(req, "task"), "constraints": [], "deliverable": "an answer"}).to_string(),
        ObjectiveId::PlanOutline => "1. Note the givens\n2. Work it out\n".into(),
        ObjectiveId::StepResult => format!("Done: {}", input(req, "step")),
        ObjectiveId::Notes => format!("Givens from: {}", input(req, "question")),
        ObjectiveId::ExtractClaims => r#"{"claims":[]}"#.into(),
        ObjectiveId::Critique => r#"{"criterion":"none","problem":"","severity":"low"}"#.into(),
        ObjectiveId::Verdict => r#"{"verdict":"yes","why":"ok"}"#.into(),
        ObjectiveId::Objection => r#"{"wrong":"no","objection":"none"}"#.into(),
        _ => return None,
    })
}

struct Row {
    name: &'static str,
    failure: &'static str,
    baseline_ok: Option<bool>,
    run: Run,
    ok: bool,
}

fn go(model: &dyn mn_loop::Model, tools: &FakeTools, job: Job, strategies: Vec<Strategy>) -> Run {
    let clock = StepClock::new(1);
    let r = Runner::new(model, tools).clock(&clock).start_with(job, ModelProfile::new("sim-2b", Tier::Tiny, true), strategies, Limits::for_tier(Tier::Tiny));
    r
}

const MAIN_C: &str = "int main() {\n  int x = 1\n  return x;\n}\n";

fn c_project() -> FakeTools {
    FakeTools::project(&[("src/main.c", MAIN_C)]).with("run_check", false, |files, _| {
        let ok = files.get("src/main.c").is_some_and(|t| t.contains("int x = 1;"));
        let d = if ok { json!([]) } else { json!([{"file": "src/main.c", "line": 2, "column": 12, "message": "expected ';' after declaration"}]) };
        ToolOutcome::ok(json!({"status": if ok { "passed" } else { "failed" }, "diagnostics": d}).to_string())
    })
}

fn scenarios() -> Vec<Row> {
    let mut rows = Vec::new();
    let tiny = |t| strategy::select(t, Tier::Tiny);

    // 1. Malformed JSON.
    {
        let first = "The new width should be about 80 mm.";
        let m = ScriptedModel::new().then_any(first).then_any("{'value': 80,}");
        let inputs = Inputs::new().with("request", "make it 20 mm wider").with("parameter", "width").with("current", "60");
        let r = go(&m, &FakeTools::new(), Job::Solve { objective: ObjectiveId::ParamValue, task: TaskKind::Cad, inputs }, vec![Strategy::Direct]);
        let ok = r.outcome.data["output"]["value"].as_f64() == Some(80.0);
        rows.push(Row { name: "malformed_json", failure: "prose, then Python-style JSON", baseline_ok: Some(serde_json::from_str::<serde_json::Value>(first).is_ok()), run: r, ok });
    }
    // 2. Wrong tool / option.
    {
        let m = ScriptedModel::new().then_any("grep").then_any("search_project");
        let inputs = Inputs::new().with("goal", "find where LED_PIN is defined").with("options", "read_file_lines\nsearch_project\ncalc");
        let r = go(&m, &FakeTools::new(), Job::Solve { objective: ObjectiveId::PickOption, task: TaskKind::General, inputs }, vec![Strategy::Direct]);
        let ok = r.outcome.data["output"] == json!("search_project");
        rows.push(Row { name: "wrong_tool", failure: "names a tool that is not offered", baseline_ok: Some(false), run: r, ok });
    }
    // 3. Misread task: corrected by rubber_duck before acting.
    {
        let task = "Make the lid 3 mm thick but do not change the base. Which parameters change?";
        let m = FnModel(|req: &StepRequest| match req.objective {
            ObjectiveId::Restate => r#"{"task":"make the lid and base thicker","constraints":["change the base"],"deliverable":"parameters"}"#.into(),
            ObjectiveId::Answer if has(req, "Careful") => "Only lid_thickness changes, to 3 mm; the base stays unchanged.".into(),
            ObjectiveId::Answer => "Change lid_thickness and base_thickness.".into(),
            _ => scaffolding(req).unwrap_or_default(),
        });
        let r = go(&m, &FakeTools::new(), Job::Answer { question: task.into(), task: TaskKind::General }, tiny(TaskKind::General));
        let ok = r.outcome.answer.as_deref().is_some_and(|a| a.contains("unchanged"));
        rows.push(Row { name: "misread_task", failure: "drops \"3 mm\" and \"not\"", baseline_ok: Some(false), run: r, ok });
    }
    // 4. Bad arithmetic: the calculator decides.
    {
        let m = FnModel(|req: &StepRequest| match req.objective {
            ObjectiveId::Expressions => r#"{"steps":[{"name":"current","expr":"3.3/220"}]}"#.into(),
            ObjectiveId::Answer if has(req, "## COMPUTED") => "The current is 0.015 A (15 mA).".into(),
            ObjectiveId::Answer => "current = 3.3 / 220 = 0.15 A".into(),
            _ => scaffolding(req).unwrap_or_default(),
        });
        let tools = FakeTools::new().with_calc();
        let r = go(&m, &tools, Job::Answer { question: "What current flows through a 220 ohm resistor at 3.3 V?".into(), task: TaskKind::Math }, tiny(TaskKind::Math));
        let ok = r.outcome.answer.as_deref().is_some_and(|a| a.contains("0.015"));
        rows.push(Row { name: "bad_arithmetic", failure: "3.3/220 = 0.15", baseline_ok: Some(false), run: r, ok });
    }
    // 5. Compiler error, malformed first edit.
    {
        let tools = c_project();
        let m = ScriptedModel::new().then_any("Add a semicolon after `int x = 1`.").then_any("src/main.c\n<<<<<<< SEARCH\n  int x = 1\n=======\n  int x = 1;\n>>>>>>> REPLACE").fallback(r#"{"criterion":"none","problem":"","severity":"low"}"#);
        let r = go(&m, &tools, Job::FixBuildError { check: "build".into() }, tiny(TaskKind::Code));
        let ok = r.stop_reason() == Some(StopReason::Completed) && tools.get("src/main.c").is_some_and(|t| t.contains("x = 1;"));
        rows.push(Row { name: "fix_build_error", failure: "prose instead of an edit block", baseline_ok: Some(false), run: r, ok });
    }
    // 6. Looping: the same useless edit again and again → stopped early, honestly.
    {
        let tools = c_project();
        let m = ScriptedModel::new().fallback("src/main.c\n<<<<<<< SEARCH\n  int x = 1\n=======\n  int x =  1\n>>>>>>> REPLACE");
        let r = go(&m, &tools, Job::FixBuildError { check: "build".into() }, vec![Strategy::Direct]);
        let ok = r.stop_reason() != Some(StopReason::Completed) && r.usage.model_calls <= 6;
        rows.push(Row { name: "looping", failure: "repeats a no-op edit", baseline_ok: None, run: r, ok });
    }
    // 7. Uncited answer → refused, not passed off.
    {
        let tools = FakeTools::project(&[("src/main.ino", "const int LED_PIN = 13;\n")]);
        let m = ScriptedModel::new().fallback("It is pin 13.");
        let r = go(&m, &tools, Job::AnswerFromProject { question: "Which pin is LED_PIN?".into() }, vec![Strategy::Direct]);
        let ok = r.stop_reason() == Some(StopReason::Unverified);
        rows.push(Row { name: "uncited_answer", failure: "never cites", baseline_ok: None, run: r, ok });
    }
    rows
}

fn bench() {
    println!("| scenario | injected failure | 1-call baseline | mn-loop | stop | calls | tool calls | tokens |");
    println!("|---|---|---|---|---|---|---|---|");
    let rows = scenarios();
    let mut wins = 0;
    for r in &rows {
        wins += usize::from(r.ok);
        let base = match r.baseline_ok {
            Some(true) => "ok",
            Some(false) => "wrong",
            None => "n/a",
        };
        let stop = r.run.stop.as_ref().map(|s| format!("{:?}", s.reason)).unwrap_or_else(|| "-".into());
        println!("| {} | {} | {} | {} | {} | {} | {} | {} |", r.name, r.failure, base, match (r.ok, r.run.stop_reason() == Some(StopReason::Completed)) { (true, true) => "recovered", (true, false) => "stopped honestly", (false, _) => "FAILED" }, stop, r.run.usage.model_calls, r.run.usage.tool_calls, r.run.usage.tokens());
    }
    println!("\n{wins}/{} scenarios handled as intended.", rows.len());
    if std::env::args().any(|a| a == "--explain") {
        for r in &rows {
            println!("\n### {}\n{}", r.name, mn_loop::explain(&r.run));
        }
    }
}

// ---------------------------------------------------------------------------
// Sweep: find one small thing, fix it, verify, repeat; then the paid cleanup
// ---------------------------------------------------------------------------

fn block(path: &str, search: &str, replace: &str) -> String {
    format!("{path}\n<<<<<<< SEARCH\n{search}\n=======\n{replace}{}>>>>>>> REPLACE", if replace.is_empty() { "" } else { "\n" })
}

fn diag(file: &str, line: usize, sev: &str, msg: &str) -> Value {
    json!({"file": file, "line": line, "column": 5, "severity": sev, "message": msg})
}

/// The app's `run_check` result.
fn check_out(diags: Vec<Value>, tail: &str) -> ToolOutcome {
    let failed = diags.iter().any(|d| d["severity"] == "error") || tail.contains("FAILED");
    ToolOutcome::ok(json!({"status": if failed { "failed" } else { "passed" }, "diagnostics": diags, "tail": tail}).to_string())
}

fn line_of(text: &str, needle: &str) -> Option<usize> {
    text.lines().position(|l| l.contains(needle)).map(|i| i + 1)
}

fn paid_budget() -> PaidBudget {
    PaidBudget { max_calls: 8, max_tokens: 30_000, max_cost_micros: 250_000, pricing: Pricing::per_mtok(3.0, 15.0) }
}

const FIRMWARE: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    let x = 1\n    a - b\n}\n\npub fn scale(v: i32) -> i32 {\n    let tmp = 3;\n    v * 2\n}\n\npub fn port(s: &str) -> u16 {\n    s.parse().unwrap()\n}\n\n// TODO: handle overflow in mul\npub fn mul(a: i32, b: i32) -> i32 {\n    a * b\n}\n";

/// build: a missing `;`, an unused variable, `a + b;` returning `()`;
/// test: `tests::adds` fails while add() subtracts.
fn firmware_tools() -> FakeTools {
    FakeTools::project(&[("src/lib.rs", FIRMWARE), ("notes/README.md", "# Wiring\n\nSee [the pinout](pinot.md).\n"), ("notes/pinout.md", "# Pinout\n\nLED on GPIO 2.\n")]).with_list().with("run_check", false, |files, a| {
        let t = files.get("src/lib.rs").cloned().unwrap_or_default();
        if a["id"] == "test" {
            return match line_of(&t, "a - b") {
                Some(n) => check_out(vec![], &format!("running 2 tests\ntest tests::adds ... FAILED\ntest tests::muls ... ok\n\nthread 'tests::adds' panicked at src/lib.rs:{n}:5:\nassertion `left == right` failed\n")),
                None => check_out(vec![], "running 2 tests\ntest tests::adds ... ok\ntest tests::muls ... ok\n"),
            };
        }
        let mut d = Vec::new();
        for (i, l) in t.lines().enumerate() {
            let l = l.trim();
            if l.starts_with("let ") && !l.ends_with(';') {
                d.push(diag("src/lib.rs", i + 1, "error", "expected `;` after `let` statement"));
            }
            if l == "a + b;" {
                d.push(diag("src/lib.rs", i + 1, "error", "mismatched types: expected `i32`, found `()`"));
            }
            if l.starts_with("let tmp ") {
                d.push(diag("src/lib.rs", i + 1, "warning", "unused variable: `tmp`"));
            }
        }
        check_out(d, "")
    })
}

/// The simulated 2B model: fixes four issues, breaks one, gives up on one.
fn firmware_local(req: &StepRequest) -> String {
    let i = input(req, "issue");
    if i.contains("expected `;`") {
        block("src/lib.rs", "    let x = 1", "    let x = 1;")
    } else if i.contains("unused variable") {
        block("src/lib.rs", "    let tmp = 3;", "    let _tmp = 3;")
    } else if i.contains("tests::adds") {
        block("src/lib.rs", "    a - b", "    a + b;")
    } else if i.contains("no-unwrap") {
        block("src/lib.rs", "    s.parse().unwrap()", "    s.parse().unwrap_or(8080)")
    } else if i.contains("broken link") {
        block("notes/README.md", "See [the pinout](pinot.md).", "See [the pinout](pinout.md).")
    } else {
        "Handling overflow needs more context than I have here.".into()
    }
}

/// The paid tier: reviews the four local fixes, fixes the two hard issues.
fn firmware_paid(req: &StepRequest) -> String {
    if req.objective == ObjectiveId::CleanupReview {
        return r#"{"findings":[{"fix":1,"verdict":"ok"},{"fix":2,"verdict":"ok"},{"fix":3,"verdict":"ok"},{"fix":4,"verdict":"ok"}]}"#.into();
    }
    if input(req, "issue").contains("tests::adds") {
        block("src/lib.rs", "    a - b", "    a + b")
    } else {
        block("src/lib.rs", "// TODO: handle overflow in mul\npub fn mul(a: i32, b: i32) -> i32 {\n    a * b\n}", "pub fn mul(a: i32, b: i32) -> i32 {\n    a.checked_mul(b).unwrap_or(i32::MAX)\n}")
    }
}

struct SweepRow {
    name: &'static str,
    what: &'static str,
    run: Run,
    rep: SweepReport,
    ok: bool,
}

fn sweep_go(local: &dyn mn_loop::Model, paid: Option<&dyn mn_loop::Escalator>, tools: &FakeTools, job: Job) -> (Run, SweepReport) {
    let clock = StepClock::new(1);
    let mut runner = Runner::new(local, tools).clock(&clock);
    if let Some(p) = paid {
        runner = runner.escalator(p);
    }
    let r = runner.start(job, ModelProfile::new("sim-2b", Tier::Tiny, true));
    let rep = sweep::report(&r).expect("a sweep report");
    (r, rep)
}

fn sweep_scenarios() -> Vec<SweepRow> {
    let mut rows = Vec::new();
    // 1. Six small issues: the 2B model fixes four, breaks one (undone), gives up on one; the paid tier cleans up.
    {
        let tools = firmware_tools();
        let paid = ModelEscalator::new(FnModel(firmware_paid));
        let scope = Scope::new(&["src/**", "notes/**"]).checks(&["build", "test"]).finding(Finding::new("src/lib.rs", 12, "no-unwrap", "unwrap() on user input can panic").evidence(".unwrap()"));
        let (run, rep) = sweep_go(&FnModel(firmware_local), Some(&paid), &tools, Pipeline::local_then_paid(scope, paid_budget()).job());
        let v = |x: Verdict| rep.passes.iter().filter(|p| p.stage == Stage::Local && p.verdict == x).count();
        let ok = rep.start.issues == 6 && rep.fixed_by(Stage::Local) == 4 && v(Verdict::Reverted) == 1 && v(Verdict::NoEdit) == 1 && rep.fixed_by(Stage::Cleanup) == 2 && rep.left.is_empty() && run.stop_reason() == Some(StopReason::Completed);
        rows.push(SweepRow { name: "local_then_paid", what: "6 small issues; Tiny fixes 4, breaks 1, gives up on 1", run, rep, ok });
    }
    // 2. Diminishing returns: two fixes, then two passes without improvement → stop (one issue never tried).
    {
        let tools = FakeTools::project(&[("src/app.c", "// TODO: a\n// TODO: b\n// TODO: c\n// TODO: d\n// TODO: e\nint main(void) { return 0; }\n")]);
        let local = FnModel(|req: &StepRequest| {
            let i = input(req, "issue");
            match ["TODO: a", "TODO: b"].iter().find(|t| i.contains(**t)) {
                Some(t) => block("src/app.c", &format!("// {t}"), ""),
                None => "I am not sure.".into(),
            }
        });
        let (run, rep) = sweep_go(&local, None, &tools, Pipeline::local(Scope::new(&["src/**"])).job());
        let ok = rep.stop == SweepStop::DiminishingReturns && rep.fixed_by(Stage::Local) == 2 && rep.passes.len() == 4 && rep.left.len() == 3;
        rows.push(SweepRow { name: "diminishing_returns", what: "5 TODOs; fixes 2, then 2 passes without gain", run, rep, ok });
    }
    // 3. Oscillation: a flaky test "fixed" in pass 1 fails again in pass 2 → stop, last edit undone.
    {
        let runs = Arc::new(AtomicUsize::new(0));
        let r2 = runs.clone();
        let tools = FakeTools::project(&[("src/lib.rs", "// TODO: tidy up\npub fn f() {}\n"), ("src/timing.rs", "pub const SETTLE_MS: u32 = 10;\n")]).with("run_check", false, move |_, _| {
            let n = r2.fetch_add(1, Ordering::SeqCst) + 1;
            check_out(vec![], if n % 2 == 1 { "test timing::settles ... FAILED\n\nthread 'timing::settles' panicked at src/timing.rs:1:5:\nsettled too late\n" } else { "test timing::settles ... ok\n" })
        });
        let local = FnModel(|req: &StepRequest| {
            if input(req, "issue").contains("timing::settles") {
                block("src/timing.rs", "pub const SETTLE_MS: u32 = 10;", "pub const SETTLE_MS: u32 = 20;")
            } else {
                block("src/lib.rs", "// TODO: tidy up\npub fn f() {}", "pub fn f() {}")
            }
        });
        let (run, rep) = sweep_go(&local, None, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["test"])).job());
        let ok = rep.stop == SweepStop::Oscillation && tools.get("src/lib.rs").is_some_and(|t| t.starts_with("// TODO: tidy up"));
        rows.push(SweepRow { name: "oscillation", what: "a flaky test comes back after its fix", run, rep, ok });
    }
    // 4. Privacy: local-only items never reach the cloud tier.
    {
        let tools = FakeTools::project(&[
            ("src/lib.rs", "// TODO: rename f\npub fn f() {}\n"),
            ("secrets/keys.rs", "// TODO: rotate the key\npub const KEY: &str = \"hunter2\";\n"),
            ("src/env.rs", "// TODO: read PORT\npub fn port() -> u16 { 80 }\n"),
        ]);
        let local = FnModel(|req: &StepRequest| {
            let i = input(req, "issue");
            if i.contains("rename f") {
                block("src/lib.rs", "// TODO: rename f\npub fn f() {}", "pub fn run() {}")
            } else if i.contains("read PORT") {
                block("src/env.rs", "// TODO: read PORT\npub fn port() -> u16 { 80 }", "pub fn port() -> u16 { std::env::var(\"PORT\").ok().and_then(|p| p.parse().ok()).unwrap_or(80) }")
            } else {
                "I cannot do that.".into()
            }
        });
        let paid = ModelEscalator::new(FnModel(|_: &StepRequest| r#"{"findings":[{"fix":1,"verdict":"ok"}]}"#.to_string()));
        let scope = Scope::new(&["src/**", "secrets/**"]).local_only(&["secrets/**", "src/env.rs"]);
        let (run, rep) = sweep_go(&local, Some(&paid), &tools, Pipeline::local_then_paid(scope, paid_budget()).job());
        let leaked = paid.requests().iter().any(|q| q.messages.iter().any(|m| m.content.contains("secrets/") || m.content.contains("hunter2") || m.content.contains("src/env.rs")));
        let refused = rep.skipped.iter().filter(|s| s.why.contains("local-only")).count();
        let ok = !leaked && refused == 2 && paid.calls() == 1;
        rows.push(SweepRow { name: "privacy_refusal", what: "2 local-only items, cloud cleanup", run, rep, ok });
    }
    rows
}

fn sweep_bench() {
    println!("| scenario | setup | issues | local fixed | undone / gave up | paid fixed | left | skipped | local stop | cleanup | issues per pass | local calls · tokens | paid calls · tokens · cost | as intended |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    let rows = sweep_scenarios();
    for r in &rows {
        let p = &r.rep;
        let local_v = |x: Verdict| p.passes.iter().filter(|q| q.stage == Stage::Local && q.verdict == x).count();
        let cleanup = match &p.cleanup {
            None => "-".to_string(),
            Some(c) => format!("{:?}", c.stop),
        };
        let paid = match &p.paid {
            Some(t) => format!("{} · {} · {}", t.calls, t.tokens(), mn_loop::run::usd(t.cost_micros)),
            None => "-".into(),
        };
        let skipped = if p.skipped.is_empty() {
            "0".to_string()
        } else {
            let local_only = p.skipped.iter().filter(|s| s.why.contains("local-only")).count();
            format!("{}{}", p.skipped.len(), if local_only > 0 { format!(" ({local_only} local-only)") } else { String::new() })
        };
        println!(
            "| {} | {} | {} | {} | {} / {} | {} | {} | {} | {:?} | {} | {} | {} · {} | {} | {} |",
            r.name,
            r.what,
            p.start.issues,
            p.fixed_by(Stage::Local),
            local_v(Verdict::Reverted),
            local_v(Verdict::NoEdit),
            p.fixed_by(Stage::Cleanup),
            p.left.len(),
            skipped,
            p.stop,
            cleanup,
            p.curve_text().replace('|', "\\|"),
            p.local.calls,
            p.local.tokens(),
            paid,
            if r.ok { "yes" } else { "NO" }
        );
    }
    let wins = rows.iter().filter(|r| r.ok).count();
    println!("\n{wins}/{} sweep scenarios handled as intended.", rows.len());
    if std::env::args().any(|a| a == "--explain") {
        for r in &rows {
            println!("\n### {}\n{}", r.name, mn_loop::explain(&r.run));
        }
    }
    if std::env::args().any(|a| a == "--report") {
        println!("\n{}", rows[0].rep.markdown());
    }
}

fn conformance() {
    // (objective, task, inputs, bad1, bad2, good)
    let cases: Vec<(ObjectiveId, TaskKind, Inputs, &str, &str, &str)> = vec![
        (ObjectiveId::ParamValue, TaskKind::Cad, Inputs::new().with("request", "make it 20 mm wider").with("parameter", "width").with("current", "60"), "eighty", r#"{"value": -3}"#, r#"{"value": 80}"#),
        (ObjectiveId::PickOption, TaskKind::General, Inputs::new().with("goal", "find LED_PIN").with("options", "read_file_lines\nsearch_project\ncalc"), "grep", "use the search", "search_project"),
        (ObjectiveId::PlanOutline, TaskKind::Plan, Inputs::new().with("goal", "add a button"), "Sure, I will plan it.", "", "1. Read pins\n2. Add button\n3. Build"),
        (ObjectiveId::Critique, TaskKind::Code, Inputs::new().with("request", "read a file").with("draft", "f = open(p)").with("rubric", "errors"), "{criterion: maybe", r#"{"criterion":"style","problem":"x","severity":"high"}"#, r#"{"criterion":"errors","problem":"open() can fail","severity":"high","fix":"handle OSError"}"#),
        (ObjectiveId::CitedAnswer, TaskKind::Notes, Inputs::new().with("question", "Which pin?").with("sources", "src/main.ino:1| const int LED_PIN = 13;"), "Pin 13.", "Pin 13 [src/main.ino:7].", "Pin 13 [src/main.ino:1]."),
        (ObjectiveId::EditBlock, TaskKind::Code, Inputs::new().with("goal", "fix").with("problem", "missing ;").with("file", "a.c").with("code", "int x = 1\n"), "add a semicolon", "a.c\n<<<<<<< SEARCH\nint y = 1\n=======\nint y = 1;\n>>>>>>> REPLACE", "a.c\n<<<<<<< SEARCH\nint x = 1\n=======\nint x = 1;\n>>>>>>> REPLACE"),
        (ObjectiveId::Expressions, TaskKind::Math, Inputs::new().with("question", "current at 3.3 V through 220 ohm?"), r#"{"steps":[{"name":"i","expr":"three point three over 220"}]}"#, "I = 0.015", r#"{"steps":[{"name":"i","expr":"3.3/220"}]}"#),
        (ObjectiveId::SweepFix, TaskKind::Code, Inputs::new().with("issue", "a.c:1: error: expected ';'").with("file", "a.c").with("code", "int x = 1\n"), "add a semicolon", "a.c\n<<<<<<< SEARCH\nint y = 1\n=======\nint y = 1;\n>>>>>>> REPLACE", "a.c\n<<<<<<< SEARCH\nint x = 1\n=======\nint x = 1;\n>>>>>>> REPLACE"),
        (ObjectiveId::CleanupReview, TaskKind::Code, Inputs::new().with("fixes", "Fix 1: a.c:1: TODO: clamp v\n+0 -1\n-// TODO: clamp v"), "looks fine to me", r#"{"findings":[{"fix":2,"verdict":"ok"}]}"#, r#"{"findings":[{"fix":1,"verdict":"weak","problem":"deletes the TODO without clamping"}]}"#),
        (ObjectiveId::SearchTerms, TaskKind::Notes, Inputs::new().with("question", "Which pin is the buzzer on?").with("tried", "buzzer, pin"), "beeper", "[beeper, tone]", r#"{"terms":["BUZZER_PIN","beeper","tone"]}"#),
    ];
    println!("| objective | tier | replies | result | calls | output re-validated | same Core + Format |");
    println!("|---|---|---|---|---|---|---|");
    let all_ok = Cell::new(true);
    for (id, task, inputs, bad1, bad2, good) in &cases {
        let obj = Objective::new(*id, *task);
        let ctx = ctx_from_inputs(inputs);
        for (tier, script, label) in [
            (Tier::Tiny, vec![*bad1, *bad2, *good], "bad, bad, good"),
            (Tier::Small, vec![*bad1, *good], "bad, good"),
            (Tier::Large, vec![*good], "good"),
            (Tier::Tiny, vec![*bad1, *bad2, *bad1], "bad x3"),
        ] {
            let mut m = ScriptedModel::new();
            for s in script {
                m = m.then_any(s);
            }
            let clock = StepClock::new(1);
            let job = Job::Solve { objective: *id, task: *task, inputs: inputs.clone() };
            let r = Runner::new(&m, &FakeTools::new()).clock(&clock).start_with(job, ModelProfile::new("sim", tier, true), vec![Strategy::Direct], Limits::default());
            // The contract part of the prompt (identity line, goal, checks, output format) is byte-identical on every tier.
            let want = format!("{}\n\n{}", obj.core_text_for(objective::DEFAULT_IDENTITY), obj.format_text());
            let same = m.requests.lock().unwrap().first().is_some_and(|q| q.messages[0].content.starts_with(&want));
            if !same {
                all_ok.set(false);
            }
            let accepted = r.stop_reason() == Some(StopReason::Completed);
            let revalid = if accepted {
                let out = &r.outcome.data["output"];
                let p = objective::accept(&obj, inputs, out, &ctx);
                if !p.is_empty() {
                    all_ok.set(false);
                }
                if p.is_empty() { "yes".to_string() } else { format!("NO: {}", p.join("; ")) }
            } else {
                "not accepted (GiveUp)".into()
            };
            let expect_accept = label != "bad x3";
            if accepted != expect_accept {
                all_ok.set(false);
            }
            println!("| {id:?} | {tier:?} | {label} | {} | {} | {revalid} | {} |", r.stop.as_ref().map(|s| format!("{:?}", s.reason)).unwrap_or_default(), r.usage.model_calls, if same { "yes" } else { "NO" });
        }
    }
    println!("\nAll accepted outputs satisfy the same acceptance checks, unmet contracts end in GiveUp, and every tier got the same Core and Format (identity line included): {}", if all_ok.get() { "yes" } else { "NO" });
}

fn main() {
    if std::env::args().any(|a| a == "conformance") {
        conformance();
    } else if std::env::args().any(|a| a == "sweep") {
        sweep_bench();
    } else {
        bench();
        println!();
        sweep_bench();
    }
}
