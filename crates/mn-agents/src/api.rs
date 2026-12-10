//! Serializable views and helpers for the Tauri commands, so the command
//! layer only supplies paths, the model list and the app state. Shapes match
//! `src/lib/agents/types.ts`.

use crate::backend::{AgentKind, RunMode};
use crate::detect::{Detection, QuotaState};
use crate::quota::QuotaBook;
use crate::roles::{Privacy, Role, RoleAssignments, CATALOG};
use crate::route::{resolve, NoAgent, ResolveCx, Resolution};
use crate::store;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoleSpecView {
    pub key: &'static str,
    pub label: &'static str,
    pub objective: &'static str,
    pub output: &'static str,
    pub mode: RunMode,
    pub default_privacy: Privacy,
    pub agents_ok: bool,
}

pub fn catalog_view() -> Vec<RoleSpecView> {
    CATALOG
        .iter()
        .map(|s| RoleSpecView { key: s.key, label: s.label, objective: s.objective, output: s.output, mode: s.mode, default_privacy: s.default_privacy, agents_ok: s.needs.agents_ok })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Effective,
    Global,
    Project,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RolesView {
    pub scope: Scope,
    pub roles: RoleAssignments,
    pub warnings: Vec<String>,
    pub has_project: bool,
    pub project_overrides: bool,
}

/// `agents_roles_get`. Global without a file is the built-in default;
/// project without a file is the effective roles (what applies now).
pub fn roles_get(data_dir: &Path, root: Option<&Path>, scope: Scope) -> Result<RolesView, String> {
    let project_overrides = root.is_some_and(|r| store::project_file(r).exists());
    let (roles, mut warnings) = match scope {
        Scope::Effective => store::effective(data_dir, root),
        Scope::Global => match store::load(&store::global_file(data_dir))? {
            Some(l) => (l.roles, l.warnings),
            None => (RoleAssignments::default(), Vec::new()),
        },
        Scope::Project => {
            let r = root.ok_or("no project is open")?;
            match store::load(&store::project_file(r))? {
                Some(l) => (RoleAssignments::layered(&store::effective(data_dir, None).0, Some(&l.roles)), l.warnings),
                None => store::effective(data_dir, Some(r)),
            }
        }
    };
    warnings.extend(roles.warnings());
    Ok(RolesView { scope, roles, warnings, has_project: root.is_some(), project_overrides })
}

/// `agents_roles_set`: validates by re-parsing (drops bad entries), saves, returns the new view.
pub fn roles_set(data_dir: &Path, root: Option<&Path>, scope: Scope, roles: &RoleAssignments) -> Result<RolesView, String> {
    let path: PathBuf = match scope {
        Scope::Global => store::global_file(data_dir),
        Scope::Project => store::project_file(root.ok_or("no project is open")?),
        Scope::Effective => return Err("save to the project or the global defaults".into()),
    };
    let text = serde_json::to_string(roles).map_err(|e| e.to_string())?;
    let clean = store::parse(&text)?;
    store::save(&path, &clean.roles)?;
    let mut v = roles_get(data_dir, root, scope)?;
    v.warnings.splice(0..0, clean.warnings);
    Ok(v)
}

/// `agents_roles_clear_project`.
pub fn roles_clear_project(data_dir: &Path, root: &Path) -> Result<RolesView, String> {
    match std::fs::remove_file(store::project_file(root)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    roles_get(data_dir, Some(root), Scope::Project)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ResolveResult {
    Ok { ok: bool, resolution: Resolution },
    Err { ok: bool, error: NoAgent },
}

/// `agents_resolve`.
pub fn resolve_view(role: Role, a: &RoleAssignments, cx: &ResolveCx) -> ResolveResult {
    match resolve(role, a, cx) {
        Ok(resolution) => ResolveResult::Ok { ok: true, resolution },
        Err(error) => ResolveResult::Err { ok: false, error },
    }
}

/// Fold the quota book into a detection (detect() cannot see quotas at zero cost).
pub fn with_quota(kind: AgentKind, mut d: Detection, book: &QuotaBook, now_ms: u64) -> Detection {
    if let Some(c) = book.blocked(kind.key(), now_ms) {
        if matches!(c.kind, crate::event::ErrorKind::Quota | crate::event::ErrorKind::RateLimit) {
            d.quota = QuotaState::Exhausted { until_ms: Some(c.until_ms), message: c.message.clone() };
        }
    }
    d
}

/// Quota book persistence: `<app data>/ai/agent-quota.json`.
pub fn quota_file(data_dir: &Path) -> PathBuf {
    data_dir.join("ai").join("agent-quota.json")
}

pub fn load_quota(data_dir: &Path) -> QuotaBook {
    std::fs::read(quota_file(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_quota(data_dir: &Path, book: &QuotaBook) -> std::io::Result<()> {
    let p = quota_file(data_dir);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(p, serde_json::to_vec(book).map_err(std::io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ErrorKind;
    use crate::roles::RoleAssignment;

    #[test]
    fn catalog_and_resolve_shapes() {
        let c = catalog_view();
        assert_eq!(c.len(), 12);
        let j = serde_json::to_value(&c[2]).unwrap();
        assert_eq!(j["key"], "coder");
        assert_eq!(j["mode"], "edit");
        let mut a = RoleAssignments { version: 2, preset: None, roles: Default::default() };
        a.roles.insert(Role::Coder, RoleAssignment::of(&["claude-code"]));
        let ok = serde_json::to_value(resolve_view(Role::Coder, &a, &ResolveCx { cloud_allowed: true, ..Default::default() })).unwrap();
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["resolution"]["agent"], "claude-code");
        let err = serde_json::to_value(resolve_view(Role::Cad, &a, &ResolveCx::default())).unwrap();
        assert_eq!(err["ok"], false);
        assert!(err["error"]["message"].as_str().unwrap().contains("No agent"));
    }

    #[test]
    fn roles_get_set_clear() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("d"), dir.path().join("p"));
        let v = roles_get(&data, Some(&root), Scope::Project).unwrap();
        assert!(v.has_project && !v.project_overrides);
        let mut r = v.roles.clone();
        r.roles.insert(Role::Coder, RoleAssignment::of(&["codex"]));
        let v = roles_set(&data, Some(&root), Scope::Project, &r).unwrap();
        assert!(v.project_overrides);
        assert_eq!(v.roles.get(Role::Coder), RoleAssignment::of(&["codex"]));
        assert_eq!(roles_get(&data, Some(&root), Scope::Effective).unwrap().roles.get(Role::Coder), RoleAssignment::of(&["codex"]));
        assert_ne!(roles_get(&data, None, Scope::Global).unwrap().roles.get(Role::Coder), RoleAssignment::of(&["codex"]));
        let v = roles_clear_project(&data, &root).unwrap();
        assert!(!v.project_overrides);
        assert!(roles_set(&data, None, Scope::Project, &r).is_err());
        assert!(roles_set(&data, None, Scope::Effective, &r).is_err());
    }

    #[test]
    fn quota_shows_on_detection_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = QuotaBook::default();
        b.note("antigravity", ErrorKind::Quota, Some(1000), "Individual quota reached", 0);
        save_quota(dir.path(), &b).unwrap();
        let b = load_quota(dir.path());
        let d = with_quota(AgentKind::Antigravity, Detection::missing("agy", ""), &b, 10);
        assert!(matches!(d.quota, QuotaState::Exhausted { until_ms: Some(1000), .. }));
        let d = with_quota(AgentKind::Antigravity, Detection::missing("agy", ""), &b, 2000);
        assert_eq!(d.quota, QuotaState::Unknown);
    }
}
