use super::*;
use std::collections::BTreeMap;

const MAIN: &str = "function wordCount(args) {\n  return { words: String(args.text || '').trim().split(/\\s+/).filter(Boolean).length };\n}\n";
const TESTS: &str = "test('counts words', () => { assertEqual(wordCount({ text: 'a b  c' }).words, 3); });\ntest('empty is zero', () => { assertEqual(wordCount({ text: '' }).words, 0); });\n";

fn spec(id: &str) -> BladeSpec {
    BladeSpec {
        id: id.into(),
        name: "Word count".into(),
        description: "Counts words in text for agents.".into(),
        kind: "tool".into(),
        capabilities: vec![],
        main_js: MAIN.into(),
        tests_js: TESTS.into(),
        readme: None,
        tool: Some(BladeTool { name: "word_count".into(), description: "Count the words in a text".into(), func: "wordCount".into(), input_schema: None }),
    }
}

fn setup() -> (tempfile::TempDir, Evolve, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let ev = Evolve::new(&t.path().join("data"));
    let dir = t.path().join("project/.maker/plugins/word-count");
    (t, ev, dir)
}

fn author() -> Authorship {
    Authorship { origin: "ai".into(), actor: "local/qwen3.5-9b".into(), spec: None }
}

#[test]
fn the_harness_runs_a_plugins_own_tests_without_network() {
    let (_t, _ev, dir) = setup();
    propose(&dir, &spec("word-count")).unwrap();
    let r = run_tests(&dir);
    assert!(r.green(), "{r:?}");
    assert_eq!((r.passed, r.failed), (2, 0));
    // A failing test is reported by name with its message.
    std::fs::write(dir.join(TESTS_FILE), "test('wrong', () => { assertEqual(wordCount({ text: 'a' }).words, 2); });\n").unwrap();
    let r = run_tests(&dir);
    assert!(!r.green());
    assert_eq!(r.results[0].name, "wrong");
    assert!(r.results[0].error.as_deref().unwrap().contains("expected 2, got 1"), "{r:?}");
    // Network is never reachable from tests, whatever the manifest asks.
    std::fs::write(dir.join(TESTS_FILE), "test('net', () => { mn.http.fetch('https://example.com/'); });\n").unwrap();
    let r = run_tests(&dir);
    assert!(r.results[0].error.as_deref().unwrap().contains("not granted"), "{r:?}");
    // No tests: not green, with a reason.
    std::fs::remove_file(dir.join(TESTS_FILE)).unwrap();
    let r = run_tests(&dir);
    assert!(!r.ran && !r.green());
}

#[test]
fn propose_writes_a_valid_quarantinable_plugin_and_refuses_bad_specs() {
    let (_t, _ev, dir) = setup();
    let files = propose(&dir, &spec("word-count")).unwrap();
    assert!(files.contains(&"tests.js".to_string()) && files.contains(&"plugin.json".to_string()));
    assert_eq!(crate::manifest::validate(&dir), vec![]);
    let m = crate::manifest::load(&dir).unwrap();
    assert_eq!(m.contributes.tools[0].name, "word_count");
    assert!(m.capabilities.contains(&"cap:agent.tools".to_string()));
    assert!(propose(&dir, &spec("word-count")).is_err(), "never overwrites");
    let mut bad = spec("serial-poker");
    bad.capabilities = vec!["cap:serial.write".into()];
    let d2 = dir.parent().unwrap().join("serial-poker");
    assert!(propose(&d2, &bad).is_err());
    assert!(!d2.exists(), "a refused proposal leaves nothing behind");
    let mut no_tests = spec("no-tests");
    no_tests.tests_js = "  ".into();
    assert!(propose(&dir.parent().unwrap().join("no-tests"), &no_tests).unwrap_err().contains("tests"));
}

#[test]
fn history_records_versions_and_rolls_back() {
    let (_t, ev, dir) = setup();
    propose(&dir, &spec("word-count")).unwrap();
    let v1 = ev.record_version("word-count", &dir, &author(), "created by Blade", None).unwrap();
    assert_eq!(v1.version, 1);
    assert!(ev.authored_by_blade("word-count"));
    std::fs::write(dir.join("main.js"), "function wordCount() { return { words: 0 }; }\n").unwrap();
    std::fs::write(dir.join("extra.txt"), "x").unwrap();
    ev.record_version("word-count", &dir, &Authorship::human("gabe"), "hand edit", None).unwrap();
    let back = ev.rollback("word-count", 1, &dir, "gabe").unwrap();
    assert_eq!(back.version, 3);
    assert_eq!(std::fs::read_to_string(dir.join("main.js")).unwrap(), MAIN);
    assert!(!dir.join("extra.txt").exists());
    let h = ev.history("word-count");
    assert_eq!(h.iter().map(|v| v.version).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(h[0].hash, h[2].hash, "rolling back restores the exact content (and so its approval pin)");
    assert!(ev.rollback("word-count", 9, &dir, "gabe").is_err());
}

#[test]
fn improvements_are_proposals_with_diffs_tests_and_cap_checks() {
    let (_t, ev, dir) = setup();
    propose(&dir, &spec("word-count")).unwrap();
    ev.record_version("word-count", &dir, &author(), "created by Blade", None).unwrap();
    let mut files = BTreeMap::new();
    files.insert("main.js".to_string(), Some(MAIN.replace("filter(Boolean)", "filter((w) => w.length > 0)")));
    files.insert("tests.js".to_string(), Some(format!("{TESTS}test('tabs', () => {{ assertEqual(wordCount({{ text: 'a\\tb' }}).words, 2); }});\n")));
    let p = ev.propose_change("word-count", &dir, files, "Treat tabs as spaces", &author()).unwrap();
    assert_eq!(p.state, ProposalState::Pending);
    assert!(p.tests.green(), "{:?}", p.tests);
    assert_eq!(p.tests.passed, 3);
    assert!(p.diff.contains("+test('tabs'"), "{}", p.diff);
    assert!(p.widened_caps.is_empty());
    // Nothing changes in the plugin until the user applies it.
    assert_eq!(std::fs::read_to_string(dir.join("main.js")).unwrap(), MAIN);
    let applied = ev.apply_proposal("word-count", p.number, &dir, false).unwrap();
    assert_eq!(applied.state, ProposalState::Applied);
    assert!(std::fs::read_to_string(dir.join("main.js")).unwrap().contains("w.length > 0"));
    let h = ev.history("word-count");
    assert_eq!(h.last().unwrap().origin, "ai");
    assert_eq!(h.last().unwrap().proposal, Some(p.number));
    assert!(ev.apply_proposal("word-count", p.number, &dir, false).is_err(), "applies once");
}

#[test]
fn proposals_that_widen_caps_fail_tests_or_escape_need_the_user_or_are_refused() {
    let (_t, ev, dir) = setup();
    propose(&dir, &spec("word-count")).unwrap();
    ev.record_version("word-count", &dir, &author(), "created", None).unwrap();
    // Widening capabilities: proposed, flagged, and refused unless the user ticks them.
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json")).unwrap()).unwrap();
    m["capabilities"].as_array_mut().unwrap().push("cap:net.domains:example.com".into());
    let mut files = BTreeMap::new();
    files.insert("plugin.json".to_string(), Some(serde_json::to_string_pretty(&m).unwrap()));
    let p = ev.propose_change("word-count", &dir, files, "fetch things", &author()).unwrap();
    assert_eq!(p.widened_caps, vec!["cap:net.domains:example.com".to_string()]);
    assert!(ev.apply_proposal("word-count", p.number, &dir, false).unwrap_err().contains("capabilit"));
    // Failing tests: never applied.
    let mut files = BTreeMap::new();
    files.insert("main.js".to_string(), Some("function wordCount() { return { words: 7 }; }\n".to_string()));
    let p = ev.propose_change("word-count", &dir, files, "break it", &author()).unwrap();
    assert!(!p.tests.green());
    assert!(ev.apply_proposal("word-count", p.number, &dir, true).unwrap_err().contains("tests"));
    // Paths outside the plugin, hidden files and the ledger are refused outright.
    for bad in ["../evil.js", "/etc/passwd", ".hidden.js", "../../provenance/ledger.jsonl"] {
        let mut files = BTreeMap::new();
        files.insert(bad.to_string(), Some("x".to_string()));
        assert!(ev.propose_change("word-count", &dir, files, "escape", &author()).is_err(), "{bad}");
    }
    // Only plugins Blade wrote can be improved this way.
    let other = dir.parent().unwrap().join("hand-made");
    crate::scaffold::scaffold(&other, "hand-made", "Hand made", "tool").unwrap();
    let mut files = BTreeMap::new();
    files.insert("main.js".to_string(), Some("function echo(){}".to_string()));
    assert!(ev.propose_change("hand-made", &other, files, "x", &author()).unwrap_err().contains("Blade"));
    // A stale proposal (plugin changed since) is refused.
    let mut files = BTreeMap::new();
    files.insert("README.md".to_string(), Some("# better\n".to_string()));
    let p = ev.propose_change("word-count", &dir, files, "docs", &author()).unwrap();
    std::fs::write(dir.join("main.js"), "function wordCount(){ return { words: 1 }; }\n").unwrap();
    assert!(ev.apply_proposal("word-count", p.number, &dir, false).unwrap_err().contains("changed"));
}

#[test]
fn usage_signals_stay_local_and_drive_one_small_suggestion() {
    let (_t, ev, dir) = setup();
    propose(&dir, &spec("word-count")).unwrap();
    ev.bump("word-count", "word_count", None);
    ev.bump("word-count", "word_count", Some("TypeError: x is undefined"));
    ev.feedback("word-count", "word_count", false);
    let u = ev.usage("word-count");
    assert_eq!(u.commands["word_count"].calls, 2);
    assert_eq!(u.commands["word_count"].errors, 1);
    assert_eq!(u.commands["word_count"].down, 1);
    // Errors outrank everything but failing tests.
    let s = ev.suggest("word-count", &dir);
    assert_eq!(s.kind, "error");
    assert!(s.prompt.contains("plugin_improve") && s.prompt.contains("TypeError"), "{}", s.prompt);
    // Failing tests come first.
    std::fs::write(dir.join(TESTS_FILE), "test('x', () => { assert(false, 'nope'); });\n").unwrap();
    assert_eq!(ev.suggest("word-count", &dir).kind, "failing_test");
    // An untested function is found.
    std::fs::write(dir.join(TESTS_FILE), TESTS).unwrap();
    std::fs::write(dir.join("main.js"), format!("{MAIN}function shout(a) {{ return String(a).toUpperCase(); }}\n")).unwrap();
    let ev2 = Evolve::new(&_t.path().join("data2"));
    let s = ev2.suggest("word-count", &dir);
    assert_eq!((s.kind.as_str(), s.target.as_str()), ("untested_function", "shout"));
    // Schedules: due when never run or older than the interval.
    ev2.set_schedule("word-count", Some(7)).unwrap();
    assert!(ev2.due(1_000_000_000_000).contains(&"word-count".to_string()));
    ev2.mark_suggested("word-count", 1_000_000_000_000).unwrap();
    assert!(ev2.due(1_000_000_000_000 + 86_400_000).is_empty());
    assert!(!ev2.due(1_000_000_000_000 + 8 * 86_400_000).is_empty());
}
