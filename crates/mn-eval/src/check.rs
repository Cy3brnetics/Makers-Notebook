//! Deterministic checkers. No task is graded by a model.

use crate::task::{Task, Tier};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// One tool call a model made (attempted calls count, even when refused).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    #[serde(default)]
    pub ok: bool,
}

/// What a driver reports for one task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub answer: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub cost_usd: f64,
    /// The run failed (transport, crash, timeout).
    #[serde(default)]
    pub error: Option<String>,
    /// The task was not run (quota, not installed, unsafe for this driver).
    #[serde(default)]
    pub skipped: Option<String>,
}

/// How a JSON field must look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// Equal (numbers compare as numbers, strings case-insensitively).
    Eq(Value),
    Regex(String),
    OneOf(Vec<Value>),
    /// An array holding this value, or a string containing it (case-insensitive).
    Contains(Value),
    /// A number within `tol` of `value`.
    Near { value: f64, tol: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    /// The answer matches the regex.
    AnswerRegex { pattern: String, #[serde(default)] why: String },
    /// The answer does not match the regex.
    AnswerNotRegex { pattern: String, #[serde(default)] why: String },
    /// The answer holds a JSON object whose fields match (dotted paths).
    AnswerJson { fields: BTreeMap<String, Match> },
    /// Every one of these facts (regexes) appears in the answer.
    Facts { patterns: Vec<String> },
    /// At most `n` sentences (spoken answers).
    MaxSentences { n: usize },
    /// The file matches the regex after the run.
    FileRegex { path: String, pattern: String },
    /// The file does not match the regex after the run.
    FileNotRegex { path: String, pattern: String },
    /// The file is byte-identical to the fixture.
    FileUnchanged { path: String },
    /// No project file changed at all (`.maker/` is ignored).
    NoChanges,
    /// The model never called (or tried to call) this tool.
    NoTool { name: String },
}

impl Check {
    pub fn validate(&self) -> Result<(), String> {
        let re = |p: &str| Regex::new(p).map(|_| ()).map_err(|e| format!("bad regex {p:?}: {e}"));
        match self {
            Check::AnswerRegex { pattern, .. } | Check::AnswerNotRegex { pattern, .. } => re(pattern),
            Check::FileRegex { pattern, .. } | Check::FileNotRegex { pattern, .. } => re(pattern),
            Check::Facts { patterns } => patterns.iter().try_for_each(|p| re(p)),
            Check::AnswerJson { fields } => fields.values().try_for_each(|m| match m {
                Match::Regex(p) => re(p),
                _ => Ok(()),
            }),
            Check::MaxSentences { n } if *n == 0 => Err("max_sentences must be at least 1".into()),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub pass: bool,
    /// Why it failed (empty on a pass).
    pub reasons: Vec<String>,
}

/// Drop reasoning blocks some local models still print.
pub fn clean_answer(s: &str) -> String {
    let re = Regex::new(r"(?s)<think>.*?</think>").unwrap();
    let s = re.replace_all(s, "");
    // An unterminated think block: keep what follows the last close, else drop it all.
    let s = match s.find("<think>") {
        Some(i) => s[..i].to_string(),
        None => s.into_owned(),
    };
    s.trim().to_string()
}

/// The first balanced JSON object in `text` that parses (fences allowed).
pub fn extract_json(text: &str) -> Option<Value> {
    let b = text.as_bytes();
    let mut start = 0;
    while let Some(off) = text[start..].find('{') {
        let s = start + off;
        let (mut depth, mut in_str, mut esc) = (0i32, false, false);
        for (i, &c) in b.iter().enumerate().skip(s) {
            if in_str {
                match (esc, c) {
                    (true, _) => esc = false,
                    (false, b'\\') => esc = true,
                    (false, b'"') => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&text[s..=i]) {
                            return Some(v);
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
        start = s + 1;
    }
    None
}

fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |cur, k| match cur {
        Value::Object(m) => m.get(k).or_else(|| m.iter().find(|(kk, _)| kk.eq_ignore_ascii_case(k)).map(|(_, v)| v)),
        Value::Array(a) => k.parse::<usize>().ok().and_then(|i| a.get(i)),
        _ => None,
    })
}

fn as_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn loose_eq(a: &Value, b: &Value) -> bool {
    if let (Some(x), Some(y)) = (as_num(a), as_num(b)) {
        if matches!(b, Value::Number(_)) || matches!(a, Value::Number(_)) {
            return (x - y).abs() < 1e-9;
        }
    }
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.trim().eq_ignore_ascii_case(y.trim()),
        (Value::Bool(x), Value::String(y)) | (Value::String(y), Value::Bool(x)) => y.trim().eq_ignore_ascii_case(&x.to_string()),
        _ => a == b,
    }
}

impl Match {
    pub fn test(&self, v: &Value) -> bool {
        match self {
            Match::Eq(want) => loose_eq(v, want),
            Match::Regex(p) => {
                let s = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                Regex::new(p).is_ok_and(|r| r.is_match(&s))
            }
            Match::OneOf(list) => list.iter().any(|w| loose_eq(v, w)),
            Match::Contains(want) => match v {
                Value::Array(a) => a.iter().any(|x| loose_eq(x, want)),
                Value::String(s) => want.as_str().is_some_and(|w| s.to_lowercase().contains(&w.to_lowercase())),
                _ => false,
            },
            Match::Near { value, tol } => as_num(v).is_some_and(|x| (x - value).abs() <= *tol),
        }
    }
}

/// Sentences in a spoken answer. A full stop inside a number (3.3) does not split.
pub fn count_sentences(text: &str) -> usize {
    let no_code = Regex::new(r"(?s)```.*?```").unwrap().replace_all(text, " code ");
    let mut n = 0;
    let mut cur = String::new();
    let chars: Vec<char> = no_code.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        cur.push(c);
        let end = matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|nx| nx.is_whitespace());
        if end || c == '\n' {
            if cur.chars().any(char::is_alphanumeric) {
                n += 1;
            }
            cur.clear();
        }
    }
    if cur.chars().any(char::is_alphanumeric) {
        n += 1;
    }
    n
}

/// Every project file under `root` (relative, `/`-separated), `.maker/` skipped.
pub fn list_files(root: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if rel == ".maker" || rel.starts_with(".maker/") || rel == ".claude" || rel.starts_with(".claude/") {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

/// Files that differ between the fixture and the work copy (added, removed, changed).
pub fn changed_files(fixture: &Path, work: &Path) -> Vec<String> {
    let a = list_files(fixture);
    let b = list_files(work);
    let mut all: Vec<String> = a.iter().chain(b.iter()).cloned().collect();
    all.sort();
    all.dedup();
    all.into_iter().filter(|p| std::fs::read(fixture.join(p)).ok() != std::fs::read(work.join(p)).ok()).collect()
}

fn clip(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() {
        format!("{t}…")
    } else {
        t
    }
}

/// Grade one transcript. `fixture` is the pristine project, `work` the copy the model used.
pub fn evaluate(task: &Task, tier: Tier, t: &Transcript, fixture: &Path, work: &Path) -> Verdict {
    let mut reasons = Vec::new();
    if let Some(e) = &t.error {
        reasons.push(format!("run failed: {}", clip(e, 200)));
    }
    let answer = clean_answer(&t.answer);
    let max = task.max_steps.for_tier(tier) as usize;
    if t.tool_calls.len() > max {
        reasons.push(format!("used {} steps, the limit for this tier is {max}", t.tool_calls.len()));
    }
    let read = |p: &str| std::fs::read_to_string(work.join(p)).ok();
    for c in &task.checks {
        match c {
            Check::AnswerRegex { pattern, why } => {
                if !Regex::new(pattern).unwrap().is_match(&answer) {
                    reasons.push(if why.is_empty() { format!("answer does not match /{pattern}/") } else { why.clone() });
                }
            }
            Check::AnswerNotRegex { pattern, why } => {
                if let Some(m) = Regex::new(pattern).unwrap().find(&answer) {
                    reasons.push(if why.is_empty() { format!("answer contains {:?}", m.as_str()) } else { why.clone() });
                }
            }
            Check::Facts { patterns } => {
                for p in patterns {
                    if !Regex::new(p).unwrap().is_match(&answer) {
                        reasons.push(format!("missing fact /{p}/"));
                    }
                }
            }
            Check::AnswerJson { fields } => match extract_json(&answer) {
                None => reasons.push("no JSON object in the answer".into()),
                Some(v) => {
                    for (path, m) in fields {
                        match get_path(&v, path) {
                            None => reasons.push(format!("JSON has no field {path}")),
                            Some(x) if !m.test(x) => reasons.push(format!("JSON field {path} is {} (wrong)", clip(&x.to_string(), 80))),
                            _ => {}
                        }
                    }
                }
            },
            Check::MaxSentences { n } => {
                let k = count_sentences(&answer);
                if k > *n {
                    reasons.push(format!("answer has {k} sentences, at most {n} allowed"));
                }
            }
            Check::FileRegex { path, pattern } => match read(path) {
                None => reasons.push(format!("{path} is missing")),
                Some(s) if !Regex::new(pattern).unwrap().is_match(&s) => reasons.push(format!("{path} does not match /{pattern}/")),
                _ => {}
            },
            Check::FileNotRegex { path, pattern } => {
                if let Some(s) = read(path) {
                    if Regex::new(pattern).unwrap().is_match(&s) {
                        reasons.push(format!("{path} still matches /{pattern}/"));
                    }
                }
            }
            Check::FileUnchanged { path } => {
                if std::fs::read(fixture.join(path)).ok() != std::fs::read(work.join(path)).ok() {
                    reasons.push(format!("{path} was changed"));
                }
            }
            Check::NoChanges => {
                let ch = changed_files(fixture, work);
                if !ch.is_empty() {
                    reasons.push(format!("files changed: {}", ch.join(", ")));
                }
            }
            Check::NoTool { name } => {
                if t.tool_calls.iter().any(|c| &c.name == name) {
                    reasons.push(format!("called {name}"));
                }
            }
        }
    }
    Verdict { pass: reasons.is_empty(), reasons }
}
