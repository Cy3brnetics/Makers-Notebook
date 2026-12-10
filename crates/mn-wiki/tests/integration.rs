//! Integration checks against real data:
//! - this repository's `docs/wiki` (a GitHub-style wiki), read-only;
//! - a real Kiwix ZIM file when `MN_WIKI_ZIM=/path/file.zim` is set.

use std::path::{Path, PathBuf};

use mn_wiki::checks;
use mn_wiki::registry::{NewSource, Registry, SourceKind};
use mn_wiki::search::{self, Scope};
use mn_wiki::tools::{self, ToolCtx};
use mn_wiki::{Hub, PageRef, View};

fn repo_wiki() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/wiki");
    p.join("Home.md").exists().then(|| p.canonicalize().unwrap())
}

#[test]
fn this_repos_docs_wiki() {
    let Some(w) = repo_wiki() else { return };
    let mut r = Registry::default();
    r.add(NewSource { kind: Some(SourceKind::Vault), path: w.clone(), name: Some("docs".into()), ..Default::default() }).unwrap();
    let h = Hub::new(r);
    let m = &h.md[0];
    assert!(m.github, "_Sidebar.md + Home.md → GitHub style");
    assert!(m.pages.len() >= 15);
    assert!(m.home().is_some() && m.sidebar().is_some());
    let v = View::human(None);
    let broken = checks::broken_links(&h, &v, None);
    let orphans = checks::orphans(&h, &v, None);
    println!("{} pages, {} links, {} broken, {} orphans", m.pages.len(), h.edges.len(), broken.len(), orphans.len());
    for b in &broken {
        println!("  broken: {}:{} {}", b.from.path, b.line, b.text);
    }
    // Every page is reachable from the sidebar, so none is an orphan.
    assert!(orphans.is_empty(), "{orphans:?}");
    let home = h.lookup(&PageRef::new("docs", "Home.md")).unwrap();
    assert!(h.outlink_edges(home.0, home.1).len() >= 10);
    let hits = search::search(&h, &v, "serial monitor", &Scope::all(), 5);
    assert!(!hits.is_empty());
    // Export to a temp folder.
    let out = tempfile::tempdir().unwrap();
    let site = out.path().join("site");
    let rep = mn_wiki::export::export_site(&h, "docs", &site, &v).unwrap();
    assert_eq!(rep.pages, m.pages.len() - 1, "all but _Sidebar");
    assert!(site.join("Getting-Started.html").exists());
}

#[test]
fn real_zim_through_tools() {
    let Ok(p) = std::env::var("MN_WIKI_ZIM") else { return };
    let mut r = Registry::default();
    let s = r.add(NewSource { path: PathBuf::from(&p), name: Some("knots".into()), ..Default::default() }).unwrap();
    assert_eq!(s.kind, SourceKind::Zim);
    let mut h = Hub::new(r);
    let ctx = ToolCtx { project: None, cloud: false };
    let t = std::time::Instant::now();
    let hits = tools::call(&mut h, &ctx, "zim_search", &serde_json::json!({"archive": "knots", "query": "reef"})).unwrap();
    println!("zim_search {:?}: {}", t.elapsed(), hits["hits"][0]);
    let out = tools::call(&mut h, &ctx, "zim_article", &serde_json::json!({"archive": "knots", "title": "Reef knot", "mode": "outline"})).unwrap();
    println!("outline:\n{}", out["text"].as_str().unwrap());
    assert!(out["text"].as_str().unwrap().lines().count() > 3);
    let min = tools::call(&mut h, &ctx, "zim_article", &serde_json::json!({"archive": "knots", "title": "Reef knot", "mode": "min", "max_tokens": 300})).unwrap();
    let text = min["text"].as_str().unwrap();
    println!("min ({} chars):\n{}", text.len(), &text[..text.len().min(600)]);
    assert!(text.to_lowercase().contains("knot") && !text.contains("<script"));
    let ctx_snips = search::cross_context(&h, "reef knot", &View::ai(None, false), 1200, &[]);
    assert!(ctx_snips.iter().any(|s| s.kind == "zim"));
    println!("cross_context: {:?}", ctx_snips.iter().map(|s| (&s.title, s.tokens, &s.why)).collect::<Vec<_>>());
}
