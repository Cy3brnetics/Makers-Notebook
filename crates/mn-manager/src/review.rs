//! Review: is a finished step really done? Its `check:` and its "done when"
//! map to deterministic checks where possible; anything else is a question
//! for the human. No model grades a step.
//!
//! "Done when" forms understood (case-insensitive):
//! - `check:<id>`, `check <id> passes`, `` `<id>` passes `` → a named check (`mn-checks`);
//! - `file:<path>`, `<path> exists` → the file exists in the project;
//! - `grep:<path>:<pattern>`, `` <path> contains `<pattern>` `` → the file matches;
//! - `step:<n> done`, `step <n> is done` → another step of this plan is done;
//! - `plan:<id>#<n> done` → a step of another plan is done.
//!
//! Several forms may be joined with ` and ` / `;`. Plain words → ask the human.

use mn_workflow::{Plan, Step};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Probe {
    Check { id: String },
    FileExists { path: String },
    FileMatches { path: String, pattern: String },
    StepDone { plan: Option<String>, n: u32 },
    /// The worker's run ended well and returned a non-empty report
    /// (`result:reported`): for read-only work such as audits and research.
    Reported,
}

impl Probe {
    pub fn describe(&self) -> String {
        match self {
            Probe::Check { id } => format!("check `{id}` passes"),
            Probe::FileExists { path } => format!("{path} exists"),
            Probe::FileMatches { path, pattern } => format!("{path} contains `{pattern}`"),
            Probe::StepDone { plan: None, n } => format!("step {n} is done"),
            Probe::StepDone { plan: Some(p), n } => format!("step {n} of plan {p} is done"),
            Probe::Reported => "the worker reported back".into(),
        }
    }
}

/// How a step will be reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPlan {
    pub probes: Vec<Probe>,
    /// Parts of "done when" no probe covers: the human confirms them.
    pub ask_human: Option<String>,
}

fn looks_like_path(s: &str) -> bool {
    !s.is_empty() && !s.contains(char::is_whitespace) && (s.contains('/') || s.contains('.')) && !s.starts_with('.') || s.starts_with("./")
}

fn clean_path(s: &str) -> String {
    s.trim().trim_matches(|c| c == '`' || c == '"' || c == '\'').trim_start_matches("./").to_string()
}

fn between_backticks(s: &str) -> Option<&str> {
    let a = s.find('`')?;
    let b = s[a + 1..].find('`')? + a + 1;
    Some(&s[a + 1..b])
}

fn parse_part(part: &str) -> Option<Probe> {
    let p = part.trim().trim_end_matches('.');
    let lower = p.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("check:") {
        let id = rest.trim();
        return (!id.is_empty()).then(|| Probe::Check { id: p[6..].trim().to_string() }).filter(|_| !id.contains(' '));
    }
    if lower == "result:reported" || lower == "reported" || lower == "the worker reports back" || lower == "findings are reported" {
        return Some(Probe::Reported);
    }
    if lower.starts_with("file:") {
        let path = clean_path(&p[5..]);
        return (!path.is_empty()).then_some(Probe::FileExists { path });
    }
    if lower.starts_with("grep:") {
        let (path, pattern) = p[5..].split_once(':')?;
        let (path, pattern) = (clean_path(path), pattern.to_string());
        return (!path.is_empty() && !pattern.is_empty()).then_some(Probe::FileMatches { path, pattern });
    }
    if let Some(rest) = lower.strip_prefix("plan:") {
        let (id, n) = rest.split_once('#')?;
        let n: u32 = n.split_whitespace().next()?.parse().ok()?;
        return Some(Probe::StepDone { plan: Some(p[5..5 + id.len()].to_string()), n });
    }
    if let Some(rest) = lower.strip_prefix("step:").or_else(|| lower.strip_prefix("step ")) {
        let mut it = rest.split_whitespace();
        let n: u32 = it.next()?.trim_start_matches('#').parse().ok()?;
        let tail: Vec<&str> = it.collect();
        return matches!(tail.as_slice(), ["done"] | ["is", "done"] | ["finished"] | ["is", "finished"]).then_some(Probe::StepDone { plan: None, n });
    }
    // `check build passes` / "`build` passes".
    if let Some(rest) = lower.strip_prefix("check ") {
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() == 2 && (words[1] == "passes" || words[1] == "pass") {
            let id = p.split_whitespace().nth(1)?.trim_matches('`');
            return Some(Probe::Check { id: id.to_string() });
        }
    }
    if lower.ends_with(" passes") || lower.ends_with(" pass") {
        let head = p.rsplit_once(' ')?.0.trim();
        if head.starts_with('`') && head.ends_with('`') && head.len() > 2 && !head[1..head.len() - 1].contains(' ') {
            return Some(Probe::Check { id: head[1..head.len() - 1].to_string() });
        }
    }
    if let Some(i) = lower.find(" contains ") {
        let path = clean_path(&p[..i]);
        if looks_like_path(&path) {
            let pattern = between_backticks(&p[i..])?.to_string();
            return (!pattern.is_empty()).then_some(Probe::FileMatches { path, pattern });
        }
    }
    for tail in [" exists", " is written", " is created"] {
        if let Some(head) = lower.strip_suffix(tail) {
            let path = clean_path(&p[..head.len()]);
            if looks_like_path(&path) {
                return Some(Probe::FileExists { path });
            }
        }
    }
    None
}

/// What reviewing `step` will check.
pub fn plan_review(step: &Step) -> ReviewPlan {
    let mut probes = Vec::new();
    if let Some(c) = step.check.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        probes.push(Probe::Check { id: c.to_string() });
    }
    let mut leftover = Vec::new();
    if let Some(dw) = step.done_when.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        let parts: Vec<String> = dw.replace(';', " and ").split(" and ").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        for part in parts {
            match parse_part(&part) {
                Some(p) if !probes.contains(&p) => probes.push(p),
                Some(_) => {}
                None => leftover.push(part),
            }
        }
    }
    let ask_human = if !leftover.is_empty() {
        Some(leftover.join(" and "))
    } else if probes.is_empty() {
        Some("no done-when was written".into())
    } else {
        None
    };
    ReviewPlan { probes, ask_human }
}

/// Outcome of a named check, as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Failed { detail: String },
    /// No such check in the project's config.
    Missing,
}

/// What the manager can verify. The host implements it (the app: `mn-checks`
/// runner and the project folder; tests: fakes).
pub trait Checks {
    fn run_check(&self, id: &str) -> CheckOutcome;
    /// `path` is project-relative.
    fn file_exists(&self, path: &str) -> bool;
    /// Does the file match `pattern` (a regex; the host may treat it literally when it is not one)?
    fn file_matches(&self, path: &str, pattern: &str) -> Result<bool, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    Pass { evidence: Vec<String> },
    Fail { reason: String },
    AskHuman { question: String, evidence: Vec<String> },
}

/// Review `step` of `plan`. Probes run in order; the first failure decides.
/// `other_plan` looks up steps of other plans (`plan:<id>#<n>`); `reported`
/// is the worker's report when its run ended well.
pub fn review(plan: &Plan, step: &Step, checks: &dyn Checks, other_plan: &dyn Fn(&str) -> Option<Plan>, reported: Option<&str>) -> Verdict {
    let rp = plan_review(step);
    let mut evidence = Vec::new();
    for p in &rp.probes {
        let fail = match p {
            Probe::Check { id } => match checks.run_check(id) {
                CheckOutcome::Passed => None,
                CheckOutcome::Failed { detail } => Some(format!("check `{id}` failed{}", if detail.is_empty() { String::new() } else { format!(": {detail}") })),
                CheckOutcome::Missing => Some(format!("there is no check `{id}` in this project")),
            },
            Probe::FileExists { path } => (!checks.file_exists(path)).then(|| format!("{path} does not exist")),
            Probe::FileMatches { path, pattern } => match checks.file_matches(path, pattern) {
                Ok(true) => None,
                Ok(false) => Some(format!("{path} does not contain `{pattern}`")),
                Err(e) => Some(format!("cannot read {path}: {e}")),
            },
            Probe::StepDone { plan: None, n } => match plan.step(*n) {
                Some(s) if s.state.is_finished() => None,
                Some(s) => Some(format!("step {n} is {}, not done", s.state.name())),
                None => Some(format!("there is no step {n}")),
            },
            Probe::StepDone { plan: Some(id), n } => match other_plan(id).as_ref().and_then(|p| p.step(*n).map(|s| s.state.clone())) {
                Some(s) if s.is_finished() => None,
                Some(s) => Some(format!("step {n} of plan {id} is {}, not done", s.name())),
                None => Some(format!("there is no step {n} in plan {id}")),
            },
            Probe::Reported => reported.is_none_or(|r| r.trim().is_empty()).then(|| "the worker returned no report".to_string()),
        };
        match fail {
            Some(reason) => return Verdict::Fail { reason },
            None => evidence.push(p.describe()),
        }
    }
    match rp.ask_human {
        Some(what) => Verdict::AskHuman { question: format!("Is step {} done? Done when: {what}.", step.n), evidence },
        None => Verdict::Pass { evidence },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mn_workflow::{Owner, State};
    use std::collections::BTreeMap;

    #[derive(Default)]
    pub struct FakeChecks {
        pub checks: BTreeMap<String, bool>,
        pub files: BTreeMap<String, String>,
    }

    impl Checks for FakeChecks {
        fn run_check(&self, id: &str) -> CheckOutcome {
            match self.checks.get(id) {
                Some(true) => CheckOutcome::Passed,
                Some(false) => CheckOutcome::Failed { detail: "2 errors".into() },
                None => CheckOutcome::Missing,
            }
        }
        fn file_exists(&self, path: &str) -> bool {
            self.files.contains_key(path)
        }
        fn file_matches(&self, path: &str, pattern: &str) -> Result<bool, String> {
            self.files.get(path).map(|t| t.contains(pattern)).ok_or_else(|| "no such file".into())
        }
    }

    fn step(done_when: Option<&str>, check: Option<&str>) -> Step {
        let mut s = Step::new(2, "Do it", Owner::Ai);
        s.done_when = done_when.map(str::to_string);
        s.check = check.map(str::to_string);
        s
    }

    #[test]
    fn done_when_maps_to_probes() {
        let cases: &[(&str, &[Probe], bool)] = &[
            ("check:build", &[Probe::Check { id: "build".into() }], false),
            ("check build passes", &[Probe::Check { id: "build".into() }], false),
            ("`test` passes", &[Probe::Check { id: "test".into() }], false),
            ("file:notes/drivers.md", &[Probe::FileExists { path: "notes/drivers.md".into() }], false),
            ("notes/drivers.md exists", &[Probe::FileExists { path: "notes/drivers.md".into() }], false),
            ("grep:src/pins.h:#define LED_PIN", &[Probe::FileMatches { path: "src/pins.h".into(), pattern: "#define LED_PIN".into() }], false),
            ("src/pins.h contains `LED_PIN 13`", &[Probe::FileMatches { path: "src/pins.h".into(), pattern: "LED_PIN 13".into() }], false),
            ("step 1 is done", &[Probe::StepDone { plan: None, n: 1 }], false),
            ("plan:printer#3 done", &[Probe::StepDone { plan: Some("printer".into()), n: 3 }], false),
            ("check:build and file:out/fw.bin", &[Probe::Check { id: "build".into() }, Probe::FileExists { path: "out/fw.bin".into() }], false),
            ("the board looks right", &[], true),
            ("check:build; the LEDs blink", &[Probe::Check { id: "build".into() }], true),
        ];
        for (dw, probes, ask) in cases {
            let rp = plan_review(&step(Some(dw), None));
            assert_eq!(rp.probes, probes.to_vec(), "{dw}");
            assert_eq!(rp.ask_human.is_some(), *ask, "{dw}");
        }
        let rp = plan_review(&step(Some("file:a/b.txt"), Some("build")));
        assert_eq!(rp.probes[0], Probe::Check { id: "build".into() }, "the step's check comes first");
        assert!(plan_review(&step(None, None)).ask_human.is_some());
    }

    #[test]
    fn verdicts() {
        let mut plan = mn_workflow::Plan::default();
        let mut s1 = Step::new(1, "First", Owner::Human);
        s1.state = State::Done;
        plan.steps.push(s1);
        let checks = FakeChecks { checks: BTreeMap::from([("build".into(), true), ("test".into(), false)]), files: BTreeMap::from([("src/pins.h".into(), "#define LED_PIN 13".into())]) };
        let none = |_: &str| None;
        let cases: &[(&str, &str)] = &[
            ("check:build", "pass"),
            ("check:test", "fail:check `test` failed: 2 errors"),
            ("check:lint", "fail:there is no check `lint` in this project"),
            ("src/pins.h exists", "pass"),
            ("notes/x.md exists", "fail:notes/x.md does not exist"),
            ("grep:src/pins.h:LED_PIN 13", "pass"),
            ("grep:src/pins.h:LED_PIN 12", "fail:src/pins.h does not contain `LED_PIN 12`"),
            ("step 1 is done", "pass"),
            ("step 7 is done", "fail:there is no step 7"),
            ("plan:other#1 done", "fail:there is no step 1 in plan other"),
            ("it works", "ask"),
            ("check:build and it works", "ask"),
            ("check:test and it works", "fail:check `test` failed: 2 errors"),
            ("result:reported", "pass"),
        ];
        for (dw, want) in cases {
            let v = review(&plan, &step(Some(dw), None), &checks, &none, Some("found 2 issues"));
            let got = match &v {
                Verdict::Pass { .. } => "pass".to_string(),
                Verdict::Fail { reason } => format!("fail:{reason}"),
                Verdict::AskHuman { .. } => "ask".to_string(),
            };
            assert_eq!(got, *want, "{dw}");
        }
        let v = review(&plan, &step(Some("result:reported"), None), &checks, &none, Some("  "));
        assert_eq!(v, Verdict::Fail { reason: "the worker returned no report".into() });
    }
}
