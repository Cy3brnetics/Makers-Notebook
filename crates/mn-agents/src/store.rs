//! `roles.json`: `<project>/.maker/ai/roles.json` (per project) over
//! `<app data>/ai/roles.json` (global defaults). Versioned; older shapes are
//! migrated on load, entries that make no sense are dropped with a warning
//! instead of failing the whole file.
//!
//! v1 (early hand-written files): `{"version": 1, "roles": {"coder": ["claude-code", "antigravity"]}}`
//! — or the same map without `version`.
//! v2: `{"version": 2, "preset": "…", "roles": {"coder": {"candidates": [{"agent": "claude-code"},
//! {"agent": "antigravity", "when": "on_limit"}], "budget": {...}, "privacy": "private", "second_opinion": true}}}`

use crate::roles::{Candidate, Condition, Privacy, Role, RoleAssignment, RoleAssignments, RoleBudget, VERSION};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub fn project_file(root: &Path) -> PathBuf {
    root.join(".maker").join("ai").join("roles.json")
}

pub fn global_file(data_dir: &Path) -> PathBuf {
    data_dir.join("ai").join("roles.json")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub roles: RoleAssignments,
    /// The file was an older version (save to upgrade it).
    pub migrated_from: Option<u32>,
    pub warnings: Vec<String>,
}

/// Parse any supported version.
pub fn parse(text: &str) -> Result<Loaded, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("roles.json is not valid JSON: {e}"))?;
    let obj = v.as_object().ok_or("roles.json must be an object")?;
    let version = obj.get("version").and_then(Value::as_u64).unwrap_or(1) as u32;
    if version > VERSION {
        return Err(format!("roles.json is version {version}; this app reads up to {VERSION}. Update the app."));
    }
    let mut warnings = Vec::new();
    let mut out = RoleAssignments { version: VERSION, preset: obj.get("preset").and_then(Value::as_str).map(str::to_string), roles: Default::default() };
    let empty = Map::new();
    let roles = obj.get("roles").and_then(Value::as_object).unwrap_or(&empty);
    for (name, val) in roles {
        let Ok(role) = name.parse::<Role>() else {
            warnings.push(format!("unknown role {name:?} ignored"));
            continue;
        };
        let a = match (version, val) {
            (1, Value::Array(list)) => RoleAssignment { candidates: candidates(list, role, &mut warnings), ..Default::default() },
            (_, Value::Object(o)) => assignment(o, role, &mut warnings),
            (_, Value::Array(list)) => RoleAssignment { candidates: candidates(list, role, &mut warnings), ..Default::default() },
            _ => {
                warnings.push(format!("{role}: not a list of agents, ignored"));
                continue;
            }
        };
        out.roles.insert(role, a);
    }
    Ok(Loaded { roles: out, migrated_from: (version < VERSION).then_some(version), warnings })
}

fn candidates(list: &[Value], role: Role, warnings: &mut Vec<String>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for item in list {
        let (agent, when) = match item {
            Value::String(s) => (s.as_str(), Value::Null),
            Value::Object(o) => (o.get("agent").and_then(Value::as_str).unwrap_or(""), o.get("when").cloned().unwrap_or(Value::Null)),
            _ => ("", Value::Null),
        };
        match agent.parse() {
            Ok(agent) => {
                let when: Condition = serde_json::from_value(when.clone()).unwrap_or_else(|_| {
                    if !when.is_null() {
                        warnings.push(format!("{role}: unknown condition {when} treated as always"));
                    }
                    Condition::Always
                });
                if out.iter().any(|c| c.agent == agent) {
                    warnings.push(format!("{role}: {agent} listed twice, kept the first"));
                } else {
                    out.push(Candidate { agent, when });
                }
            }
            Err(e) => warnings.push(format!("{role}: {e}, dropped")),
        }
    }
    out
}

fn assignment(o: &Map<String, Value>, role: Role, warnings: &mut Vec<String>) -> RoleAssignment {
    let list = o.get("candidates").and_then(Value::as_array).cloned().unwrap_or_default();
    let budget = o.get("budget").and_then(|b| match serde_json::from_value::<RoleBudget>(b.clone()) {
        Ok(b) => Some(clean_budget(b)),
        Err(_) => {
            warnings.push(format!("{role}: budget not understood, ignored"));
            None
        }
    });
    let privacy = o.get("privacy").map(|p| match serde_json::from_value::<Privacy>(p.clone()) {
        Ok(p) => p,
        Err(_) => {
            // Unknown privacy: be strict rather than loose.
            warnings.push(format!("{role}: privacy {p} not understood, using local only"));
            Privacy::LocalOnly
        }
    });
    RoleAssignment { candidates: candidates(&list, role, warnings), budget: budget.filter(|b| *b != RoleBudget::default()), privacy, second_opinion: o.get("second_opinion").and_then(Value::as_bool).unwrap_or(false) }
}

/// Non-finite or non-positive caps are "no cap".
pub fn clean_budget(b: RoleBudget) -> RoleBudget {
    let usd = |x: Option<f64>| x.filter(|v| v.is_finite() && *v > 0.0);
    RoleBudget { max_usd_per_run: usd(b.max_usd_per_run), max_usd_per_day: usd(b.max_usd_per_day), max_tokens_per_run: b.max_tokens_per_run.filter(|t| *t > 0) }
}

/// `None` when the file does not exist.
pub fn load(path: &Path) -> Result<Option<Loaded>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => parse(&t).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Write atomically (temp file + rename), always as the current version.
pub fn save(path: &Path, roles: &RoleAssignments) -> Result<(), String> {
    let mut r = roles.clone();
    r.version = VERSION;
    for a in r.roles.values_mut() {
        a.budget = a.budget.map(clean_budget).filter(|b| *b != RoleBudget::default());
    }
    let text = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())? + "\n";
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = path.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// What applies in `root`: global defaults (or the built-in default preset)
/// with the project's roles on top. Warnings from both files are returned.
pub fn effective(data_dir: &Path, root: Option<&Path>) -> (RoleAssignments, Vec<String>) {
    let mut warnings = Vec::new();
    let mut take = |p: PathBuf| match load(&p) {
        Ok(l) => l.map(|l| {
            warnings.extend(l.warnings);
            l.roles
        }),
        Err(e) => {
            warnings.push(e);
            None
        }
    };
    let global = take(global_file(data_dir)).unwrap_or_default();
    let project = root.and_then(|r| take(project_file(r)));
    (RoleAssignments::layered(&global, project.as_ref()), warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_v1_lists() {
        let l = parse(r#"{"version":1,"roles":{"coder":["claude-code","antigravity","model:engine/qwen3.5-9b"],"review":["codex"],"boss":["codex"]}}"#).unwrap();
        assert_eq!(l.migrated_from, Some(1));
        assert_eq!(l.roles.version, VERSION);
        assert_eq!(l.roles.get(Role::Coder), RoleAssignment::of(&["claude-code", "antigravity", "model:engine/qwen3.5-9b"]));
        assert_eq!(l.roles.get(Role::Reviewer), RoleAssignment::of(&["codex"]), "aliases accepted");
        assert!(l.warnings.iter().any(|w| w.contains("boss")));
        // No version at all is v1.
        let l = parse(r#"{"roles":{"chat":["model:@local"]}}"#).unwrap();
        assert_eq!(l.migrated_from, Some(1));
        assert_eq!(l.roles.get(Role::Chat), RoleAssignment::of(&["model:@local"]));
    }

    #[test]
    fn v2_round_trip_and_lenient_entries() {
        let text = r#"{"version":2,"preset":"x","roles":{"coder":{"candidates":[{"agent":"claude-code"},{"agent":"antigravity","when":"on_limit"},{"agent":"gpt-9"},{"agent":"claude-code"},{"agent":"model:@local","when":"sometimes"}],"budget":{"max_usd_per_run":-1,"max_usd_per_day":5},"privacy":"weird","second_opinion":true}}}"#;
        let l = parse(text).unwrap();
        assert_eq!(l.migrated_from, None);
        let a = l.roles.get(Role::Coder);
        assert_eq!(a.candidates.iter().map(|c| c.agent.to_string()).collect::<Vec<_>>(), ["claude-code", "antigravity", "model:@local"]);
        assert_eq!(a.candidates[1].when, Condition::OnLimit);
        assert_eq!(a.candidates[2].when, Condition::Always);
        assert_eq!(a.budget, Some(RoleBudget { max_usd_per_run: None, max_usd_per_day: Some(5.0), max_tokens_per_run: None }));
        assert_eq!(a.privacy, Some(Privacy::LocalOnly), "unknown privacy is strict");
        assert!(a.second_opinion);
        assert_eq!(l.warnings.len(), 4, "{:?}", l.warnings);
        let again = parse(&serde_json::to_string(&l.roles).unwrap()).unwrap();
        assert_eq!(again.roles, l.roles);
        assert!(again.warnings.is_empty());
    }

    #[test]
    fn rejects_newer_and_garbage() {
        assert!(parse(r#"{"version":99,"roles":{}}"#).unwrap_err().contains("Update the app"));
        assert!(parse("[]").is_err());
        assert!(parse("{").is_err());
        let l = parse(r#"{"version":2,"roles":{"coder":42}}"#).unwrap();
        assert!(l.roles.roles.is_empty() && !l.warnings.is_empty());
    }

    #[test]
    fn save_load_and_layering_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("data"), dir.path().join("proj"));
        let (eff, w) = effective(&data, Some(&root));
        assert!(w.is_empty());
        assert_eq!(eff, RoleAssignments::default(), "nothing saved: the built-in default");
        let mut g = crate::presets::preset("cheapest").unwrap();
        g.roles.get_mut(&Role::Coder).unwrap().budget = Some(RoleBudget { max_usd_per_run: Some(f64::NAN), ..Default::default() });
        save(&global_file(&data), &g).unwrap();
        let mut p = RoleAssignments { version: VERSION, preset: None, roles: Default::default() };
        p.roles.insert(Role::Coder, RoleAssignment::of(&["codex"]));
        save(&project_file(&root), &p).unwrap();
        let (eff, w) = effective(&data, Some(&root));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(eff.get(Role::Coder), RoleAssignment::of(&["codex"]));
        assert_eq!(eff.get(Role::Chat), g.get(Role::Chat));
        let back = load(&global_file(&data)).unwrap().unwrap();
        assert_eq!(back.roles.get(Role::Coder).budget, None, "a NaN cap is saved as no cap");
        std::fs::write(project_file(&root), "{oops").unwrap();
        let (_, w) = effective(&data, Some(&root));
        assert!(w[0].contains("not valid JSON"));
    }
}
