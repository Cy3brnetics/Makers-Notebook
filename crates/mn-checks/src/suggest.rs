//! Suggested checks, from the files in the project root. Reading only: this
//! never runs a tool, and a suggestion is not a check until the user saves it.

use mn_config::Check;
use serde_json::Value;
use std::path::Path;

fn check(id: &str, command: &str) -> Check {
    Check::new(id, command)
}

/// `package.json` scripts worth offering, in the order they are suggested.
const NODE_SCRIPTS: [&str; 4] = ["check", "typecheck", "lint", "test"];

fn node(root: &Path, out: &mut Vec<Check>) {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else { return };
    let Ok(pkg) = serde_json::from_str::<Value>(&text) else { return };
    let Some(scripts) = pkg.get("scripts").and_then(Value::as_object) else { return };
    let has = |f: &str| root.join(f).is_file();
    let pm = if has("pnpm-lock.yaml") {
        "pnpm"
    } else if has("yarn.lock") {
        "yarn"
    } else if has("bun.lockb") || has("bun.lock") {
        "bun"
    } else {
        "npm"
    };
    for name in NODE_SCRIPTS {
        let Some(body) = scripts.get(name).and_then(Value::as_str) else { continue };
        // `npm init` writes a `test` script that only fails.
        if body.trim().is_empty() || body.contains("no test specified") {
            continue;
        }
        let command = if name == "test" && pm != "bun" { format!("{pm} test") } else { format!("{pm} run {name}") };
        out.push(check(name, &command));
    }
}

fn cargo(root: &Path, out: &mut Vec<Check>) {
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else { return };
    let workspace = text.lines().map(str::trim).any(|l| l == "[workspace]" || l.starts_with("[workspace."));
    let all = if workspace { " --workspace" } else { "" };
    out.push(check("cargo-check", &format!("cargo check{all}")));
    out.push(check("cargo-clippy", &format!("cargo clippy{all}")));
}

fn make(root: &Path, out: &mut Vec<Check>) {
    let Some(text) = ["Makefile", "makefile", "GNUmakefile"].iter().find_map(|f| std::fs::read_to_string(root.join(f)).ok()) else { return };
    for target in ["check", "lint", "test"] {
        let rule = format!("{target}:");
        // A rule, not an assignment such as `test := x`.
        if text.lines().any(|l| l.strip_prefix(&rule).is_some_and(|rest| !rest.starts_with('='))) {
            out.push(check(&format!("make-{target}"), &format!("make {target}")));
        }
    }
}

fn python(root: &Path, out: &mut Vec<Check>) {
    let pyproject = std::fs::read_to_string(root.join("pyproject.toml")).unwrap_or_default();
    if pyproject.contains("[tool.ruff") || root.join("ruff.toml").is_file() {
        out.push(check("ruff", "ruff check ."));
    }
    if pyproject.contains("[tool.pytest") || root.join("pytest.ini").is_file() {
        out.push(check("pytest", "python -m pytest -q"));
    }
}

fn go(root: &Path, out: &mut Vec<Check>) {
    if root.join("go.mod").is_file() {
        out.push(check("go-vet", "go vet ./..."));
        out.push(check("go-test", "go test ./..."));
    }
}

/// Checks this project probably wants, judged by `package.json` scripts,
/// `Cargo.toml`, a Makefile, Python and Go project files. An unknown project
/// gets none.
pub fn suggest(root: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    node(root, &mut out);
    cargo(root, &mut out);
    make(root, &mut out);
    python(root, &mut out);
    go(root, &mut out);
    out
}

/// The suggestions that are not configured yet (neither the id nor the same
/// command line is in `existing`).
pub fn missing(suggested: Vec<Check>, existing: &[Check]) -> Vec<Check> {
    suggested.into_iter().filter(|s| !existing.iter().any(|e| e.id == s.id || e.command.trim() == s.command)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn commands(root: &Path) -> Vec<String> {
        suggest(root).into_iter().map(|c| c.command).collect()
    }

    #[test]
    fn unknown_project_has_no_suggestions() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("notes.md"), "# notes\n").unwrap();
        assert!(suggest(d.path()).is_empty());
    }

    /// The layout of this repository: npm scripts `check` and `test`, a Cargo workspace.
    #[test]
    fn node_and_cargo_workspace() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("package.json"),
            r#"{"name":"makers-notebook","scripts":{"dev":"vite","build":"vite build","check":"svelte-check --tsconfig ./tsconfig.json","test":"vitest run","tauri":"tauri"}}"#,
        )
        .unwrap();
        fs::write(d.path().join("package-lock.json"), "{}").unwrap();
        fs::write(d.path().join("Cargo.toml"), "[workspace]\nresolver = \"2\"\nmembers = [\"crates/*\", \"src-tauri\"]\n").unwrap();
        assert_eq!(commands(d.path()), ["npm run check", "npm test", "cargo check --workspace", "cargo clippy --workspace"]);
        let s = suggest(d.path());
        assert_eq!(s.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["check", "test", "cargo-check", "cargo-clippy"]);
        assert!(mn_config::validate_checks(&s).is_empty(), "suggestions are valid config");
        assert!(s.iter().all(|c| c.label == c.command && c.cwd.is_none() && c.error_regex.is_none()));
    }

    /// The real files of this repository give the four checks the roadmap names.
    #[test]
    fn this_repository() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_eq!(commands(&root), ["npm run check", "npm test", "cargo check --workspace", "cargo clippy --workspace"]);
    }

    #[test]
    fn package_managers_and_placeholder_scripts() {
        let d = tempfile::tempdir().unwrap();
        let pkg = r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1","lint":"eslint .","typecheck":"tsc --noEmit"}}"#;
        fs::write(d.path().join("package.json"), pkg).unwrap();
        assert_eq!(commands(d.path()), ["npm run typecheck", "npm run lint"]);
        fs::write(d.path().join("package.json"), r#"{"scripts":{"test":"vitest run","check":"tsc"}}"#).unwrap();
        fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(commands(d.path()), ["pnpm run check", "pnpm test"]);
        fs::remove_file(d.path().join("pnpm-lock.yaml")).unwrap();
        fs::write(d.path().join("bun.lock"), "").unwrap();
        assert_eq!(commands(d.path()), ["bun run check", "bun run test"]);
        // Broken or script-less package.json: nothing, and no panic.
        fs::write(d.path().join("package.json"), "{not json").unwrap();
        assert!(suggest(d.path()).is_empty());
        fs::write(d.path().join("package.json"), r#"{"name":"x"}"#).unwrap();
        assert!(suggest(d.path()).is_empty());
    }

    #[test]
    fn single_crate_make_python_go() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(d.path().join("Makefile"), "CC := gcc\ntest := no\nall:\n\t$(CC) main.c\ntest: all\n\t./a.out\n").unwrap();
        fs::write(d.path().join("pyproject.toml"), "[tool.pytest.ini_options]\n[tool.ruff]\n").unwrap();
        fs::write(d.path().join("go.mod"), "module x\n").unwrap();
        assert_eq!(commands(d.path()), ["cargo check", "cargo clippy", "make test", "ruff check .", "python -m pytest -q", "go vet ./...", "go test ./..."]);
    }

    #[test]
    fn missing_skips_what_is_configured() {
        let s = vec![check("check", "npm run check"), check("test", "npm test"), check("cargo-check", "cargo check --workspace")];
        // Same id, or the same command under another id.
        let existing = vec![Check::new("check", "npx svelte-check"), Check::new("rust", " cargo check --workspace ")];
        assert_eq!(missing(s, &existing).into_iter().map(|c| c.id).collect::<Vec<_>>(), ["test"]);
    }
}
