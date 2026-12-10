//! AI tool handlers. Plain functions over a [`Hub`]; the lead registers them
//! with the MCP tool registry using [`specs`] (name, description, safety
//! class, JSON schema). Every handler sees the hub through an AI [`View`]:
//! `ProjectOnly` sources of other projects are invisible, policy-refused and
//! `#encrypted` pages never come back, local-only content is flagged (and
//! dropped for cloud models).

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::checks;
use crate::hub::{Access, Hub, PageRef, View};
use crate::index;
use crate::reader::{read_html, shape, Mode};
use crate::registry::SourceKind;
use crate::rename::{self, RenameRequest};
use crate::search::{self, Scope};

#[derive(Debug, Clone, serde::Serialize)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// `read_only` or `state_changing` (maps to `mn_mcp::tool::Safety`).
    pub safety: &'static str,
    pub schema: Value,
}

/// Who is calling: the open project, and whether the model is a cloud model.
#[derive(Debug, Clone, Default)]
pub struct ToolCtx {
    pub project: Option<PathBuf>,
    pub cloud: bool,
}

impl ToolCtx {
    fn view(&self) -> View {
        View::ai(self.project.as_deref(), self.cloud)
    }
}

pub fn specs() -> Vec<ToolSpec> {
    let scope = json!({"description": "\"project\" (this project's wikis), \"all\" (every source this project may use), or a list of source ids", "oneOf": [{"type": "string", "enum": ["project", "all"]}, {"type": "array", "items": {"type": "string"}}]});
    let mode = json!({"type": "string", "enum": ["min", "outline", "section", "full"], "description": "min: readable text within the budget; outline: headings; section: one section (give `section`); full: everything (capped)"});
    vec![
        ToolSpec { name: "wiki_sources", description: "List the wikis and offline archives (ZIM) this project can use, with kind, privacy and page counts.", safety: "read_only", schema: json!({"type": "object", "properties": {}}) },
        ToolSpec {
            name: "wiki_search",
            description: "Search wiki pages (titles and full text) and offline ZIM archive titles. Returns ranked hits with source, path and a snippet.",
            safety: "read_only",
            schema: json!({"type": "object", "properties": {"query": {"type": "string"}, "scope": scope, "limit": {"type": "integer", "minimum": 1, "maximum": 50}}, "required": ["query"]}),
        },
        ToolSpec {
            name: "wiki_page",
            description: "Read a wiki page by title or path, as min text, outline or one section.",
            safety: "read_only",
            schema: json!({"type": "object", "properties": {"title": {"type": "string", "description": "Page title, name or path"}, "source": {"type": "string", "description": "Source id (optional)"}, "mode": mode, "section": {"type": "string"}, "max_tokens": {"type": "integer"}}, "required": ["title"]}),
        },
        ToolSpec {
            name: "wiki_backlinks",
            description: "Pages that link to a page (across wikis).",
            safety: "read_only",
            schema: json!({"type": "object", "properties": {"page": {"type": "string"}, "source": {"type": "string"}}, "required": ["page"]}),
        },
        ToolSpec { name: "wiki_broken_links", description: "Links to pages that do not exist, with a suggested page when one is close.", safety: "read_only", schema: json!({"type": "object", "properties": {"source": {"type": "string"}}}) },
        ToolSpec {
            name: "zim_search",
            description: "Search article titles in an offline ZIM archive (Wikipedia, iFixit, Arch wiki …). Title search only.",
            safety: "read_only",
            schema: json!({"type": "object", "properties": {"archive": {"type": "string", "description": "ZIM source id or name"}, "query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["archive", "query"]}),
        },
        ToolSpec {
            name: "zim_article",
            description: "Read an article from an offline ZIM archive as min text, outline or one section.",
            safety: "read_only",
            schema: json!({"type": "object", "properties": {"archive": {"type": "string"}, "title": {"type": "string", "description": "Article title or path (C/Foo)"}, "mode": mode, "section": {"type": "string"}, "max_tokens": {"type": "integer"}}, "required": ["archive", "title"]}),
        },
        ToolSpec {
            name: "wiki_create_page",
            description: "Create a wiki page from a template. dry_run (default true) returns the path and text without writing.",
            safety: "state_changing",
            schema: json!({"type": "object", "properties": {"title": {"type": "string"}, "source": {"type": "string"}, "template": {"type": "string"}, "folder": {"type": "string"}, "dry_run": {"type": "boolean"}}, "required": ["title"]}),
        },
        ToolSpec {
            name: "wiki_rename_page",
            description: "Rename or move a wiki page and rewrite every link to it. dry_run (default true) returns a diff of every file that would change and a fingerprint; apply with dry_run=false and that fingerprint.",
            safety: "state_changing",
            schema: json!({"type": "object", "properties": {"from": {"type": "string"}, "to": {"type": "string", "description": "New path (or name) inside the wiki"}, "source": {"type": "string"}, "to_source": {"type": "string"}, "dry_run": {"type": "boolean"}, "fingerprint": {"type": "string"}}, "required": ["from", "to"]}),
        },
    ]
}

fn arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty())
}

fn need<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    arg(a, k).ok_or_else(|| format!("missing \"{k}\""))
}

/// Dispatch a tool call by name.
pub fn call(hub: &mut Hub, ctx: &ToolCtx, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "wiki_sources" => Ok(wiki_sources(hub, ctx)),
        "wiki_search" => wiki_search(hub, ctx, args),
        "wiki_page" => wiki_page(hub, ctx, args),
        "wiki_backlinks" => wiki_backlinks(hub, ctx, args),
        "wiki_broken_links" => Ok(wiki_broken_links(hub, ctx, args)),
        "zim_search" => zim_search(hub, ctx, args),
        "zim_article" => zim_article(hub, ctx, args),
        "wiki_create_page" => wiki_create_page(hub, ctx, args),
        "wiki_rename_page" => wiki_rename_page(hub, ctx, args),
        _ => Err(format!("unknown tool {name}")),
    }
}

pub fn wiki_sources(hub: &Hub, ctx: &ToolCtx) -> Value {
    let view = ctx.view();
    let rows: Vec<Value> = hub
        .registry
        .sources
        .iter()
        .filter(|src| hub.source_visible(src, &view))
        .map(|src| {
            let pages = hub.md_index(&src.id).map(|i| hub.md[i].pages.len()).or_else(|| hub.zim(&src.id).map(|a| a.article_count())).unwrap_or(0);
            json!({"id": src.id, "name": src.name, "kind": src.kind, "privacy": src.privacy, "own_project": view.project.is_some() && src.project_root == view.project, "pages": pages, "tags": src.tags})
        })
        .collect();
    json!({"sources": rows})
}

/// A page this view may read, by title/name/path, preferring the own project.
fn find_page(hub: &Hub, view: &View, source: Option<&str>, title: &str) -> Result<(usize, usize), String> {
    let mut order: Vec<usize> = (0..hub.md.len()).filter(|&i| source.is_none_or(|id| hub.md[i].id == id)).filter(|&i| hub.source_of(i).is_some_and(|src| hub.source_visible(src, view))).collect();
    order.sort_by_key(|&i| hub.tier(i, view));
    for i in &order {
        let id = hub.md[*i].id.clone();
        if let Some((s, p)) = hub.find(Some(&id), title) {
            return match hub.access(s, p, view) {
                Access::Hidden(r) => Err(format!("refused: {r}")),
                _ => Ok((s, p)),
            };
        }
    }
    Err(format!("no page \"{title}\" in the wikis available here"))
}

pub fn wiki_search(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let q = need(a, "query")?;
    let scope: Scope = a.get("scope").cloned().map(serde_json::from_value).transpose().map_err(|e| format!("bad scope: {e}"))?.unwrap_or_else(Scope::all);
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
    let hits = search::search(hub, &ctx.view(), q, &scope, limit);
    Ok(json!({"query": q, "hits": hits, "note": "ZIM archives are searched by title only"}))
}

pub fn wiki_page(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let view = ctx.view();
    let (s, p) = find_page(hub, &view, arg(a, "source"), need(a, "title")?)?;
    let mode: Mode = a.get("mode").cloned().map(serde_json::from_value).transpose().map_err(|e| format!("bad mode: {e}"))?.unwrap_or_default();
    let max = a.get("max_tokens").and_then(Value::as_u64).unwrap_or(1500).clamp(50, 16000) as usize;
    let page = hub.page(s, p);
    let text = shape(&page.text, mode, arg(a, "section"), max).map_err(|e| e.to_string())?;
    let links: Vec<String> = hub.outlink_edges(s, p).iter().map(|&e| hub.edges[e].to).filter(|&(ts, tp)| hub.access(ts, tp, &view).visible()).map(|(ts, tp)| hub.page_ref(ts, tp).id()).collect();
    Ok(json!({
        "source": hub.md[s].id, "path": page.rel, "title": page.title, "mode": mode, "text": text,
        "tags": page.tags, "links_to": links, "backlinks": hub.backlink_edges(s, p).len(),
        "local_only": hub.access(s, p, &view) == Access::LocalOnly,
    }))
}

pub fn wiki_backlinks(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let view = ctx.view();
    let (s, p) = find_page(hub, &view, arg(a, "source"), need(a, "page")?)?;
    let rows: Vec<Value> = hub
        .backlink_edges(s, p)
        .iter()
        .map(|&e| &hub.edges[e])
        .filter(|e| e.from != (s, p) && hub.access(e.from.0, e.from.1, &view).visible())
        .map(|e| {
            let pg = hub.page(e.from.0, e.from.1);
            let l = &pg.links[e.link];
            json!({"source": hub.md[e.from.0].id, "path": pg.rel, "title": pg.title, "line": l.line + 1, "context": pg.text.lines().nth(l.line).unwrap_or("").trim()})
        })
        .collect();
    Ok(json!({"page": hub.page_ref(s, p), "backlinks": rows}))
}

pub fn wiki_broken_links(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Value {
    let view = ctx.view();
    let src = arg(a, "source");
    let rows: Vec<checks::BrokenLink> = checks::broken_links(hub, &view, src)
        .into_iter()
        .filter(|b| src.is_some() || view.project.is_none() || hub.source(&b.from.source).and_then(|x| x.project_root.as_ref()) == view.project.as_ref())
        .take(200)
        .collect();
    json!({"broken": rows})
}

fn zim_source<'a>(hub: &'a Hub, view: &View, name: &str) -> Result<(String, &'a std::sync::Arc<crate::zim::Archive>), String> {
    let src = hub
        .registry
        .sources
        .iter()
        .filter(|x| x.kind == SourceKind::Zim)
        .find(|x| x.id.eq_ignore_ascii_case(name) || x.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("no ZIM archive \"{name}\""))?;
    if !hub.source_visible(src, view) {
        return Err(format!("refused: \"{}\" is not available here", src.name));
    }
    let a = hub.zim(&src.id).ok_or_else(|| format!("\"{}\" is not open", src.name))?;
    Ok((src.id.clone(), a))
}

pub fn zim_search(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let (id, z) = zim_source(hub, &ctx.view(), need(a, "archive")?)?;
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
    Ok(json!({"archive": id, "hits": z.search_titles(need(a, "query")?, limit), "note": "title search only"}))
}

pub fn zim_article(hub: &Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let view = ctx.view();
    let (id, z) = zim_source(hub, &view, need(a, "archive")?)?;
    let title = need(a, "title")?;
    let d = z.find_title(title).ok_or_else(|| format!("no article \"{title}\""))?;
    let item = z.item(d).map_err(|e| e.to_string())?;
    if !item.mime.starts_with("text/") {
        return Err(format!("{} is {}, not an article", item.path, item.mime));
    }
    let mode: Mode = a.get("mode").cloned().map(serde_json::from_value).transpose().map_err(|e| format!("bad mode: {e}"))?.unwrap_or_default();
    let max = a.get("max_tokens").and_then(Value::as_u64).unwrap_or(1500).clamp(50, 16000) as usize;
    let html = String::from_utf8_lossy(&item.data);
    let (_, text) = if item.mime.starts_with("text/html") { read_html(&html, &format!("zim://{id}/{}", item.path)) } else { (String::new(), html.to_string()) };
    let text = shape(&text, mode, arg(a, "section"), max).map_err(|e| e.to_string())?;
    let local = hub.source(&id).is_some_and(|x| x.privacy == crate::Privacy::LocalOnly);
    Ok(json!({"archive": id, "path": item.path, "title": item.title, "redirected_from": item.redirected_from, "mode": mode, "text": text, "local_only": local}))
}

/// Sources the AI may write to: its own project's wikis, or sources that allow writes.
fn ai_writable(hub: &Hub, view: &View, id: &str) -> bool {
    hub.source(id).is_some_and(|x| x.kind != SourceKind::Zim && (x.allow_writes || (view.project.is_some() && x.project_root == view.project)))
}

fn default_source(hub: &Hub, view: &View) -> Option<String> {
    hub.registry.sources.iter().find(|x| x.kind == SourceKind::ProjectWiki && view.project.is_some() && x.project_root == view.project && x.enabled).map(|x| x.id.clone())
}

pub fn wiki_create_page(hub: &mut Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let view = ctx.view();
    let src = arg(a, "source").map(String::from).or_else(|| default_source(hub, &view)).ok_or("no wiki for this project; pass \"source\"")?;
    if !ai_writable(hub, &view, &src) {
        return Err(format!("refused: writes to \"{src}\" are not allowed"));
    }
    let dry = a.get("dry_run").and_then(Value::as_bool).unwrap_or(true);
    let c = index::create_page(hub, &src, need(a, "title")?, arg(a, "template"), arg(a, "folder"), dry).map_err(|e| e.to_string())?;
    if !dry {
        hub.refresh_source(&src);
    }
    Ok(json!({"page": c.page, "dry_run": dry, "text": c.text}))
}

pub fn wiki_rename_page(hub: &mut Hub, ctx: &ToolCtx, a: &Value) -> Result<Value, String> {
    let view = ctx.view();
    let (s0, p0) = find_page(hub, &view, arg(a, "source"), need(a, "from")?)?;
    let from = hub.page_ref(s0, p0);
    let to_source = arg(a, "to_source").map(String::from).unwrap_or_else(|| from.source.clone());
    for id in [&from.source, &to_source] {
        if !ai_writable(hub, &view, id) {
            return Err(format!("refused: writes to \"{id}\" are not allowed"));
        }
    }
    let mut to = need(a, "to")?.to_string();
    if !to.contains('/') {
        // A bare name keeps the page's folder.
        let dir = crate::util::dir_of(&from.path);
        let name = hub.md[s0].file_name_for(crate::util::strip_md(&to));
        to = if dir.is_empty() { format!("{name}.md") } else { format!("{dir}/{name}.md") };
    }
    let req = RenameRequest { from, to: PageRef::new(&to_source, &to), retitle: true, leave_stub: false };
    let mut plan = rename::plan_rename(hub, &req).map_err(|e| e.to_string())?;
    // The AI may only rewrite files in sources it may write to.
    let (ok, no): (Vec<_>, Vec<_>) = plan.edits.drain(..).partition(|e| ai_writable(hub, &view, &e.source));
    plan.edits = ok;
    plan.blocked.extend(no);
    let dry = a.get("dry_run").and_then(Value::as_bool).unwrap_or(true);
    if dry {
        return Ok(json!({"dry_run": true, "plan": plan}));
    }
    let fp = arg(a, "fingerprint").ok_or("run with dry_run=true first and pass its fingerprint")?;
    // Recompute the fingerprint over the AI-filtered plan.
    if fp != plan.fingerprint {
        return Err("the wiki changed since the dry run (or the fingerprint is wrong); run the dry run again".into());
    }
    let applied = rename::apply(&plan, &plan.fingerprint).map_err(|e| e.to_string())?;
    hub.refresh();
    Ok(json!({"dry_run": false, "applied": applied}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Privacy, Registry};
    use crate::zim::writer::{build, Entry, Options};

    #[test]
    fn tools_respect_privacy_and_work_end_to_end() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        write(&a, &[("wiki/Motor.md", "# Motor\n## Pins\nAIN1, AIN2\n## Power\n5V"), ("wiki/Index.md", "[[Motor]] [[Nope]]"), ("wiki/private/Keys.md", "# Keys"), (".maker/config.json", r#"{"schema_version":1,"project_name":"a","ai":{"context_boundary":{"blacklist":["wiki/private/"]}}}"#)]);
        write(&b, &[("wiki/Secret Plan.md", "# Secret plan\nmotor stuff")]);
        let zim = d.path().join("knots.zim");
        std::fs::write(&zim, build(vec![Entry::html("Bowline", "Bowline", "<h1>Bowline</h1><p>A loop knot.</p><h2>Tying</h2><p>Rabbit.</p>")], &Options::default())).unwrap();
        let mut r = Registry::default();
        r.sources.push(source("a", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::ProjectOnly, false));
        r.sources.push(source("b", SourceKind::ProjectWiki, &b.join("wiki"), Some(&b), Privacy::ProjectOnly, false));
        r.sources.push(source("knots", SourceKind::Zim, &zim, None, Privacy::Shared, false));
        let mut h = Hub::new(r);
        let ctx = ToolCtx { project: Some(crate::util::canon(&a)), cloud: true };
        let srcs = call(&mut h, &ctx, "wiki_sources", &json!({})).unwrap();
        let ids: Vec<&str> = srcs["sources"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["a", "knots"], "beta is ProjectOnly");
        let hits = call(&mut h, &ctx, "wiki_search", &json!({"query": "motor", "scope": "all"})).unwrap();
        assert!(hits["hits"].as_array().unwrap().iter().all(|x| x["source"] != "b"));
        let page = call(&mut h, &ctx, "wiki_page", &json!({"title": "motor", "mode": "section", "section": "Pins"})).unwrap();
        assert_eq!(page["text"], "## Pins\nAIN1, AIN2");
        assert!(call(&mut h, &ctx, "wiki_page", &json!({"title": "Keys"})).unwrap_err().starts_with("refused"));
        assert!(call(&mut h, &ctx, "wiki_page", &json!({"title": "Secret Plan"})).is_err());
        let bl = call(&mut h, &ctx, "wiki_backlinks", &json!({"page": "Motor"})).unwrap();
        assert_eq!(bl["backlinks"][0]["path"], "Index.md");
        let br = call(&mut h, &ctx, "wiki_broken_links", &json!({})).unwrap();
        assert_eq!(br["broken"][0]["target"], "Nope");
        let zs = call(&mut h, &ctx, "zim_search", &json!({"archive": "knots", "query": "bow"})).unwrap();
        assert_eq!(zs["hits"][0]["title"], "Bowline");
        let za = call(&mut h, &ctx, "zim_article", &json!({"archive": "knots", "title": "bowline", "mode": "outline"})).unwrap();
        assert!(za["text"].as_str().unwrap().contains("Tying"), "{za}");
        // Create (dry run, then for real) in the own project's wiki.
        let c = call(&mut h, &ctx, "wiki_create_page", &json!({"title": "Encoder"})).unwrap();
        assert_eq!(c["dry_run"], true);
        assert!(!a.join("wiki/Encoder.md").exists());
        call(&mut h, &ctx, "wiki_create_page", &json!({"title": "Encoder", "dry_run": false})).unwrap();
        assert!(a.join("wiki/Encoder.md").exists());
        assert!(call(&mut h, &ctx, "wiki_create_page", &json!({"title": "X", "source": "b"})).is_err(), "no writes to other projects");
        // Rename: dry run lists the diff; apply needs the fingerprint.
        let dry = call(&mut h, &ctx, "wiki_rename_page", &json!({"from": "Motor", "to": "Motor Driver"})).unwrap();
        let plan = &dry["plan"];
        assert_eq!(plan["edits"][0]["path"], "Index.md");
        assert_eq!(plan["edits"][0]["changes"][0]["after"], "[[Motor Driver]] [[Nope]]");
        assert!(call(&mut h, &ctx, "wiki_rename_page", &json!({"from": "Motor", "to": "Motor Driver", "dry_run": false})).is_err());
        let fp = plan["fingerprint"].as_str().unwrap();
        call(&mut h, &ctx, "wiki_rename_page", &json!({"from": "Motor", "to": "Motor Driver", "dry_run": false, "fingerprint": fp})).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("wiki/Index.md")).unwrap(), "[[Motor Driver]] [[Nope]]");
        assert!(a.join("wiki/Motor-Driver.md").exists() || a.join("wiki/Motor Driver.md").exists());
        assert_eq!(specs().len(), 9);
        assert_eq!(specs().iter().filter(|s| s.safety == "state_changing").count(), 2);
    }
}
