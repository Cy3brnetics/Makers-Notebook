//! Hard-coded task router.
//!
//! [`route`] looks at the shape of a query — length, number of sub-asks,
//! the verbs it uses, code markers — and decides what kind of task it is,
//! how hard, whether it needs a plan first and which model tier should take
//! it. Some queries need no model at all: arithmetic ("3.3V / 220 ohm"),
//! "open notes/x.md", "search servo" come back as a [`DirectAnswer`] the app
//! can run straight away (only when a matching tool is offered).
//! [`escalate`] moves a failed task one tier up.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::util::words;
use crate::{Task, Tier};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difficulty {
    Easy,
    Medium,
    Hard,
}

/// A tool call the app can run without a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectAnswer {
    /// One of the offered tool names.
    pub tool: String,
    pub args: Value,
    /// For arithmetic: the value worked out locally (so the app can answer
    /// even without running the tool), e.g. `"0.015 A (15 mA)"`.
    pub local_result: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub task: Task,
    pub difficulty: Difficulty,
    pub direct: Option<DirectAnswer>,
    pub needs_plan: bool,
    pub suggested_tier: Tier,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// Output did not parse (bad JSON, no edit block).
    InvalidOutput,
    /// Parsed but failed validation (unknown tool, bad args, edit did not apply).
    ValidationFailed,
    /// A compile / test check kept failing.
    CheckFailed,
    /// The model repeated itself or the same failing call.
    Loop,
    Refused,
    /// Too slow; a bigger model will not help.
    Timeout,
}

/// Tool names tried, in order, for each direct intent.
const CALC_TOOLS: &[&str] = &["calc", "calculator", "calculate", "math", "eval"];
const OPEN_TOOLS: &[&str] = &["open_file", "open_note", "open", "read_file", "read_note"];
const SEARCH_TOOLS: &[&str] = &["search", "search_notes", "search_files", "search_library", "find", "grep"];

const CODE_WORDS: &[&str] = &[
    "code", "function", "compile", "compiler", "bug", "error", "sketch", "firmware", "refactor", "implement", "class",
    "struct", "method", "variable", "library", "segfault", "stacktrace", "traceback", "build", "arduino", "platformio",
    "python", "rust", "cpp", "openscad", "script", "regex", "unit", "test", "tests", "lint", "warning",
];
const PLAN_WORDS: &[&str] = &["plan", "design", "roadmap", "architecture", "approach", "strategy", "outline", "steps", "milestones", "schedule"];
const EXTRACT_WORDS: &[&str] = &["extract", "parse", "json", "csv", "table", "fields", "bom", "tabulate", "structured"];
const TOOL_WORDS: &[&str] = &[
    "open", "search", "find", "read", "list", "show", "create", "rename", "delete", "move", "run", "flash", "upload",
    "connect", "send", "save", "tag", "pin", "add", "set",
];
const HARD_WORDS: &[&str] = &[
    "refactor", "design", "architecture", "why", "optimize", "optimise", "debug", "compare", "tradeoff", "tradeoffs",
    "trade-off", "prove", "migrate", "rewrite", "redesign", "analyze", "analyse", "evaluate", "port", "concurrency",
    "race", "deadlock", "interrupt", "dma", "rtos",
];
const MEDIUM_WORDS: &[&str] = &["extract", "parse", "explain", "write", "fix", "implement", "convert", "summarize", "summarise", "improve", "review", "generate", "add"];
const LOOKUP_STARTS: &[&str] = &["what is", "what's", "whats", "who is", "where is", "open", "find", "search", "list", "show", "define", "lookup", "look up"];

fn offered<'a>(tools: &[&'a str], wanted: &[&str]) -> Option<&'a str> {
    wanted.iter().find_map(|w| tools.iter().find(|t| t.eq_ignore_ascii_case(w)).copied())
}

fn count_hits(ws: &[String], table: &[&str]) -> usize {
    ws.iter().filter(|w| table.contains(&w.as_str())).count()
}

/// Number of separate things asked for.
fn sub_asks(query: &str) -> usize {
    let q = query.to_lowercase();
    let questions = q.matches('?').count();
    let numbered = q.lines().filter(|l| {
        let t = l.trim_start();
        t.starts_with("- ") || t.starts_with("* ") || t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains(". ")
    }).count();
    let joins = [" and then ", " then ", " also ", " after that ", "; "].iter().map(|j| q.matches(j).count()).sum::<usize>();
    // "...: power budget, enclosure, firmware" — an enumerated list after a colon
    let listed = q
        .split_once(':')
        .map(|(_, rest)| rest.split([',', '\n']).filter(|p| !p.trim().is_empty()).count())
        .filter(|&n| n >= 3)
        .unwrap_or(0);
    (questions.max(1) + joins).max(numbered).max(listed).max(1)
}

fn direct(query: &str, tools: &[&str]) -> Option<DirectAnswer> {
    let q = query.trim().trim_end_matches(['?', '.', '!']).trim();
    let lower = q.to_lowercase();
    // arithmetic
    let expr = ["calculate ", "calc ", "compute ", "what is ", "what's ", "whats ", "eval ", "= "]
        .iter()
        .find_map(|p| lower.strip_prefix(p).map(|_| q[p.len()..].trim()))
        .unwrap_or(q);
    if expr.chars().any(|c| c.is_ascii_digit()) && expr.chars().any(|c| "+-*/^×÷".contains(c)) {
        if let Some(value) = calc::eval(expr) {
            if let Some(tool) = offered(tools, CALC_TOOLS) {
                return Some(DirectAnswer { tool: tool.to_string(), args: json!({"expr": expr}), local_result: Some(value) });
            }
        }
    }
    // open <path>
    let open = regex::Regex::new(r"(?i)^(?:open|show|edit|view)\s+(?:the\s+)?(?:file\s+|note\s+)?([^\s]+\.[A-Za-z0-9]{1,8}|[^\s]*/[^\s]+)$").expect("static regex");
    if let Some(c) = open.captures(q) {
        if let Some(tool) = offered(tools, OPEN_TOOLS) {
            return Some(DirectAnswer { tool: tool.to_string(), args: json!({"path": c[1].trim_matches(['"', '\'', '`'])}), local_result: None });
        }
    }
    // search <a few words>
    let search = regex::Regex::new(r"(?i)^(?:search|find|look\s*up|grep)(?:\s+for)?\s+(.+)$").expect("static regex");
    if let Some(c) = search.captures(q) {
        let terms = c[1].trim().trim_matches(['"', '\'']);
        let ws = words(terms);
        let questiony = ["how", "why", "what", "which", "where", "best", "should"].iter().any(|w| ws.iter().any(|x| x == w));
        if !ws.is_empty() && ws.len() <= 6 && !questiony {
            if let Some(tool) = offered(tools, SEARCH_TOOLS) {
                return Some(DirectAnswer { tool: tool.to_string(), args: json!({"query": terms}), local_result: None });
            }
        }
    }
    None
}

/// Classify a query. `has_focus`: a file or selection is open in the editor
/// (makes "fix this" a code task and supplies context). `tools`: the names
/// of the tools offered this turn.
pub fn route(query: &str, has_focus: bool, tools: &[&str]) -> Route {
    let mut reasons = Vec::new();
    let ws = words(query);
    let lower = query.trim().to_lowercase();
    let n_words = ws.len();

    if let Some(d) = direct(query, tools) {
        reasons.push(format!("answerable without a model via `{}`", d.tool));
        return Route { task: Task::ToolUse, difficulty: Difficulty::Easy, direct: Some(d), needs_plan: false, suggested_tier: Tier::Tiny, reasons };
    }

    let code_markers = query.contains("```")
        || regex::Regex::new(r"\b[\w/.-]+\.(?:c|cc|cpp|h|hpp|ino|py|rs|js|ts|scad|toml|ini|yaml|yml)\b").expect("static regex").is_match(query)
        || regex::Regex::new(r"[;{}]\s*$|\w+\(\)").expect("static regex").is_match(query);
    let code = count_hits(&ws, CODE_WORDS) + 2 * usize::from(code_markers);
    let plan = count_hits(&ws, PLAN_WORDS) + 2 * usize::from(lower.starts_with("how should i") || lower.contains("step by step"));
    let extract = count_hits(&ws, EXTRACT_WORDS) + 2 * usize::from(lower.starts_with("extract") || lower.contains("list all"));
    let tool = count_hits(&ws, TOOL_WORDS) + usize::from(ws.first().is_some_and(|w| TOOL_WORDS.contains(&w.as_str())));
    let deictic = ws.iter().any(|w| matches!(w.as_str(), "this" | "it" | "here" | "selection" | "selected"));

    let mut task = Task::Chat;
    let mut best = 0;
    for (t, score) in [(Task::Code, code + usize::from(has_focus && deictic) * 2), (Task::Plan, plan), (Task::Extract, extract), (Task::ToolUse, tool)] {
        if score > best {
            best = score;
            task = t;
        }
    }
    reasons.push(if best == 0 { "no task keywords: chat".to_string() } else { format!("{task:?} keywords ({best})") });
    if has_focus && deictic {
        reasons.push("refers to the focused file".into());
    }

    let mut score: i32 = 0;
    if n_words > 150 {
        score += 2;
        reasons.push(format!("long request ({n_words} words)"));
    } else if n_words > 50 {
        score += 1;
        reasons.push(format!("medium-length request ({n_words} words)"));
    }
    let asks = sub_asks(query);
    if asks >= 3 {
        score += 2;
        reasons.push(format!("{asks} separate asks"));
    } else if asks == 2 {
        score += 1;
        reasons.push("2 separate asks".into());
    }
    let hard = count_hits(&ws, HARD_WORDS);
    if hard > 0 {
        score += 2 + i32::from(hard > 1);
        reasons.push(format!("hard verbs ({hard})"));
    } else if count_hits(&ws, MEDIUM_WORDS) > 0 {
        score += 1;
        reasons.push("generative verb".into());
    }
    if LOOKUP_STARTS.iter().any(|s| lower.starts_with(s)) && n_words <= 12 {
        score -= 1;
        reasons.push("short lookup".into());
    }
    if task == Task::Code {
        score += 1;
    }
    let difficulty = match score {
        i32::MIN..=0 => Difficulty::Easy,
        1..=2 => Difficulty::Medium,
        _ => Difficulty::Hard,
    };
    let needs_plan = (difficulty == Difficulty::Hard && matches!(task, Task::Code | Task::Plan)) || asks >= 3;
    if needs_plan {
        reasons.push("plan first".into());
    }
    let suggested_tier = match (difficulty, task) {
        (Difficulty::Easy, Task::Chat | Task::ToolUse | Task::Extract) => Tier::Tiny,
        (Difficulty::Easy | Difficulty::Medium, _) => Tier::Small,
        (Difficulty::Hard, _) => Tier::Large,
    };
    Route { task, difficulty, direct: None, needs_plan, suggested_tier, reasons }
}

/// The tier to retry on after `failure`, one above the route's current
/// tier. `None` when escalating would not help (timeouts) or there is
/// nowhere to go; never `Cloud` unless `allow_cloud`. To escalate again,
/// store the returned tier in `route.suggested_tier`.
pub fn escalate(route: &Route, failure: FailureKind, allow_cloud: bool) -> Option<Tier> {
    if failure == FailureKind::Timeout {
        return None;
    }
    let next = match route.suggested_tier {
        Tier::Tiny => Tier::Small,
        Tier::Small => Tier::Large,
        Tier::Large => Tier::Cloud,
        Tier::Cloud => return None,
    };
    (next != Tier::Cloud || allow_cloud).then_some(next)
}

/// A tiny calculator with SI prefixes and electrical units.
pub mod calc {
    /// Unit exponents over (volt, ampere, second).
    type Dim = [i8; 3];

    #[derive(Clone, Copy, Debug)]
    struct Q {
        v: f64,
        d: Dim,
    }

    const UNITS: &[(&str, Dim)] = &[
        ("ohms", [1, -1, 0]),
        ("ohm", [1, -1, 0]),
        ("Ω", [1, -1, 0]),
        ("Hz", [0, 0, -1]),
        ("V", [1, 0, 0]),
        ("A", [0, 1, 0]),
        ("W", [1, 1, 0]),
        ("F", [-1, 1, 1]),
        ("H", [1, -1, 1]),
        ("C", [0, 1, 1]),
        ("s", [0, 0, 1]),
    ];

    fn prefix(c: char) -> Option<f64> {
        Some(match c {
            'p' => 1e-12,
            'n' => 1e-9,
            'u' | 'µ' | 'μ' => 1e-6,
            'm' => 1e-3,
            'k' | 'K' => 1e3,
            'M' => 1e6,
            'G' => 1e9,
            _ => return None,
        })
    }

    struct P {
        s: Vec<char>,
        i: usize,
    }

    impl P {
        fn ws(&mut self) {
            while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
                self.i += 1;
            }
        }
        fn peek(&mut self) -> Option<char> {
            self.ws();
            self.s.get(self.i).copied()
        }
        fn expr(&mut self) -> Option<Q> {
            let mut a = self.term()?;
            while let Some(op @ ('+' | '-')) = self.peek() {
                self.i += 1;
                let b = self.term()?;
                if a.d != b.d && a.v != 0.0 && b.v != 0.0 {
                    return None; // adding volts to amps
                }
                let d = if a.v == 0.0 { b.d } else { a.d };
                a = Q { v: if op == '+' { a.v + b.v } else { a.v - b.v }, d };
            }
            Some(a)
        }
        fn term(&mut self) -> Option<Q> {
            let mut a = self.power()?;
            loop {
                match self.peek() {
                    Some('*' | '×' | '·') => {
                        self.i += 1;
                        let b = self.power()?;
                        a = Q { v: a.v * b.v, d: [a.d[0] + b.d[0], a.d[1] + b.d[1], a.d[2] + b.d[2]] };
                    }
                    Some('/' | '÷') => {
                        self.i += 1;
                        let b = self.power()?;
                        if b.v == 0.0 {
                            return None;
                        }
                        a = Q { v: a.v / b.v, d: [a.d[0] - b.d[0], a.d[1] - b.d[1], a.d[2] - b.d[2]] };
                    }
                    _ => return Some(a),
                }
            }
        }
        fn power(&mut self) -> Option<Q> {
            let base = self.unary()?;
            if self.peek() == Some('^') {
                self.i += 1;
                let e = self.unary()?;
                if e.d != [0, 0, 0] || e.v.fract() != 0.0 || e.v.abs() > 8.0 {
                    return if base.d == [0, 0, 0] && e.d == [0, 0, 0] { Some(Q { v: base.v.powf(e.v), d: base.d }) } else { None };
                }
                let k = e.v as i8;
                return Some(Q { v: base.v.powi(k as i32), d: [base.d[0] * k, base.d[1] * k, base.d[2] * k] });
            }
            Some(base)
        }
        fn unary(&mut self) -> Option<Q> {
            if self.peek() == Some('-') {
                self.i += 1;
                let q = self.unary()?;
                return Some(Q { v: -q.v, d: q.d });
            }
            if self.peek() == Some('(') {
                self.i += 1;
                let q = self.expr()?;
                if self.peek() != Some(')') {
                    return None;
                }
                self.i += 1;
                return Some(q);
            }
            self.number()
        }
        fn number(&mut self) -> Option<Q> {
            self.ws();
            let start = self.i;
            while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                self.i += 1;
            }
            if self.s.get(self.i).is_some_and(|c| *c == 'e' || *c == 'E')
                && self.s.get(self.i + 1).is_some_and(|c| c.is_ascii_digit() || *c == '-')
            {
                self.i += 2;
                while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
            }
            let text: String = self.s[start..self.i].iter().collect();
            let mut v: f64 = text.parse().ok()?;
            // optional space, then [prefix]unit
            let save = self.i;
            self.ws();
            let rest: String = self.s[self.i..].iter().take_while(|c| c.is_alphabetic()).collect();
            let mut d = [0, 0, 0];
            if !rest.is_empty() {
                let mut matched = false;
                for (name, dim) in UNITS {
                    if rest == *name {
                        d = *dim;
                        matched = true;
                    } else if let Some(p) = rest.strip_suffix(name).filter(|p| p.chars().count() == 1).and_then(|p| prefix(p.chars().next()?)) {
                        v *= p;
                        d = *dim;
                        matched = true;
                    }
                    if matched {
                        break;
                    }
                }
                if !matched && rest.chars().count() == 1 {
                    if let Some(p) = prefix(rest.chars().next().unwrap()) {
                        v *= p; // bare prefix, e.g. 4.7k
                        matched = true;
                    }
                }
                if !matched {
                    return None;
                }
                self.i += rest.chars().count();
            } else {
                self.i = save;
            }
            Some(Q { v, d })
        }
    }

    fn unit_name(d: Dim) -> Option<&'static str> {
        if d == [0, 0, 0] {
            return Some("");
        }
        UNITS.iter().filter(|(n, _)| *n != "ohms" && *n != "ohm").find(|(_, u)| *u == d).map(|(n, _)| *n)
    }

    fn fmt_num(v: f64) -> String {
        if v == 0.0 {
            return "0".into();
        }
        let s = if v.abs() >= 1e6 || v.abs() < 1e-4 { format!("{v:.4e}") } else { format!("{:.6}", v) };
        if s.contains('e') {
            s
        } else {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    }

    /// Evaluate e.g. `3.3V / 220 ohm` → `"0.015 A (15 mA)"`, `4.7k * 2` →
    /// `"9400"`. None when the text is not a well-formed expression or mixes
    /// incompatible units.
    pub fn eval(expr: &str) -> Option<String> {
        let mut p = P { s: expr.chars().collect(), i: 0 };
        let q = p.expr()?;
        if p.peek().is_some() || !q.v.is_finite() {
            return None;
        }
        let unit = unit_name(q.d)?;
        if unit.is_empty() {
            return Some(fmt_num(q.v));
        }
        let mut out = format!("{} {unit}", fmt_num(q.v));
        let a = q.v.abs();
        let scaled = [(1e9, "G"), (1e6, "M"), (1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "µ"), (1e-9, "n"), (1e-12, "p")]
            .into_iter()
            .find(|(f, _)| a >= *f);
        if let Some((f, p)) = scaled.filter(|(f, _)| *f != 1.0) {
            out.push_str(&format!(" ({} {p}{unit})", fmt_num(q.v / f)));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOLS: &[&str] = &["calc", "open_file", "search_notes", "read_file", "write_file"];

    #[test]
    fn calculator() {
        assert_eq!(calc::eval("3.3V / 220 ohm").as_deref(), Some("0.015 A (15 mA)"));
        assert_eq!(calc::eval("4.7k * 2").as_deref(), Some("9400"));
        assert_eq!(calc::eval("(5V - 2.1V) / 20mA").as_deref(), Some("145 Ω"));
        assert_eq!(calc::eval("12V * 1.5A").as_deref(), Some("18 W"));
        assert_eq!(calc::eval("2^10").as_deref(), Some("1024"));
        assert_eq!(calc::eval("1 / (2 * 3.14159 * 10kohm * 100nF)").as_deref().map(|s| s.starts_with("159.15") && s.ends_with("Hz")), Some(true));
        assert!(calc::eval("3V + 2A").is_none());
        assert!(calc::eval("1 / 0").is_none());
        assert!(calc::eval("servo angle").is_none());
    }

    #[test]
    fn direct_answers() {
        let r = route("3.3V / 220 ohm", false, TOOLS);
        let d = r.direct.unwrap();
        assert_eq!((d.tool.as_str(), r.suggested_tier), ("calc", Tier::Tiny));
        assert_eq!(d.args["expr"], "3.3V / 220 ohm");
        assert_eq!(d.local_result.as_deref(), Some("0.015 A (15 mA)"));
        assert_eq!(route("what is 12 * 7?", false, TOOLS).direct.unwrap().local_result.as_deref(), Some("84"));
        let d = route("open notes/x.md", false, TOOLS).direct.unwrap();
        assert_eq!((d.tool.as_str(), d.args["path"].as_str()), ("open_file", Some("notes/x.md")));
        let d = route("search servo", false, TOOLS).direct.unwrap();
        assert_eq!((d.tool.as_str(), d.args["query"].as_str()), ("search_notes", Some("servo")));
        // no matching tool offered: no direct answer
        assert!(route("search servo", false, &["write_file"]).direct.is_none());
        // a question disguised as a search goes to a model
        assert!(route("find out why my servo jitters", false, TOOLS).direct.is_none());
        assert!(route("open the pod bay doors", false, TOOLS).direct.is_none());
    }

    #[test]
    fn task_and_difficulty_table() {
        let cases: &[(&str, bool, Task, Difficulty)] = &[
            ("hi there", false, Task::Chat, Difficulty::Easy),
            ("what is a pull-up resistor", false, Task::Chat, Difficulty::Easy),
            ("fix this", true, Task::Code, Difficulty::Medium),
            ("why does my sketch crash when the interrupt fires during Serial.print()?", false, Task::Code, Difficulty::Hard),
            ("refactor src/main.cpp into a state machine and explain the tradeoffs", false, Task::Code, Difficulty::Hard),
            ("extract the part numbers from this BOM as json", false, Task::Extract, Difficulty::Medium),
            ("list my notes tagged servo", false, Task::ToolUse, Difficulty::Easy),
            ("design a plan for a solar powered weather station: power budget, enclosure, firmware", false, Task::Plan, Difficulty::Hard),
        ];
        for (q, focus, task, diff) in cases {
            let r = route(q, *focus, TOOLS);
            assert_eq!((r.task, r.difficulty), (*task, *diff), "{q}: {:?}", r.reasons);
        }
    }

    #[test]
    fn plans_and_tiers() {
        let r = route("design a plan for a solar powered weather station: power budget, enclosure, firmware", false, TOOLS);
        assert!(r.needs_plan);
        assert_eq!(r.suggested_tier, Tier::Large);
        let multi = route("1. read the sketch\n2. fix the pin numbers\n3. add a debounce\n4. compile it", false, TOOLS);
        assert!(multi.needs_plan);
        assert_eq!(route("hi there", false, TOOLS).suggested_tier, Tier::Tiny);
        assert_eq!(route("fix this", true, TOOLS).suggested_tier, Tier::Small);
        assert!(!route("hi there", false, TOOLS).reasons.is_empty());
    }

    #[test]
    fn escalation() {
        let mut r = route("fix this", true, TOOLS);
        assert_eq!(escalate(&r, FailureKind::ValidationFailed, false), Some(Tier::Large));
        r.suggested_tier = Tier::Large;
        assert_eq!(escalate(&r, FailureKind::CheckFailed, false), None, "no cloud unless allowed");
        assert_eq!(escalate(&r, FailureKind::CheckFailed, true), Some(Tier::Cloud));
        assert_eq!(escalate(&r, FailureKind::Timeout, true), None);
        r.suggested_tier = Tier::Cloud;
        assert_eq!(escalate(&r, FailureKind::Loop, true), None);
        r.suggested_tier = Tier::Tiny;
        assert_eq!(escalate(&r, FailureKind::InvalidOutput, false), Some(Tier::Small));
    }
}
