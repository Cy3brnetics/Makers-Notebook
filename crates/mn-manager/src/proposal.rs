//! Goal → plan: the schema a model's plan proposal must meet before the
//! manager creates the plan. The model writes the proposal (through the
//! planner role and the plan tools); this module only checks it. Every step
//! needs an owner and a "done when"; hands-on, money and deletion steps
//! cannot belong to the AI alone. Invalid proposals come back with every
//! reason, so a small model can be re-asked with the exact list.
//!
//! Shape (one JSON object, optionally inside a ```json fence or prose):
//!
//! ```json
//! {"goal": "Build the CoreXY controller board",
//!  "steps": [{"title": "Pick stepper drivers", "who": "ai", "done_when": "notes/drivers.md exists",
//!             "after": [], "tools": ["read_file", "write_file"], "risk": null, "check": null}]}
//! ```
//! `after` uses 1-based positions in `steps`.

use crate::step::{sensitive, Sensitive};
use chrono::NaiveDateTime;
use mn_workflow::{Actor, Op, Owner, Plan, Risk, Step};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_STEPS: usize = 40;

/// The schema text to put in the planner's brief (same text for every model).
pub const SCHEMA_HINT: &str = r#"Reply with one JSON object only: {"goal": "<goal>", "steps": [{"title": "<short step>", "who": "ai" | "human" | "both", "done_when": "<how we know it is done: check:<name>, file:<path>, grep:<path>:<text>, step:<n> done, or plain words>", "after": [<step numbers>], "tools": ["<tool>"], "risk": "hardware" | "money" | "irreversible" | "safety" | null}]}. Every step needs who and done_when. Hands-on work (solder, flash, measure, buy, delete) is "human"."#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProposedStep {
    pub title: String,
    pub who: Owner,
    pub done_when: String,
    pub after: Vec<u32>,
    pub tools: Vec<String>,
    pub risk: Option<Risk>,
    pub check: Option<String>,
    /// Context refs (`src/main.cpp`, `note:servo`, `step:2`).
    #[serde(default)]
    pub ctx: Vec<String>,
    /// Extra lines for the step (the full draft item).
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub goal: String,
    pub steps: Vec<ProposedStep>,
}

/// One reason a proposal was rejected. `step` is 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    pub step: Option<u32>,
    pub code: String,
    pub message: String,
}

fn reason(step: Option<u32>, code: &str, message: impl Into<String>) -> Reason {
    Reason { step, code: code.into(), message: message.into() }
}

/// The first JSON object in `text`: a fenced block, or the outermost `{…}`.
pub fn extract_json(text: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        return v.is_object().then_some(v);
    }
    if let Some(i) = text.find("```") {
        let rest = &text[i + 3..];
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        if let Some(j) = rest.find("```") {
            if let Ok(v) = serde_json::from_str::<Value>(rest[..j].trim()) {
                if v.is_object() {
                    return Some(v);
                }
            }
        }
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| serde_json::from_str::<Value>(&text[start..=end]).ok()).flatten().filter(Value::is_object)
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    }
}

fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null") && !s.eq_ignore_ascii_case("none")).map(str::to_string)
}

/// Parse and validate a model's reply. `Err` lists every problem found.
pub fn validate(text: &str) -> Result<Proposal, Vec<Reason>> {
    let Some(v) = extract_json(text) else {
        return Err(vec![reason(None, "not_json", "the reply has no JSON object; reply with one JSON object only")]);
    };
    let mut bad = Vec::new();
    let goal = opt_str(v.get("goal")).unwrap_or_default();
    if goal.chars().count() < 3 {
        bad.push(reason(None, "no_goal", "\"goal\" is missing or too short"));
    }
    let raw_steps = match v.get("steps") {
        Some(Value::Array(a)) if a.is_empty() => {
            bad.push(reason(None, "no_steps", "the plan has no steps"));
            Vec::new()
        }
        Some(Value::Array(a)) => a.clone(),
        _ => {
            bad.push(reason(None, "no_steps", "\"steps\" must be a list of step objects"));
            Vec::new()
        }
    };
    if raw_steps.len() > MAX_STEPS {
        bad.push(reason(None, "too_many_steps", format!("{} steps; at most {MAX_STEPS}", raw_steps.len())));
    }
    let count = raw_steps.len() as u32;
    let mut steps = Vec::new();
    for (i, s) in raw_steps.iter().enumerate() {
        let n = i as u32 + 1;
        let Some(o) = s.as_object() else {
            bad.push(reason(Some(n), "not_object", format!("step {n} is not an object with title, who and done_when")));
            continue;
        };
        let title = opt_str(o.get("title")).unwrap_or_default();
        if title.is_empty() {
            bad.push(reason(Some(n), "no_title", format!("step {n} has no title")));
        }
        let who = match opt_str(o.get("who").or_else(|| o.get("owner"))) {
            None => {
                bad.push(reason(Some(n), "no_owner", format!("step {n} has no owner; set who to ai, human or both")));
                None
            }
            Some(w) => match Owner::parse(&w) {
                Some(o) => Some(o),
                None => {
                    bad.push(reason(Some(n), "bad_owner", format!("step {n}: who is \"{w}\"; use ai, human or both")));
                    None
                }
            },
        };
        let done_when = opt_str(o.get("done_when").or_else(|| o.get("done-when")).or_else(|| o.get("doneWhen"))).unwrap_or_default();
        if done_when.is_empty() {
            bad.push(reason(Some(n), "no_done_when", format!("step {n} has no done_when; say how we know it is done")));
        }
        let after: Vec<u32> = match o.get("after") {
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).map(|x| x as u32).collect(),
            Some(Value::Number(x)) => x.as_u64().map(|x| vec![x as u32]).unwrap_or_default(),
            _ => Vec::new(),
        };
        for a in &after {
            if *a == n {
                bad.push(reason(Some(n), "self_after", format!("step {n} waits for itself")));
            } else if *a == 0 || *a > count {
                bad.push(reason(Some(n), "dangling_after", format!("step {n} waits for step {a}, which does not exist")));
            } else if *a > n {
                bad.push(reason(Some(n), "forward_after", format!("step {n} waits for a later step ({a}); list steps in order")));
            }
        }
        let tools = str_list(o.get("tools"));
        let risk = opt_str(o.get("risk")).map(|r| Risk::parse(&r));
        let check = opt_str(o.get("check"));
        let ctx = str_list(o.get("ctx"));
        let Some(who) = who else { continue };
        let ps = ProposedStep { title, who, done_when, after, tools, risk, check, ctx, notes: Vec::new() };
        if who == Owner::Ai {
            let probe = ps.as_step(n);
            let sens = sensitive(&probe);
            if let Some(s) = sens.first() {
                let what = match s {
                    Sensitive::Risk => format!("is @risk({})", ps.risk.as_ref().map(Risk::as_str).unwrap_or("")),
                    other => other.as_str().to_string(),
                };
                bad.push(reason(Some(n), "ai_owns_hands_on", format!("step {n} {what}; give it to human or both")));
            }
        }
        steps.push(ps);
    }
    if bad.is_empty() {
        Ok(Proposal { goal, steps })
    } else {
        Err(bad)
    }
}

/// One-line feedback for re-asking the model.
pub fn feedback(reasons: &[Reason]) -> String {
    let list: Vec<&str> = reasons.iter().map(|r| r.message.as_str()).collect();
    format!("The plan was not accepted: {}. {}", list.join("; "), SCHEMA_HINT)
}

impl ProposedStep {
    fn as_step(&self, n: u32) -> Step {
        let mut s = Step::new(n, self.title.clone(), self.who);
        s.tools = self.tools.clone();
        s.risk = self.risk.clone();
        s.done_when = Some(self.done_when.clone());
        s.check = self.check.clone();
        s.after = self.after.clone();
        s
    }

    fn op(&self) -> Op {
        Op::AddStep { title: self.title.clone(), who: Some(self.who), after: self.after.clone(), tools: self.tools.clone(), ctx: self.ctx.iter().map(|c| mn_workflow::CtxRef::parse(c)).collect(), check: self.check.clone(), risk: self.risk.clone(), done_when: Some(self.done_when.clone()), needs: vec![], parent: None, before: None }
    }
}

impl Proposal {
    /// The ops that add the steps to an empty plan (step numbers 1..=n match positions).
    /// Step `i` (0-based) becomes step `i + 1`; notes follow as `edit_step` notes.
    pub fn ops(&self) -> Vec<Op> {
        let mut ops: Vec<Op> = self.steps.iter().map(ProposedStep::op).collect();
        for (i, s) in self.steps.iter().enumerate() {
            for note in s.notes.iter().filter(|n| !n.trim().is_empty()) {
                ops.push(Op::EditStep { n: i as u32 + 1, title: None, after: None, tools: None, check: None, risk: None, done_when: None, needs: None, note: Some(note.clone()) });
            }
        }
        ops
    }

    /// The plan, built through the normal permission-checked ops as the AI.
    pub fn to_plan(&self, now: NaiveDateTime) -> Result<Plan, String> {
        let mut plan = Plan::new(&self.goal, now.date());
        plan.apply_all(self.ops(), Actor::Ai, now).map_err(|e| e.to_string())?;
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap().and_hms_opt(9, 0, 0).unwrap()
    }

    const GOOD: &str = r#"Here is the plan:
```json
{"goal": "Build the CoreXY printer controller board",
 "steps": [
  {"title": "Pick stepper drivers for 24 V", "who": "ai", "done_when": "file:notes/drivers.md", "tools": ["read_file", "write_file"]},
  {"title": "Order the drivers", "who": "human", "done_when": "the drivers have arrived", "after": [1], "risk": "money"},
  {"title": "Draw the schematic", "who": "ai", "done_when": "check:erc", "after": [1]},
  {"title": "Solder the board", "who": "human", "done_when": "board powers up without smoke", "after": [2, 3], "risk": "hardware"}
 ]}
```"#;

    #[test]
    fn a_good_proposal_becomes_a_plan() {
        let p = validate(GOOD).unwrap();
        assert_eq!(p.steps.len(), 4);
        let plan = p.to_plan(now()).unwrap();
        assert_eq!(plan.steps.len(), 4);
        assert_eq!(plan.step(4).unwrap().after, vec![2, 3]);
        assert!(plan.steps.iter().all(|s| s.done_when.is_some()));
        assert_eq!(plan.step(2).unwrap().who, Owner::Human);
        assert!(mn_workflow::validate(&plan, &mn_workflow::Toolbox::standard()).iter().all(|p| p.level != mn_workflow::rules::Level::Error));
    }

    fn codes(text: &str) -> Vec<(Option<u32>, String)> {
        validate(text).unwrap_err().into_iter().map(|r| (r.step, r.code)).collect()
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn bad_proposals_are_rejected_with_reasons() {
        // Canned outputs from small models, each with its expected reasons.
        let cases: &[(&str, &[(Option<u32>, &str)])] = &[
            ("Sure! I'll build the board step by step.", &[(None, "not_json")]),
            (r#"{"goal": "x", "steps": []}"#, &[(None, "no_goal"), (None, "no_steps")]),
            (r#"{"goal": "Board", "steps": "1. do it"}"#, &[(None, "no_steps")]),
            (r#"{"goal": "Board", "steps": [{"title": "Pick drivers", "done_when": "notes exist"}]}"#, &[(Some(1), "no_owner")]),
            (r#"{"goal": "Board", "steps": [{"title": "Pick drivers", "who": "robot", "done_when": "x"}]}"#, &[(Some(1), "bad_owner")]),
            (r#"{"goal": "Board", "steps": [{"title": "Pick drivers", "who": "ai"}]}"#, &[(Some(1), "no_done_when")]),
            (r#"{"goal": "Board", "steps": [{"title": "Pick drivers", "who": "ai", "done_when": "null"}]}"#, &[(Some(1), "no_done_when")]),
            (r#"{"goal": "Board", "steps": [{"title": "A", "who": "ai", "done_when": "x", "after": [3]}, {"title": "B", "who": "ai", "done_when": "y", "after": [2]}]}"#, &[(Some(1), "dangling_after"), (Some(2), "self_after")]),
            (r#"{"goal": "Board", "steps": [{"title": "A", "who": "ai", "done_when": "x", "after": [2]}, {"title": "B", "who": "ai", "done_when": "y"}]}"#, &[(Some(1), "forward_after")]),
            (r#"{"goal": "Board", "steps": [{"title": "Flash the firmware", "who": "ai", "done_when": "it boots"}]}"#, &[(Some(1), "ai_owns_hands_on")]),
            (r#"{"goal": "Board", "steps": [{"title": "Buy parts", "who": "ai", "done_when": "ordered"}]}"#, &[(Some(1), "ai_owns_hands_on")]),
            (r#"{"goal": "Board", "steps": [{"title": "Pick PSU", "who": "ai", "done_when": "picked", "risk": "safety"}]}"#, &[(Some(1), "ai_owns_hands_on")]),
            (r#"{"goal": "Board", "steps": [{"title": "Clean up", "who": "ai", "done_when": "gone", "tools": ["delete_file"]}]}"#, &[(Some(1), "ai_owns_hands_on")]),
            (r#"{"goal": "Board", "steps": [{"who": "ai", "done_when": "x"}, 5]}"#, &[(Some(1), "no_title"), (Some(2), "not_object")]),
        ];
        for (text, want) in cases {
            let want: Vec<(Option<u32>, String)> = want.iter().map(|(s, c)| (*s, c.to_string())).collect();
            assert_eq!(codes(text), want, "{text}");
        }
    }

    #[test]
    fn owners_accept_aliases_and_feedback_names_every_problem() {
        let p = validate(r#"{"goal": "Board", "steps": [{"title": "Pick drivers", "owner": "assistant", "doneWhen": "notes/drivers.md exists"}]}"#).unwrap();
        assert_eq!(p.steps[0].who, Owner::Ai);
        let r = validate(r#"{"goal": "Board", "steps": [{"title": "A"}]}"#).unwrap_err();
        let f = feedback(&r);
        assert!(f.contains("no owner") && f.contains("no done_when") && f.contains("Reply with one JSON object"), "{f}");
        assert!(validate("{\"goal\": \"Board\", \"steps\": [").is_err());
    }
}
