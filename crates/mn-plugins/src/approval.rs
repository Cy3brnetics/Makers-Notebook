//! Pinned approvals and dev mode (ADR 0026 §3).
//!
//! Approvals live in the app's data folder, never in a project, so a cloned
//! repository cannot approve its own plugins.

use crate::discover::{PluginRecord, Scope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Approval {
    /// Content hash the user reviewed.
    pub hash: String,
    /// Capabilities the user granted (a subset of what the manifest asked for).
    pub granted: Vec<String>,
    #[serde(default)]
    pub dev_mode: bool,
    #[serde(default)]
    pub approved_ms: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PluginState {
    Quarantined { reason: String },
    Approved { granted: Vec<String> },
    DevMode { granted: Vec<String> },
    Invalid { reason: String },
}

impl PluginState {
    pub fn granted(&self) -> Option<&[String]> {
        match self {
            PluginState::Approved { granted } | PluginState::DevMode { granted } => Some(granted),
            _ => None,
        }
    }
    pub fn active(&self) -> bool {
        self.granted().is_some()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    plugins: BTreeMap<String, Approval>,
}

/// Approvals for one scope: user plugins, or one project's plugins.
pub struct ApprovalStore {
    path: PathBuf,
}

/// A stable key for a project folder (same scheme as other per-project app data).
pub fn project_key(root: &Path) -> String {
    let s = root.to_string_lossy();
    let h = blake3::hash(s.as_bytes()).to_hex();
    let name: String = root.file_name().map(|n| n.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(32).collect()).unwrap_or_default();
    format!("{name}-{}", &h[..12])
}

impl ApprovalStore {
    pub fn user(data_dir: &Path) -> Self {
        Self { path: data_dir.join("plugins").join("approvals.json") }
    }

    pub fn project(data_dir: &Path, project_root: &Path) -> Self {
        Self { path: data_dir.join("plugins").join("project-approvals").join(format!("{}.json", project_key(project_root))) }
    }

    pub fn for_scope(data_dir: &Path, project_root: Option<&Path>, scope: Scope) -> Option<Self> {
        match scope {
            Scope::User => Some(Self::user(data_dir)),
            Scope::Project => project_root.map(|r| Self::project(data_dir, r)),
        }
    }

    fn read(&self) -> File {
        std::fs::read_to_string(&self.path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn write(&self, f: &File) -> Result<(), String> {
        if let Some(p) = self.path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(f).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    pub fn get(&self, id: &str) -> Option<Approval> {
        self.read().plugins.get(id).cloned()
    }

    /// Record the user's approval of exactly this content with these capabilities.
    pub fn approve(&self, id: &str, hash: &str, granted: Vec<String>, now_ms: u64) -> Result<(), String> {
        let mut f = self.read();
        let dev = f.plugins.get(id).map(|a| a.dev_mode).unwrap_or(false);
        f.plugins.insert(id.to_string(), Approval { hash: hash.to_string(), granted, dev_mode: dev, approved_ms: now_ms });
        self.write(&f)
    }

    /// Dev mode can only be switched on for a plugin that has an approval.
    pub fn set_dev_mode(&self, id: &str, on: bool) -> Result<(), String> {
        let mut f = self.read();
        let a = f.plugins.get_mut(id).ok_or("approve the plugin once before turning on dev mode")?;
        a.dev_mode = on;
        self.write(&f)
    }

    pub fn revoke(&self, id: &str) -> Result<bool, String> {
        let mut f = self.read();
        let had = f.plugins.remove(id).is_some();
        self.write(&f)?;
        Ok(had)
    }

    /// The state machine: unchanged content keeps its approval; changed content
    /// stays active only in dev mode and only without new capabilities.
    pub fn state(&self, rec: &PluginRecord) -> PluginState {
        let Some(m) = &rec.manifest else {
            return PluginState::Invalid { reason: rec.errors.first().map(|e| e.message.clone()).unwrap_or_else(|| "no manifest".into()) };
        };
        if !rec.errors.is_empty() {
            return PluginState::Invalid { reason: format!("{} problem(s) in the manifest or files", rec.errors.len()) };
        }
        let Some(a) = self.get(&rec.id) else {
            return PluginState::Quarantined { reason: "new plugin: review and approve it".into() };
        };
        let requested: Vec<&String> = m.capabilities.iter().collect();
        let new_caps: Vec<&&String> = requested.iter().filter(|c| !a.granted.contains(c)).collect();
        if a.hash == rec.hash {
            // Unchanged; capabilities the user left unticked are simply not granted.
            return if a.dev_mode { PluginState::DevMode { granted: a.granted } } else { PluginState::Approved { granted: a.granted } };
        }
        if !a.dev_mode {
            return PluginState::Quarantined { reason: "files changed since approval: review again".into() };
        }
        if !new_caps.is_empty() {
            return PluginState::Quarantined {
                reason: format!("asks for new capabilities: {}", new_caps.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")),
            };
        }
        PluginState::DevMode { granted: a.granted }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn quarantine_dev_mode_and_escalation() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let proj = t.path().join("proj");
        let pd = discover::project_dir(&proj).join("demo-one");
        let manifest = |caps: &str| format!(r#"{{"id":"demo-one","name":"Demo","version":"0.1.0","capabilities":["cap:ui.statusbar",{caps}],"contributes":{{"statusbar":[{{"id":"s","fn":"a"}}]}}}}"#);
        write(&pd, "plugin.json", &manifest(r#""cap:fs.project_only:read""#));
        write(&pd, "main.js", "function a(){ return 0 }");
        let store = ApprovalStore::project(&data, &proj);
        let rec = || discover::discover(Some(&proj), &data).remove(0);

        assert!(matches!(store.state(&rec()), PluginState::Quarantined { .. }));
        assert!(store.set_dev_mode("demo-one", true).is_err(), "dev mode needs an approval first");
        let r = rec();
        store.approve("demo-one", &r.hash, vec!["cap:ui.statusbar".into(), "cap:fs.project_only:read".into()], 1).unwrap();
        assert!(matches!(store.state(&rec()), PluginState::Approved { .. }));

        // A change without dev mode quarantines again.
        write(&pd, "main.js", "function a(){}");
        assert!(matches!(store.state(&rec()), PluginState::Quarantined { .. }));

        // Dev mode keeps it active for the same capabilities.
        store.set_dev_mode("demo-one", true).unwrap();
        assert!(matches!(store.state(&rec()), PluginState::DevMode { .. }));
        write(&pd, "main.js", "function a(){ return 2 }");
        assert!(matches!(store.state(&rec()), PluginState::DevMode { .. }));

        // Asking for a new capability always quarantines, even in dev mode.
        write(&pd, "plugin.json", &manifest(r#""cap:fs.project_only:read","cap:ai""#));
        match store.state(&rec()) {
            PluginState::Quarantined { reason } => assert!(reason.contains("cap:ai")),
            s => panic!("expected quarantine, got {s:?}"),
        }
        assert!(store.revoke("demo-one").unwrap());
    }

    #[test]
    fn approvals_live_outside_the_project() {
        let t = tempfile::tempdir().unwrap();
        let s = ApprovalStore::project(&t.path().join("data"), &t.path().join("proj"));
        assert!(s.path.starts_with(t.path().join("data")));
    }
}
