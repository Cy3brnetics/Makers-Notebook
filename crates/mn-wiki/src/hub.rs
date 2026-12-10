//! All enabled sources together: cross-source link resolution, the link
//! graph, and who may see what (human vs AI, own project vs others).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mn_privacy::{Boundary, Policy};
use serde::{Deserialize, Serialize};

use crate::links::{Link, LinkKind};
use crate::page::{Page, Verdict};
use crate::registry::{Privacy, Registry, Source, SourceKind};
use crate::source::{MdSource, PolicyCtx};
use crate::util::{dir_of, is_md, join_norm, name_key};
use crate::zim::Archive;

/// A page anywhere: source id + path inside the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct PageRef {
    pub source: String,
    pub path: String,
}

impl PageRef {
    pub fn new(source: &str, path: &str) -> PageRef {
        PageRef { source: source.into(), path: path.into() }
    }
    pub fn id(&self) -> String {
        format!("{}:{}", self.source, self.path)
    }
}

/// Where a link points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Page(usize, usize),
    Asset { source: usize, rel: String },
    /// A file outside the source folder (e.g. `../images/x.png` from `docs/wiki`).
    OutsideFile(PathBuf),
    /// An article in a ZIM source (`[[wikipedia:Ohm's law]]`).
    Zim { source: String, path: String },
    Missing { source: Option<usize>, name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    #[default]
    Human,
    Ai,
}

/// Who is looking: the open project, and human or AI (cloud or local model).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct View {
    pub project: Option<PathBuf>,
    #[serde(default)]
    pub audience: Audience,
    /// AI only: the model is a cloud model, so local-only content is dropped.
    #[serde(default)]
    pub cloud: bool,
}

impl View {
    pub fn human(project: Option<&Path>) -> View {
        View { project: project.map(crate::util::canon), audience: Audience::Human, cloud: false }
    }
    pub fn ai(project: Option<&Path>, cloud: bool) -> View {
        View { project: project.map(crate::util::canon), audience: Audience::Ai, cloud }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum Access {
    Full,
    /// Visible, but must stay away from cloud models.
    LocalOnly,
    Hidden(String),
}

impl Access {
    pub fn visible(&self) -> bool {
        !matches!(self, Access::Hidden(_))
    }
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub from: (usize, usize),
    pub to: (usize, usize),
    pub link: usize,
}

#[derive(Debug, Clone)]
pub struct Broken {
    pub from: (usize, usize),
    pub link: usize,
}

pub struct Hub {
    pub registry: Registry,
    /// Enabled Markdown sources (wiki folders and vaults).
    pub md: Vec<MdSource>,
    pub zims: Vec<(String, Arc<Archive>)>,
    /// Sources that failed to open, with why.
    pub errors: Vec<(String, String)>,
    pub edges: Vec<Edge>,
    pub broken: Vec<Broken>,
    incoming: HashMap<(usize, usize), Vec<usize>>,
    outgoing: HashMap<(usize, usize), Vec<usize>>,
    policies: HashMap<PathBuf, Policy>,
}

/// A policy that refuses everything (a project whose policy fails to load).
fn deny_all() -> Policy {
    Policy::from_boundary(&Boundary { allow: vec![], deny: vec!["**".into()] }).unwrap_or_default()
}

/// The AI privacy policy of a project, from its `.maker/config.json`.
/// A config that fails to load or compile denies everything (fail closed).
pub fn project_policy(root: &Path) -> Policy {
    match mn_config::load(root) {
        Ok(c) => Policy::from_ai_config(c.config.extra.get("ai")).unwrap_or_else(|_| deny_all()),
        Err(_) if !root.join(".maker").exists() && !root.join("maker.config.json").exists() => Policy::default(),
        Err(_) => deny_all(),
    }
}

impl Hub {
    pub fn new(registry: Registry) -> Hub {
        let mut h = Hub { registry, md: vec![], zims: vec![], errors: vec![], edges: vec![], broken: vec![], incoming: HashMap::new(), outgoing: HashMap::new(), policies: HashMap::new() };
        h.refresh();
        h
    }

    /// Re-scan every enabled source (unchanged files are reused) and rebuild the graph.
    pub fn refresh(&mut self) {
        self.policies.clear();
        let mut prev: HashMap<String, MdSource> = std::mem::take(&mut self.md).into_iter().map(|m| (m.id.clone(), m)).collect();
        let prev_zims: HashMap<String, Arc<Archive>> = std::mem::take(&mut self.zims).into_iter().collect();
        self.errors.clear();
        for s in self.registry.sources.clone() {
            if !s.enabled {
                continue;
            }
            match s.kind {
                SourceKind::Zim => {
                    if let Some(a) = prev_zims.get(&s.id).filter(|a| a.path() == s.path) {
                        self.zims.push((s.id.clone(), a.clone()));
                        continue;
                    }
                    match Archive::open(&s.path) {
                        Ok(a) => self.zims.push((s.id.clone(), Arc::new(a))),
                        Err(e) => self.errors.push((s.id.clone(), e.to_string())),
                    }
                }
                SourceKind::ProjectWiki | SourceKind::Vault => {
                    if !s.path.is_dir() {
                        self.errors.push((s.id.clone(), format!("{} is not a folder", s.path.display())));
                        continue;
                    }
                    let ctx = self.policy_ctx(&s);
                    let p = prev.remove(&s.id).filter(|p| p.root == s.path);
                    self.md.push(MdSource::load(&s.id, &s.path, s.link_style, &ctx, p.as_ref()));
                }
            }
        }
        self.rebuild();
    }

    /// Replace the registry (after add/remove/patch) and refresh.
    pub fn set_registry(&mut self, r: Registry) {
        self.registry = r;
        self.refresh();
    }

    /// Re-read a single source.
    pub fn refresh_source(&mut self, id: &str) {
        let Some(s) = self.registry.get(id).cloned() else { return };
        if let Some(i) = self.md.iter().position(|m| m.id == id) {
            let ctx = self.policy_ctx(&s);
            let fresh = MdSource::load(&s.id, &s.path, s.link_style, &ctx, Some(&self.md[i]));
            self.md[i] = fresh;
            self.rebuild();
        }
    }

    fn policy_ctx(&mut self, s: &Source) -> PolicyCtx {
        match &s.project_root {
            Some(root) => {
                let policy = self.policies.entry(root.clone()).or_insert_with(|| project_policy(root)).clone();
                let prefix = s.path.strip_prefix(root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let prefix = if prefix.is_empty() { prefix } else { format!("{prefix}/") };
                PolicyCtx { policy, prefix }
            }
            None => PolicyCtx { policy: Policy::default(), prefix: String::new() },
        }
    }

    /// Rebuild the link graph from the loaded pages.
    #[allow(clippy::needless_range_loop)] // `resolve` borrows `self`
    pub fn rebuild(&mut self) {
        self.edges.clear();
        self.broken.clear();
        self.incoming.clear();
        self.outgoing.clear();
        for s in 0..self.md.len() {
            for p in 0..self.md[s].pages.len() {
                for (li, link) in self.md[s].pages[p].links.iter().enumerate() {
                    match self.resolve(s, p, link) {
                        Target::Page(ts, tp) => {
                            let e = self.edges.len();
                            self.edges.push(Edge { from: (s, p), to: (ts, tp), link: li });
                            self.incoming.entry((ts, tp)).or_default().push(e);
                            self.outgoing.entry((s, p)).or_default().push(e);
                        }
                        Target::Missing { .. } => self.broken.push(Broken { from: (s, p), link: li }),
                        _ => {}
                    }
                }
            }
        }
    }

    pub fn source(&self, id: &str) -> Option<&Source> {
        self.registry.get(id)
    }
    pub fn md_index(&self, id: &str) -> Option<usize> {
        self.md.iter().position(|m| m.id == id)
    }
    pub fn source_of(&self, s: usize) -> Option<&Source> {
        self.registry.get(&self.md[s].id)
    }
    pub fn zim(&self, id: &str) -> Option<&Arc<Archive>> {
        self.zims.iter().find(|(i, _)| i == id).map(|(_, a)| a)
    }
    pub fn page(&self, s: usize, p: usize) -> &Page {
        &self.md[s].pages[p]
    }
    pub fn page_ref(&self, s: usize, p: usize) -> PageRef {
        PageRef::new(&self.md[s].id, &self.md[s].pages[p].rel)
    }
    pub fn lookup(&self, r: &PageRef) -> Option<(usize, usize)> {
        let s = self.md_index(&r.source)?;
        Some((s, self.md[s].page(&r.path)?))
    }

    /// Find a page by title/name, optionally within one source.
    pub fn find(&self, source: Option<&str>, name: &str) -> Option<(usize, usize)> {
        if let Some(id) = source {
            let s = self.md_index(id)?;
            if let Some(p) = self.md[s].page(name).or_else(|| self.md[s].find(name, "")) {
                return Some((s, p));
            }
            let k = name_key(name);
            return self.md[s].pages.iter().position(|p| name_key(&p.title) == k).map(|p| (s, p));
        }
        for (s, m) in self.md.iter().enumerate() {
            if let Some(p) = m.find(name, "") {
                return Some((s, p));
            }
        }
        let k = name_key(name);
        (0..self.md.len()).find_map(|s| self.md[s].pages.iter().position(|p| name_key(&p.title) == k).map(|p| (s, p)))
    }

    /// The source a qualifier names: an id, or a source/project name.
    pub fn qualifier_source(&self, q: &str) -> Option<&Source> {
        let k = name_key(q);
        self.registry.sources.iter().filter(|s| s.enabled).find(|s| s.id.eq_ignore_ascii_case(q)).or_else(|| self.registry.sources.iter().filter(|s| s.enabled).find(|s| name_key(&s.name) == k))
    }

    /// Sources tried for an unqualified name not found locally: same project,
    /// then shared vaults, then other projects.
    fn fallback_order(&self, s: usize) -> Vec<usize> {
        let me = self.source_of(s).cloned();
        let mut order: Vec<(u8, usize)> = (0..self.md.len())
            .filter(|&i| i != s)
            .map(|i| {
                let o = self.source_of(i);
                let rank = match (o, &me) {
                    (Some(o), Some(m)) if o.project_root.is_some() && o.project_root == m.project_root => 0,
                    (Some(o), _) if o.kind == SourceKind::Vault => 1,
                    _ => 2,
                };
                (rank, i)
            })
            .collect();
        order.sort();
        order.into_iter().map(|(_, i)| i).collect()
    }

    pub fn resolve(&self, s: usize, p: usize, link: &Link) -> Target {
        let src = &self.md[s];
        let page = &src.pages[p];
        let dir = dir_of(&page.rel);
        match link.kind {
            LinkKind::Wiki => {
                if link.target.is_empty() {
                    // `[[#Heading]]`: this page.
                    return Target::Page(s, p);
                }
                if let Some(q) = &link.qualifier {
                    if let Some(qs) = self.qualifier_source(q) {
                        if qs.kind == SourceKind::Zim {
                            if let Some(a) = self.zim(&qs.id) {
                                if let Some(d) = a.find_title(&link.target) {
                                    return Target::Zim { source: qs.id.clone(), path: d.path() };
                                }
                            }
                            return Target::Missing { source: None, name: link.full_target() };
                        }
                        if let Some(ti) = self.md_index(&qs.id) {
                            return match self.md[ti].find(&link.target, if ti == s { dir } else { "" }) {
                                Some(tp) => Target::Page(ti, tp),
                                None => Target::Missing { source: Some(ti), name: link.target.clone() },
                            };
                        }
                    }
                }
                let full = link.full_target();
                let ext = full.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.contains('/') && !e.contains(' ') && e.len() <= 5);
                if ext.is_some_and(|e| !e.eq_ignore_ascii_case("md")) && src.find(&full, dir).is_none() {
                    return match src.find_asset(&full, dir) {
                        Some(rel) => Target::Asset { source: s, rel },
                        None => Target::Missing { source: Some(s), name: full },
                    };
                }
                if let Some(tp) = src.find(&full, dir) {
                    return Target::Page(s, tp);
                }
                for o in self.fallback_order(s) {
                    if let Some(tp) = self.md[o].find(&full, "") {
                        return Target::Page(o, tp);
                    }
                }
                Target::Missing { source: Some(s), name: full }
            }
            LinkKind::Markdown | LinkKind::Reference => {
                let t = link.target.trim();
                let Some(rel) = join_norm(dir, t) else {
                    let disk = src.root.join(dir).join(t);
                    return if disk.exists() { Target::OutsideFile(disk) } else { Target::Missing { source: Some(s), name: t.to_string() } };
                };
                let last = rel.rsplit('/').next().unwrap_or(&rel);
                let has_ext = last.contains('.') && !is_md(last);
                if !has_ext {
                    let cand = if is_md(&rel) { rel.clone() } else { format!("{rel}.md") };
                    if let Some(tp) = src.page(&cand) {
                        return Target::Page(s, tp);
                    }
                    if !is_md(&rel) && !t.contains('/') {
                        if let Some(tp) = src.find(t, dir) {
                            return Target::Page(s, tp);
                        }
                    }
                    if is_md(&rel) {
                        // Case-insensitive name match in the same folder (GitHub is case-insensitive).
                        if let Some(tp) = src.page(&rel) {
                            return Target::Page(s, tp);
                        }
                    }
                    return Target::Missing { source: Some(s), name: t.to_string() };
                }
                if src.assets.contains(&rel.to_lowercase()) || src.root.join(&rel).is_file() {
                    return Target::Asset { source: s, rel };
                }
                Target::Missing { source: Some(s), name: t.to_string() }
            }
        }
    }

    pub fn backlink_edges(&self, s: usize, p: usize) -> &[usize] {
        self.incoming.get(&(s, p)).map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn outlink_edges(&self, s: usize, p: usize) -> &[usize] {
        self.outgoing.get(&(s, p)).map(Vec::as_slice).unwrap_or(&[])
    }

    // ------------------------------------------------------------ visibility

    pub fn source_visible(&self, src: &Source, view: &View) -> bool {
        if !src.enabled {
            return false;
        }
        match view.audience {
            Audience::Human => true,
            Audience::Ai => {
                let own = view.project.is_some() && src.project_root == view.project;
                match src.privacy {
                    Privacy::ProjectOnly => own,
                    Privacy::LocalOnly => !view.cloud || own,
                    Privacy::Shared => true,
                }
            }
        }
    }

    pub fn is_own(&self, s: usize, view: &View) -> bool {
        view.project.is_some() && self.source_of(s).and_then(|x| x.project_root.as_ref()) == view.project.as_ref()
    }

    /// What `view` may see of a page.
    pub fn access(&self, s: usize, p: usize, view: &View) -> Access {
        let Some(src) = self.source_of(s) else { return Access::Hidden("unknown source".into()) };
        if !self.source_visible(src, view) {
            return Access::Hidden(format!("\"{}\" is limited to its own project", src.name));
        }
        let own = self.is_own(s, view);
        let page = &self.md[s].pages[p];
        match view.audience {
            Audience::Human => match (&page.verdict, own) {
                (_, true) => Access::Full,
                (Verdict::Allowed, _) => Access::Full,
                (Verdict::LocalOnly, _) => Access::Hidden("hidden by that project's privacy policy (local-only)".into()),
                (Verdict::Denied(r), _) => Access::Hidden(format!("hidden by that project's privacy policy ({r})")),
                (Verdict::Encrypted, _) => Access::Hidden("encrypted note".into()),
            },
            Audience::Ai => {
                let local = matches!(page.verdict, Verdict::LocalOnly) || (src.privacy == Privacy::LocalOnly && !own);
                match &page.verdict {
                    Verdict::Denied(r) => Access::Hidden(format!("refused by the privacy policy ({r})")),
                    Verdict::Encrypted => Access::Hidden("encrypted note".into()),
                    _ if local && view.cloud => Access::Hidden("local-only content is not sent to cloud models".into()),
                    _ if local => Access::LocalOnly,
                    _ => Access::Full,
                }
            }
        }
    }

    /// Display name of the project a source belongs to.
    pub fn project_label(&self, s: usize) -> Option<String> {
        let src = self.source_of(s)?;
        let root = src.project_root.as_ref()?;
        Some(if src.kind == SourceKind::ProjectWiki { src.name.clone() } else { crate::registry::project_name(root) })
    }

    /// Context tier of a source for `view` (lower is closer).
    pub fn tier(&self, s: usize, view: &View) -> u8 {
        let Some(src) = self.source_of(s) else { return 9 };
        if self.is_own(s, view) {
            0
        } else if src.kind == SourceKind::Vault {
            1
        } else {
            2
        }
    }
}

#[cfg(test)]
pub(crate) mod testkit {
    use super::*;
    use crate::registry::{LinkStyle, Source};

    /// Write files under `root` and return the path.
    pub fn write(root: &Path, files: &[(&str, &str)]) {
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    pub fn source(id: &str, kind: SourceKind, path: &Path, project: Option<&Path>, privacy: Privacy, writes: bool) -> Source {
        Source {
            id: id.into(),
            name: id.into(),
            kind,
            path: crate::util::canon(path),
            project_root: project.map(crate::util::canon),
            tags: vec![],
            enabled: true,
            privacy,
            allow_writes: writes,
            link_style: LinkStyle::Auto,
            added: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::*;
    use super::*;

    #[test]
    fn cross_project_resolution_and_graph() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("alpha");
        let b = d.path().join("beta");
        let v = d.path().join("shared");
        write(&a, &[("wiki/Home.md", "# Alpha\n[[Motor]] [[beta:Sensors#I2C]] [[Glossary]] [[beta:Nope]] [[Missing Page]]\n[up](../README.md)"), ("wiki/Motor.md", "# Motor\n[[Home]]"), ("README.md", "x")]);
        write(&b, &[("wiki/Sensors.md", "# Sensors\n## I2C\n[[Motor]]"), ("wiki/Motor.md", "# Beta motor")]);
        write(&v, &[("Glossary.md", "# Glossary\n[[alpha:Motor]]")]);
        let mut r = Registry::default();
        r.sources.push(source("alpha", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::ProjectOnly, true));
        r.sources.push(source("beta", SourceKind::ProjectWiki, &b.join("wiki"), Some(&b), Privacy::Shared, false));
        r.sources.push(source("shared", SourceKind::Vault, &v, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let home = h.lookup(&PageRef::new("alpha", "Home.md")).unwrap();
        let links = &h.page(home.0, home.1).links;
        let t: Vec<Target> = links.iter().map(|l| h.resolve(home.0, home.1, l)).collect();
        let pr = |t: &Target| match t {
            Target::Page(s, p) => h.page_ref(*s, *p).id(),
            Target::Missing { name, .. } => format!("missing:{name}"),
            Target::OutsideFile(_) => "outside".into(),
            x => format!("{x:?}"),
        };
        let got: Vec<String> = t.iter().map(pr).collect();
        assert_eq!(got, ["alpha:Motor.md", "beta:Sensors.md", "shared:Glossary.md", "missing:Nope", "missing:Missing Page", "outside"]);
        // Beta's unqualified [[Motor]] stays in beta (local first).
        let s = h.lookup(&PageRef::new("beta", "Sensors.md")).unwrap();
        assert_eq!(pr(&h.resolve(s.0, s.1, &h.page(s.0, s.1).links[0])), "beta:Motor.md");
        // Backlinks across sources.
        let motor = h.lookup(&PageRef::new("alpha", "Motor.md")).unwrap();
        let from: Vec<String> = h.backlink_edges(motor.0, motor.1).iter().map(|&e| h.page_ref(h.edges[e].from.0, h.edges[e].from.1).id()).collect();
        assert_eq!(from, ["alpha:Home.md", "shared:Glossary.md"]);
        assert_eq!(h.broken.len(), 2);
    }

    #[test]
    fn privacy_access_rules() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("alpha");
        let b = d.path().join("beta");
        write(&a, &[("wiki/Open.md", "# Open"), ("wiki/lab/Notes.md", "# Lab"), (".maker/config.json", r#"{"schema_version":1,"project_name":"alpha","ai":{"context_boundary":{"blacklist":["wiki/lab/"],"local_only":["wiki/Open.md"]}}}"#)]);
        write(&b, &[("wiki/B.md", "# B")]);
        let mut r = Registry::default();
        r.sources.push(source("alpha", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::Shared, true));
        r.sources.push(source("beta", SourceKind::ProjectWiki, &b.join("wiki"), Some(&b), Privacy::ProjectOnly, true));
        let h = Hub::new(r);
        let open = h.lookup(&PageRef::new("alpha", "Open.md")).unwrap();
        let lab = h.lookup(&PageRef::new("alpha", "lab/Notes.md")).unwrap();
        let bb = h.lookup(&PageRef::new("beta", "B.md")).unwrap();
        // Alpha's own human view sees everything.
        let own = View::human(Some(&a));
        assert_eq!(h.access(lab.0, lab.1, &own), Access::Full);
        // From beta, alpha's denied and local-only pages are hidden.
        let other = View::human(Some(&b));
        assert!(!h.access(lab.0, lab.1, &other).visible());
        assert!(!h.access(open.0, open.1, &other).visible());
        // AI in alpha: lab refused, Open is local-only, dropped for cloud.
        assert!(!h.access(lab.0, lab.1, &View::ai(Some(&a), false)).visible());
        assert_eq!(h.access(open.0, open.1, &View::ai(Some(&a), false)), Access::LocalOnly);
        assert!(!h.access(open.0, open.1, &View::ai(Some(&a), true)).visible());
        // Beta is ProjectOnly: invisible to the AI in alpha, visible in beta.
        assert!(!h.access(bb.0, bb.1, &View::ai(Some(&a), false)).visible());
        assert_eq!(h.access(bb.0, bb.1, &View::ai(Some(&b), true)), Access::Full);
    }
}
