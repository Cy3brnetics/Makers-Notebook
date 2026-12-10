//! Health checks: broken links (with suggestions), orphan pages, duplicate
//! titles/names, and a per-source summary for the Sources panel.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::hub::{Hub, PageRef, Target, View};
use crate::links::LinkKind;
use crate::registry::{Privacy, SourceKind};
use crate::util::{name_key, stem};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BrokenLink {
    pub from: PageRef,
    pub line: usize,
    /// The link as written.
    pub text: String,
    pub target: String,
    pub kind: LinkKind,
    pub embed: bool,
    /// Source the missing page would go in.
    pub missing_in: Option<String>,
    /// Closest existing page, for "did you mean".
    pub suggestion: Option<PageRef>,
    pub suggestion_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Orphan {
    pub page: PageRef,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Duplicate {
    pub source: String,
    /// `title` (same H1/title) or `name` (same file name: bare links are ambiguous).
    pub reason: &'static str,
    pub value: String,
    pub pages: Vec<PageRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZimSummary {
    pub title: String,
    pub articles: usize,
    pub fulltext_index: bool,
    pub main_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceHealth {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    pub path: String,
    pub project_root: Option<String>,
    pub enabled: bool,
    pub privacy: Privacy,
    pub allow_writes: bool,
    pub github_style: bool,
    pub pages: usize,
    pub hidden: usize,
    pub broken: usize,
    pub orphans: usize,
    pub duplicates: usize,
    pub skipped: usize,
    pub last_indexed: Option<u64>,
    pub error: Option<String>,
    pub zim: Option<ZimSummary>,
}

fn levenshtein(a: &str, b: &str, cap: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > cap {
        return cap + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            row_min = row_min.min(cur[j]);
        }
        if row_min > cap {
            return cap + 1;
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Closest page name in source `s` to `target`.
pub fn suggest(hub: &Hub, s: usize, target: &str) -> Option<usize> {
    let k = name_key(crate::util::strip_md(target.rsplit('/').next().unwrap_or(target)));
    let cap = (k.chars().count() / 4).max(2);
    hub.md[s]
        .pages
        .iter()
        .enumerate()
        .map(|(i, p)| (levenshtein(&k, &name_key(stem(&p.rel)), cap).min(levenshtein(&k, &name_key(&p.title), cap)), i))
        .filter(|(d, _)| *d <= cap)
        .min()
        .map(|(_, i)| i)
}

fn in_filter(hub: &Hub, s: usize, source: Option<&str>) -> bool {
    source.is_none_or(|id| hub.md[s].id == id)
}

pub fn broken_links(hub: &Hub, view: &View, source: Option<&str>) -> Vec<BrokenLink> {
    let mut out = Vec::new();
    for b in &hub.broken {
        let (s, p) = b.from;
        if !in_filter(hub, s, source) || !hub.access(s, p, view).visible() {
            continue;
        }
        let page = hub.page(s, p);
        let link = &page.links[b.link];
        let (missing_in, target_src) = match hub.resolve(s, p, link) {
            Target::Missing { source: Some(ms), .. } => (Some(hub.md[ms].id.clone()), Some(ms)),
            _ => (None, None),
        };
        let sugg = target_src.and_then(|ms| suggest(hub, ms, &link.target).map(|i| (ms, i)));
        out.push(BrokenLink {
            from: hub.page_ref(s, p),
            line: link.line + 1,
            text: page.text.get(link.start..link.end).unwrap_or("").to_string(),
            target: link.full_target(),
            kind: link.kind,
            embed: link.embed,
            missing_in,
            suggestion: sugg.map(|(ms, i)| hub.page_ref(ms, i)),
            suggestion_title: sugg.map(|(ms, i)| hub.page(ms, i).title.clone()),
        });
    }
    out
}

pub fn orphans(hub: &Hub, view: &View, source: Option<&str>) -> Vec<Orphan> {
    let mut out = Vec::new();
    for (s, m) in hub.md.iter().enumerate() {
        if !in_filter(hub, s, source) {
            continue;
        }
        for p in 0..m.pages.len() {
            if m.is_special(p) || !hub.access(s, p, view).visible() {
                continue;
            }
            let linked = hub.backlink_edges(s, p).iter().any(|&e| hub.edges[e].from != (s, p));
            if !linked {
                out.push(Orphan { page: hub.page_ref(s, p), title: m.pages[p].title.clone() });
            }
        }
    }
    out
}

pub fn duplicates(hub: &Hub, view: &View, source: Option<&str>) -> Vec<Duplicate> {
    let mut out = Vec::new();
    for (s, m) in hub.md.iter().enumerate() {
        if !in_filter(hub, s, source) {
            continue;
        }
        let mut by_title: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, p) in m.pages.iter().enumerate() {
            if !hub.access(s, i, view).visible() || m.is_special(i) {
                continue;
            }
            by_title.entry(p.title.trim().to_lowercase()).or_default().push(i);
            by_name.entry(name_key(stem(&p.rel))).or_default().push(i);
        }
        let mut seen_sets: HashSet<Vec<usize>> = HashSet::new();
        for (reason, map) in [("name", by_name), ("title", by_title)] {
            let mut groups: Vec<(String, Vec<usize>)> = map.into_iter().filter(|(k, v)| v.len() > 1 && !k.is_empty()).collect();
            groups.sort();
            for (_, v) in groups {
                if !seen_sets.insert(v.clone()) {
                    continue;
                }
                out.push(Duplicate { source: m.id.clone(), reason, value: if reason == "title" { m.pages[v[0]].title.clone() } else { m.pages[v[0]].name() }, pages: v.iter().map(|&i| hub.page_ref(s, i)).collect() });
            }
        }
    }
    out
}

/// One row per registered source (enabled or not), for the Sources panel.
pub fn health(hub: &Hub, view: &View) -> Vec<SourceHealth> {
    let broken = broken_links(hub, view, None);
    let orph = orphans(hub, view, None);
    let dups = duplicates(hub, view, None);
    hub.registry
        .sources
        .iter()
        .map(|src| {
            let md = hub.md_index(&src.id);
            let error = hub.errors.iter().find(|(i, _)| i == &src.id).map(|(_, e)| e.clone());
            let zim = hub.zim(&src.id).map(|a| {
                let i = a.info();
                ZimSummary { title: if i.title.is_empty() { src.name.clone() } else { i.title }, articles: i.article_count, fulltext_index: i.has_fulltext_index, main_page: i.main_page }
            });
            let (pages, hidden, skipped, indexed, github) = match md {
                Some(s) => {
                    let m = &hub.md[s];
                    let hidden = (0..m.pages.len()).filter(|&p| !hub.access(s, p, view).visible()).count();
                    (m.pages.len(), hidden, m.skipped.len(), Some(m.indexed_at), m.github)
                }
                None => (zim.as_ref().map(|z| z.articles).unwrap_or(0), 0, 0, None, false),
            };
            SourceHealth {
                id: src.id.clone(),
                name: src.name.clone(),
                kind: src.kind,
                path: src.path.display().to_string(),
                project_root: src.project_root.as_ref().map(|p| p.display().to_string()),
                enabled: src.enabled,
                privacy: src.privacy,
                allow_writes: src.allow_writes,
                github_style: github,
                pages,
                hidden,
                broken: broken.iter().filter(|b| b.from.source == src.id).count(),
                orphans: orph.iter().filter(|o| o.page.source == src.id).count(),
                duplicates: dups.iter().filter(|d| d.source == src.id).count(),
                skipped,
                last_indexed: indexed,
                error,
                zim,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::Registry;

    #[test]
    fn broken_orphans_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        write(&w, &[
            ("Home.md", "# Home\n[[Motor Drivr]] [[Sensors]] [x](Gone.md) ![[missing.png]]\n```\n[[Not A Link]]\n```"),
            ("Sensors.md", "# Sensors\n[[Home]]"),
            ("Motor Driver.md", "# Motor driver"),
            ("Lonely.md", "# Lonely"),
            ("a/Dup.md", "# Same"),
            ("b/Dup.md", "# Same"),
            ("_Sidebar.md", "[[Home]]"),
        ]);
        let mut r = Registry::default();
        r.sources.push(source("w", SourceKind::Vault, &w, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let v = View::human(None);
        let b = broken_links(&h, &v, None);
        let t: Vec<&str> = b.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(t, ["Motor Drivr", "Gone.md", "missing.png"]);
        assert_eq!(b[0].suggestion.as_ref().unwrap().path, "Motor Driver.md");
        assert_eq!(b[0].text, "[[Motor Drivr]]");
        assert_eq!(b[0].line, 2);
        let o: Vec<String> = orphans(&h, &v, None).into_iter().map(|o| o.page.path).collect();
        assert_eq!(o, ["Lonely.md", "Motor Driver.md", "a/Dup.md", "b/Dup.md"]);
        let du = duplicates(&h, &v, None);
        assert_eq!(du.len(), 1, "same pages under name and title are reported once: {du:?}");
        assert_eq!(du[0].reason, "name");
        let hl = health(&h, &v);
        assert_eq!((hl[0].pages, hl[0].broken, hl[0].orphans, hl[0].duplicates), (7, 3, 4, 1));
    }
}
