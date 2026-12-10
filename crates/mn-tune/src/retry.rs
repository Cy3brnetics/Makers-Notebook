//! Check-and-retry loop as a pure state machine, plus compiler/runtime
//! error extraction.
//!
//! ```text
//! edit applied ──► RunCheck("compile") ──ok──► RunCheck("test") ──ok──► Done
//!                        │ fail                     │ fail
//!                        ▼                          ▼
//!                  Retry { feedback }  (or GiveUp after max attempts /
//!                                       the same errors three times)
//! ```
//!
//! The caller runs the named check, feeds the output back with
//! [`Loop::on_check_result`] and, on `Retry`, sends `feedback` to the model.
//! Feedback holds only the error lines plus one line of context, deduped and
//! capped, because a small model drowns in a full build log.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::estimate_tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// gcc / clang / arduino-cli / platformio / rustc / ld.
    Compiler,
    OpenScad,
    Python,
    Generic,
}

impl ToolKind {
    /// Guess from a check name or command line.
    pub fn guess(name: &str) -> ToolKind {
        let n = name.to_lowercase();
        if n.contains("scad") {
            ToolKind::OpenScad
        } else if ["python", "pytest", ".py", "micropython", "mpremote"].iter().any(|k| n.contains(k)) {
            ToolKind::Python
        } else if ["cargo", "rustc", "gcc", "g++", "clang", "arduino", "pio", "platformio", "make", "cmake", "ninja", "compile", "build"]
            .iter()
            .any(|k| n.contains(k))
        {
            ToolKind::Compiler
        } else {
            ToolKind::Generic
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Diag {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub severity: Severity,
    pub message: String,
    /// 0-based index of the line in the output this came from.
    pub at: usize,
}

impl Diag {
    fn location(&self) -> String {
        match (&self.file, self.line, self.col) {
            (Some(f), Some(l), Some(c)) => format!("{f}:{l}:{c}: "),
            (Some(f), Some(l), None) => format!("{f}:{l}: "),
            (Some(f), None, _) => format!("{f}: "),
            _ => String::new(),
        }
    }
}

fn sev(s: &str) -> Severity {
    let s = s.to_lowercase();
    if s.contains("warn") {
        Severity::Warning
    } else if s.contains("note") || s.contains("trace") || s.contains("help") {
        Severity::Note
    } else {
        Severity::Error
    }
}

fn re(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).expect("static regex")
}

fn gcc_like(lines: &[&str], out: &mut Vec<Diag>) {
    let main = re(r"^((?:[A-Za-z]:)?[^:\s][^:]*?):(\d+):(?:(\d+):)?\s*(fatal error|error|warning|note):\s*(.*)$");
    let undefined = re(r"^((?:[A-Za-z]:)?[^:\s][^:]*?):(?:\(\.text[^)]*\)|(\d+)):?\s*(undefined reference to .*|multiple definition of .*)$");
    let ld = re(r"^(?:/\S*)?(?:ld|collect2|ld\.lld|xtensa-\S+-ld|avr-ld)(?:\.exe)?: (?:error: )?(.*)$");
    for (i, l) in lines.iter().enumerate() {
        let l = l.trim_end();
        if let Some(c) = main.captures(l) {
            out.push(Diag {
                file: Some(c[1].to_string()),
                line: c[2].parse().ok(),
                col: c.get(3).and_then(|m| m.as_str().parse().ok()),
                severity: sev(&c[4]),
                message: c[5].trim().to_string(),
                at: i,
            });
        } else if let Some(c) = undefined.captures(l) {
            out.push(Diag {
                file: Some(c[1].to_string()),
                line: c.get(2).and_then(|m| m.as_str().parse().ok()),
                col: None,
                severity: Severity::Error,
                message: c[3].to_string(),
                at: i,
            });
        } else if let Some(c) = ld.captures(l) {
            out.push(Diag { file: None, line: None, col: None, severity: Severity::Error, message: c[1].to_string(), at: i });
        }
    }
}

fn rustc(lines: &[&str], out: &mut Vec<Diag>) {
    let head = re(r"^(error|warning)(\[E\d{4}\])?: (.*)$");
    let arrow = re(r"^\s*--> (.+?):(\d+):(\d+)$");
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = head.captures(l.trim_end()) else { continue };
        let msg = c[3].to_string();
        // summary lines carry no location and add nothing
        if msg.starts_with("aborting due to") || msg.starts_with("could not compile") || msg.contains("generated ") && msg.contains("warning") {
            continue;
        }
        let code = c.get(2).map(|m| m.as_str()).unwrap_or("");
        let loc = lines.iter().skip(i + 1).take(3).find_map(|n| arrow.captures(n));
        out.push(Diag {
            file: loc.as_ref().map(|m| m[1].to_string()),
            line: loc.as_ref().and_then(|m| m[2].parse().ok()),
            col: loc.as_ref().and_then(|m| m[3].parse().ok()),
            severity: sev(&c[1]),
            message: format!("{msg}{}", if code.is_empty() { String::new() } else { format!(" {code}") }),
            at: i,
        });
    }
}

fn openscad(lines: &[&str], out: &mut Vec<Diag>) {
    let head = re(r"^(ERROR|WARNING|DEPRECATED):\s*(.*)$");
    let loc = re(r#",?\s*in file\s+"?([^",]+?)"?,\s*line\s+(\d+)\s*:?"#);
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = head.captures(l.trim_end()) else { continue };
        let body = c[2].to_string();
        let (file, line, message) = match loc.captures(&body) {
            Some(m) => {
                let whole = m.get(0).unwrap();
                let (before, after) = (body[..whole.start()].trim(), body[whole.end()..].trim());
                let msg = if after.is_empty() { before.to_string() } else { format!("{before}: {after}") };
                (Some(m[1].trim().to_string()), m[2].parse().ok(), msg.trim_end_matches(':').trim().to_string())
            }
            None => (None, None, body.trim().to_string()),
        };
        let severity = if &c[1] == "ERROR" { Severity::Error } else { Severity::Warning };
        out.push(Diag { file, line, col: None, severity, message, at: i });
    }
}

fn python(lines: &[&str], out: &mut Vec<Diag>) {
    let frame = re(r#"^\s*File "([^"]+)", line (\d+)"#);
    let exc = re(r"^([A-Za-z_][\w.]*(?:Error|Exception|Warning|Interrupt|Exit)|[A-Z]\w*Error|AssertionError|StopIteration)(?::\s*(.*))?$");
    let mut last_frame: Option<(String, u32)> = None;
    let mut in_tb = false;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_end();
        if t.starts_with("Traceback (most recent call last)") {
            in_tb = true;
            last_frame = None;
            continue;
        }
        if let Some(c) = frame.captures(t) {
            in_tb = true;
            last_frame = Some((c[1].to_string(), c[2].parse().unwrap_or(0)));
            continue;
        }
        if in_tb && !t.starts_with(' ') {
            if let Some(c) = exc.captures(t) {
                let message = match c.get(2) {
                    Some(m) if !m.as_str().is_empty() => format!("{}: {}", &c[1], m.as_str()),
                    _ => c[1].to_string(),
                };
                out.push(Diag {
                    file: last_frame.as_ref().map(|f| f.0.clone()),
                    line: last_frame.as_ref().map(|f| f.1),
                    col: None,
                    severity: if c[1].ends_with("Warning") { Severity::Warning } else { Severity::Error },
                    message,
                    at: i,
                });
                in_tb = false;
                last_frame = None;
            }
        }
    }
}

fn generic(lines: &[&str], out: &mut Vec<Diag>) {
    let e = re(r"(?i)\b(error|failed|failure|fatal|exception)\b");
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if !t.is_empty() && e.is_match(t) {
            out.push(Diag { file: None, line: None, col: None, severity: Severity::Error, message: t.to_string(), at: i });
        }
    }
}

/// Diagnostics in tool output, in output order, deduplicated by
/// (file, line, message). Errors and warnings are both returned; notes
/// only when they carry a location.
pub fn extract_errors(output: &str, tool: ToolKind) -> Vec<Diag> {
    let lines: Vec<&str> = output.lines().collect();
    let mut found = Vec::new();
    match tool {
        ToolKind::Compiler => {
            rustc(&lines, &mut found);
            gcc_like(&lines, &mut found);
        }
        ToolKind::OpenScad => openscad(&lines, &mut found),
        ToolKind::Python => python(&lines, &mut found),
        ToolKind::Generic => {
            rustc(&lines, &mut found);
            gcc_like(&lines, &mut found);
            openscad(&lines, &mut found);
            python(&lines, &mut found);
            if found.is_empty() {
                generic(&lines, &mut found);
            }
        }
    }
    if found.is_empty() && tool != ToolKind::Generic {
        generic(&lines, &mut found);
    }
    found.sort_by_key(|d| d.at);
    let mut seen = HashSet::new();
    found.retain(|d| (d.severity != Severity::Note || d.file.is_some()) && seen.insert((d.file.clone(), d.line, d.message.clone())));
    found
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub tool: ToolKind,
}

impl Check {
    /// A check whose output format is guessed from its name.
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        let tool = ToolKind::guess(&name);
        Self { name, tool }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    /// Failed check rounds allowed before giving up.
    pub max_attempts: u32,
    pub checks: Vec<Check>,
    /// Cap on the feedback text sent back to the model.
    pub feedback_tokens: u32,
    /// Warnings alone do not fail a check, but list them in feedback.
    pub include_warnings: bool,
}

impl Policy {
    pub fn new(max_attempts: u32, checks: Vec<Check>) -> Self {
        Self { max_attempts, checks, feedback_tokens: 400, include_warnings: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Next {
    /// Run this check and report back with `on_check_result`.
    RunCheck(String),
    Done,
    Retry {
        feedback: String,
        /// The same errors came back after an edit: suggest a bigger model.
        escalate: bool,
    },
    GiveUp { summary: String },
}

/// (file, line, message): what makes two failures "the same".
type ErrorKey = (Option<String>, Option<u32>, String);

#[derive(Debug, Clone)]
pub struct Loop {
    policy: Policy,
    attempt: u32,
    check: usize,
    files: Vec<String>,
    last_sig: Option<Vec<ErrorKey>>,
    repeats: u32,
    log: Vec<String>,
}

impl Loop {
    pub fn new(policy: Policy) -> Self {
        Self { policy, attempt: 0, check: 0, files: Vec::new(), last_sig: None, repeats: 0, log: Vec::new() }
    }

    /// Failed rounds so far.
    pub fn attempts(&self) -> u32 {
        self.attempt
    }

    /// An edit landed: start the checks from the top.
    pub fn on_edit_applied(&mut self, files: &[&str]) -> Next {
        for f in files {
            if !self.files.iter().any(|x| x == f) {
                self.files.push(f.to_string());
            }
        }
        self.check = 0;
        match self.policy.checks.first() {
            Some(c) => Next::RunCheck(c.name.clone()),
            None => Next::Done,
        }
    }

    /// Result of the check last returned by `RunCheck`.
    pub fn on_check_result(&mut self, output: &str, ok: bool) -> Next {
        let Some(check) = self.policy.checks.get(self.check).cloned() else { return Next::Done };
        if ok {
            self.log.push(format!("{} passed", check.name));
            self.check += 1;
            return match self.policy.checks.get(self.check) {
                Some(c) => Next::RunCheck(c.name.clone()),
                None => Next::Done,
            };
        }
        self.attempt += 1;
        let diags = extract_errors(output, check.tool);
        let errors: Vec<&Diag> = diags.iter().filter(|d| d.severity == Severity::Error).collect();
        let sig: Vec<_> = errors.iter().map(|d| (d.file.clone(), d.line, d.message.clone())).collect();
        let same = !sig.is_empty() && self.last_sig.as_ref() == Some(&sig);
        self.repeats = if same { self.repeats + 1 } else { 0 };
        self.last_sig = Some(sig);
        let first = errors.first().map(|d| format!("{}{}", d.location(), d.message)).unwrap_or_else(|| "failed".into());
        self.log.push(format!("{} failed: {first}", check.name));

        if self.attempt >= self.policy.max_attempts || self.repeats >= 2 {
            let why = if self.repeats >= 2 { "the same errors came back three times" } else { "out of attempts" };
            return Next::GiveUp {
                summary: format!(
                    "Stopped after {} attempt(s) ({why}). Files touched: {}.\n{}",
                    self.attempt,
                    if self.files.is_empty() { "none".to_string() } else { self.files.join(", ") },
                    self.log.join("\n")
                ),
            };
        }
        let feedback = self.feedback(&check, output, &diags);
        self.check = 0;
        Next::Retry { feedback, escalate: same }
    }

    fn feedback(&self, check: &Check, output: &str, diags: &[Diag]) -> String {
        let lines: Vec<&str> = output.lines().collect();
        let cap = self.policy.feedback_tokens.max(50);
        let mut out = format!("`{}` failed (attempt {}/{}). Fix these and reply with edit blocks:\n", check.name, self.attempt, self.policy.max_attempts);
        let wanted: Vec<&Diag> = diags
            .iter()
            .filter(|d| d.severity == Severity::Error || (self.policy.include_warnings && d.severity == Severity::Warning))
            .collect();
        if wanted.is_empty() {
            // nothing recognisable: the tail of the log
            let tail: Vec<&str> = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(8).copied().collect();
            for l in tail.into_iter().rev() {
                out.push_str(l.trim_end());
                out.push('\n');
            }
            return truncate_tokens(out, cap);
        }
        let mut shown = 0;
        for d in &wanted {
            let mut item = format!("{}{}: {}\n", d.location(), match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Note => "note",
            }, d.message);
            // one line of context: the source line most tools print next
            if let Some(ctx) = lines.get(d.at + 1).map(|l| l.trim_end()).filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with("-->") && !(t.contains(": error") || t.contains(": warning") || t.starts_with("error") || t.starts_with("File \""))
            }) {
                item.push_str(ctx);
                item.push('\n');
            }
            if estimate_tokens(&out) + estimate_tokens(&item) > cap {
                break;
            }
            out.push_str(&item);
            shown += 1;
        }
        if shown < wanted.len() {
            out.push_str(&format!("({} more not shown)\n", wanted.len() - shown));
        }
        out
    }
}

fn truncate_tokens(s: String, cap: u32) -> String {
    if estimate_tokens(&s) <= cap {
        return s;
    }
    let keep = (cap as usize) * 4;
    let cut: String = s.chars().take(keep).collect();
    format!("{cut}…\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARDUINO: &str = r#"/home/u/Arduino/blink/blink.ino: In function 'void loop()':
/home/u/Arduino/blink/blink.ino:12:3: error: 'digitalWrit' was not declared in this scope; did you mean 'digitalWrite'?
   12 |   digitalWrit(LED, HIGH);
      |   ^~~~~~~~~~~
      |   digitalWrite
/home/u/Arduino/blink/blink.ino:14:17: warning: unused variable 'x' [-Wunused-variable]
   14 |   int x = 5;
/home/u/Arduino/blink/blink.ino:12:3: error: 'digitalWrit' was not declared in this scope; did you mean 'digitalWrite'?
exit status 1

Compilation error: 'digitalWrit' was not declared in this scope; did you mean 'digitalWrite'?"#;

    const PIO_LINK: &str = r#"Linking .pio/build/esp32dev/firmware.elf
/home/u/.platformio/packages/toolchain-xtensa-esp32/bin/../lib/gcc/xtensa-esp32-elf/8.4.0/../../../../xtensa-esp32-elf/bin/ld: .pio/build/esp32dev/src/main.cpp.o:(.literal._Z5setupv+0x0): undefined reference to `initSensor()'
collect2: error: ld returned 1 exit status
*** [.pio/build/esp32dev/firmware.elf] Error 1"#;

    const RUSTC: &str = r#"   Compiling demo v0.1.0 (/tmp/demo)
error[E0425]: cannot find value `pinn` in this scope
 --> src/main.rs:4:20
  |
4 |     println!("{}", pinn);
  |                    ^^^^ help: a local variable with a similar name exists: `pin`

warning: unused variable: `y`
 --> src/main.rs:5:9
  |
error: aborting due to 1 previous error; 1 warning emitted
error: could not compile `demo` (bin "demo") due to 1 previous error"#;

    const SCAD: &str = r#"Parsing design (AST generation)...
WARNING: Ignoring unknown variable 'wall' in file case.scad, line 7
ERROR: Parser error in file "/home/u/case.scad", line 12: syntax error
Execution aborted"#;

    const PY: &str = r#"Traceback (most recent call last):
  File "/home/u/tool.py", line 30, in <module>
    main()
  File "/home/u/tool.py", line 22, in main
    value = int(port)
ValueError: invalid literal for int() with base 10: '/dev/ttyUSB0'"#;

    #[test]
    fn gcc_arduino_errors() {
        let d = extract_errors(ARDUINO, ToolKind::Compiler);
        assert_eq!(d.len(), 2, "{d:#?}");
        assert_eq!(d[0].file.as_deref(), Some("/home/u/Arduino/blink/blink.ino"));
        assert_eq!((d[0].line, d[0].col, d[0].severity), (Some(12), Some(3), Severity::Error));
        assert!(d[0].message.starts_with("'digitalWrit' was not declared"));
        assert_eq!(d[1].severity, Severity::Warning);
    }

    #[test]
    fn linker_errors() {
        let d = extract_errors(PIO_LINK, ToolKind::Compiler);
        assert!(d.iter().any(|x| x.message.contains("undefined reference to `initSensor()'")), "{d:#?}");
        assert!(d.iter().any(|x| x.message.contains("ld returned 1 exit status")));
    }

    #[test]
    fn rustc_errors() {
        let d = extract_errors(RUSTC, ToolKind::Compiler);
        assert_eq!(d.len(), 2, "{d:#?}");
        assert_eq!(d[0].message, "cannot find value `pinn` in this scope [E0425]");
        assert_eq!((d[0].file.as_deref(), d[0].line, d[0].col), (Some("src/main.rs"), Some(4), Some(20)));
        assert_eq!(d[1].severity, Severity::Warning);
    }

    #[test]
    fn openscad_errors() {
        let d = extract_errors(SCAD, ToolKind::OpenScad);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].file.as_deref(), d[0].line, d[0].severity), (Some("case.scad"), Some(7), Severity::Warning));
        assert_eq!(d[0].message, "Ignoring unknown variable 'wall'");
        assert_eq!((d[1].file.as_deref(), d[1].line), (Some("/home/u/case.scad"), Some(12)));
        assert_eq!(d[1].message, "Parser error: syntax error");
    }

    #[test]
    fn python_traceback() {
        let d = extract_errors(PY, ToolKind::Python);
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].file.as_deref(), d[0].line), (Some("/home/u/tool.py"), Some(22)));
        assert!(d[0].message.starts_with("ValueError: invalid literal"));
        // generic mode finds it too; unknown output falls back to error-ish lines
        assert_eq!(extract_errors(PY, ToolKind::Generic).len(), 1);
        let g = extract_errors("step 1 ok\nupload FAILED: no device\n", ToolKind::Generic);
        assert_eq!(g[0].message, "upload FAILED: no device");
        assert_eq!(ToolKind::guess("arduino-cli compile"), ToolKind::Compiler);
        assert_eq!(ToolKind::guess("openscad -o out.stl case.scad"), ToolKind::OpenScad);
        assert_eq!(ToolKind::guess("pytest -q"), ToolKind::Python);
    }

    #[test]
    fn loop_runs_checks_in_order_and_finishes() {
        let mut l = Loop::new(Policy::new(3, vec![Check::new("arduino-cli compile"), Check::new("pytest")]));
        assert_eq!(l.on_edit_applied(&["blink.ino"]), Next::RunCheck("arduino-cli compile".into()));
        assert_eq!(l.on_check_result("ok", true), Next::RunCheck("pytest".into()));
        assert_eq!(l.on_check_result("1 passed", true), Next::Done);
        let mut none = Loop::new(Policy::new(3, vec![]));
        assert_eq!(none.on_edit_applied(&["a"]), Next::Done);
    }

    #[test]
    fn loop_feedback_is_trimmed_and_detects_repeats() {
        let mut l = Loop::new(Policy::new(5, vec![Check::new("arduino-cli compile")]));
        l.on_edit_applied(&["blink.ino"]);
        let Next::Retry { feedback, escalate } = l.on_check_result(ARDUINO, false) else { panic!() };
        assert!(!escalate);
        assert!(feedback.contains("blink.ino:12:3: error: 'digitalWrit' was not declared"));
        assert!(feedback.contains("digitalWrit(LED, HIGH);"), "one line of context:\n{feedback}");
        assert!(!feedback.contains("unused variable"), "warnings hidden by default");
        assert_eq!(feedback.matches("was not declared").count(), 1, "deduped:\n{feedback}");
        assert!(!feedback.contains("exit status"));
        // same errors again -> escalate hint
        l.on_edit_applied(&["blink.ino"]);
        let Next::Retry { escalate, .. } = l.on_check_result(ARDUINO, false) else { panic!() };
        assert!(escalate);
        // third time: give up even though attempts remain
        l.on_edit_applied(&["blink.ino"]);
        let Next::GiveUp { summary } = l.on_check_result(ARDUINO, false) else { panic!() };
        assert!(summary.contains("same errors") && summary.contains("blink.ino"));
    }

    #[test]
    fn loop_gives_up_after_max_attempts_and_caps_feedback() {
        let big: String = (0..200).map(|i| format!("src/m.c:{i}:1: error: problem number {i}\n")).collect();
        let mut p = Policy::new(2, vec![Check::new("make")]);
        p.feedback_tokens = 120;
        let mut l = Loop::new(p);
        l.on_edit_applied(&["src/m.c"]);
        let Next::Retry { feedback, .. } = l.on_check_result(&big, false) else { panic!() };
        assert!(estimate_tokens(&feedback) <= 140, "{}", estimate_tokens(&feedback));
        assert!(feedback.contains("more not shown"));
        l.on_edit_applied(&["src/m.c"]);
        assert!(matches!(l.on_check_result(SCAD, false), Next::GiveUp { .. }));
        assert_eq!(l.attempts(), 2);
    }
}
