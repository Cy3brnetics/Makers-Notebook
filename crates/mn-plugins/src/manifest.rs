//! `plugin.json`: types and validation (ADR 0026 §1–§2).

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MANIFEST: &str = "plugin.json";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LogicRuntime {
    #[default]
    QuickJs,
    #[serde(alias = "wasm")]
    Wasmtime,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    #[serde(default)]
    pub runtime: LogicRuntime,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub contributes: Contributes,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Contributes {
    #[serde(default)]
    pub columns: Vec<ColumnDef>,
    #[serde(default)]
    pub commands: Vec<CommandDef>,
    #[serde(default)]
    pub statusbar: Vec<StatusDef>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    #[serde(default)]
    pub files: Vec<FileDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ColumnDef {
    pub id: String,
    pub title: String,
    pub ui: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommandDef {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub short: String,
    #[serde(default)]
    pub icon: String,
    pub run: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StatusDef {
    pub id: String,
    #[serde(rename = "fn")]
    pub func: String,
    #[serde(default = "default_every")]
    pub every_s: u32,
}

fn default_every() -> u32 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    #[serde(rename = "fn")]
    pub func: String,
    #[serde(default = "empty_schema")]
    pub input_schema: serde_json::Value,
}

fn empty_schema() -> serde_json::Value {
    serde_json::json!({ "type": "object", "properties": {} })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileDef {
    #[serde(default)]
    pub ext: Vec<String>,
    pub column: String,
    #[serde(default, rename = "match")]
    pub pattern: Option<String>,
}

/// One problem found by [`validate`], with the JSON path it concerns.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ValidationError {
    pub path: String,
    pub message: String,
}

fn err(out: &mut Vec<ValidationError>, path: impl Into<String>, message: impl Into<String>) {
    out.push(ValidationError { path: path.into(), message: message.into() });
}

/// Capabilities a plugin may request (ADR 0026 §2). `cap:net.domains:<host>` is checked separately.
pub const KNOWN_CAPS: &[&str] = &[
    "cap:fs.project_only:read",
    "cap:fs.project_only:write",
    "cap:ai",
    "cap:inventory.read",
    "cap:inventory.write",
    "cap:serial.read",
    "cap:ui.column",
    "cap:ui.statusbar",
    "cap:ui.commands",
    "cap:agent.tools",
];

/// Capabilities that exist in the roadmap but are never granted to plugins.
pub const FORBIDDEN_CAPS: &[(&str, &str)] = &[
    ("cap:serial.write", "plugins may not write to serial ports (no unattended hardware control)"),
    ("cap:scpi", "plugins may not drive bench instruments (no unattended hardware control)"),
    ("cap:power", "plugins may not control power supplies (no unattended hardware control)"),
    ("cap:motion", "plugins may not move machines (no unattended hardware control)"),
];

pub const NET_PREFIX: &str = "cap:net.domains:";

/// A plain DNS hostname: labels of letters, digits and `-`, at least one dot, no wildcard.
pub fn is_hostname(h: &str) -> bool {
    h.len() <= 253
        && h.contains('.')
        && h.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

pub fn valid_id(id: &str) -> bool {
    (3..=40).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_ident(s: &str) -> bool {
    let mut cs = s.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !matches!(s, "eval" | "Function" | "constructor" | "__proto__")
}

fn valid_semver(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A relative path inside the plugin folder: no `..`, not absolute, no backslash.
pub fn safe_rel(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains('\0')
        && p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// What a capability means, for the review screen.
pub fn describe_cap(cap: &str) -> String {
    if let Some(host) = cap.strip_prefix(NET_PREFIX) {
        return format!("Connect to https://{host}");
    }
    match cap {
        "cap:fs.project_only:read" => "Read files in this project (hidden and secret files stay hidden)".into(),
        "cap:fs.project_only:write" => "Change files in this project (not .maker, VCS folders or hidden files)".into(),
        "cap:ai" => "Send prompts to your AI providers (privacy rules and budget apply)".into(),
        "cap:inventory.read" => "Look up parts in the inventory".into(),
        "cap:inventory.write" => "Change the inventory".into(),
        "cap:serial.read" => "Read lines received on the serial monitor".into(),
        "cap:ui.column" => "Add a column".into(),
        "cap:ui.statusbar" => "Show text in the status bar".into(),
        "cap:ui.commands" => "Add commands to the tool rail".into(),
        "cap:agent.tools" => "Offer tools to AI agents".into(),
        other => format!("Unknown capability {other}"),
    }
}

/// Top-level manifest fields; anything else is reported (models often invent `kind`, `main`, `author`…).
const MANIFEST_FIELDS: &[&str] = &["runtime", "id", "name", "version", "description", "capabilities", "contributes"];
const CONTRIBUTION_FIELDS: &[&str] = &["columns", "commands", "statusbar", "tools", "files"];

/// Things that do not exist in the plugin sandbox, with what to use instead.
const SANDBOX_MISSES: &[(&str, &str)] = &[
    (r"\brequire\s*\(", "require() does not exist: plugins are plain JavaScript in QuickJS; use mn.fs.read(path) for files"),
    (r"(?m)^\s*import\s", "modules are not supported: put everything in main.js"),
    (r"(?m)^\s*export\s", "modules are not supported: declare top-level functions instead of exports"),
    (r"\bmodule\.exports\b", "module.exports does not exist: declare top-level functions; the app calls them by name"),
    (r"\bset(Interval|Timeout)\s*\(", "timers do not exist: the app calls your function itself (statusbar every_s, commands, tools)"),
    (r"\bprocess\.", "process does not exist in the sandbox"),
    (r"\b(fetch|XMLHttpRequest)\s*\(", "use mn.http.fetch(url) with a cap:net.domains:<host> capability"),
    (r"\bui\.statusbar\b", "there is no ui.statusbar API: return the text from the function named in contributes.statusbar"),
];

/// Lint main.js for sandbox mistakes and check the functions the manifest names exist.
fn check_main_js(dir: &Path, m: &Manifest, out: &mut Vec<ValidationError>) {
    let Ok(src) = std::fs::read_to_string(dir.join("main.js")) else { return };
    for (pat, why) in SANDBOX_MISSES {
        if let Ok(re) = regex::Regex::new(pat) {
            if let Some(hit) = re.find(&src) {
                let line = src[..hit.start()].matches('\n').count() + 1;
                err(out, format!("main.js:{line}"), *why);
            }
        }
    }
    let co = &m.contributes;
    let named = co
        .statusbar
        .iter()
        .map(|s| s.func.clone())
        .chain(co.tools.iter().map(|t| t.func.clone()))
        .chain(co.commands.iter().filter_map(|c| c.run.strip_prefix("fn:").map(str::to_string)));
    for f in named {
        let re = regex::Regex::new(&format!(r"(?m)(^|[^.\w])function\s+{}\s*\(|(^|\s)(const|let|var)\s+{}\s*=", regex::escape(&f), regex::escape(&f))).ok();
        if re.is_some_and(|re| !re.is_match(&src)) {
            err(out, "main.js", format!("the manifest calls {f}() but main.js does not define a top-level function {f}"));
        }
    }
}

/// Parse `plugin.json` in `dir`.
pub fn load(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{MANIFEST}: {e}"))
}

/// Every rule from ADR 0026 §1–§2. An empty result means the plugin is well formed.
pub fn validate(dir: &Path) -> Vec<ValidationError> {
    let mut out = Vec::new();
    let m = match load(dir) {
        Ok(m) => m,
        Err(e) => {
            err(&mut out, "", e);
            return out;
        }
    };
    if let Ok(raw) = std::fs::read_to_string(dir.join(MANIFEST)).map(|t| serde_json::from_str::<serde_json::Value>(&t).unwrap_or_default()) {
        for k in raw.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
            if !MANIFEST_FIELDS.contains(&k.as_str()) {
                err(&mut out, k.clone(), format!("unknown field '{k}' (allowed: {})", MANIFEST_FIELDS.join(", ")));
            }
        }
        for k in raw.get("contributes").and_then(|c| c.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
            if !CONTRIBUTION_FIELDS.contains(&k.as_str()) {
                err(&mut out, format!("contributes.{k}"), format!("unknown contribution '{k}' (allowed: {})", CONTRIBUTION_FIELDS.join(", ")));
            }
        }
    }
    if !valid_id(&m.id) {
        err(&mut out, "id", "3-40 characters of a-z, 0-9 and -");
    }
    if let Some(folder) = dir.file_name().and_then(|n| n.to_str()) {
        if folder != m.id {
            err(&mut out, "id", format!("must match the folder name ({folder})"));
        }
    }
    if m.name.trim().is_empty() {
        err(&mut out, "name", "must not be empty");
    }
    if !valid_semver(&m.version) {
        err(&mut out, "version", "must be semver, for example 0.1.0");
    }
    let caps = &m.capabilities;
    for (i, c) in caps.iter().enumerate() {
        let p = format!("capabilities[{i}]");
        if let Some((_, why)) = FORBIDDEN_CAPS.iter().find(|(f, _)| c == f || c.starts_with(&format!("{f}:"))) {
            err(&mut out, p, format!("{c} is never granted: {why}"));
        } else if let Some(host) = c.strip_prefix(NET_PREFIX) {
            if !is_hostname(host) {
                err(&mut out, p, format!("'{host}' is not a plain hostname (one capability per host, no wildcards)"));
            }
        } else if !KNOWN_CAPS.contains(&c.as_str()) {
            err(&mut out, p, format!("unknown capability {c}"));
        }
    }
    let has = |c: &str| caps.iter().any(|x| x == c);
    let wasm = m.runtime == LogicRuntime::Wasmtime;
    let entry = if wasm { "main.wasm" } else { "main.js" };
    let logic = dir.join(entry).symlink_metadata().is_ok_and(|m| m.is_file());
    if wasm && !logic {
        err(&mut out, entry, "expected a regular WebAssembly module");
    }
    let co = &m.contributes;
    let mut col_ids = Vec::new();
    for (i, c) in co.columns.iter().enumerate() {
        let p = format!("contributes.columns[{i}]");
        if c.id.is_empty() || col_ids.contains(&c.id) {
            err(&mut out, format!("{p}.id"), "missing or duplicate column id");
        }
        col_ids.push(c.id.clone());
        if !safe_rel(&c.ui) {
            err(&mut out, format!("{p}.ui"), "must be a relative path inside the plugin folder");
        } else if !dir.join(&c.ui).is_file() {
            err(&mut out, format!("{p}.ui"), format!("{} does not exist", c.ui));
        }
    }
    if !co.columns.is_empty() && !has("cap:ui.column") {
        err(&mut out, "contributes.columns", "needs the capability cap:ui.column");
    }
    let check_fn = |out: &mut Vec<ValidationError>, p: String, f: &str| {
        if !valid_ident(f) {
            err(out, p, format!("'{f}' is not a valid function name"));
        } else if !logic {
            err(out, p, format!("calls {f}() but there is no {entry}"));
        }
    };
    for (i, c) in co.commands.iter().enumerate() {
        let p = format!("contributes.commands[{i}]");
        if c.id.is_empty() {
            err(&mut out, format!("{p}.id"), "missing");
        }
        if c.short.chars().count() > 6 {
            err(&mut out, format!("{p}.short"), "at most 6 characters");
        }
        if let Some(col) = c.run.strip_prefix("column:") {
            if !col_ids.iter().any(|x| x == col) {
                err(&mut out, format!("{p}.run"), format!("no column with id '{col}'"));
            }
        } else if let Some(f) = c.run.strip_prefix("fn:") {
            check_fn(&mut out, format!("{p}.run"), f);
        } else {
            err(&mut out, format!("{p}.run"), "must be column:<id> or fn:<name>");
        }
    }
    if !co.commands.is_empty() && !has("cap:ui.commands") {
        err(&mut out, "contributes.commands", "needs the capability cap:ui.commands");
    }
    for (i, s) in co.statusbar.iter().enumerate() {
        let p = format!("contributes.statusbar[{i}]");
        check_fn(&mut out, format!("{p}.fn"), &s.func);
        if s.every_s < 2 {
            err(&mut out, format!("{p}.every_s"), "at least 2");
        }
    }
    if !co.statusbar.is_empty() && !has("cap:ui.statusbar") {
        err(&mut out, "contributes.statusbar", "needs the capability cap:ui.statusbar");
    }
    let mut tool_names = Vec::new();
    for (i, t) in co.tools.iter().enumerate() {
        let p = format!("contributes.tools[{i}]");
        if t.name.is_empty() || !t.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') || tool_names.contains(&t.name) {
            err(&mut out, format!("{p}.name"), "missing, duplicate, or not lowercase_with_underscores");
        }
        tool_names.push(t.name.clone());
        if t.description.trim().is_empty() {
            err(&mut out, format!("{p}.description"), "agents need a description");
        }
        check_fn(&mut out, format!("{p}.fn"), &t.func);
        if t.input_schema.get("type").and_then(|v| v.as_str()) != Some("object") {
            err(&mut out, format!("{p}.input_schema"), "must be a JSON schema with type \"object\"");
        }
    }
    if !co.tools.is_empty() && !has("cap:agent.tools") {
        err(&mut out, "contributes.tools", "needs the capability cap:agent.tools");
    }
    let contributes_nothing = co.columns.is_empty() && co.commands.is_empty() && co.statusbar.is_empty() && co.tools.is_empty();
    let handles_events = std::fs::read_to_string(dir.join("main.js")).is_ok_and(|src| src.contains("function onEvent"));
    if contributes_nothing && !wasm && !handles_events {
        err(&mut out, "contributes", "the plugin contributes nothing: add a column, command, statusbar item or tool");
    }
    if !wasm { check_main_js(dir, &m, &mut out); }
    for (i, f) in co.files.iter().enumerate() {
        let p = format!("contributes.files[{i}]");
        if !col_ids.contains(&f.column) {
            err(&mut out, format!("{p}.column"), format!("no column with id '{}'", f.column));
        }
        if let Some(re) = &f.pattern {
            if regex::Regex::new(re).is_err() {
                err(&mut out, format!("{p}.match"), "not a valid regular expression");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn the_skill_example_is_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/maker-plugin/examples/pin-map");
        assert_eq!(validate(&dir), vec![]);
    }

    #[test]
    fn reports_each_rule() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("bad-one");
        write(
            &d,
            "plugin.json",
            r#"{"id":"Bad_One","name":"","version":"1.0","capabilities":["cap:serial.write","cap:net.domains:*.evil.com","cap:what"],
               "contributes":{"columns":[{"id":"main","title":"x","ui":"../escape.html"}],
                              "commands":[{"id":"c","title":"t","short":"toolong","run":"column:nope"}],
                              "statusbar":[{"id":"s","fn":"eval","every_s":1}],
                              "tools":[{"name":"Bad Name","description":"","fn":"x","input_schema":{"type":"string"}}]}}"#,
        );
        let errs = validate(&d);
        let paths: Vec<&str> = errs.iter().map(|e| e.path.as_str()).collect();
        for p in [
            "id", "name", "version", "capabilities[0]", "capabilities[1]", "capabilities[2]", "contributes.columns[0].ui", "contributes.columns",
            "contributes.commands[0].short", "contributes.commands[0].run", "contributes.statusbar[0].fn", "contributes.statusbar[0].every_s",
            "contributes.tools[0].name", "contributes.tools[0].description", "contributes.tools[0].input_schema",
        ] {
            assert!(paths.contains(&p), "missing error for {p}: {errs:#?}");
        }
        assert!(errs.iter().any(|e| e.message.contains("never granted")));
    }

    #[test]
    fn catches_what_weaker_models_get_wrong() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("cp-progress");
        write(&d, "plugin.json", r#"{"id":"cp-progress","name":"CP","version":"1.0.0","kind":"statusbar","capabilities":["cap:ui.statusbar"],
            "contributes":{"statusbar":[{"id":"s","fn":"statusText","every_s":10}],"widgets":[]}}"#);
        write(&d, "main.js", "const fs = require(\"fs\");\nsetInterval(update, 10000);\nfunction update(){ ui.statusbar.set('x') }\n");
        let errs = validate(&d);
        let has = |p: &str, m: &str| errs.iter().any(|e| e.path == p && e.message.contains(m));
        assert!(has("kind", "unknown field"), "{errs:#?}");
        assert!(has("contributes.widgets", "unknown contribution"));
        assert!(has("main.js:1", "require() does not exist"));
        assert!(has("main.js:2", "timers do not exist"));
        assert!(has("main.js:3", "no ui.statusbar API"));
        assert!(has("main.js", "does not define a top-level function statusText"));
    }
}
