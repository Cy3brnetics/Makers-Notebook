//! The app-level list of wiki sources (`<app data>/wiki/registry.json`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::util::{atomic_write, canon, now_secs};
use crate::{Error, Result};

pub const REGISTRY_VERSION: u32 = 1;
pub const REGISTRY_FILE: &str = "registry.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    /// A project's wiki folder (`wiki/`, `docs/wiki/`, or the whole project).
    ProjectWiki,
    /// A standalone wiki or notes vault folder, shared across projects.
    Vault,
    /// A Kiwix `.zim` archive (read-only).
    Zim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Privacy {
    /// Any project (and its AI context) may use it.
    Shared,
    /// Only its own project sees it in context and AI tools.
    ProjectOnly,
    /// Shared, but snippets are flagged `local_only` (never sent to cloud models).
    LocalOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LinkStyle {
    /// GitHub style when the folder has `_Sidebar.md`/`_Footer.md`/`Home.md`.
    #[default]
    Auto,
    Obsidian,
    Github,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    /// Folder (wiki, vault) or file (ZIM).
    pub path: PathBuf,
    /// The project this wiki belongs to (its `.maker` policy applies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<PathBuf>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub privacy: Privacy,
    /// Rename/promotion may rewrite links in this source.
    #[serde(default)]
    pub allow_writes: bool,
    #[serde(default)]
    pub link_style: LinkStyle,
    #[serde(default)]
    pub added: u64,
}

fn yes() -> bool {
    true
}

/// A shared page pinned into a project's context ("Include in project").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Include {
    pub project_root: PathBuf,
    pub source: String,
    pub page: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub version: u32,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub includes: Vec<Include>,
}

impl Default for Registry {
    fn default() -> Self {
        Registry { version: REGISTRY_VERSION, sources: Vec::new(), includes: Vec::new() }
    }
}

/// Fields for a new source; `None` picks the default for its kind.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NewSource {
    pub kind: Option<SourceKind>,
    pub path: PathBuf,
    pub name: Option<String>,
    pub project_root: Option<PathBuf>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub privacy: Option<Privacy>,
    pub allow_writes: Option<bool>,
}

/// Partial update from the Sources panel.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SourcePatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub privacy: Option<Privacy>,
    pub allow_writes: Option<bool>,
    pub tags: Option<Vec<String>>,
    pub link_style: Option<LinkStyle>,
    pub path: Option<PathBuf>,
}

impl Registry {
    pub fn path_in(app_data: &Path) -> PathBuf {
        app_data.join("wiki").join(REGISTRY_FILE)
    }

    /// Missing file → empty registry. A newer version is refused (never overwritten).
    pub fn load(path: &Path) -> Result<Registry> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Registry::default()),
            Err(e) => return Err(Error::Io(format!("{}: {e}", path.display()))),
        };
        let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(format!("wiki registry is not valid JSON: {e}")))?;
        let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0);
        if ver > REGISTRY_VERSION as u64 {
            return Err(Error::Invalid(format!("wiki registry version {ver} is newer than this app understands ({REGISTRY_VERSION})")));
        }
        let mut r: Registry = serde_json::from_value(v).map_err(|e| Error::Invalid(format!("wiki registry: {e}")))?;
        r.version = REGISTRY_VERSION;
        Ok(r)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| Error::Invalid(e.to_string()))?;
        atomic_write(path, &data).map_err(|e| Error::Io(format!("{}: {e}", path.display())))
    }

    pub fn get(&self, id: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    fn unique_id(&self, name: &str) -> String {
        let mut base: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        while base.contains("--") {
            base = base.replace("--", "-");
        }
        let base = base.trim_matches('-').chars().take(40).collect::<String>();
        let base = if base.is_empty() { "wiki".to_string() } else { base };
        if self.get(&base).is_none() {
            return base;
        }
        (2..).map(|i| format!("{base}-{i}")).find(|c| self.get(c).is_none()).unwrap_or(base)
    }

    pub fn add(&mut self, n: NewSource) -> Result<Source> {
        let path = canon(&n.path);
        let kind = n.kind.unwrap_or(if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zim")) { SourceKind::Zim } else { SourceKind::Vault });
        match kind {
            SourceKind::Zim if !path.is_file() => return Err(Error::Invalid(format!("{} is not a file", path.display()))),
            SourceKind::ProjectWiki | SourceKind::Vault if !path.is_dir() => return Err(Error::Invalid(format!("{} is not a folder", path.display()))),
            _ => {}
        }
        if let Some(s) = self.sources.iter().find(|s| s.path == path) {
            return Err(Error::Invalid(format!("{} is already added as \"{}\"", path.display(), s.name)));
        }
        let project_root = n.project_root.map(|p| canon(&p));
        let name = n.name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| default_name(kind, &path, project_root.as_deref()));
        let s = Source {
            id: self.unique_id(&name),
            name,
            kind,
            path,
            project_root,
            tags: n.tags,
            enabled: true,
            privacy: n.privacy.unwrap_or(match kind {
                SourceKind::ProjectWiki => Privacy::ProjectOnly,
                SourceKind::Vault | SourceKind::Zim => Privacy::Shared,
            }),
            allow_writes: n.allow_writes.unwrap_or(kind == SourceKind::Vault),
            link_style: LinkStyle::Auto,
            added: now_secs(),
        };
        self.sources.push(s.clone());
        Ok(s)
    }

    pub fn remove(&mut self, id: &str) -> Result<Source> {
        let i = self.sources.iter().position(|s| s.id == id).ok_or_else(|| Error::NotFound(format!("source {id}")))?;
        self.includes.retain(|x| x.source != id);
        Ok(self.sources.remove(i))
    }

    pub fn update(&mut self, id: &str, p: SourcePatch) -> Result<Source> {
        let s = self.sources.iter_mut().find(|s| s.id == id).ok_or_else(|| Error::NotFound(format!("source {id}")))?;
        if let Some(v) = p.name.filter(|n| !n.trim().is_empty()) {
            s.name = v;
        }
        if let Some(v) = p.enabled {
            s.enabled = v;
        }
        if let Some(v) = p.privacy {
            s.privacy = v;
        }
        if let Some(v) = p.allow_writes {
            s.allow_writes = v && s.kind != SourceKind::Zim;
        }
        if let Some(v) = p.tags {
            s.tags = v;
        }
        if let Some(v) = p.link_style {
            s.link_style = v;
        }
        if let Some(v) = p.path {
            let v = canon(&v);
            if s.kind != SourceKind::Zim && !v.is_dir() {
                return Err(Error::Invalid(format!("{} is not a folder", v.display())));
            }
            s.path = v;
        }
        Ok(s.clone())
    }

    /// Register the wiki of each known project that is not registered yet.
    /// Returns the new sources. `project_roots` comes from the app's recent
    /// project list (the frontend's `mn.recent.v1`).
    pub fn discover(&mut self, project_roots: &[PathBuf]) -> Vec<Source> {
        let mut added = Vec::new();
        for root in project_roots {
            let root = canon(root);
            if !root.is_dir() || self.sources.iter().any(|s| s.kind == SourceKind::ProjectWiki && s.project_root.as_deref() == Some(root.as_path())) {
                continue;
            }
            let wiki = detect_wiki_root(&root);
            if let Ok(s) = self.add(NewSource { kind: Some(SourceKind::ProjectWiki), path: wiki, project_root: Some(root.clone()), ..Default::default() }) {
                added.push(s);
            }
        }
        added
    }

    pub fn include(&mut self, project_root: &Path, source: &str, page: &str) -> Result<()> {
        if self.get(source).is_none() {
            return Err(Error::NotFound(format!("source {source}")));
        }
        let inc = Include { project_root: canon(project_root), source: source.into(), page: page.into() };
        if !self.includes.contains(&inc) {
            self.includes.push(inc);
        }
        Ok(())
    }

    pub fn exclude(&mut self, project_root: &Path, source: &str, page: &str) {
        let root = canon(project_root);
        self.includes.retain(|x| !(x.project_root == root && x.source == source && x.page == page));
    }
}

/// The wiki folder of a project: `wiki/`, `docs/wiki/`, `Wiki/`, `notes/wiki/`,
/// else the whole project (as a notes vault).
pub fn detect_wiki_root(project_root: &Path) -> PathBuf {
    for c in ["wiki", "docs/wiki", "Wiki", "notes/wiki", "doc/wiki"] {
        let p = project_root.join(c);
        if p.is_dir() {
            return canon(&p);
        }
    }
    canon(project_root)
}

/// The project's display name: `project_name` from its config, else the folder name.
pub fn project_name(root: &Path) -> String {
    mn_config::load(root)
        .ok()
        .map(|c| c.config.project_name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into()))
}

fn default_name(kind: SourceKind, path: &Path, project_root: Option<&Path>) -> String {
    match (kind, project_root) {
        (SourceKind::ProjectWiki, Some(r)) => project_name(r),
        (SourceKind::Zim, _) => path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into()),
        _ => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "wiki".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_discover_save_load() {
        let d = tempfile::tempdir().unwrap();
        let proj = d.path().join("robot");
        std::fs::create_dir_all(proj.join("docs/wiki")).unwrap();
        let vault = d.path().join("Shared Notes");
        std::fs::create_dir_all(&vault).unwrap();
        let mut r = Registry::default();
        let added = r.discover(&[proj.clone(), d.path().join("missing")]);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].kind, SourceKind::ProjectWiki);
        assert!(added[0].path.ends_with("docs/wiki"));
        assert_eq!(added[0].privacy, Privacy::ProjectOnly);
        assert!(!added[0].allow_writes);
        assert!(r.discover(std::slice::from_ref(&proj)).is_empty(), "idempotent");
        let v = r.add(NewSource { path: vault.clone(), ..Default::default() }).unwrap();
        assert_eq!((v.id.as_str(), v.kind, v.privacy, v.allow_writes), ("shared-notes", SourceKind::Vault, Privacy::Shared, true));
        assert!(r.add(NewSource { path: vault, ..Default::default() }).is_err(), "no duplicates");
        r.update("shared-notes", SourcePatch { privacy: Some(Privacy::LocalOnly), enabled: Some(false), ..Default::default() }).unwrap();
        let p = Registry::path_in(d.path());
        r.save(&p).unwrap();
        let back = Registry::load(&p).unwrap();
        assert_eq!(back, r);
        std::fs::write(&p, r#"{"version": 99, "sources": []}"#).unwrap();
        assert!(Registry::load(&p).is_err(), "newer versions are refused");
        assert_eq!(Registry::load(&d.path().join("none.json")).unwrap(), Registry::default());
    }
}
