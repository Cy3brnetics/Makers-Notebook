//! Acceptance: the safe expression language, templates and JSON path picks.
//! A closed grammar evaluated by recursive descent: no eval, no host access.

use mn_flow::expr::{check, eval, pick, render, Scope};
use serde_json::{json, Value};

fn scope() -> Scope {
    Scope::new()
        .with("msg", json!({ "ok": false, "errors": [{ "file": "src/main.cpp", "line": 12 }, { "file": "lib/a.h", "line": 3 }], "count": 2, "text": "Brownout detected", "name": "Servo", "mixed": ["plain", { "message": "from a finding" }] }))
        .with("vars", json!({ "round": 3 }))
        .with("trigger", json!({ "path": "src/main.cpp" }))
}

fn ev(s: &str) -> Value {
    eval(s, &scope()).unwrap_or_else(|e| panic!("{s}: {e}"))
}

#[test]
fn arithmetic_and_precedence() {
    assert_eq!(ev("1 + 2 * 3"), json!(7.0));
    assert_eq!(ev("(1 + 2) * 3"), json!(9.0));
    assert_eq!(ev("-2 + 10 % 4"), json!(0.0));
    assert_eq!(ev("msg.count * 1.5"), json!(3.0));
    assert_eq!(ev("7 / 2"), json!(3.5));
}

#[test]
fn comparisons_logic_and_truthiness() {
    assert_eq!(ev("msg.count > 1 && !msg.ok"), json!(true));
    assert_eq!(ev("msg.count >= 3 || vars.round == 3"), json!(true));
    assert_eq!(ev("msg.name == 'Servo'"), json!(true));
    assert_eq!(ev("msg.name != \"Servo\""), json!(false));
    assert_eq!(ev("msg.missing == null"), json!(true));
    // empty values are falsy
    assert_eq!(ev("!''"), json!(true));
    assert_eq!(ev("![]"), json!(true));
    assert_eq!(ev("!msg.errors"), json!(false));
    // short-circuit: the right side is not evaluated
    assert_eq!(ev("true || nosuchfn(1)"), json!(true));
    assert_eq!(ev("false && nosuchfn(1)"), json!(false));
    // `and` / `or` / `not` read naturally in the inspector
    assert_eq!(ev("not msg.ok and msg.count == 2"), json!(true));
}

#[test]
fn paths_indexing_and_literals() {
    assert_eq!(ev("msg.errors[0].file"), json!("src/main.cpp"));
    assert_eq!(ev("msg.errors[1]['line']"), json!(3));
    assert_eq!(ev("msg.errors[-1].file"), json!("lib/a.h"));
    assert_eq!(ev("msg.errors[5]"), Value::Null);
    assert_eq!(ev("[1, 'a', true][1]"), json!("a"));
    assert_eq!(ev("'a' + 'b' + 1"), json!("ab1"));
    assert_eq!(ev("[1] + [2]"), json!([1, 2]));
}

#[test]
fn functions() {
    assert_eq!(ev("len(msg.errors)"), json!(2));
    assert_eq!(ev("len(msg.text)"), json!(17));
    assert_eq!(ev("contains(lower(msg.text), 'brownout')"), json!(true));
    assert_eq!(ev("contains(msg.errors[0], 'file')"), json!(true));
    assert_eq!(ev("starts_with(trigger.path, 'src/')"), json!(true));
    assert_eq!(ev("matches(msg.text, '(?i)brown')"), json!(true));
    assert_eq!(ev("upper(msg.name)"), json!("SERVO"));
    assert_eq!(ev("round(2.71828, 2)"), json!(2.72));
    assert_eq!(ev("max(1, 5, 3) + min(4, 2)"), json!(7.0));
    assert_eq!(ev("default(msg.missing, 'n/a')"), json!("n/a"));
    assert_eq!(ev("join(split('a,b,c', ','), '-')"), json!("a-b-c"));
    assert_eq!(ev("num('4.5') + 1"), json!(5.5));
    assert_eq!(ev("str(12)"), json!("12"));
    assert_eq!(ev("keys(msg.errors[0])"), json!(["file", "line"]));
    assert_eq!(ev("first(msg.errors).line + last(msg.errors).line"), json!(15.0));
    assert_eq!(ev("map(msg.errors, 'file')"), json!(["src/main.cpp", "lib/a.h"]));
    assert_eq!(ev("map(msg.mixed, 'message')"), json!(["plain", "from a finding"]), "items that are not objects stay as they are");
    assert_eq!(ev("sum([1, 2, 3.5])"), json!(6.5));
    assert_eq!(ev("trim('  x ')"), json!("x"));
}

#[test]
fn mistakes_come_back_with_suggestions() {
    let e = eval("lenght(msg.errors)", &scope()).unwrap_err();
    assert!(e.contains("did you mean len"), "{e}");
    let e = eval("mgs.count", &scope()).unwrap_err();
    assert!(e.contains("did you mean msg"), "{e}");
    assert!(eval("1 +", &scope()).is_err());
    assert!(eval("msg.count = 3", &scope()).is_err(), "no assignment");
    assert!(eval("1 / 0", &scope()).is_err(), "not a finite number");
    assert!(eval(&"(".repeat(200), &scope()).is_err(), "nesting is bounded");
    assert!(eval(&"1+".repeat(2000), &scope()).is_err(), "length is bounded");
    assert!(eval("matches(msg.text, '(')", &scope()).is_err(), "bad regex is an error, not a panic");
    // there is no way to reach the host
    for evil in ["eval('1')", "system('ls')", "msg.__proto__.x", "import('fs')", "std::process"] {
        let r = eval(evil, &scope());
        assert!(r.is_err() || r == Ok(Value::Null), "{evil}: {r:?}");
    }
    assert!(check("msg.ok && len(msg.errors) > 0").is_ok());
    assert!(check("msg.ok &&").is_err());
}

#[test]
fn templates_keep_types_for_whole_expressions() {
    let s = scope();
    assert_eq!(render(&json!("{{ msg.count }}"), &s).unwrap(), json!(2), "a lone expression keeps its JSON type");
    assert_eq!(render(&json!("Fix {{ msg.errors[0].file }}:{{msg.errors[0].line}}"), &s).unwrap(), json!("Fix src/main.cpp:12"));
    assert_eq!(render(&json!({ "path": "{{ trigger.path }}", "n": "{{ msg.count + 1 }}", "keep": 5, "list": ["{{ vars.round }}", "x"] }), &s).unwrap(), json!({ "path": "src/main.cpp", "n": 3.0, "keep": 5, "list": [3, "x"] }));
    assert_eq!(render(&json!("no braces"), &s).unwrap(), json!("no braces"));
    assert_eq!(render(&json!("obj: {{ msg.errors[0] }}"), &s).unwrap(), json!("obj: {\"file\":\"src/main.cpp\",\"line\":12}"));
    assert!(render(&json!("{{ nope.x }}"), &s).is_err());
    assert!(render(&json!("{{ unclosed"), &s).is_err());
}

#[test]
fn json_path_pick() {
    let s = scope();
    assert_eq!(pick("msg.errors[0].file", &s).unwrap(), json!("src/main.cpp"));
    assert_eq!(pick("$.errors[1].line", &s).unwrap(), json!(3), "$ is the message");
    assert_eq!(pick("msg.errors[*].file", &s).unwrap(), json!(["src/main.cpp", "lib/a.h"]));
    assert_eq!(pick("msg.nothing.deeper", &s).unwrap(), Value::Null);
    assert_eq!(pick("trigger.path", &s).unwrap(), json!("src/main.cpp"));
    assert!(pick("msg.errors[", &s).is_err());
}
