//! Export one wiki as a static HTML site folder: one page per Markdown file,
//! navigation from `_Sidebar.md` (or the page tree), `_Footer.md`, relative
//! links rewritten to `.html`, attachments copied, no JavaScript.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::hub::{Hub, View};
use crate::mdhtml::{render, LinkReq};
use crate::util::{dir_of, href_encode, html_escape, join_norm, percent_decode, relative, strip_md};
use crate::{Error, Result};

pub const MARKER: &str = ".mn-wiki-site";

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub out_dir: String,
    pub pages: usize,
    pub assets: usize,
    pub missing_links: usize,
    pub index: String,
}

const CSS: &str = r#":root{--bg:#fdfcf9;--fg:#1d1d1f;--dim:#6b6b70;--line:#e3e1dc;--accent:#2f6fde;--code:#f3f1ec;--nav:#f7f5f0}
@media (prefers-color-scheme:dark){:root{--bg:#141518;--fg:#e6e6e9;--dim:#9a9aa2;--line:#2b2d33;--accent:#7aa7ff;--code:#1e2026;--nav:#181a1e}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif}
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}
header{border-bottom:1px solid var(--line);padding:10px 20px;font-weight:600}header a{color:var(--fg)}
.wrap{display:flex;gap:28px;max-width:1180px;margin:0 auto;padding:0 20px}
nav{flex:0 0 240px;padding:18px 0;font-size:14px;position:sticky;top:0;align-self:flex-start;max-height:100vh;overflow:auto}
nav ul{list-style:none;padding-left:12px;margin:4px 0}nav>ul{padding-left:0}nav p{margin:12px 0 4px}
main{flex:1;min-width:0;padding:18px 0 60px}article{max-width:780px}
h1,h2,h3,h4{line-height:1.25}h2{border-bottom:1px solid var(--line);padding-bottom:4px}
code,pre{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:.9em;background:var(--code);border-radius:4px}
code{padding:1px 4px}pre{padding:12px;overflow:auto}pre code{padding:0;background:none}
table{border-collapse:collapse;margin:12px 0}th,td{border:1px solid var(--line);padding:5px 9px}
blockquote{margin:12px 0;padding:4px 14px;border-left:3px solid var(--line);color:var(--dim)}
.callout{border-left-color:var(--accent);background:var(--nav);color:var(--fg)}
img{max-width:100%}.missing{color:#c0392b;border-bottom:1px dashed}
footer{margin-top:40px;padding-top:10px;border-top:1px solid var(--line);color:var(--dim);font-size:14px}
@media (max-width:760px){.wrap{display:block}nav{position:static;max-height:none;border-bottom:1px solid var(--line)}}
"#;

fn html_rel(rel: &str) -> String {
    format!("{}.html", strip_md(rel))
}

/// Export source `source` to `out_dir`. The folder must be new, empty, or a
/// previous export (it carries a marker file); it must not be inside a wiki.
pub fn export_site(hub: &Hub, source: &str, out_dir: &Path, view: &View) -> Result<ExportReport> {
    let s = hub.md_index(source).ok_or_else(|| Error::NotFound(format!("source {source}")))?;
    let m = &hub.md[s];
    let site = hub.source(source).map(|x| x.name.clone()).unwrap_or_else(|| source.to_string());
    if !out_dir.is_absolute() {
        return Err(Error::Invalid("choose a full path for the export folder".into()));
    }
    let out_c = crate::util::canon(out_dir);
    if hub.md.iter().any(|x| out_c.starts_with(&x.root)) {
        return Err(Error::Refused("the export folder must not be inside a wiki".into()));
    }
    if out_dir.exists() {
        let empty = std::fs::read_dir(out_dir).map(|mut r| r.next().is_none()).unwrap_or(false);
        if !empty && !out_dir.join(MARKER).exists() {
            return Err(Error::Refused(format!("{} is not empty and is not a previous wiki export", out_dir.display())));
        }
    }
    std::fs::create_dir_all(out_dir)?;
    let visible: Vec<usize> = (0..m.pages.len()).filter(|&p| hub.access(s, p, view).visible()).collect();
    let visible_set: HashSet<usize> = visible.iter().copied().collect();
    let published: Vec<usize> = visible.iter().copied().filter(|&p| !m.pages[p].rel.rsplit('/').next().unwrap_or("").starts_with('_')).collect();
    let mut assets: BTreeMap<String, PathBuf> = BTreeMap::new(); // out rel -> source file
    let missing: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
    let assets_cell = std::cell::RefCell::new(&mut assets);

    // Resolve a link written in `doc_rel` (whose links are relative to it) for a page emitted at `emit_rel`.
    let resolve = |doc_rel: &str, emit_rel: &str, req: &LinkReq| -> Option<String> {
        let doc_dir = dir_of(doc_rel);
        let emit_dir = dir_of(emit_rel);
        let page_href = |p: usize, heading: Option<&str>| {
            let h = heading.map(|h| format!("#{}", crate::util::slug(h))).unwrap_or_default();
            format!("{}{h}", href_encode(&relative(emit_dir, &html_rel(&m.pages[p].rel))))
        };
        let asset_href = |out_rel: String, src: PathBuf, assets: &mut BTreeMap<String, PathBuf>| {
            let href = href_encode(&relative(emit_dir, &out_rel));
            assets.insert(out_rel, src);
            href
        };
        let r = match req {
            LinkReq::Wiki { target, heading, embed } => {
                if target.is_empty() {
                    return Some(heading.map(|h| format!("#{}", crate::util::slug(h))).unwrap_or_else(|| "#".into()));
                }
                if let Some(p) = m.find(target, doc_dir).filter(|p| visible_set.contains(p)) {
                    if m.pages[p].rel.rsplit('/').next().unwrap_or("").starts_with('_') {
                        None
                    } else {
                        Some(page_href(p, *heading))
                    }
                } else if let Some(a) = m.find_asset(target, doc_dir).filter(|_| *embed || target.contains('.')) {
                    let src = m.root.join(&a);
                    Some(asset_href(a, src, &mut assets_cell.borrow_mut()))
                } else {
                    None
                }
            }
            LinkReq::Md { dest, image } => {
                let raw = percent_decode(dest.split('#').next().unwrap_or(dest));
                let frag = dest.split_once('#').map(|(_, f)| f);
                if raw.is_empty() {
                    return Some(format!("#{}", frag.unwrap_or("")));
                }
                match join_norm(doc_dir, &raw) {
                    Some(rel) => {
                        let as_page = m.page(&rel).or_else(|| m.page(&format!("{rel}.md"))).or_else(|| (!raw.contains('/') && !raw.contains('.')).then(|| m.find(&raw, doc_dir)).flatten());
                        if let Some(p) = as_page.filter(|p| visible_set.contains(p)) {
                            Some(page_href(p, frag))
                        } else if m.root.join(&rel).is_file() && !crate::util::is_md(&rel) {
                            Some(asset_href(rel.clone(), m.root.join(&rel), &mut assets_cell.borrow_mut()))
                        } else {
                            None
                        }
                    }
                    None => {
                        // Outside the wiki (e.g. ../images/x.png): copy into _assets/.
                        let src = m.root.join(doc_dir).join(&raw);
                        let file = src.file_name().map(|f| f.to_string_lossy().into_owned());
                        match (src.is_file() && (*image || !crate::util::is_md(&raw)), file) {
                            (true, Some(f)) => Some(asset_href(format!("_assets/{f}"), src, &mut assets_cell.borrow_mut())),
                            _ => None,
                        }
                    }
                }
            }
        };
        if r.is_none() {
            missing.borrow_mut().insert(format!("{doc_rel}\u{0}{req:?}"));
        }
        r
    };

    let sidebar = m.sidebar().filter(|p| visible_set.contains(p));
    let footer = m.footer().filter(|p| visible_set.contains(p));
    let tree_nav = |emit_rel: &str| -> String {
        let mut by_dir: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for &p in &published {
            by_dir.entry(dir_of(&m.pages[p].rel).to_string()).or_default().push(p);
        }
        let mut out = String::new();
        for (d, mut ps) in by_dir {
            ps.sort_by_key(|&p| m.pages[p].title.to_lowercase());
            if !d.is_empty() {
                out.push_str(&format!("<p><strong>{}</strong></p>", html_escape(&d)));
            }
            out.push_str("<ul>");
            for p in ps {
                out.push_str(&format!("<li><a href=\"{}\">{}</a></li>", href_encode(&relative(dir_of(emit_rel), &html_rel(&m.pages[p].rel))), html_escape(&m.pages[p].title)));
            }
            out.push_str("</ul>");
        }
        out
    };
    let page_html = |title: &str, emit_rel: &str, body: &str| -> String {
        let up = "../".repeat(dir_of(emit_rel).split('/').filter(|x| !x.is_empty()).count());
        let nav = match sidebar {
            Some(sp) => render(&m.pages[sp].text, &|r: &LinkReq| resolve(&m.pages[sp].rel, emit_rel, r)),
            None => tree_nav(emit_rel),
        };
        let foot = footer.map(|fp| render(&m.pages[fp].text, &|r: &LinkReq| resolve(&m.pages[fp].rel, emit_rel, r))).unwrap_or_default();
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"generator\" content=\"Maker's Notebook wiki export\">\n<title>{} · {}</title>\n<link rel=\"stylesheet\" href=\"{up}style.css\">\n</head>\n<body>\n<header><a href=\"{up}index.html\">{}</a></header>\n<div class=\"wrap\">\n<nav>\n{nav}</nav>\n<main>\n<article>\n{body}</article>\n<footer>{foot}</footer>\n</main>\n</div>\n</body>\n</html>\n",
            html_escape(title),
            html_escape(&site),
            html_escape(&site)
        )
    };
    let mut written = 0;
    for &p in &published {
        let pg = &m.pages[p];
        let emit = html_rel(&pg.rel);
        let body = render(&pg.text, &|r: &LinkReq| resolve(&pg.rel, &emit, r));
        let target = out_dir.join(&emit);
        if let Some(d) = target.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&target, page_html(&pg.title, &emit, &body))?;
        written += 1;
    }
    // index.html: the home page, else an A–Z list.
    let index_body = match m.home().filter(|p| visible_set.contains(p)) {
        Some(h) => render(&m.pages[h].text, &|r: &LinkReq| resolve(&m.pages[h].rel, "index.html", r)),
        None => {
            let mut v = published.clone();
            v.sort_by_key(|&p| m.pages[p].title.to_lowercase());
            let items: String = v.iter().map(|&p| format!("<li><a href=\"{}\">{}</a></li>\n", href_encode(&html_rel(&m.pages[p].rel)), html_escape(&m.pages[p].title))).collect();
            format!("<h1>{}</h1>\n<ul>\n{items}</ul>\n", html_escape(&site))
        }
    };
    std::fs::write(out_dir.join("index.html"), page_html(&site, "index.html", &index_body))?;
    std::fs::write(out_dir.join("style.css"), CSS)?;
    std::fs::write(out_dir.join(MARKER), format!("source={source}\n"))?;
    let mut n_assets = 0;
    for (rel, src) in assets.iter() {
        let Some(rel) = crate::util::safe_rel(rel) else { continue };
        let dst = out_dir.join(&rel);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d)?;
        }
        if std::fs::metadata(src).map(|x| x.len() <= 64 * 1024 * 1024).unwrap_or(false) && std::fs::copy(src, &dst).is_ok() {
            n_assets += 1;
        }
    }
    let missing_links = missing.borrow().len();
    Ok(ExportReport { out_dir: out_dir.display().to_string(), pages: written, assets: n_assets, missing_links, index: out_dir.join("index.html").display().to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Privacy, Registry, SourceKind};

    #[test]
    fn exports_with_rewritten_links() {
        let d = tempfile::tempdir().unwrap();
        let proj = d.path().join("proj");
        let w = proj.join("docs/wiki");
        write(&proj, &[("docs/images/shot.png", "PNG")]);
        write(&w, &[
            ("Home.md", "# Welcome\n![shot](../images/shot.png)\n[Start](Getting-Started.md) [[Getting Started#Install|install]] [gone](Nope.md)\n"),
            ("Getting-Started.md", "# Getting started\n## Install\n[Home](Home) [Deep](guides/Deep%20Dive.md) ![[diagram.png]] [doc](files/spec.pdf)\n<script>x</script>\n"),
            ("guides/Deep Dive.md", "# Deep dive\n[back](../Home.md) [[Getting Started]]"),
            ("diagram.png", "PNG"),
            ("files/spec.pdf", "%PDF"),
            ("_Sidebar.md", "**[Home](Home.md)**\n- [Getting started](Getting-Started.md)\n- [Deep](guides/Deep%20Dive.md)\n"),
            ("_Footer.md", "Footer [[Home]]"),
        ]);
        let mut r = Registry::default();
        r.sources.push(source("w", SourceKind::ProjectWiki, &w, Some(&proj), Privacy::Shared, true));
        let h = Hub::new(r);
        let out = d.path().join("site");
        let rep = export_site(&h, "w", &out, &View::human(Some(&proj))).unwrap();
        assert_eq!(rep.pages, 3);
        assert_eq!(rep.missing_links, 1);
        let gs = std::fs::read_to_string(out.join("Getting-Started.html")).unwrap();
        assert!(gs.contains("<a href=\"Home.html\">Home</a>"), "{gs}");
        assert!(gs.contains("<a href=\"guides/Deep%20Dive.html\">Deep</a>"));
        assert!(gs.contains("<img src=\"diagram.png\" alt=\"diagram.png\">"));
        assert!(gs.contains("<a href=\"files/spec.pdf\">doc</a>"));
        assert!(!gs.contains("<script"));
        assert!(gs.contains("<h2 id=\"install\">Install</h2>"));
        let deep = std::fs::read_to_string(out.join("guides/Deep Dive.html")).unwrap();
        assert!(deep.contains("<a href=\"../Home.html\">back</a>") && deep.contains("<a href=\"../Getting-Started.html\">Getting Started</a>"));
        assert!(deep.contains("href=\"../style.css\""), "nested pages link the stylesheet relatively");
        assert!(deep.contains("<li><a href=\"../Getting-Started.html\">Getting started</a></li>"), "sidebar links are relative to each page");
        assert!(deep.contains("Footer <a href=\"../Home.html\">Home</a>"));
        let index = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(index.contains("<img src=\"_assets/shot.png\" alt=\"shot\">"));
        assert!(index.contains("<a href=\"Getting-Started.html#install\">install</a>"));
        assert!(index.contains("<span class=\"missing\">gone</span>"));
        assert!(out.join("_assets/shot.png").exists() && out.join("diagram.png").exists() && out.join("files/spec.pdf").exists());
        assert!(!out.join("_Sidebar.html").exists());
        // Re-export into the same folder works; a foreign non-empty folder is refused.
        export_site(&h, "w", &out, &View::human(Some(&proj))).unwrap();
        let other = d.path().join("other");
        write(&other, &[("keep.txt", "x")]);
        assert!(export_site(&h, "w", &other, &View::human(Some(&proj))).is_err());
        assert!(export_site(&h, "w", &w.join("out"), &View::human(Some(&proj))).is_err(), "not inside a wiki");
    }
}
