//! Compiler diagnostics: GCC/Clang text, Cargo JSON and user regexes.
//! File paths are made project-relative when they point inside the project.

use crate::Plan;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

fn sev(s: &str) -> Severity {
    match s.to_lowercase().as_str() {
        "warning" | "warn" => Severity::Warning,
        "note" | "info" | "help" => Severity::Note,
        _ => Severity::Error,
    }
}

fn gcc() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // `path:line:col: error: message` (column optional); `fatal error` counts as error.
    R.get_or_init(|| Regex::new(r"^(?P<file>(?:[A-Za-z]:)?[^:\n]+?):(?P<line>\d+):(?:(?P<col>\d+):)? (?:fatal )?(?P<severity>error|warning|note): (?P<message>.+)$").expect("static"))
}

fn ansi() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\x1b\[[0-9;]*m").expect("static"))
}

pub fn relativize(file: &str, root: &Path) -> String {
    let p = Path::new(file);
    let rootc = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    for r in [root.to_path_buf(), rootc] {
        if let Ok(rel) = p.strip_prefix(&r) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    file.trim_start_matches("./").to_string()
}

/// `text` without ANSI colour sequences.
pub fn strip_ansi(text: &str) -> std::borrow::Cow<'_, str> {
    ansi().replace_all(text, "")
}

/// Append one diagnostic per line of `text` that `re` matches. Named groups:
/// `file`, `line`, `col`, `severity`, `message` (all optional). Used for the
/// GCC format, user regexes and the line-based formats of project checks.
pub fn parse_regex(re: &Regex, text: &str, root: &Path, out: &mut Vec<Diagnostic>) {
    from_regex(re, text, root, out)
}

fn from_regex(re: &Regex, text: &str, root: &Path, out: &mut Vec<Diagnostic>) {
    // `$ cmd` lines are the commands we echoed, not compiler output.
    for l in text.lines().filter(|l| !l.starts_with("$ ")) {
        let l = ansi().replace_all(l, "");
        if let Some(c) = re.captures(&l) {
            let get = |n: &str| c.name(n).map(|m| m.as_str().to_string());
            let d = Diagnostic {
                severity: get("severity").map_or(Severity::Error, |s| sev(&s)),
                message: get("message").unwrap_or_else(|| l.to_string()).trim().to_string(),
                file: get("file").map(|f| relativize(f.trim(), root)),
                line: get("line").and_then(|x| x.parse().ok()),
                column: get("col").and_then(|x| x.parse().ok()),
            };
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
}

/// Diagnostics from Cargo's `--message-format=json*` lines.
fn cargo(text: &str, root: &Path, out: &mut Vec<Diagnostic>) {
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if v.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let m = &v["message"];
        let level = m["level"].as_str().unwrap_or("error");
        if level == "failure-note" {
            continue;
        }
        let span = m["spans"].as_array().and_then(|a| a.iter().find(|s| s["is_primary"].as_bool() == Some(true)).or(a.first()));
        out.push(Diagnostic {
            severity: sev(level),
            message: m["message"].as_str().unwrap_or("").to_string(),
            file: span.and_then(|s| s["file_name"].as_str()).map(|f| relativize(f, root)),
            line: span.and_then(|s| s["line_start"].as_u64()).map(|x| x as u32),
            column: span.and_then(|s| s["column_start"].as_u64()).map(|x| x as u32),
        });
    }
}

/// What to show for a Cargo JSON line: the rendered message, plain lines as is, nothing for other JSON.
pub fn cargo_rendered(line: &str) -> Option<String> {
    match serde_json::from_str::<Value>(line) {
        Ok(v) => v.get("message").and_then(|m| m.get("rendered")).and_then(Value::as_str).map(|s| ansi().replace_all(s.trim_end(), "").to_string()),
        Err(_) => Some(line.to_string()),
    }
}

pub fn parse(text: &str, plan: &Plan, root: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if plan.cargo_json {
        cargo(text, root, &mut out);
    }
    if let Some(re) = plan.error_regex.as_deref().and_then(|r| Regex::new(r).ok()) {
        from_regex(&re, text, root, &mut out);
    }
    from_regex(gcc(), text, root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Plan {
        Plan { steps: vec![], error_regex: None, cargo_json: false }
    }

    #[test]
    fn gcc_and_clang() {
        let root = Path::new("/home/u/proj");
        let t = "/home/u/proj/src/main.cpp:12:5: error: 'foo' was not declared in this scope\n\
                 src/util.h:3: warning: unused variable 'x' [-Wunused-variable]\n\
                 \x1b[1m/usr/include/stdio.h:10:2: \x1b[0mnote: expanded from macro\n\
                 C:/work/a.c:7:1: fatal error: missing.h: No such file or directory\n\
                 make: *** [Makefile:3: all] Error 1\n";
        let d = parse(t, &plain(), root);
        assert_eq!(d.len(), 4);
        assert_eq!((d[0].file.as_deref(), d[0].line, d[0].column, d[0].severity), (Some("src/main.cpp"), Some(12), Some(5), Severity::Error));
        assert_eq!((d[1].severity, d[1].column), (Severity::Warning, None));
        assert_eq!(d[2].file.as_deref(), Some("/usr/include/stdio.h"));
        assert_eq!((d[3].file.as_deref(), d[3].severity), (Some("C:/work/a.c"), Severity::Error));
    }

    #[test]
    fn cargo_json() {
        let l = r#"{"reason":"compiler-message","message":{"level":"error","message":"cannot find value `x`","rendered":"error[E0425]: cannot find value `x`\n","spans":[{"file_name":"src/main.rs","line_start":4,"column_start":13,"is_primary":true}]}}"#;
        let p = Plan { steps: vec![], error_regex: None, cargo_json: true };
        let d = parse(&format!("{l}\n{{\"reason\":\"build-finished\",\"success\":false}}\n"), &p, Path::new("/x"));
        assert_eq!(d, vec![Diagnostic { severity: Severity::Error, message: "cannot find value `x`".into(), file: Some("src/main.rs".into()), line: Some(4), column: Some(13) }]);
        assert_eq!(cargo_rendered(l).as_deref(), Some("error[E0425]: cannot find value `x`"));
        assert_eq!(cargo_rendered(r#"{"reason":"build-finished"}"#), None);
        assert_eq!(cargo_rendered("   Compiling foo").as_deref(), Some("   Compiling foo"));
    }

    #[test]
    fn user_regex() {
        let p = Plan { steps: vec![], error_regex: Some(r"^ERR (?P<file>\S+) line (?P<line>\d+): (?P<message>.*)$".into()), cargo_json: false };
        let d = parse("ERR fpga/top.v line 42: syntax error\n", &p, Path::new("/x"));
        assert_eq!((d[0].file.as_deref(), d[0].line, d[0].message.as_str()), (Some("fpga/top.v"), Some(42), "syntax error"));
    }
}
