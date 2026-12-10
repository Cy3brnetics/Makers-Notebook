//! Acceptance tests for the sweep ("find one small thing, fix it, verify,
//! repeat") and the local-then-paid cleanup pipeline.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::model::{Model, ModelProfile, StepReply, StepRequest, StepRole, Tier};
use crate::objective::{self, AcceptCtx, Inputs, Objective, ObjectiveId};
use crate::rubric::TaskKind;
use crate::run::{Event, Limits, PaidBudget, Pricing, Run, StopReason};
use crate::strategy::Strategy;
use crate::sweep::{self, CleanupStop, Finding, FinderKind, Pipeline, Privacy, Scope, Stage, SweepReport, SweepStop, Verdict};
use crate::testing::{FakeTools, FnModel, ModelEscalator, ScriptedModel, StepClock};
use crate::tools::ToolOutcome;
use crate::Runner;

const BLADE_LINE: &str = "You are Blade, working inside BLADE, the Balanced Linear Action Dev Env.";

fn tiny() -> ModelProfile {
    ModelProfile::new("sim-2b", Tier::Tiny, true)
}

fn go(model: &dyn Model, tools: &FakeTools, job: crate::Job) -> Run {
    let clock = StepClock::new(1);
    let r = Runner::new(model, tools).clock(&clock).start(job, tiny());
    r
}

fn rep(r: &Run) -> SweepReport {
    sweep::report(r).unwrap_or_else(|| panic!("no sweep report: {}", crate::explain(r)))
}

fn curve(r: &SweepReport) -> Vec<u32> {
    r.curve().iter().map(|c| c.1).collect()
}

/// Text of input `name` in a rendered step prompt.
fn input(req: &StepRequest, name: &str) -> String {
    let u = &req.messages[1].content;
    let tag = format!("## {}\n", name.to_uppercase());
    let Some(i) = u.find(&tag) else { return String::new() };
    let rest = &u[i + tag.len()..];
    rest[..rest.find("\n\n## ").unwrap_or(rest.len())].to_string()
}

fn block(path: &str, search: &str, replace: &str) -> String {
    if replace.is_empty() {
        format!("{path}\n<<<<<<< SEARCH\n{search}\n=======\n>>>>>>> REPLACE")
    } else {
        format!("{path}\n<<<<<<< SEARCH\n{search}\n=======\n{replace}\n>>>>>>> REPLACE")
    }
}

fn diag(file: &str, line: usize, sev: &str, msg: &str) -> Value {
    json!({"file": file, "line": line, "column": 5, "severity": sev, "message": msg})
}

/// The app's `run_check` result: failed when there is an error diagnostic or
/// a failed test in the output tail.
fn check_out(diags: Vec<Value>, tail: &str) -> ToolOutcome {
    let failed = diags.iter().any(|d| d["severity"] == "error") || tail.contains("FAILED");
    ToolOutcome::ok(json!({"status": if failed { "failed" } else { "passed" }, "diagnostics": diags, "tail": tail}).to_string())
}

/// `let name = 3;` with a name not starting with `_` is an unused variable.
fn unused_warnings(files: &BTreeMap<String, String>, path: &str) -> Vec<Value> {
    let re = regex::Regex::new(r"let ([a-z][a-z0-9_]*) = \d+;").unwrap();
    files
        .get(path)
        .map(|t| t.lines().enumerate().filter_map(|(i, l)| re.captures(l).map(|c| diag(path, i + 1, "warning", &format!("unused variable: `{}`", &c[1])))).collect())
        .unwrap_or_default()
}

fn lib_tools(text: &str) -> FakeTools {
    FakeTools::project(&[("src/lib.rs", text), ("README.md", "# Demo\n")]).with_list().with("run_check", false, |files, _| check_out(unused_warnings(files, "src/lib.rs"), ""))
}

fn budget() -> PaidBudget {
    PaidBudget { max_calls: 6, max_tokens: 20_000, max_cost_micros: 1_000_000, pricing: Pricing::per_mtok(3.0, 15.0) }
}

/// A model computed from the request that records every request.
struct Rec<F: Fn(&StepRequest) -> String>(F, Mutex<Vec<StepRequest>>);

impl<F: Fn(&StepRequest) -> String> Rec<F> {
    fn new(f: F) -> Self {
        Rec(f, Mutex::new(Vec::new()))
    }
    fn reqs(&self) -> Vec<StepRequest> {
        self.1.lock().unwrap().clone()
    }
}

impl<F: Fn(&StepRequest) -> String> Model for Rec<F> {
    fn complete(&self, req: StepRequest) -> Result<StepReply, String> {
        let t = (self.0)(&req);
        self.1.lock().unwrap().push(req);
        Ok(StepReply::text(t))
    }
}

const LIB1: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    let tmp = 3;\n    a + b\n}\n// TODO: remove the debug helper\npub fn debug() {}\n";

// --- the contract -------------------------------------------------------------

#[test]
fn the_fix_contract_wants_one_block_inside_the_window() {
    let obj = Objective::new(ObjectiveId::SweepFix, TaskKind::Code);
    let core = obj.core_text();
    assert!(core.starts_with(BLADE_LINE), "{core}");
    for want in ["exactly one SEARCH/REPLACE block", "the ISSUE must be gone", "no new issue", "no worse than before"] {
        assert!(core.contains(want), "missing {want}: {core}");
    }
    assert!(obj.accept.iter().filter(|a| a.is_external()).count() == 3, "issue gone, no new issues, checks no worse are run by the recipe");
    let job = Pipeline::local(Scope::new(&["src/**"])).job();
    assert_eq!(crate::objective_for(&job, "fix"), Some(obj.clone()));
    assert_eq!(crate::objective_for(&job, "review").map(|o| o.id), Some(ObjectiveId::CleanupReview));

    let text = "a\nb\nc\nd\ne\nf\n";
    let mut ctx = AcceptCtx::default();
    ctx.files.insert("x.txt".into(), text.into());
    ctx.default_path = Some("x.txt".into());
    ctx.window = Some((2, 4));
    let inputs = Inputs::new();
    let check = |reply: &str| {
        let v = objective::parse_output(&obj, &inputs, reply).unwrap();
        objective::accept(&obj, &inputs, &v, &ctx)
    };
    assert!(check(&block("x.txt", "c", "C")).is_empty());
    assert!(check(&format!("{}\n{}", block("x.txt", "b", "B"), block("x.txt", "c", "C"))).iter().any(|p| p.contains("exactly one")));
    assert!(check(&block("x.txt", "f", "F")).iter().any(|p| p.contains("outside the CODE lines")));
    assert!(!check(&block("y.txt", "c", "C")).is_empty());

    // The review contract: every finding names a listed fix and says what is wrong.
    let rev = Objective::new(ObjectiveId::CleanupReview, TaskKind::Code);
    let rctx = AcceptCtx { fixes: 2, ..Default::default() };
    let rcheck = |reply: &str| {
        let v = objective::parse_output(&rev, &inputs, reply).unwrap();
        objective::accept(&rev, &inputs, &v, &rctx)
    };
    assert!(rcheck(r#"{"findings":[{"fix":1,"verdict":"ok"},{"fix":2,"verdict":"weak","problem":"hides the warning"}]}"#).is_empty());
    let p = rcheck(r#"{"findings":[{"fix":3,"verdict":"ok"},{"fix":1,"verdict":"regression"}]}"#);
    assert!(p.iter().any(|x| x.contains("fix 3")) && p.iter().any(|x| x.contains("fix 1")), "{p:?}");
}

// --- finders -------------------------------------------------------------------

#[test]
fn finder_parsers() {
    assert!(sweep::glob_match("src/**/*.rs", "src/a/b.rs") && sweep::glob_match("src/**/*.rs", "src/b.rs"));
    assert!(!sweep::glob_match("src/**/*.rs", "srcx/b.rs") && !sweep::glob_match("src/**/*.rs", "src/b.c"));
    assert!(sweep::glob_match("*.md", "notes/a.md") && sweep::glob_match("notes/*.md", "notes/a.md"));
    assert!(!sweep::glob_match("notes/*.md", "notes/x/a.md") && sweep::glob_match("notes/**", "notes/x/a.md"));
    assert!(sweep::glob_match("src", "src/lib.rs") && sweep::glob_match("src/lib.rs", "src/lib.rs") && !sweep::glob_match("src", "srcs/lib.rs"));
    assert!(sweep::glob_match("**/*", "a.md") && sweep::glob_match("a?.c", "ab.c"));
    let scope = Scope::new(&["src/**"]).local_only(&["src/secret/**"]);
    assert!(scope.contains("src/a.rs") && !scope.contains("docs/a.md"));
    assert!(Scope::new(&[]).contains("anything/at/all.txt"));
    assert_eq!(scope.privacy_of("src/secret/k.rs"), Privacy::LocalOnly);
    assert_eq!(scope.privacy_of("src/a.rs"), Privacy::Shareable);

    // TODO/FIXME markers: the upper-case words only.
    let t = sweep::todo_markers("let x = 1; // TODO: handle overflow\n# FIXME later\nmy todo list\nTODOS: none\n/* TODO */\n");
    assert_eq!(t, vec![(1, "TODO: handle overflow".to_string()), (2, "FIXME: later".to_string()), (5, "TODO".to_string())]);

    // Markdown: broken links and empty headings; code fences, URLs and anchors skipped.
    let note = "# Title\n\nSee [wiring](wirring.md) and [ok](pinout.md#pins) and [web](https://x.org) and [top](#title).\n\n##\n\n```\n[not a link](nowhere.md)\n```\n[[Pinout]] and [[Missing Note]]\n![board](img/board.png)\n";
    let known = vec!["notes/pinout.md".to_string(), "notes/wiring.md".to_string(), "notes/a.md".to_string()];
    let exists = |p: &str| known.iter().any(|k| k == p);
    let probs = sweep::markdown_problems("notes/a.md", note, &exists, &known);
    let kinds: Vec<(u32, &str, &str)> = probs.iter().map(|p| (p.line, p.kind.as_str(), p.detail.as_str())).collect();
    assert_eq!(kinds, vec![(3, "broken_link", "wirring.md"), (5, "empty_heading", "##"), (10, "broken_link", "Missing Note"), (11, "broken_link", "img/board.png")]);
    assert!(probs[0].message.contains("did you mean wiring.md?"), "{}", probs[0].message);
    assert!(!probs[2].message.contains("did you mean"), "{}", probs[2].message);

    // Failing tests: cargo (with the panic location) and pytest.
    let cargo = "running 2 tests\ntest math::tests::adds ... FAILED\ntest math::tests::subs ... ok\n\nfailures:\n\n---- math::tests::adds stdout ----\n\nthread 'math::tests::adds' panicked at src/math.rs:9:5:\nassertion `left == right` failed\n  left: 0\n right: 4\n";
    let f = sweep::failing_tests(cargo);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].name.as_str(), f[0].file.as_deref(), f[0].line), ("math::tests::adds", Some("src/math.rs"), Some(9)));
    assert!(f[0].message.contains("assertion `left == right` failed"), "{}", f[0].message);
    let py = "FAILED tests/test_calc.py::test_div - ZeroDivisionError: division by zero\n";
    let f = sweep::failing_tests(py);
    assert_eq!((f[0].name.as_str(), f[0].file.as_deref()), ("test_div", Some("tests/test_calc.py")));
    assert!(f[0].message.contains("ZeroDivisionError"));
    assert!(sweep::failing_tests("test a ... ok\n").is_empty());
}

// --- the local sweep -----------------------------------------------------------

#[test]
fn sweep_fixes_one_issue_per_pass_and_verifies_each_fix() {
    let tools = lib_tools(LIB1);
    let m = ScriptedModel::new()
        .then(ObjectiveId::SweepFix, block("src/lib.rs", "    let tmp = 3;", "    let _tmp = 3;"))
        .then(ObjectiveId::SweepFix, block("src/lib.rs", "// TODO: remove the debug helper\npub fn debug() {}", ""));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["build"])).job());
    assert_eq!(r.stop_reason(), Some(StopReason::Completed), "{}", crate::explain(&r));
    let rep = rep(&r);
    assert_eq!(rep.stop, SweepStop::Clean);
    assert_eq!(rep.passes.iter().map(|p| p.verdict).collect::<Vec<_>>(), vec![Verdict::Fixed, Verdict::Fixed]);
    assert_eq!(curve(&rep), vec![2, 1, 0]);
    assert_eq!(rep.fixed_by(Stage::Local), 2);
    assert_eq!((rep.start.issues, rep.end.issues, rep.start.warnings, rep.start.other), (2, 0, 1, 1));
    // One issue per step, in finder priority order: the warning, then the TODO.
    let reqs = m.requests.lock().unwrap().clone();
    let issues: Vec<String> = reqs.iter().map(|q| input(q, "issue")).collect();
    assert_eq!(issues, vec!["src/lib.rs:2: warning: unused variable: `tmp`".to_string(), "src/lib.rs:5: TODO: remove the debug helper".to_string()]);
    assert!(input(&reqs[0], "code").contains("   2|     let tmp = 3;"), "{}", input(&reqs[0], "code"));
    assert!(reqs[0].messages[0].content.starts_with(BLADE_LINE));
    // Every fix was verified by running the check again.
    assert_eq!(tools.calls("run_check"), 3);
    assert_eq!(tools.get("src/lib.rs").unwrap(), "pub fn add(a: i32, b: i32) -> i32 {\n    let _tmp = 3;\n    a + b\n}\n");
    assert_eq!(r.outcome.files_changed, vec!["src/lib.rs".to_string()]);
    assert!(r.events.iter().any(|e| matches!(e, Event::Stage { name, .. } if name == "local sweep")));
    assert_eq!(r.events.iter().filter(|e| matches!(e, Event::SweepPass { .. })).count(), 2);
}

#[test]
fn a_fix_that_adds_an_issue_is_reverted_and_marked_hard() {
    let tools = lib_tools(LIB1);
    let m = ScriptedModel::new()
        // Renaming moves the warning instead of fixing it: a new issue appears.
        .then(ObjectiveId::SweepFix, block("src/lib.rs", "    let tmp = 3;", "    let other = 3;"))
        .then(ObjectiveId::SweepFix, block("src/lib.rs", "// TODO: remove the debug helper\npub fn debug() {}", ""));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["build"])).job());
    let rep = rep(&r);
    assert_eq!(rep.passes[0].verdict, Verdict::Reverted, "{}", crate::explain(&r));
    assert!(rep.passes[0].why.contains("unused variable: `other`"), "{}", rep.passes[0].why);
    assert_eq!(rep.passes[1].verdict, Verdict::Fixed);
    assert_eq!(rep.hard.len(), 1);
    assert!(rep.hard[0].issue.message.contains("`tmp`"));
    assert_eq!(rep.stop, SweepStop::OnlyHardLeft);
    assert_eq!(curve(&rep), vec![2, 2, 1]);
    // The revert put the exact text back.
    let now = tools.get("src/lib.rs").unwrap();
    assert!(now.contains("    let tmp = 3;\n") && !now.contains("other"), "{now}");
    // One issue is left, so the run hands it to the human by name.
    assert_eq!(r.stop_reason(), Some(StopReason::NeedsHuman));
    assert!(r.outcome.questions.iter().any(|q| q.contains("unused variable: `tmp`")), "{:?}", r.outcome.questions);
}

#[test]
fn a_fix_that_makes_a_check_worse_is_reverted() {
    let text = "pub fn helper() {}\n// TODO: drop the old helper\npub fn old() {}\n";
    let tools = FakeTools::project(&[("src/lib.rs", text)]).with("run_check", false, |files, a| {
        let t = files.get("src/lib.rs").cloned().unwrap_or_default();
        if a["id"] == "link" && !t.contains("fn helper") {
            return ToolOutcome::ok(json!({"status": "failed", "diagnostics": [], "tail": "error: undefined reference to `helper`"}).to_string());
        }
        check_out(vec![], "")
    });
    // The model deletes too much: the TODO goes, and so does helper().
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "pub fn helper() {}\n// TODO: drop the old helper\npub fn old() {}", ""));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["build", "link"])).job());
    let rep = rep(&r);
    assert_eq!(rep.passes[0].verdict, Verdict::Reverted, "{}", crate::explain(&r));
    assert!(rep.passes[0].why.contains("`link`"), "{}", rep.passes[0].why);
    assert_eq!(tools.get("src/lib.rs").unwrap(), text);
}

#[test]
fn no_valid_block_marks_the_issue_hard_without_writing() {
    let tools = lib_tools("pub fn f() {}\n// TODO: document f\n");
    let m = ScriptedModel::new().fallback("You should add a doc comment above f.");
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"])).job());
    let rep = rep(&r);
    assert_eq!(rep.passes.len(), 1, "{}", crate::explain(&r));
    assert_eq!(rep.passes[0].verdict, Verdict::NoEdit);
    assert_eq!(rep.passes[0].model_calls, 3, "Tiny gets 2 format retries");
    assert_eq!(rep.hard.len(), 1);
    assert!(rep.hard[0].why.contains("no SEARCH/REPLACE block"), "{}", rep.hard[0].why);
    assert_eq!(tools.calls("edit_file") + tools.calls("write_file"), 0);
    assert_eq!(rep.stop, SweepStop::OnlyHardLeft);
}

#[test]
fn guard_findings_count_until_their_evidence_is_gone() {
    let text = "pub fn port(s: &str) -> u16 {\n    s.parse().unwrap()\n}\n";
    let tools = FakeTools::project(&[("src/cfg.rs", text)]);
    let scope = Scope::new(&["src/**"]).finding(Finding::new("src/cfg.rs", 2, "no-unwrap", "unwrap() on user input can panic"));
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/cfg.rs", "    s.parse().unwrap()", "    s.parse().unwrap_or(8080)"));
    let r = go(&m, &tools, Pipeline::local(scope).job());
    let rep = rep(&r);
    assert_eq!(rep.stop, SweepStop::Clean, "{}", crate::explain(&r));
    assert_eq!(input(&m.requests.lock().unwrap()[0], "issue"), "src/cfg.rs:2: no-unwrap: unwrap() on user input can panic");
    assert_eq!(rep.fixes.len(), 1);
}

#[test]
fn sweep_follows_the_scope_and_the_finder_order() {
    let tools = FakeTools::project(&[
        ("src/a.c", "int a(void) { return 1; } // TODO: name the constant\n"),
        ("docs/b.md", "# Wiring\n\nSee [the pinout](pinot.md).\n"),
        ("docs/pinout.md", "# Pinout\n"),
        ("vendor/c.c", "// TODO: not ours\n"),
    ])
    .with_list();
    let m = ScriptedModel::new()
        .then(ObjectiveId::SweepFix, block("docs/b.md", "See [the pinout](pinot.md).", "See [the pinout](pinout.md)."))
        .then(ObjectiveId::SweepFix, block("src/a.c", "int a(void) { return 1; } // TODO: name the constant", "#define ONE 1\nint a(void) { return ONE; }"));
    let scope = Scope::new(&["src/**", "docs/**"]).finders(&[FinderKind::Markdown, FinderKind::Todos]);
    let r = go(&m, &tools, Pipeline::local(scope).job());
    let rep = rep(&r);
    assert_eq!(rep.stop, SweepStop::Clean, "{}", crate::explain(&r));
    let issues: Vec<String> = m.requests.lock().unwrap().iter().map(|q| input(q, "issue")).collect();
    assert!(issues[0].starts_with("docs/b.md:3: broken link") && issues[0].contains("did you mean pinout.md"), "{issues:?}");
    assert!(issues[1].starts_with("src/a.c:1: TODO"), "{issues:?}");
    assert!(issues.iter().all(|i| !i.contains("vendor")));
    assert_eq!(tools.get("vendor/c.c").unwrap(), "// TODO: not ours\n");
}

// --- stop rules ----------------------------------------------------------------

#[test]
fn sweep_stops_when_passes_stop_improving() {
    let tools = lib_tools("// TODO: a\n// TODO: b\n// TODO: c\n// TODO: d\nfn main() {}\n");
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "// TODO: a", "")).fallback("I am not sure what to do here.");
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"])).job());
    let rep = rep(&r);
    assert_eq!(rep.stop, SweepStop::DiminishingReturns, "{}", crate::explain(&r));
    assert_eq!(curve(&rep), vec![4, 3, 3, 3]);
    assert_eq!(rep.hard.len(), 2);
    assert_eq!(rep.left.len(), 3);
    // The last TODO was never handed to the model.
    assert!(m.requests.lock().unwrap().iter().all(|q| !input(q, "issue").contains("TODO: d")));
    assert_eq!(r.stop_reason(), Some(StopReason::NeedsHuman));
}

#[test]
fn sweep_stops_when_a_fixed_issue_comes_back() {
    let runs = Arc::new(AtomicUsize::new(0));
    let r2 = runs.clone();
    let tools = FakeTools::project(&[("src/lib.rs", "// TODO: tidy up\npub fn f() {}\n"), ("src/timing.rs", "pub const SETTLE_MS: u32 = 10;\n")]).with("run_check", false, move |_, _| {
        // A flaky test: it fails on odd runs, whatever the code says.
        let n = r2.fetch_add(1, Ordering::SeqCst) + 1;
        let tail = if n % 2 == 1 { "test timing::settles ... FAILED\n\nthread 'timing::settles' panicked at src/timing.rs:1:5:\nsettled too late\n" } else { "test timing::settles ... ok\n" };
        check_out(vec![], tail)
    });
    let m = ScriptedModel::new()
        .then(ObjectiveId::SweepFix, block("src/timing.rs", "pub const SETTLE_MS: u32 = 10;", "pub const SETTLE_MS: u32 = 20;"))
        .then(ObjectiveId::SweepFix, block("src/lib.rs", "// TODO: tidy up\npub fn f() {}", "pub fn f() {}"));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["test"])).job());
    let rep = rep(&r);
    assert_eq!(rep.stop, SweepStop::Oscillation, "{}", crate::explain(&r));
    assert!(rep.stop_detail.contains("timing::settles") && rep.stop_detail.contains("came back"), "{}", rep.stop_detail);
    assert_eq!(rep.passes.iter().map(|p| p.verdict).collect::<Vec<_>>(), vec![Verdict::Fixed, Verdict::Oscillation]);
    // The edit made while the issue came back was undone.
    assert!(tools.get("src/lib.rs").unwrap().starts_with("// TODO: tidy up"));
    assert_eq!(r.stop_reason(), Some(StopReason::NeedsHuman));
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[test]
fn an_edit_is_undone_when_the_run_stops_before_it_is_verified() {
    let cancel: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let text = "pub fn f() {\n    let tmp = 3;\n}\n";
    let runs = Arc::new(AtomicUsize::new(0));
    let r2 = runs.clone();
    let tools = FakeTools::project(&[("src/lib.rs", text)]).with("run_check", false, move |files, _| {
        // The user cancels while the fix is being verified.
        if r2.fetch_add(1, Ordering::SeqCst) == 1 {
            cancel.store(true, Ordering::SeqCst);
        }
        check_out(unused_warnings(files, "src/lib.rs"), "")
    });
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "    let tmp = 3;", "    let _tmp = 3;"));
    let clock = StepClock::new(1);
    let r = Runner::new(&m, &tools).clock(&clock).cancel_flag(cancel).start(Pipeline::local(Scope::new(&["src/**"]).checks(&["build"])).job(), tiny());
    assert_eq!(r.stop_reason(), Some(StopReason::Cancelled), "{}", crate::explain(&r));
    assert_eq!(tools.get("src/lib.rs").unwrap(), text, "the unverified edit was undone");
    // The report is kept, labelled as a stopped run, with the last verified state.
    let rp = rep(&r);
    assert_eq!(rp.stop, SweepStop::Stopped);
    assert!(rp.stop_detail.contains("cancelled"), "{}", rp.stop_detail);
    assert_eq!((rp.fixes.len(), rp.left.len()), (0, 1));
}

const TEXT_FALLBACK: &str = "pub fn f() {\n    let tmp = 3;\n}\n";

#[test]
fn a_revert_falls_back_to_restoring_the_saved_version() {
    let tools = lib_tools(TEXT_FALLBACK)
        // The edit tool refuses to take the new name out again (say the guard blocks it) ...
        .with("edit_file", false, |files, a| {
            let (path, old, new) = (a["path"].as_str().unwrap().to_string(), a["old_text"].as_str().unwrap().to_string(), a["new_text"].as_str().unwrap().to_string());
            if old.contains("other") {
                return ToolOutcome::err("refused by the guard");
            }
            let t = files.get(&path).cloned().unwrap();
            files.insert(path.clone(), t.replacen(&old, &new, 1));
            ToolOutcome::ok("edited").changed(path)
        })
        // ... so the saved version comes back from local history.
        .with("restore_file_version", false, |files, a| {
            assert_eq!(a["version"], json!(1));
            files.insert("src/lib.rs".into(), TEXT_FALLBACK.to_string());
            ToolOutcome::ok("restored").changed("src/lib.rs")
        });
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "    let tmp = 3;", "    let other = 3;"));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["build"])).job());
    assert_eq!(rep(&r).passes[0].verdict, Verdict::Reverted, "{}", crate::explain(&r));
    assert_eq!(tools.calls("restore_file_version"), 1);
    assert_eq!(tools.get("src/lib.rs").unwrap(), TEXT_FALLBACK);
}

// --- the local-then-paid pipeline ----------------------------------------------

const MAIN_LIB: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    let tmp = 3;\n    a - b\n}\n// TODO: remove the debug helper\npub fn debug() {}\n";

/// build: unused-variable warnings; test: `tests::adds` fails while add() does not add.
fn main_tools() -> FakeTools {
    FakeTools::project(&[("src/lib.rs", MAIN_LIB)]).with("run_check", false, |files, a| {
        let t = files.get("src/lib.rs").cloned().unwrap_or_default();
        if a["id"] == "test" {
            return match t.lines().position(|l| l.contains("a - b") || l.contains("a * b")) {
                Some(i) => check_out(vec![], &format!("running 1 test\ntest tests::adds ... FAILED\n\nthread 'tests::adds' panicked at src/lib.rs:{}:5:\nassertion `left == right` failed\n", i + 1)),
                None => check_out(vec![], "running 1 test\ntest tests::adds ... ok\n"),
            };
        }
        check_out(unused_warnings(files, "src/lib.rs"), "")
    })
}

fn main_local(req: &StepRequest) -> String {
    let i = input(req, "issue");
    if i.contains("unused variable: `tmp`") {
        block("src/lib.rs", "    let tmp = 3;", "    let _tmp = 3;")
    } else if i.contains("tests::adds") {
        // Still wrong: the test keeps failing, so this is reverted.
        block("src/lib.rs", "    a - b", "    a * b")
    } else if i.contains("TODO") {
        block("src/lib.rs", "// TODO: remove the debug helper\npub fn debug() {}", "")
    } else {
        "?".into()
    }
}

fn main_paid(req: &StepRequest) -> String {
    match req.objective {
        ObjectiveId::CleanupReview => r#"{"findings":[{"fix":1,"verdict":"ok"},{"fix":2,"verdict":"ok"}]}"#.into(),
        _ => block("src/lib.rs", "    a - b", "    a + b"),
    }
}

fn main_job() -> crate::Job {
    Pipeline::local_then_paid(Scope::new(&["src/**"]).checks(&["build", "test"]), budget()).job()
}

#[test]
fn local_then_paid_hands_the_diff_and_the_hard_issues_to_the_paid_tier() {
    let tools = main_tools();
    let local = Rec::new(main_local);
    let paid = ModelEscalator::new(FnModel(main_paid));
    let clock = StepClock::new(1);
    let r = Runner::new(&local, &tools).escalator(&paid).clock(&clock).start(main_job(), tiny());
    assert_eq!(r.stop_reason(), Some(StopReason::Completed), "{}", crate::explain(&r));
    let rep = rep(&r);
    assert_eq!((rep.fixed_by(Stage::Local), rep.fixed_by(Stage::Cleanup), rep.left.len()), (2, 1, 0));
    assert_eq!(rep.stop, SweepStop::OnlyHardLeft);
    let c = rep.cleanup.clone().unwrap();
    assert_eq!((c.stop, c.reviewed, c.flagged.len()), (CleanupStop::Done, 2, 0));
    assert!(rep.regressions.is_empty());
    assert_eq!(rep.curve_text(), "3 → 2 → 2 → 1 | cleanup → 0");
    assert!(tools.get("src/lib.rs").unwrap().contains("    a + b\n"));

    // The paid tier was reached only through the escalator, as the Cloud tier, with role "cleanup".
    let calls = paid.tiers_and_reasons();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|(t, why)| *t == Tier::Cloud && why.starts_with("cleanup:")), "{calls:?}");
    let preqs = paid.requests();
    assert!(preqs.iter().all(|q| q.role == StepRole::Cleanup));
    assert_eq!(serde_json::to_value(preqs[0].role).unwrap(), json!("cleanup"));

    // (a) The review saw the accumulated diff of the local fixes, numbered.
    assert_eq!(preqs[0].objective, ObjectiveId::CleanupReview);
    let fixes = input(&preqs[0], "fixes");
    assert!(fixes.contains("Fix 1: src/lib.rs:2: warning: unused variable: `tmp`") && fixes.contains("+    let _tmp = 3;") && fixes.contains("Fix 2: src/lib.rs:5: TODO"), "{fixes}");

    // (b) The hard issue went to the paid tier under the same contract.
    assert_eq!(preqs[1].objective, ObjectiveId::SweepFix);
    let local_t = local.reqs().into_iter().find(|q| input(q, "issue").contains("tests::adds")).unwrap();
    let paid_t = &preqs[1];
    assert_eq!(input(paid_t, "issue"), input(&local_t, "issue"));
    // Core and Format are byte-identical; only the delivery add-ons differ.
    let (lsys, psys) = (&local_t.messages[0].content, &paid_t.messages[0].content);
    assert!(lsys.starts_with(psys.as_str()) && lsys.len() > psys.len(), "local:\n{lsys}\n\npaid:\n{psys}");
    assert!(psys.starts_with(BLADE_LINE));
    // Why the local attempt was rejected goes in as an input, not as "your last reply".
    assert!(input(paid_t, "earlier").contains("still there"), "{}", input(paid_t, "earlier"));
    assert!(input(&local_t, "earlier").is_empty());

    // Every change was re-verified by code at the end.
    assert!(r.events.iter().any(|e| matches!(e, Event::Stage { name, .. } if name == "final verification")));

    // Calls, tokens and cost per tier.
    let p = rep.paid.clone().unwrap();
    assert_eq!(p.calls, 2);
    assert_eq!(rep.local.calls, r.usage.model_calls - 2);
    assert_eq!(p.prompt_tokens, r.usage.escalated_prompt_tokens);
    assert_eq!(p.cost_micros, budget().pricing.cost_micros(p.prompt_tokens, p.completion_tokens));
    assert!(p.cost_micros > 0 && rep.local.cost_micros == 0);
    assert_eq!((rep.local.fixes, p.fixes), (2, 1));
}

#[test]
fn the_review_flags_a_weak_fix_and_the_paid_tier_redoes_it() {
    let text = "pub fn set(v: i32) -> i32 {\n    // TODO: clamp v to 0..=100\n    v\n}\n";
    let tools = FakeTools::project(&[("src/level.rs", text)]);
    // The local model just deletes the TODO: it passes the checks, but it is weak.
    let local = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/level.rs", "    // TODO: clamp v to 0..=100", ""));
    let paid = ModelEscalator::new(
        ScriptedModel::new()
            .then(ObjectiveId::CleanupReview, r#"{"findings":[{"fix":1,"verdict":"weak","problem":"deletes the TODO without clamping"}]}"#)
            .then(ObjectiveId::SweepFix, block("src/level.rs", "    // TODO: clamp v to 0..=100\n    v", "    v.clamp(0, 100)")),
    );
    let clock = StepClock::new(1);
    let job = Pipeline::local_then_paid(Scope::new(&["src/**"]), budget()).job();
    let r = Runner::new(&local, &tools).escalator(&paid).clock(&clock).start(job, tiny());
    assert_eq!(r.stop_reason(), Some(StopReason::Completed), "{}", crate::explain(&r));
    let rep = rep(&r);
    assert_eq!(rep.fixes.len(), 2);
    assert_eq!((rep.fixes[0].stage, rep.fixes[0].replaced_by), (Stage::Local, Some(2)));
    assert_eq!((rep.fixes[1].stage, rep.fixes[1].replaces), (Stage::Cleanup, Some(1)));
    assert_eq!((rep.fixed_by(Stage::Local), rep.fixed_by(Stage::Cleanup)), (0, 1));
    let c = rep.cleanup.unwrap();
    assert_eq!(c.flagged.len(), 1);
    assert_eq!((c.flagged[0].fix, c.flagged[0].verdict.as_str()), (1, "weak"));
    assert!(rep.passes.iter().any(|p| p.stage == Stage::Cleanup && p.verdict == Verdict::Replaced));
    let now = tools.get("src/level.rs").unwrap();
    assert!(now.contains("v.clamp(0, 100)") && !now.contains("TODO"), "{now}");
    let redo = paid.requests().into_iter().find(|q| q.objective == ObjectiveId::SweepFix).unwrap();
    let earlier = input(&redo, "earlier");
    assert!(earlier.contains("weak") && earlier.contains("deletes the TODO without clamping"), "{earlier}");
    assert!(input(&redo, "issue").contains("TODO: clamp v to 0..=100"));
}

#[test]
fn the_paid_tier_has_its_own_caps() {
    let text = "// TODO: a\n// TODO: b\nfn main() {}\n";
    let mk = |b: PaidBudget| {
        let tools = lib_tools(text);
        let m = ScriptedModel::new().fallback("not sure");
        let paid = ModelEscalator::new(FnModel(|req: &StepRequest| {
            let line = if input(req, "issue").contains("TODO: a") { "// TODO: a" } else { "// TODO: b" };
            block("src/lib.rs", line, "")
        }));
        let job = Pipeline::local_then_paid(Scope::new(&["src/**"]), b).review(false).job();
        let clock = StepClock::new(1);
        let r = Runner::new(&m, &tools).escalator(&paid).clock(&clock).start(job, tiny());
        let n = paid.calls();
        (r, n)
    };
    // Calls: one paid call → one hard issue fixed, the other skipped.
    let (r, calls) = mk(PaidBudget { max_calls: 1, ..budget() });
    let rp = rep(&r);
    assert_eq!(calls, 1, "{}", crate::explain(&r));
    assert_eq!(rp.fixed_by(Stage::Cleanup), 1);
    assert_eq!(rp.cleanup.as_ref().unwrap().stop, CleanupStop::PaidBudget);
    assert!(rp.skipped.iter().any(|s| s.why.contains("paid budget")), "{:?}", rp.skipped);
    // Tokens: the first call's worst case does not fit, so nothing is sent.
    let (r, calls) = mk(PaidBudget { max_tokens: 50, ..budget() });
    assert_eq!(calls, 0);
    assert!(rep(&r).skipped.iter().any(|s| s.why.contains("tokens")), "{:?}", rep(&r).skipped);
    // Cost: the same, by price.
    let (r, calls) = mk(PaidBudget { max_cost_micros: 10, ..budget() });
    assert_eq!(calls, 0);
    assert!(rep(&r).skipped.iter().any(|s| s.why.contains("cost")), "{:?}", rep(&r).skipped);
    assert_ne!(r.stop_reason(), Some(StopReason::PaidBudget), "a paid cap never ends the run early");
}

fn privacy_tools() -> FakeTools {
    FakeTools::project(&[
        ("src/lib.rs", "// TODO: rename f\npub fn f() {}\n"),
        ("secrets/keys.rs", "// TODO: rotate the key\npub const KEY: &str = \"hunter2\";\n"),
        ("src/env.rs", "// TODO: read PORT\npub fn port() -> u16 { 80 }\n"),
    ])
}

fn privacy_local(req: &StepRequest) -> String {
    let i = input(req, "issue");
    if i.contains("rename f") {
        block("src/lib.rs", "// TODO: rename f\npub fn f() {}", "pub fn run() {}")
    } else if i.contains("read PORT") {
        block("src/env.rs", "// TODO: read PORT\npub fn port() -> u16 { 80 }", "pub fn port() -> u16 { std::env::var(\"PORT\").ok().and_then(|p| p.parse().ok()).unwrap_or(80) }")
    } else {
        "I cannot do that.".into()
    }
}

#[test]
fn cloud_cleanup_never_gets_local_only_items() {
    let tools = privacy_tools();
    let scope = Scope::new(&["src/**", "secrets/**"]).local_only(&["secrets/**", "src/env.rs"]);
    let paid = ModelEscalator::new(ScriptedModel::new().then(ObjectiveId::CleanupReview, r#"{"findings":[{"fix":1,"verdict":"ok"}]}"#));
    let clock = StepClock::new(1);
    let r = Runner::new(&FnModel(privacy_local), &tools).escalator(&paid).clock(&clock).start(Pipeline::local_then_paid(scope.clone(), budget()).job(), tiny());
    let rp = rep(&r);
    // Only the review of the shareable fix went out.
    assert_eq!(paid.calls(), 1, "{}", crate::explain(&r));
    for q in paid.requests() {
        let all: String = q.messages.iter().map(|m| m.content.clone()).collect();
        assert!(!all.contains("secrets/") && !all.contains("hunter2") && !all.contains("src/env.rs") && !all.contains("PORT"), "{all}");
    }
    let refused: Vec<_> = rp.skipped.iter().filter(|s| s.why.contains("local-only")).collect();
    assert_eq!(refused.len(), 2, "{:?}", rp.skipped);
    assert!(refused.iter().any(|s| s.what.contains("secrets/keys.rs")) && refused.iter().any(|s| s.what.contains("src/env.rs")), "{refused:?}");
    assert_eq!(rp.cleanup.as_ref().unwrap().reviewed, 1);
    assert_eq!(r.stop_reason(), Some(StopReason::NeedsHuman));

    // A finding the caller flags local-only stays local, even in a shareable file.
    let tools = FakeTools::project(&[("src/cfg.rs", "pub const TOKEN: &str = \"ghp_123\";\n")]);
    let scope_f = Scope::new(&["src/**"]).finding(Finding::new("src/cfg.rs", 1, "secret", "a token in the source").evidence("ghp_123").local_only());
    let paid = ModelEscalator::new(FnModel(|_: &StepRequest| "?".to_string()));
    let r = Runner::new(&ScriptedModel::new().fallback("cannot"), &tools).escalator(&paid).clock(&clock).start(Pipeline::local_then_paid(scope_f, budget()).job(), tiny());
    assert_eq!(paid.calls(), 0, "{}", crate::explain(&r));
    assert!(rep(&r).skipped.iter().any(|s| s.why.contains("local-only") && s.what.contains("secret")), "{:?}", rep(&r).skipped);

    // A local "paid" tier (not cloud) may see local-only items.
    let tools = privacy_tools();
    let paid = ModelEscalator::new(FnModel(|req: &StepRequest| match req.objective {
        ObjectiveId::CleanupReview => r#"{"findings":[{"fix":1,"verdict":"ok"},{"fix":2,"verdict":"ok"}]}"#.to_string(),
        _ => block("secrets/keys.rs", "// TODO: rotate the key", ""),
    }));
    let r = Runner::new(&FnModel(privacy_local), &tools).escalator(&paid).clock(&clock).start(Pipeline::local_then_paid(scope, budget()).paid_tier(Tier::Large).job(), tiny());
    assert!(paid.requests().iter().any(|q| input(q, "issue").contains("secrets/keys.rs")), "{}", crate::explain(&r));
    assert_eq!(rep(&r).left.len(), 0);
    assert!(paid.tiers_and_reasons().iter().all(|(t, _)| *t == Tier::Large));
}

#[test]
fn cleanup_without_an_escalator_is_skipped_with_a_reason() {
    let tools = lib_tools("// TODO: a\nfn main() {}\n");
    let m = ScriptedModel::new().fallback("hmm");
    let r = go(&m, &tools, Pipeline::local_then_paid(Scope::new(&["src/**"]), budget()).job());
    let c = rep(&r).cleanup.unwrap();
    assert_eq!(c.stop, CleanupStop::NoEscalator, "{}", crate::explain(&r));
    assert!(c.detail.contains("escalator"), "{}", c.detail);
    assert_eq!(r.stop_reason(), Some(StopReason::NeedsHuman));
}

#[test]
fn the_local_stage_leaves_the_paid_share_of_the_run_budget() {
    let tools = lib_tools("// TODO: a\n// TODO: b\n// TODO: c\nfn main() {}\n");
    let m = FnModel(|req: &StepRequest| {
        let i = input(req, "issue");
        let todo = i.split_once(": ").map(|(_, t)| t.to_string()).unwrap_or_default();
        block("src/lib.rs", &format!("// {todo}"), "")
    });
    let paid = ModelEscalator::new(FnModel(|_: &StepRequest| r#"{"findings":[]}"#.to_string()));
    let job = Pipeline::local_then_paid(Scope::new(&["src/**"]), PaidBudget { max_calls: 3, ..budget() }).hard(false).job();
    let mut limits = Limits::for_job(&job, Tier::Tiny);
    limits.max_steps = 3 + 3 + 1;
    let clock = StepClock::new(1);
    let r = Runner::new(&m, &tools).escalator(&paid).clock(&clock).start_with(job, tiny(), vec![Strategy::Direct], limits);
    let rp = rep(&r);
    assert_eq!(rp.stop, SweepStop::Budget, "{}", crate::explain(&r));
    assert!(rp.stop_detail.contains("paid"), "{}", rp.stop_detail);
    assert_eq!(rp.fixed_by(Stage::Local), 2);
    // The cleanup stage still ran inside the share kept for it.
    assert_eq!(paid.calls(), 1);
    assert_ne!(r.stop_reason(), Some(StopReason::MaxSteps));
}

// --- observability and checkpoints ------------------------------------------------

#[test]
fn explain_and_transcript_cover_the_stages() {
    let tools = main_tools();
    let paid = ModelEscalator::new(FnModel(main_paid));
    let clock = StepClock::new(1);
    let r = Runner::new(&FnModel(main_local), &tools).escalator(&paid).clock(&clock).start(main_job(), tiny());
    let ex = crate::explain(&r);
    assert!(ex.contains("The local model fixed 2 issue(s) and the paid tier 1; 0 left."), "{ex}");
    assert!(ex.contains("3 → 2 → 2 → 1 | cleanup → 0"), "{ex}");
    assert!(ex.contains("Paid tier: 2 call(s)"), "{ex}");
    let md = crate::transcript_markdown(&r);
    for s in ["### Stage: local sweep", "### Stage: cleanup", "### Stage: final verification", "pass 1 (local", "pass 4 (cleanup", "→ fixed", "→ reverted", "Quality curve", "| tier |", "**Assistant:** Blade"] {
        assert!(md.contains(s), "missing {s:?}:\n{md}");
    }
}

#[test]
fn a_paused_sweep_resumes_to_the_same_run() {
    let clock = StepClock::new(1);
    let full = Runner::new(&FnModel(main_local), &main_tools()).escalator(&ModelEscalator::new(FnModel(main_paid))).clock(&clock).start(main_job(), tiny());
    assert_eq!(full.stop_reason(), Some(StopReason::Completed), "{}", crate::explain(&full));

    let tools = main_tools();
    let (local, paid) = (FnModel(main_local), ModelEscalator::new(FnModel(main_paid)));
    let clock = StepClock::new(1);
    let paused = Runner::new(&local, &tools).escalator(&paid).clock(&clock).pause_after(Some(2)).start(main_job(), tiny());
    assert!(paused.paused && paused.stop.is_none());
    let saved = paused.to_json();
    let clock = StepClock::new(1);
    let resumed = Runner::new(&local, &tools).escalator(&paid).clock(&clock).resume(Run::from_json(&saved).unwrap());
    assert_eq!(resumed.to_json(), full.to_json());
}

// --- finder sources ------------------------------------------------------------------

#[test]
fn warnings_come_from_read_diagnostics_for_the_checks_the_sweep_ran() {
    let tools = FakeTools::project(&[("src/lib.rs", LIB1)])
        .with("run_check", false, |_, _| ToolOutcome::ok(json!({"status": "passed", "diagnostics": []}).to_string()))
        .with("read_diagnostics", true, |files, _| {
            // The app's last results: `build` (run by the sweep) and a stale `clippy` it never ran.
            let mut w = unused_warnings(files, "src/lib.rs");
            w.iter_mut().for_each(|d| d["message"] = json!(format!("{} (read_diagnostics)", d["message"].as_str().unwrap())));
            ToolOutcome::ok(json!({"results": [{"id": "build", "status": "passed", "diagnostics": w}, {"id": "clippy", "status": "failed", "diagnostics": [diag("src/lib.rs", 1, "warning", "stale")]}]}).to_string())
        });
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "    let tmp = 3;", "    let _tmp = 3;")).fallback("no");
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["build"]).finders(&[FinderKind::Warnings])).job());
    let rp = rep(&r);
    assert_eq!(input(&m.requests.lock().unwrap()[0], "issue"), "src/lib.rs:2: warning: unused variable: `tmp` (read_diagnostics)");
    assert_eq!((rp.stop, rp.fixed_by(Stage::Local)), (SweepStop::Clean, 1), "{}", crate::explain(&r));
    assert!(tools.calls("read_diagnostics") >= 2, "read after every check run");
    assert!(!m.requests.lock().unwrap().iter().any(|q| input(q, "issue").contains("stale")));
}

#[test]
fn failing_tests_are_located_when_the_output_has_no_location() {
    let lib = "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(2, 2), 4);\n    }\n}\n";
    let tools = FakeTools::project(&[("src/lib.rs", lib)]).with("run_check", false, |files, _| {
        let bad = files.get("src/lib.rs").is_some_and(|t| t.contains("a - b"));
        check_out(vec![], if bad { "test tests::adds ... FAILED\n" } else { "test tests::adds ... ok\n" })
    });
    let m = ScriptedModel::new().then(ObjectiveId::SweepFix, block("src/lib.rs", "    a - b", "    a + b"));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["src/**"]).checks(&["test"])).job());
    assert_eq!(input(&m.requests.lock().unwrap()[0], "issue"), "src/lib.rs:8: test `tests::adds` fails");
    assert_eq!(rep(&r).stop, SweepStop::Clean, "{}", crate::explain(&r));
    let searches: Vec<Value> = tools.log.lock().unwrap().iter().filter(|(n, _)| n == "search_project").map(|(_, a)| a["query"].clone()).collect();
    assert_eq!(searches.iter().filter(|q| **q == json!("fn adds")).count(), 1, "the definition is searched once per run: {searches:?}");
}

#[test]
fn todos_and_links_are_found_without_search_or_list_tools() {
    // No search: TODOs come from reading the scope's files. No list: link targets are checked by reading them.
    let tools = FakeTools::project(&[("notes/a.md", "# A\n\nSee [b](b.md) and [c](c.md).\n<!-- TODO: add a photo -->\n"), ("notes/b.md", "# B\n")]).without("search_project");
    let m = ScriptedModel::new()
        .then(ObjectiveId::SweepFix, block("notes/a.md", "<!-- TODO: add a photo -->", "![board](b.md)"))
        .then(ObjectiveId::SweepFix, block("notes/a.md", "See [b](b.md) and [c](c.md).", "See [b](b.md)."));
    let r = go(&m, &tools, Pipeline::local(Scope::new(&["notes/a.md"]).finders(&[FinderKind::Todos, FinderKind::Markdown])).job());
    let issues: Vec<String> = m.requests.lock().unwrap().iter().map(|q| input(q, "issue")).collect();
    assert_eq!(issues, vec!["notes/a.md:4: TODO: add a photo".to_string(), "notes/a.md:3: broken link: c.md does not exist".to_string()], "{}", crate::explain(&r));
    assert_eq!(rep(&r).stop, SweepStop::Clean);
}
