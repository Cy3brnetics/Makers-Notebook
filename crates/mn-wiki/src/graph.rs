//! Graph data for the graph view: pages as nodes, links as edges (layout is
//! done in the frontend).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::hub::{Hub, Target, View};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GraphFilter {
    /// Only these sources (all visible when empty).
    #[serde(default)]
    pub sources: Vec<String>,
    pub tag: Option<String>,
    /// Folder prefix inside a source.
    pub folder: Option<String>,
    /// Add ghost nodes for missing link targets.
    #[serde(default)]
    pub include_missing: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Node {
    /// `source:path` (ghosts: `missing:source:name`).
    pub id: String,
    pub source: String,
    pub path: String,
    pub title: String,
    pub project: Option<String>,
    pub folder: String,
    pub tags: Vec<String>,
    pub degree: usize,
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    /// Pairs of node indices (deduplicated, no self-loops).
    pub edges: Vec<(usize, usize)>,
    pub sources: Vec<(String, String)>,
}

pub fn graph(hub: &Hub, view: &View, f: &GraphFilter) -> Graph {
    let mut g = Graph::default();
    let mut index: HashMap<(usize, usize), usize> = HashMap::new();
    let keep = |s: usize, p: usize| -> bool {
        let m = &hub.md[s];
        let pg = &m.pages[p];
        (f.sources.is_empty() || f.sources.contains(&m.id))
            && hub.access(s, p, view).visible()
            && f.tag.as_ref().is_none_or(|t| pg.tags.iter().any(|x| x.eq_ignore_ascii_case(t.trim_start_matches('#'))))
            && f.folder.as_ref().is_none_or(|d| pg.rel.starts_with(d.trim_end_matches('/')))
    };
    for (s, m) in hub.md.iter().enumerate() {
        let mut any = false;
        for p in 0..m.pages.len() {
            if !keep(s, p) {
                continue;
            }
            any = true;
            let pg = &m.pages[p];
            index.insert((s, p), g.nodes.len());
            g.nodes.push(Node { id: format!("{}:{}", m.id, pg.rel), source: m.id.clone(), path: pg.rel.clone(), title: pg.title.clone(), project: hub.project_label(s), folder: pg.folder().to_string(), tags: pg.tags.clone(), degree: 0, missing: false });
        }
        if any {
            g.sources.push((m.id.clone(), hub.source_of(s).map(|x| x.name.clone()).unwrap_or_default()));
        }
    }
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for e in &hub.edges {
        let (Some(&a), Some(&b)) = (index.get(&e.from), index.get(&e.to)) else { continue };
        if a != b && seen.insert((a.min(b), a.max(b))) {
            g.edges.push((a, b));
        }
    }
    if f.include_missing {
        let mut ghosts: HashMap<String, usize> = HashMap::new();
        for b in &hub.broken {
            let Some(&a) = index.get(&b.from) else { continue };
            let link = &hub.page(b.from.0, b.from.1).links[b.link];
            let (src, name) = match hub.resolve(b.from.0, b.from.1, link) {
                Target::Missing { source, name } => (source.map(|s| hub.md[s].id.clone()).unwrap_or_default(), name),
                _ => continue,
            };
            let id = format!("missing:{src}:{}", name.to_lowercase());
            let gi = *ghosts.entry(id.clone()).or_insert_with(|| {
                g.nodes.push(Node { id, source: src.clone(), path: name.clone(), title: name.clone(), project: None, folder: String::new(), tags: vec![], degree: 0, missing: true });
                g.nodes.len() - 1
            });
            if seen.insert((a.min(gi), a.max(gi))) {
                g.edges.push((a, gi));
            }
        }
    }
    for &(a, b) in &g.edges {
        g.nodes[a].degree += 1;
        g.nodes[b].degree += 1;
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Privacy, Registry, SourceKind};

    #[test]
    fn nodes_edges_filters() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let v = d.path().join("v");
        write(&a, &[("A.md", "# A\n#hw [[B]] [[B]] [[v:C]] [[Ghost]]"), ("B.md", "# B\n[[A]]"), ("x/D.md", "# D\n#hw")]);
        write(&v, &[("C.md", "# C")]);
        let mut r = Registry::default();
        r.sources.push(source("a", SourceKind::Vault, &a, None, Privacy::Shared, true));
        r.sources.push(source("v", SourceKind::Vault, &v, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let g = graph(&h, &View::human(None), &GraphFilter::default());
        assert_eq!(g.nodes.len(), 4);
        assert_eq!(g.edges.len(), 2, "A-B once, A-C across sources");
        assert_eq!(g.nodes.iter().find(|n| n.path == "A.md").unwrap().degree, 2);
        let hw = graph(&h, &View::human(None), &GraphFilter { tag: Some("#hw".into()), ..Default::default() });
        assert_eq!(hw.nodes.len(), 2);
        let only_v = graph(&h, &View::human(None), &GraphFilter { sources: vec!["v".into()], ..Default::default() });
        assert_eq!(only_v.nodes.len(), 1);
        let folder = graph(&h, &View::human(None), &GraphFilter { folder: Some("x/".into()), ..Default::default() });
        assert_eq!(folder.nodes.len(), 1);
        let ghosts = graph(&h, &View::human(None), &GraphFilter { include_missing: true, ..Default::default() });
        assert!(ghosts.nodes.iter().any(|n| n.missing && n.title == "Ghost"));
    }

    #[test]
    fn two_thousand_pages_under_200ms() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        std::fs::create_dir_all(&w).unwrap();
        for i in 0..2000 {
            let links: String = (1..6).map(|k| format!("[[Page {}]] ", (i * 7 + k * 13) % 2000)).collect();
            std::fs::write(w.join(format!("Page {i}.md")), format!("# Page {i}\n#tag{}\n{links}\n[md](Page%20{}.md)\nSome body text about motors and sensors.\n", i % 10, (i + 1) % 2000)).unwrap();
        }
        let mut r = Registry::default();
        r.sources.push(source("w", SourceKind::Vault, &w, None, Privacy::Shared, true));
        let mut h = Hub::new(r);
        assert_eq!(h.md[0].pages.len(), 2000);
        // Link graph rebuild (resolution of 12,000 links) is the hot path.
        let t = std::time::Instant::now();
        h.rebuild();
        let rebuild = t.elapsed();
        assert_eq!(h.edges.len(), 12_000);
        let t = std::time::Instant::now();
        let g = graph(&h, &View::human(None), &GraphFilter::default());
        let gt = t.elapsed();
        // A full refresh re-stats files but reuses parsed pages.
        let t = std::time::Instant::now();
        h.refresh();
        let refresh = t.elapsed();
        println!("rebuild {rebuild:?}, graph {gt:?}, refresh {refresh:?}, {} nodes", g.nodes.len());
        let limit = if cfg!(debug_assertions) { 2000 } else { 200 };
        assert!(rebuild.as_millis() < limit, "rebuild took {rebuild:?}");
        assert!((rebuild + gt).as_millis() < limit, "graph took {:?}", rebuild + gt);
    }
}
