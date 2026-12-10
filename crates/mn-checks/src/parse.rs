//! Diagnostics from a check's output.
//!
//! With an `error_regex` on the check, only that regex is used (through
//! `mn-build`, exactly like a `custom_script` build). Without one, the
//! built-in parsers run:
//!
//! | Tool | Format |
//! |---|---|
//! | gcc, clang, eslint `--format unix`, … | `file:line:col: error: message` (`mn-build`) |
//! | cargo `--message-format=json*` | compiler-message lines (`mn-build`) |
//! | cargo / rustc `--message-format=short` | `file:line:col: error[E0425]: message` |
//! | cargo / rustc, clippy (default output) | `error[E0425]: message` then ` --> file:line:col` |
//! | cargo test | `thread 'name' panicked at file:line:col:` then the message |
//! | tsc | `file(line,col): error TS2322: message`, and the `--pretty` form |
//! | svelte-check (piped: machine output) | `<ms> ERROR "file" line:col "message"` |
//! | svelte-check `--output human` | `file:line:col` then `Error: message` |
//! | vitest | ` FAIL  file > suite > test`, the error, then ` ❯ file:line:col` |
//!
//! Paths a tool prints are relative to the check's working directory; the
//! diagnostics carry project-relative paths so the editor can open them.

use mn_build::diag::{parse_regex, relativize, strip_ansi};
use mn_build::{Diagnostic, Plan, Severity};
use mn_config::Check;
use regex::Regex;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

/// No check needs more than this many diagnostics to be acted on.
pub const MAX_DIAGNOSTICS: usize = 500;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).expect("static regex"))
        }
    };
}

// Line formats, run through `mn_build::diag::parse_regex`.
re!(rustc_short, r"^(?P<file>[^\s:][^:]*):(?P<line>\d+):(?P<col>\d+): (?P<severity>error|warning)(?:\[[A-Za-z0-9_:]+\])?: (?P<message>.+)$");
re!(tsc_plain, r"^(?P<file>[^\s(][^(]*)\((?P<line>\d+),(?P<col>\d+)\): (?P<severity>error|warning) (?P<message>TS\d+: .+)$");
re!(tsc_pretty, r"^(?P<file>[^\s:][^:]*):(?P<line>\d+):(?P<col>\d+) - (?P<severity>error|warning) (?P<message>TS\d+: .+)$");

// Formats that span lines or quote their fields.
re!(rustc_head, r"^(error|warning)(?:\[[A-Za-z0-9_:]+\])?: (.+)$");
re!(rustc_arrow, r"^\s*--> (.+):(\d+):(\d+)$");
re!(rust_panic, r"^thread '(.+?)'(?: \(\d+\))? panicked at (.+?):(\d+):(\d+):$");
re!(svelte_machine, r#"^\d+ (ERROR|WARNING) ("(?:[^"\\]|\\.)*") (\d+):(\d+) ("(?:[^"\\]|\\.)*")"#);
re!(location_line, r"^(\S.*):(\d+):(\d+)$");
re!(svelte_human, r"^(Error|Warn|Hint): (.+)$");
re!(vitest_fail, r"^\s*FAIL\s+(.+)$");
re!(vitest_frame, r"^\s*❯ (?:\S.*\s)?(\S+?):(\d+):(\d+)$");

fn diag(severity: Severity, message: &str, file: Option<&str>, line: Option<&str>, column: Option<&str>, base: &Path) -> Diagnostic {
    Diagnostic {
        severity,
        message: message.trim().to_string(),
        file: file.map(|f| relativize(f.trim(), base)),
        line: line.and_then(|x| x.parse().ok()),
        column: column.and_then(|x| x.parse().ok()),
    }
}

fn push(out: &mut Vec<Diagnostic>, d: Diagnostic) {
    if !out.contains(&d) {
        out.push(d);
    }
}

/// Summary lines of cargo and rustc: they repeat what the real diagnostics said.
fn is_rust_summary(message: &str) -> bool {
    message.starts_with("could not compile")
        || message.starts_with("aborting due to")
        || message.starts_with("test failed")
        || message.starts_with("build failed")
        || message.contains(" generated ") && message.contains(" warning")
        || message.contains("previous error")
}

/// `error[E0425]: message` followed by ` --> file:line:col`.
fn rustc_human(lines: &[&str], base: &Path, out: &mut Vec<Diagnostic>) {
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = rustc_head().captures(l) else { continue };
        let severity = if &c[1] == "warning" { Severity::Warning } else { Severity::Error };
        match lines.get(i + 1).and_then(|n| rustc_arrow().captures(n)) {
            Some(loc) => push(out, diag(severity, &c[2], Some(&loc[1]), Some(&loc[2]), Some(&loc[3]), base)),
            // No location: a linker or cargo error. Keep it unless it is a summary.
            None if !is_rust_summary(&c[2]) => push(out, diag(severity, &c[2], None, None, None, base)),
            None => {}
        }
    }
}

/// `thread 'tests::sums' panicked at src/lib.rs:13:9:` and the message below it.
fn rust_panics(lines: &[&str], base: &Path, out: &mut Vec<Diagnostic>) {
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = rust_panic().captures(l) else { continue };
        let what = lines.get(i + 1).map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("panicked");
        push(out, diag(Severity::Error, &format!("{}: {what}", &c[1]), Some(&c[2]), Some(&c[3]), Some(&c[4]), base));
    }
}

/// svelte-check's machine output (what it prints when its output is piped).
fn svelte_check_machine(lines: &[&str], base: &Path, out: &mut Vec<Diagnostic>) {
    for l in lines {
        let Some(c) = svelte_machine().captures(l) else { continue };
        let (Ok(file), Ok(message)) = (serde_json::from_str::<String>(&c[2]), serde_json::from_str::<String>(&c[5])) else { continue };
        let severity = if &c[1] == "WARNING" { Severity::Warning } else { Severity::Error };
        // The second line of a Svelte message is a documentation link.
        let message = message.lines().next().unwrap_or("").to_string();
        push(out, diag(severity, &message, Some(&file), Some(&c[3]), Some(&c[4]), base));
    }
}

/// svelte-check `--output human`: a location line, then `Error: …` or `Warn: …`.
fn svelte_check_human(lines: &[&str], base: &Path, out: &mut Vec<Diagnostic>) {
    for (i, l) in lines.iter().enumerate() {
        let Some(m) = svelte_human().captures(l) else { continue };
        let Some(loc) = i.checked_sub(1).and_then(|p| location_line().captures(lines[p])) else { continue };
        let severity = match &m[1] {
            "Error" => Severity::Error,
            "Warn" => Severity::Warning,
            _ => Severity::Note,
        };
        let message = m[2].trim().trim_end_matches("(ts)").trim_end_matches("(svelte)");
        push(out, diag(severity, message, Some(&loc[1]), Some(&loc[2]), Some(&loc[3]), base));
    }
}

/// vitest: ` FAIL  file > suite > test`, the error on the next line, and the
/// first ` ❯ file:line:col` frame as the location.
fn vitest(lines: &[&str], base: &Path, out: &mut Vec<Diagnostic>) {
    let mut i = 0;
    while i < lines.len() {
        let Some(c) = vitest_fail().captures(lines[i]) else {
            i += 1;
            continue;
        };
        let head = c[1].trim();
        // "file > suite > test", or "file [ file ]" when the file itself failed to load.
        let (file, name) = match head.split_once(" > ") {
            Some((f, rest)) => (f.trim(), rest.trim()),
            None => (head.split(" [").next().unwrap_or(head).trim(), ""),
        };
        let mut error = "";
        let mut loc: Option<regex::Captures> = None;
        let mut j = i + 1;
        while j < lines.len() && !vitest_fail().is_match(lines[j]) {
            let l = lines[j];
            if error.is_empty() && !l.trim().is_empty() {
                error = l.trim();
            }
            if let Some(f) = vitest_frame().captures(l) {
                if !f[1].contains("node_modules") {
                    loc = Some(f);
                    break;
                }
            }
            j += 1;
        }
        let message = match (name.is_empty(), error.is_empty()) {
            (false, false) => format!("{name}: {error}"),
            (false, true) => name.to_string(),
            (true, false) => error.to_string(),
            (true, true) => "failed".to_string(),
        };
        let d = match &loc {
            Some(f) => diag(Severity::Error, &message, Some(&f[1]), Some(&f[2]), Some(&f[3]), base),
            None => diag(Severity::Error, &message, Some(file), None, None, base),
        };
        push(out, d);
        i = j.max(i + 1);
    }
}

/// `dir/./a/../b` → `dir/b`; `None` when the path climbs out of the project.
fn normalize(p: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Make a path printed in `cwd` relative to the project root. Paths outside
/// the project stay as the tool printed them.
fn to_project(file: &str, cwd: &str, root: &Path) -> String {
    let p = Path::new(file);
    if p.is_absolute() {
        return relativize(file, root);
    }
    normalize(&PathBuf::from(cwd).join(p)).filter(|s| !s.is_empty()).unwrap_or_else(|| file.to_string())
}

/// Diagnostics in `output` for `check`, run in the project at `root`.
pub fn parse(output: &str, check: &Check, root: &Path) -> Vec<Diagnostic> {
    let text = strip_ansi(output);
    let cwd = check.dir();
    let base = root.join(cwd);
    let mut out = Vec::new();
    if let Some(user) = check.error_regex.as_deref() {
        if let Ok(re) = Regex::new(user) {
            parse_regex(&re, &text, &base, &mut out);
        }
    } else {
        let lines: Vec<&str> = text.lines().collect();
        // GCC-shaped lines, and cargo's JSON messages when the command asked for them.
        let plan = Plan { steps: vec![], error_regex: None, cargo_json: text.contains("\"reason\":\"compiler-message\"") };
        out = mn_build::diag::parse(&text, &plan, &base);
        for re in [rustc_short(), tsc_plain(), tsc_pretty()] {
            parse_regex(re, &text, &base, &mut out);
        }
        rustc_human(&lines, &base, &mut out);
        rust_panics(&lines, &base, &mut out);
        svelte_check_machine(&lines, &base, &mut out);
        svelte_check_human(&lines, &base, &mut out);
        vitest(&lines, &base, &mut out);
    }
    for d in &mut out {
        if let Some(f) = &d.file {
            d.file = Some(to_project(f, cwd, root));
        }
    }
    out.dedup();
    out.truncate(MAX_DIAGNOSTICS);
    out
}

/// `(errors, warnings)` in a list of diagnostics.
pub fn count(diagnostics: &[Diagnostic]) -> (usize, usize) {
    let n = |s: Severity| diagnostics.iter().filter(|d| d.severity == s).count();
    (n(Severity::Error), n(Severity::Warning))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real output, captured from a throw-away project (see the fixtures directory).
    const SVELTE_MACHINE: &str = include_str!("../fixtures/svelte-check-machine.txt");
    const SVELTE_HUMAN: &str = include_str!("../fixtures/svelte-check-human.txt");
    const SVELTE_PASS: &str = include_str!("../fixtures/svelte-check-pass.txt");
    const VITEST_FAIL: &str = include_str!("../fixtures/vitest-fail.txt");
    const VITEST_PASS: &str = include_str!("../fixtures/vitest-pass.txt");
    const TSC: &str = include_str!("../fixtures/tsc.txt");
    const TSC_PRETTY: &str = include_str!("../fixtures/tsc-pretty.txt");
    const CARGO_HUMAN: &str = include_str!("../fixtures/cargo-check-human.txt");
    const CARGO_SHORT: &str = include_str!("../fixtures/cargo-check-short.txt");
    const CARGO_JSON: &str = include_str!("../fixtures/cargo-check-json.txt");
    const CARGO_PASS: &str = include_str!("../fixtures/cargo-check-pass.txt");
    const CLIPPY: &str = include_str!("../fixtures/cargo-clippy-human.txt");
    const CARGO_TEST: &str = include_str!("../fixtures/cargo-test-fail.txt");

    /// The directory the failing fixtures were captured in.
    const CAP: &str = "/tmp/mn-cap-7OeQuH";

    /// Severity, file, line, column, message.
    type Row = (Severity, String, Option<u32>, Option<u32>, String);

    fn run(text: &str, check: &Check, root: &str) -> Vec<Row> {
        parse(text, check, Path::new(root)).into_iter().map(|d| (d.severity, d.file.unwrap_or_default(), d.line, d.column, d.message)).collect()
    }

    fn plain(text: &str) -> Vec<Row> {
        run(text, &Check::new("c", "x"), CAP)
    }

    fn row(s: Severity, file: &str, line: u32, col: u32, msg: &str) -> Row {
        (s, file.to_string(), Some(line), Some(col), msg.to_string())
    }

    use Severity::{Error as E, Warning as W};

    #[test]
    fn svelte_check_piped_output() {
        assert_eq!(
            plain(SVELTE_MACHINE),
            [
                row(E, "src/math.ts", 4, 14, "Type 'string' is not assignable to type 'number'."),
                row(W, "src/Widget.svelte", 3, 25, "This reference only captures the initial value of `count`. Did you mean to reference it inside a closure instead?"),
                row(W, "src/Widget.svelte", 6, 1, "`<img>` element should have an alt attribute"),
                row(E, "src/Widget.svelte", 3, 9, "Type 'number' is not assignable to type 'string'."),
                row(E, "src/Widget.svelte", 7, 47, "Cannot find name 'missing'."),
            ]
        );
        assert_eq!(count(&parse(SVELTE_MACHINE, &Check::new("c", "x"), Path::new(CAP))), (3, 2));
    }

    #[test]
    fn svelte_check_human_output_has_absolute_paths() {
        let d = plain(SVELTE_HUMAN);
        assert_eq!(d.len(), 5);
        assert_eq!(d[0], row(E, "src/math.ts", 4, 14, "Type 'string' is not assignable to type 'number'."));
        assert_eq!(d[2], row(W, "src/Widget.svelte", 6, 1, "`<img>` element should have an alt attribute"));
        assert_eq!(d[4], row(E, "src/Widget.svelte", 7, 47, "Cannot find name 'missing'."));
    }

    #[test]
    fn vitest_failures() {
        assert_eq!(
            plain(VITEST_FAIL),
            [
                row(E, "src/math.test.ts", 9, 23, "add > is wrong on purpose: AssertionError: expected 4 to be 5 // Object.is equality"),
                row(E, "src/math.test.ts", 13, 14, "add > throws: TypeError: Cannot read properties of undefined (reading 'x')"),
            ]
        );
        // A file that fails to load has no test name and may have no frame.
        let d = plain(" FAIL  src/broken.test.ts [ src/broken.test.ts ]\nError: Cannot find module './nope'\n\n Test Files  1 failed (1)\n");
        assert_eq!(d, [(E, "src/broken.test.ts".to_string(), None, None, "Error: Cannot find module './nope'".to_string())]);
    }

    #[test]
    fn tsc_plain_and_pretty() {
        let want = [row(E, "src/math.ts", 4, 14, "TS2322: Type 'string' is not assignable to type 'number'.")];
        assert_eq!(plain(TSC), want);
        assert!(TSC_PRETTY.contains('\x1b'), "the pretty fixture keeps its colour codes");
        assert_eq!(plain(TSC_PRETTY), want);
    }

    #[test]
    fn cargo_default_short_and_json() {
        let root = format!("{CAP}/rs");
        let human = run(CARGO_HUMAN, &Check::new("c", "cargo check"), &root);
        assert_eq!(human, [row(E, "src/lib.rs", 5, 29, "cannot find value `missing` in this scope"), row(E, "src/util.rs", 2, 18, "mismatched types")]);
        let short = run(CARGO_SHORT, &Check::new("c", "cargo check --message-format=short"), &root);
        assert_eq!(
            short,
            [
                row(E, "src/lib.rs", 5, 29, "cannot find value `missing` in this scope: not found in this scope"),
                row(E, "src/util.rs", 2, 18, "mismatched types: expected `u32`, found `&str`"),
            ]
        );
        let json = run(CARGO_JSON, &Check::new("c", "cargo check --message-format=json"), &root);
        assert_eq!(json, [row(E, "src/lib.rs", 5, 29, "cannot find value `missing` in this scope")]);
    }

    #[test]
    fn clippy_warnings_and_test_panics() {
        let root = format!("{CAP}/rs");
        assert_eq!(
            run(CLIPPY, &Check::new("c", "cargo clippy"), &root),
            [row(W, "src/lib.rs", 2, 9, "unused variable: `unused`"), row(W, "src/lib.rs", 3, 8, "length comparison to zero")]
        );
        assert_eq!(run(CARGO_TEST, &Check::new("c", "cargo test"), &root), [row(E, "src/lib.rs", 13, 9, "tests::sums: assertion `left == right` failed: sum of 1 and 2")]);
    }

    #[test]
    fn passing_runs_have_no_diagnostics() {
        for (name, text) in [("svelte-check", SVELTE_PASS), ("vitest", VITEST_PASS), ("cargo", CARGO_PASS)] {
            assert!(plain(text).is_empty(), "{name}: {:?}", plain(text));
        }
    }

    #[test]
    fn paths_follow_the_working_directory() {
        // The same output, run from a sub-directory of the project.
        let sub = Check { cwd: Some("rs".into()), ..Check::new("c", "cargo check") };
        let d = run(CARGO_HUMAN, &sub, CAP);
        assert_eq!((d[0].1.as_str(), d[1].1.as_str()), ("rs/src/lib.rs", "rs/src/util.rs"));
        // Absolute paths inside the project lose the root, whatever the cwd.
        let sub = Check { cwd: Some("src".into()), ..Check::new("c", "svelte-check --output human") };
        assert_eq!(run(SVELTE_HUMAN, &sub, CAP)[0].1, "src/math.ts");
        // `..` is resolved; outside the project the path is left as printed.
        let sub = Check { cwd: Some("a/b".into()), ..Check::new("c", "x") };
        let d = run("../c/x.c:1:2: error: boom\n../../../out.c:3:4: error: far\n/usr/include/stdio.h:5:6: warning: sys\n", &sub, "/p");
        assert_eq!(d.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["a/c/x.c", "../../../out.c", "/usr/include/stdio.h"]);
    }

    #[test]
    fn user_regex_replaces_the_built_in_parsers() {
        let c = Check { error_regex: Some(r"^LINT (?P<severity>\w+) (?P<file>\S+)@(?P<line>\d+) (?P<message>.*)$".into()), ..Check::new("c", "x") };
        let text = "LINT warning fpga/top.v@42 unused wire\nsrc/main.c:1:5: error: ignored because the regex is set\n";
        assert_eq!(run(text, &c, "/p"), [(W, "fpga/top.v".to_string(), Some(42), None, "unused wire".to_string())]);
        // An invalid regex yields nothing here; the runner reports it before running.
        let bad = Check { error_regex: Some("(".into()), ..Check::new("c", "x") };
        assert!(run(text, &bad, "/p").is_empty());
    }

    #[test]
    fn location_less_errors_and_caps() {
        let d = plain("error: linking with `cc` failed: exit status: 1\n  |\nerror: could not compile `x` (bin \"x\") due to 1 previous error\nwarning: `x` (lib) generated 2 warnings\nerror: aborting due to 3 previous errors\n");
        assert_eq!(d, [(E, String::new(), None, None, "linking with `cc` failed: exit status: 1".to_string())]);
        let many: String = (1..=MAX_DIAGNOSTICS + 50).map(|i| format!("a.c:{i}:1: error: e{i}\n")).collect();
        assert_eq!(plain(&many).len(), MAX_DIAGNOSTICS);
    }
}
