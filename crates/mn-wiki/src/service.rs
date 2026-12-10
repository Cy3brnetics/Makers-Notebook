//! One method per Tauri command. The lead keeps a [`WikiService`] in app
//! state (`app.manage(WikiService::new(&app_data_dir))`) and wraps each
//! method in a `#[tauri::command]` (inside `spawn_blocking`). Paths are
//! absolute strings; `project` is the open project's root (or `None`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::checks::{self, BrokenLink, Duplicate, Orphan, SourceHealth};
use crate::export::{self, ExportReport};
use crate::gitsync::{self, GitWikiStatus};
use crate::graph::{self, Graph, GraphFilter};
use crate::hub::{Access, Hub, PageRef, Target, View};
use crate::index::{self, Created, IndexKind, TemplateInfo};
use crate::links::{Link, LinkKind};
use crate::registry::{Include, NewSource, Registry, Source, SourceKind, SourcePatch};
use crate::rename::{self, Applied, Plan, PromoteRequest, RenameRequest};
use crate::search::{self, Hit, Scope, Snippet};
use crate::tools::{self, ToolCtx};
use crate::util::{atomic_write, base64, dir_of, html_escape};
use crate::zim::html::{sanitize, LinkOut};
use crate::zim::{Info, TitleHit};
use crate::{Error, Result};

const FRESH: Duration = Duration::from_secs(2);
const MAX_IMAGE: usize = 2 * 1024 * 1024;
const MAX_IMAGES_TOTAL: usize = 12 * 1024 * 1024;

pub struct WikiService {
    registry_path: PathBuf,
    hub: Mutex<(Hub, Instant)>,
    /// Why the registry could not be read (it is then not overwritten).
    pub load_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreePage {
    pub path: String,
    pub title: String,
    pub folder: String,
    pub tags: Vec<String>,
    pub mtime: u64,
    pub links: usize,
    pub backlinks: usize,
    /// Hidden from this viewer by the owning project's privacy policy.
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tree {
    pub source: String,
    pub name: String,
    pub kind: SourceKind,
    pub project: Option<String>,
    pub project_root: Option<String>,
    pub own: bool,
    pub github_style: bool,
    pub home: Option<String>,
    pub sidebar: Option<String>,
    pub footer: Option<String>,
    pub pages: Vec<TreePage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkRow {
    pub source: String,
    pub path: String,
    pub title: String,
    pub line: usize,
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageView {
    pub page: PageRef,
    pub title: String,
    /// `None` when hidden (see `hidden_reason`).
    pub text: Option<String>,
    pub hidden_reason: Option<String>,
    pub own: bool,
    /// Project-relative path for `openFile` when the page is in the open project.
    pub project_path: Option<String>,
    pub abs_path: String,
    pub project: Option<String>,
    pub project_root: Option<String>,
    pub source_name: String,
    pub tags: Vec<String>,
    pub headings: Vec<crate::page::Heading>,
    pub backlinks: Vec<LinkRow>,
    pub outlinks: Vec<LinkRow>,
    pub sidebar: Option<String>,
    pub footer: Option<String>,
    pub mtime: u64,
    pub writable: bool,
}

/// Where a clicked link goes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resolved {
    Page { page: PageRef, project_path: Option<String>, heading: Option<String> },
    Zim { source: String, path: String },
    Asset { abs_path: String, project_path: Option<String> },
    Missing { source: Option<String>, name: String, suggested_title: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct Checks {
    pub broken: Vec<BrokenLink>,
    pub orphans: Vec<Orphan>,
    pub duplicates: Vec<Duplicate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZimArticle {
    pub source: String,
    pub path: String,
    pub title: String,
    /// Sanitized HTML (no scripts; `data-zim` internal links, `data-ext` external).
    pub html: String,
    pub redirected_from: Option<String>,
    pub internal_links: usize,
    pub images: usize,
    pub images_inlined: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Generated {
    pub path: String,
    pub text: String,
    pub written: bool,
}

fn view(project: Option<&str>) -> View {
    View::human(project.map(Path::new))
}

impl WikiService {
    /// Load `<app_data>/wiki/registry.json` (an unreadable file is kept, not overwritten).
    pub fn new(app_data: &Path) -> WikiService {
        let registry_path = Registry::path_in(app_data);
        let (reg, err) = match Registry::load(&registry_path) {
            Ok(r) => (r, None),
            Err(e) => (Registry::default(), Some(e.to_string())),
        };
        WikiService { registry_path, hub: Mutex::new((Hub::new(reg), Instant::now())), load_error: err }
    }

    fn with<T>(&self, fresh: bool, f: impl FnOnce(&mut Hub) -> T) -> T {
        let mut g = self.hub.lock().unwrap_or_else(|p| p.into_inner());
        if fresh && g.1.elapsed() > FRESH {
            g.0.refresh();
            g.1 = Instant::now();
        }
        f(&mut g.0)
    }

    fn save_registry(&self, r: &Registry) -> Result<()> {
        if self.load_error.is_some() {
            return Err(Error::Refused(format!("the wiki registry could not be read ({}); fix or remove {}", self.load_error.clone().unwrap_or_default(), self.registry_path.display())));
        }
        r.save(&self.registry_path)
    }

    fn mutate_registry<T>(&self, f: impl FnOnce(&mut Registry) -> Result<T>) -> Result<T> {
        self.with(false, |h| {
            let mut r = h.registry.clone();
            let out = f(&mut r)?;
            self.save_registry(&r)?;
            h.set_registry(r);
            Ok(out)
        })
    }

    fn touched(&self) {
        self.with(false, |h| h.refresh());
    }

    // ------------------------------------------------------------ sources

    /// `wiki_sources(project)`: every registered source with health numbers.
    pub fn sources(&self, project: Option<&str>) -> Vec<SourceHealth> {
        self.with(true, |h| checks::health(h, &view(project)))
    }

    /// `wiki_discover(projects)`: register the wiki of each known project root.
    pub fn discover(&self, projects: Vec<String>) -> Result<Vec<Source>> {
        let roots: Vec<PathBuf> = projects.into_iter().map(PathBuf::from).collect();
        self.mutate_registry(|r| Ok(r.discover(&roots)))
    }

    pub fn add_source(&self, s: NewSource) -> Result<Source> {
        self.mutate_registry(|r| r.add(s))
    }
    pub fn remove_source(&self, id: &str) -> Result<Source> {
        self.mutate_registry(|r| r.remove(id))
    }
    pub fn update_source(&self, id: &str, patch: SourcePatch) -> Result<Source> {
        self.mutate_registry(|r| r.update(id, patch))
    }
    pub fn refresh(&self, source: Option<&str>) -> Vec<SourceHealth> {
        self.with(false, |h| {
            match source {
                Some(id) => h.refresh_source(id),
                None => h.refresh(),
            }
            checks::health(h, &View::default())
        })
    }

    pub fn include(&self, project: &str, source: &str, page: &str) -> Result<()> {
        self.mutate_registry(|r| r.include(Path::new(project), source, page))
    }
    pub fn exclude(&self, project: &str, source: &str, page: &str) -> Result<()> {
        self.mutate_registry(|r| {
            r.exclude(Path::new(project), source, page);
            Ok(())
        })
    }
    pub fn includes(&self, project: &str) -> Vec<Include> {
        let root = crate::util::canon(Path::new(project));
        self.with(false, |h| h.registry.includes.iter().filter(|i| i.project_root == root).cloned().collect())
    }

    // ------------------------------------------------------------ pages

    /// `wiki_tree(project)`: all Markdown sources with their pages.
    pub fn tree(&self, project: Option<&str>) -> Vec<Tree> {
        let v = view(project);
        self.with(true, |h| {
            (0..h.md.len())
                .filter_map(|s| {
                    let src = h.source_of(s)?.clone();
                    let m = &h.md[s];
                    let pages = m
                        .pages
                        .iter()
                        .enumerate()
                        .map(|(p, pg)| {
                            let hidden = !h.access(s, p, &v).visible();
                            TreePage {
                                path: pg.rel.clone(),
                                title: if hidden { pg.name() } else { pg.title.clone() },
                                folder: pg.folder().to_string(),
                                tags: if hidden { vec![] } else { pg.tags.clone() },
                                mtime: pg.mtime,
                                links: h.outlink_edges(s, p).len(),
                                backlinks: h.backlink_edges(s, p).len(),
                                hidden,
                            }
                        })
                        .collect();
                    Some(Tree {
                        source: m.id.clone(),
                        name: src.name.clone(),
                        kind: src.kind,
                        project: h.project_label(s),
                        project_root: src.project_root.as_ref().map(|p| p.display().to_string()),
                        own: h.is_own(s, &v),
                        github_style: m.github,
                        home: m.home().map(|i| m.pages[i].rel.clone()),
                        sidebar: m.sidebar().map(|i| m.pages[i].rel.clone()),
                        footer: m.footer().map(|i| m.pages[i].rel.clone()),
                        pages,
                    })
                })
                .collect()
        })
    }

    fn project_path(h: &Hub, s: usize, rel: &str, v: &View) -> Option<String> {
        let src = h.source_of(s)?;
        let root = src.project_root.as_ref()?;
        if !h.is_own(s, v) {
            return None;
        }
        let inner = src.path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
        Some(if inner.is_empty() { rel.to_string() } else { format!("{inner}/{rel}") })
    }

    /// `wiki_page(source, path, project)`.
    pub fn page(&self, source: &str, path: &str, project: Option<&str>) -> Result<PageView> {
        let v = view(project);
        self.with(true, |h| {
            let (s, p) = h.lookup(&PageRef::new(source, path)).ok_or_else(|| Error::NotFound(format!("{source}:{path}")))?;
            let pg = h.page(s, p);
            let src = h.source_of(s).cloned().ok_or_else(|| Error::NotFound(source.into()))?;
            let acc = h.access(s, p, &v);
            let rows = |edges: &[usize], from: bool| -> Vec<LinkRow> {
                edges
                    .iter()
                    .map(|&e| &h.edges[e])
                    .filter(|e| if from { e.from != (s, p) } else { e.to != (s, p) })
                    .filter_map(|e| {
                        let (ts, tp) = if from { e.from } else { e.to };
                        if !h.access(ts, tp, &v).visible() {
                            return None;
                        }
                        let other = h.page(ts, tp);
                        let lp = if from { other } else { pg };
                        let l = &lp.links[e.link];
                        Some(LinkRow { source: h.md[ts].id.clone(), path: other.rel.clone(), title: other.title.clone(), line: l.line + 1, context: lp.text.lines().nth(l.line).unwrap_or("").trim().to_string() })
                    })
                    .collect()
            };
            let hidden = match &acc {
                Access::Hidden(r) => Some(r.clone()),
                _ => None,
            };
            let side = h.md[s].sidebar().filter(|&i| h.access(s, i, &v).visible()).map(|i| h.md[s].pages[i].text.clone());
            let foot = h.md[s].footer().filter(|&i| h.access(s, i, &v).visible()).map(|i| h.md[s].pages[i].text.clone());
            Ok(PageView {
                page: PageRef::new(source, &pg.rel),
                title: if hidden.is_some() { pg.name() } else { pg.title.clone() },
                text: hidden.is_none().then(|| pg.text.clone()),
                hidden_reason: hidden.clone(),
                own: h.is_own(s, &v),
                project_path: Self::project_path(h, s, &pg.rel, &v),
                abs_path: h.md[s].root.join(&pg.rel).display().to_string(),
                project: h.project_label(s),
                project_root: src.project_root.as_ref().map(|p| p.display().to_string()),
                source_name: src.name.clone(),
                tags: if hidden.is_some() { vec![] } else { pg.tags.clone() },
                headings: if hidden.is_some() { vec![] } else { pg.headings.clone() },
                backlinks: if hidden.is_some() { vec![] } else { rows(h.backlink_edges(s, p), true) },
                outlinks: if hidden.is_some() { vec![] } else { rows(h.outlink_edges(s, p), false) },
                sidebar: side,
                footer: foot,
                mtime: pg.mtime,
                writable: src.kind != SourceKind::Zim && (src.allow_writes || h.is_own(s, &v)),
            })
            .map(|mut x: PageView| {
                if hidden.is_some() {
                    x.sidebar = None;
                }
                x
            })
        })
    }

    /// `wiki_resolve_link(source, path, target, wiki, project)`: where a link clicked in a page goes.
    /// `target` is the `mn-wiki:` target (wiki) or the raw href (Markdown).
    pub fn resolve_link(&self, source: &str, path: &str, target: &str, wiki: bool, project: Option<&str>) -> Result<Resolved> {
        let v = view(project);
        self.with(true, |h| {
            let (s, p) = h.lookup(&PageRef::new(source, path)).ok_or_else(|| Error::NotFound(format!("{source}:{path}")))?;
            let text = if wiki { format!("[[{target}]]") } else { format!("[x]({target})") };
            let github = h.md[s].github;
            let parsed: Vec<Link> = crate::links::parse(&text, github && wiki && target.contains('|'));
            let mut link = parsed.into_iter().next().ok_or_else(|| Error::Invalid(format!("not a link: {target}")))?;
            if !wiki {
                link.kind = LinkKind::Markdown;
            }
            Ok(match h.resolve(s, p, &link) {
                Target::Page(ts, tp) => Resolved::Page { page: h.page_ref(ts, tp), project_path: Self::project_path(h, ts, &h.page(ts, tp).rel, &v), heading: link.heading.clone() },
                Target::Zim { source, path } => Resolved::Zim { source, path },
                Target::Asset { source: a, rel } => Resolved::Asset { abs_path: h.md[a].root.join(&rel).display().to_string(), project_path: Self::project_path(h, a, &rel, &v) },
                Target::OutsideFile(pb) => {
                    let pp = h.source_of(s).and_then(|src| src.project_root.as_ref()).filter(|_| h.is_own(s, &v)).and_then(|root| pb.canonicalize().ok().and_then(|c| c.strip_prefix(root).ok().map(|x| x.to_string_lossy().replace('\\', "/"))));
                    Resolved::Asset { abs_path: pb.display().to_string(), project_path: pp }
                }
                Target::Missing { source: ms, name } => Resolved::Missing { source: ms.map(|i| h.md[i].id.clone()), suggested_title: index::title_for_target(&name), name },
            })
        })
    }

    // ------------------------------------------------------------ search, context

    pub fn search(&self, query: &str, scope: Scope, project: Option<&str>, limit: usize) -> Vec<Hit> {
        let scope = if scope == Scope::Default { Scope::all() } else { scope };
        self.with(true, |h| search::search(h, &view(project), query, &scope, limit.clamp(1, 200)))
    }

    /// `wiki_related`: "Related across projects" for an open page or note.
    pub fn related(&self, page: Option<PageRef>, title: &str, text: &str, project: Option<&str>, budget: usize) -> Vec<Snippet> {
        self.with(true, |h| search::related(h, &view(project), page.as_ref(), title, text, budget.clamp(100, 8000)))
    }

    /// For the lead's context engine (and the transparency view): what the AI would get.
    pub fn cross_context(&self, query: &str, project: Option<&str>, budget_tokens: usize, allow: &[String], cloud: bool) -> Vec<Snippet> {
        self.with(true, |h| search::cross_context(h, query, &View::ai(project.map(Path::new), cloud), budget_tokens, allow))
    }

    pub fn checks(&self, source: Option<&str>, project: Option<&str>) -> Checks {
        let v = view(project);
        self.with(true, |h| Checks { broken: checks::broken_links(h, &v, source), orphans: checks::orphans(h, &v, source), duplicates: checks::duplicates(h, &v, source) })
    }

    pub fn graph(&self, filter: GraphFilter, project: Option<&str>) -> Graph {
        self.with(true, |h| graph::graph(h, &view(project), &filter))
    }

    // ------------------------------------------------------------ editing

    pub fn templates(&self, project: Option<&str>) -> Vec<TemplateInfo> {
        index::templates(project.map(Path::new))
    }

    pub fn create_page(&self, source: &str, title: &str, template: Option<&str>, folder: Option<&str>, dry_run: bool) -> Result<Created> {
        let c = self.with(true, |h| index::create_page(h, source, title, template, folder, dry_run))?;
        if !dry_run {
            self.touched();
        }
        Ok(c)
    }

    pub fn rename_preview(&self, req: &RenameRequest) -> Result<Plan> {
        self.with(false, |h| {
            h.refresh();
            rename::plan_rename(h, req)
        })
    }
    pub fn rename_apply(&self, req: &RenameRequest, fingerprint: &str) -> Result<Applied> {
        let r = self.with(false, |h| {
            h.refresh();
            let plan = rename::plan_rename(h, req)?;
            rename::apply(&plan, fingerprint)
        });
        self.touched();
        r
    }
    pub fn promote_preview(&self, req: &PromoteRequest) -> Result<Plan> {
        self.with(false, |h| {
            h.refresh();
            rename::plan_promote(h, req)
        })
    }
    pub fn promote_apply(&self, req: &PromoteRequest, fingerprint: &str) -> Result<Applied> {
        let r = self.with(false, |h| {
            h.refresh();
            let plan = rename::plan_promote(h, req)?;
            rename::apply(&plan, fingerprint)
        });
        self.touched();
        r
    }

    /// `wiki_index_page`: generate an index page; `write` saves it at `path` (default per kind).
    pub fn index_page(&self, source: &str, kind: IndexKind, path: Option<&str>, write: bool) -> Result<Generated> {
        let path = crate::util::safe_rel(path.unwrap_or(kind.default_path())).ok_or_else(|| Error::Invalid("bad path".into()))?;
        let (text, abs) = self.with(true, |h| -> Result<(String, PathBuf)> {
            let t = index::generate(h, source, kind, &path, 30)?;
            let s = h.md_index(source).ok_or_else(|| Error::NotFound(source.into()))?;
            Ok((t, h.md[s].root.join(&path)))
        })?;
        if write {
            atomic_write(&abs, text.as_bytes())?;
            self.touched();
        }
        Ok(Generated { path, text, written: write })
    }

    /// `wiki_insert_toc`: add or refresh `## Contents`; `write` saves the page.
    pub fn insert_toc(&self, source: &str, path: &str, write: bool) -> Result<Generated> {
        let (old, abs) = self.with(true, |h| -> Result<(String, PathBuf)> {
            let (s, p) = h.lookup(&PageRef::new(source, path)).ok_or_else(|| Error::NotFound(format!("{source}:{path}")))?;
            Ok((h.page(s, p).text.clone(), h.md[s].root.join(&h.page(s, p).rel)))
        })?;
        let text = index::insert_toc(&old);
        let changed = text != old;
        if write && changed {
            let disk = std::fs::read_to_string(&abs)?;
            if disk != old {
                return Err(Error::Conflict(path.into()));
            }
            atomic_write(&abs, text.as_bytes())?;
            self.touched();
        }
        Ok(Generated { path: path.into(), text, written: write && changed })
    }

    pub fn export_site(&self, source: &str, out_dir: &str, project: Option<&str>) -> Result<ExportReport> {
        self.with(true, |h| export::export_site(h, source, Path::new(out_dir), &view(project)))
    }

    // ------------------------------------------------------------ GitHub wiki sync

    fn source_dir(&self, source: &str) -> Result<PathBuf> {
        self.with(false, |h| h.source(source).filter(|s| s.kind != SourceKind::Zim).map(|s| s.path.clone())).ok_or_else(|| Error::NotFound(format!("source {source}")))
    }
    pub fn git_status(&self, source: &str) -> Result<GitWikiStatus> {
        Ok(gitsync::status(&self.source_dir(source)?))
    }
    /// Connect a new folder to `<repo>.wiki.git` and register it as a vault.
    pub fn git_connect(&self, dir: &str, url: &str, name: Option<String>, ssh_key: Option<&str>) -> Result<Source> {
        gitsync::connect(Path::new(dir), url, ssh_key)?;
        self.add_source(NewSource { kind: Some(SourceKind::Vault), path: dir.into(), name, ..Default::default() })
    }
    pub fn git_pull(&self, source: &str, ssh_key: Option<&str>) -> Result<String> {
        let out = gitsync::pull(&self.source_dir(source)?, ssh_key)?;
        self.touched();
        Ok(out)
    }
    pub fn git_push(&self, source: &str, message: &str, ssh_key: Option<&str>) -> Result<String> {
        gitsync::push(&self.source_dir(source)?, message, ssh_key)
    }

    // ------------------------------------------------------------ ZIM viewer

    fn with_zim<T>(&self, source: &str, f: impl FnOnce(&crate::zim::Archive) -> Result<T>) -> Result<T> {
        let a = self.with(false, |h| h.zim(source).cloned()).ok_or_else(|| Error::NotFound(format!("ZIM source {source}")))?;
        f(&a)
    }

    pub fn zim_info(&self, source: &str) -> Result<Info> {
        self.with_zim(source, |a| Ok(a.info()))
    }

    pub fn zim_search(&self, source: &str, query: &str, limit: usize) -> Result<Vec<TitleHit>> {
        self.with_zim(source, |a| Ok(a.search_titles(query, limit.clamp(1, 200))))
    }

    /// `zim_article(source, path)`: sanitized HTML; `path` may be a title. Empty path → main page.
    pub fn zim_article(&self, source: &str, path: &str) -> Result<ZimArticle> {
        let src = source.to_string();
        self.with_zim(source, |a| {
            let d = if path.trim().is_empty() {
                a.main_page().ok_or_else(|| Error::NotFound("this archive has no main page".into()))?
            } else {
                a.find_path(path)?.or_else(|| a.find_title(path)).ok_or_else(|| Error::NotFound(path.into()))?
            };
            let item = a.item(d)?;
            if !item.mime.starts_with("text/html") {
                let body = if item.mime.starts_with("text/") { format!("<pre>{}</pre>", html_escape(&String::from_utf8_lossy(&item.data))) } else { format!("<p>{} ({} bytes)</p>", html_escape(&item.mime), item.data.len()) };
                return Ok(ZimArticle { source: src.clone(), path: item.path, title: item.title, html: body, redirected_from: item.redirected_from, internal_links: 0, images: 0, images_inlined: 0 });
            }
            let base = item.path.clone();
            let html = String::from_utf8_lossy(&item.data).into_owned();
            let mut budget = MAX_IMAGES_TOTAL;
            let s = sanitize(
                &html,
                &mut |href: &str| {
                    let l = href.to_ascii_lowercase();
                    if l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:") {
                        LinkOut::External(href.to_string())
                    } else if let Some(f) = href.strip_prefix('#') {
                        LinkOut::Anchor(f.to_string())
                    } else {
                        match a.resolve_href(&base, href) {
                            Some(p) => LinkOut::Internal(p),
                            None => LinkOut::Drop,
                        }
                    }
                },
                &mut |src_attr: &str| {
                    let p = a.resolve_href(&base, src_attr)?;
                    let it = a.get(&p).ok()?;
                    if !it.mime.starts_with("image/") || it.mime.contains("svg") || it.data.len() > MAX_IMAGE || it.data.len() > budget {
                        return None;
                    }
                    budget -= it.data.len();
                    Some(format!("data:{};base64,{}", it.mime, base64(&it.data)))
                },
            );
            let title = if item.title.is_empty() { s.title.clone() } else { item.title.clone() };
            Ok(ZimArticle { source: src.clone(), path: item.path, title, html: s.html, redirected_from: item.redirected_from, internal_links: s.internal_links, images: s.images, images_inlined: s.images_inlined })
        })
    }

    /// `zim_markdown(source, path)`: the article as Markdown (through the page reader) for "copy as Markdown" / "save to note".
    pub fn zim_markdown(&self, source: &str, path: &str) -> Result<Generated> {
        let src = source.to_string();
        self.with_zim(source, |a| {
            let d = a.find_path(path)?.or_else(|| a.find_title(path)).ok_or_else(|| Error::NotFound(path.into()))?;
            let item = a.item(d)?;
            let (_, text) = crate::reader::read_html(&String::from_utf8_lossy(&item.data), &format!("zim://{src}/{}", item.path));
            let title = if item.title.is_empty() { item.path.clone() } else { item.title.clone() };
            let body = if text.trim_start().starts_with("# ") { text } else { format!("# {title}\n\n{text}") };
            let md = format!("{body}\n\n---\nSource: offline archive \"{src}\", {}\n", item.path);
            Ok(Generated { path: format!("{}.md", mn_library::notes::file_name(&title)), text: md, written: false })
        })
    }

    // ------------------------------------------------------------ AI tools

    /// `wiki_tool(name, args, project, cloud)`: run an AI tool handler.
    pub fn tool(&self, name: &str, args: &Value, project: Option<&str>, cloud: bool) -> std::result::Result<Value, String> {
        let ctx = ToolCtx { project: project.map(|p| crate::util::canon(Path::new(p))), cloud };
        self.with(true, |h| tools::call(h, &ctx, name, args))
    }
}

/// Folder of a page path (re-exported for the frontend docs).
pub fn folder_of(rel: &str) -> &str {
    dir_of(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::write;
    use crate::zim::writer::{build, Entry, Options};

    #[test]
    fn service_end_to_end() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("appdata");
        let proj = d.path().join("robot");
        write(&proj, &[("docs/wiki/Home.md", "# Home\n[[Motor]] [[knots:Bowline]] ![shot](../img/s.png)"), ("docs/wiki/Motor.md", "# Motor\n#hw"), ("docs/img/s.png", "PNG")]);
        let zim = d.path().join("knots.zim");
        std::fs::write(&zim, build(vec![Entry::html("Bowline", "Bowline", "<h1>Bowline</h1><p>See <a href=\"Reef\">reef</a> <img src=\"b.png\" alt=\"d\"></p><script>x()</script>"), Entry::html("Reef", "Reef knot", "<p>r</p>"), Entry::file('C', "b.png", "image/png", b"\x89PNG")], &Options { main_page: Some("C/Bowline".into()), ..Default::default() })).unwrap();
        let svc = WikiService::new(&app);
        let added = svc.discover(vec![proj.display().to_string()]).unwrap();
        assert_eq!(added.len(), 1);
        let z = svc.add_source(NewSource { path: zim.clone(), name: Some("knots".into()), ..Default::default() }).unwrap();
        assert_eq!(z.kind, SourceKind::Zim);
        assert!(app.join("wiki/registry.json").exists());
        let p = proj.canonicalize().unwrap().display().to_string();
        let pr = Some(p.as_str());
        let tree = svc.tree(pr);
        assert_eq!(tree.len(), 1);
        assert!(tree[0].own);
        let pv = svc.page(&added[0].id, "Home.md", pr).unwrap();
        assert_eq!(pv.project_path.as_deref(), Some("docs/wiki/Home.md"));
        assert_eq!(pv.outlinks.len(), 1);
        match svc.resolve_link(&added[0].id, "Home.md", "knots:Bowline", true, pr).unwrap() {
            Resolved::Zim { path, .. } => assert_eq!(path, "C/Bowline"),
            x => panic!("{x:?}"),
        }
        match svc.resolve_link(&added[0].id, "Home.md", "../img/s.png", false, pr).unwrap() {
            Resolved::Asset { project_path, .. } => assert_eq!(project_path.as_deref(), Some("docs/img/s.png")),
            x => panic!("{x:?}"),
        }
        match svc.resolve_link(&added[0].id, "Home.md", "New Thing", true, pr).unwrap() {
            Resolved::Missing { suggested_title, .. } => assert_eq!(suggested_title, "New Thing"),
            x => panic!("{x:?}"),
        }
        let art = svc.zim_article("knots", "").unwrap();
        assert_eq!(art.path, "C/Bowline");
        assert!(art.html.contains("data-zim=\"C/Reef\"") && art.html.contains("src=\"data:image/png;base64,") && !art.html.contains("script"));
        let md = svc.zim_markdown("knots", "Bowline").unwrap();
        assert!(md.text.starts_with("# Bowline") && md.text.contains("offline archive"));
        assert_eq!(svc.zim_search("knots", "reef", 5).unwrap()[0].path, "C/Reef");
        let hits = svc.search("motor", Scope::Default, pr, 10);
        assert_eq!(hits[0].path, "Motor.md");
        let sources = svc.sources(pr);
        assert_eq!(sources.len(), 2);
        let tool = svc.tool("wiki_sources", &serde_json::json!({}), pr, false).unwrap();
        assert_eq!(tool["sources"].as_array().unwrap().len(), 2);
        let ctx = svc.cross_context("bowline knot", pr, 1000, &[], false);
        assert!(ctx.iter().any(|s| s.kind == "zim"));
        let toc = svc.insert_toc(&added[0].id, "Home.md", false).unwrap();
        assert!(!toc.written);
        let idx = svc.index_page(&added[0].id, IndexKind::AToZ, None, true).unwrap();
        assert!(idx.written && proj.join("docs/wiki/Index.md").exists());
        // A second service instance reads the same registry.
        let again = WikiService::new(&app);
        assert_eq!(again.sources(pr).len(), 2);
        // A corrupt registry is reported and never overwritten.
        std::fs::write(app.join("wiki/registry.json"), "{oops").unwrap();
        let bad = WikiService::new(&app);
        assert!(bad.load_error.is_some());
        assert!(bad.add_source(NewSource { path: zim, ..Default::default() }).is_err());
        assert_eq!(std::fs::read_to_string(app.join("wiki/registry.json")).unwrap(), "{oops");
    }
}
