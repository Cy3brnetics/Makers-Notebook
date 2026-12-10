//! Search across sources (titles + full text of Markdown, ZIM titles) and
//! the ranked, privacy-filtered context feed (`cross_context`) that both the
//! AI context engine and the "Related across projects" panel use.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::hub::{Access, Hub, PageRef, View};
use crate::page::Page;
use crate::reader::{budget, read_html, tokens};
use crate::registry::{Privacy, SourceKind};
use crate::util::{name_key, terms};

/// Which sources a search covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(untagged)]
pub enum Scope {
    Named(NamedScope),
    Sources(Vec<String>),
    #[default]
    #[serde(skip)]
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NamedScope {
    /// The open project's own sources.
    Project,
    /// Every source the viewer may see.
    All,
}

impl Scope {
    pub fn all() -> Scope {
        Scope::Named(NamedScope::All)
    }
    pub fn project() -> Scope {
        Scope::Named(NamedScope::Project)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    /// `page` or `zim`.
    pub kind: &'static str,
    pub source: String,
    pub source_name: String,
    pub project: Option<String>,
    pub path: String,
    pub title: String,
    pub heading: Option<String>,
    pub line: Option<usize>,
    pub snippet: String,
    pub score: f32,
    /// 0 own project, 1 shared vault, 2 other project, 3 ZIM.
    pub tier: u8,
    pub local_only: bool,
    pub tags: Vec<String>,
}

fn in_scope(hub: &Hub, id: &str, scope: &Scope, view: &View) -> bool {
    match scope {
        Scope::Sources(ids) => ids.iter().any(|x| x == id),
        Scope::Named(NamedScope::Project) => match &view.project {
            Some(p) => hub.source(id).and_then(|s| s.project_root.as_ref()) == Some(p),
            None => true,
        },
        _ => true,
    }
}

/// Score a page against query terms; returns (score, best line).
pub fn score_page(p: &Page, terms: &[String], phrase: &str) -> (f32, Option<usize>) {
    if terms.is_empty() {
        return (0.0, None);
    }
    let title = p.title.to_lowercase();
    let name = p.name().to_lowercase();
    let mut score = 0.0f32;
    let mut matched = 0usize;
    let mut first_line = None;
    for t in terms {
        let mut s = 0.0;
        if title.split(|c: char| !c.is_alphanumeric()).any(|w| w == t) {
            s += 12.0;
        } else if title.contains(t.as_str()) || name.contains(t.as_str()) {
            s += 7.0;
        }
        if p.headings.iter().any(|h| h.text.to_lowercase().contains(t.as_str())) {
            s += 3.0;
        }
        if p.tags.iter().any(|g| g.eq_ignore_ascii_case(t)) {
            s += 4.0;
        }
        let c = p.lower.matches(t.as_str()).take(20).count();
        if c > 0 {
            s += 1.0 + (c as f32).ln_1p() * 1.5;
            if first_line.is_none() {
                if let Some(pos) = p.lower.find(t.as_str()) {
                    first_line = Some(p.lower[..pos].matches('\n').count());
                }
            }
        }
        if s > 0.0 {
            matched += 1;
        }
        score += s;
    }
    if matched == 0 {
        return (0.0, None);
    }
    let frac = matched as f32 / terms.len() as f32;
    score *= frac * frac;
    if phrase.len() > 3 && terms.len() > 1 {
        if title.contains(phrase) {
            score += 10.0;
        } else if p.lower.contains(phrase) {
            score += 4.0;
        }
    }
    (score, first_line)
}

fn snippet_at(p: &Page, line: Option<usize>) -> (String, Option<String>) {
    let Some(l) = line else {
        let first = p.text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("---")).unwrap_or("");
        return (crate::util::clip(first, 200).to_string(), None);
    };
    let text = p.text.lines().nth(l).unwrap_or("").trim();
    let heading = p.headings.iter().rev().find(|h| h.line <= l).map(|h| h.text.clone());
    (crate::util::clip(text, 240).to_string(), heading)
}

fn tier_weight(t: u8) -> f32 {
    match t {
        0 => 1.0,
        1 => 0.8,
        2 => 0.6,
        _ => 0.45,
    }
}

/// Search titles and text of every visible page, and ZIM titles.
pub fn search(hub: &Hub, view: &View, query: &str, scope: &Scope, limit: usize) -> Vec<Hit> {
    let ts = terms(query);
    let phrase = query.trim().to_lowercase();
    let mut hits = Vec::new();
    if ts.is_empty() {
        return hits;
    }
    for (s, m) in hub.md.iter().enumerate() {
        let Some(src) = hub.source(&m.id) else { continue };
        if !in_scope(hub, &m.id, scope, view) || !hub.source_visible(src, view) {
            continue;
        }
        let tier = hub.tier(s, view);
        for (pi, p) in m.pages.iter().enumerate() {
            let acc = hub.access(s, pi, view);
            if !acc.visible() {
                continue;
            }
            let (sc, line) = score_page(p, &ts, &phrase);
            if sc <= 0.0 {
                continue;
            }
            let (snippet, heading) = snippet_at(p, line);
            hits.push(Hit {
                kind: "page",
                source: m.id.clone(),
                source_name: src.name.clone(),
                project: hub.project_label(s),
                path: p.rel.clone(),
                title: p.title.clone(),
                heading,
                line,
                snippet,
                score: sc * tier_weight(tier),
                tier,
                local_only: acc == Access::LocalOnly,
                tags: p.tags.clone(),
            });
        }
    }
    for (id, a) in &hub.zims {
        let Some(src) = hub.source(id) else { continue };
        if !in_scope(hub, id, scope, view) || !hub.source_visible(src, view) {
            continue;
        }
        for h in a.search_titles(query, limit.min(20)) {
            let tl = h.title.to_lowercase();
            let sc = if tl == phrase { 14.0 } else if tl.starts_with(&phrase) { 9.0 } else { 5.0 };
            hits.push(Hit {
                kind: "zim",
                source: id.clone(),
                source_name: src.name.clone(),
                project: None,
                path: h.path,
                title: h.title,
                heading: None,
                line: None,
                snippet: if h.redirect { "redirect".into() } else { String::new() },
                score: sc * tier_weight(3),
                tier: 3,
                local_only: src.privacy == Privacy::LocalOnly,
                tags: vec![],
            });
        }
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.tier.cmp(&b.tier)).then(a.title.cmp(&b.title)));
    hits.truncate(limit);
    hits
}

// ------------------------------------------------------------------ context

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Snippet {
    /// `page` or `zim`.
    pub kind: &'static str,
    pub source: String,
    pub source_name: String,
    pub project: Option<String>,
    pub page: String,
    pub title: String,
    pub heading: Option<String>,
    pub text: String,
    pub tokens: usize,
    /// Why it was picked, for the transparency view.
    pub why: String,
    pub score: f32,
    pub tier: u8,
    /// Must never reach a cloud model.
    pub local_only: bool,
}

/// Sections of a page (split at headings of level <= 3) as (heading, line, text).
fn sections(p: &Page) -> Vec<(Option<String>, usize, String)> {
    let lines: Vec<&str> = p.text.lines().collect();
    let cuts: Vec<&crate::page::Heading> = p.headings.iter().filter(|h| h.level <= 3).collect();
    let mut out = Vec::new();
    let first = cuts.first().map(|h| h.line).unwrap_or(lines.len());
    if first > 0 {
        let pre = lines[..first.min(lines.len())].join("\n");
        if !pre.trim().is_empty() {
            out.push((None, 0, pre));
        }
    }
    for (i, h) in cuts.iter().enumerate() {
        let end = cuts.get(i + 1).map(|n| n.line).unwrap_or(lines.len()).min(lines.len());
        if h.line < end {
            out.push((Some(h.text.clone()), h.line, lines[h.line..end].join("\n")));
        }
    }
    out
}

fn why_terms(text: &str, title: &str, ts: &[String]) -> String {
    let tl = title.to_lowercase();
    let lower = text.to_lowercase();
    let mut parts = Vec::new();
    for t in ts.iter().take(4) {
        if tl.contains(t.as_str()) {
            parts.push(format!("title has \"{t}\""));
        } else {
            let c = lower.matches(t.as_str()).count();
            if c > 0 {
                parts.push(format!("{c}× \"{t}\""));
            }
        }
    }
    parts.join(", ")
}

/// Ranked context for a query: the current project first, then pinned and
/// shared pages, then other projects, then ZIM articles, within `budget_tokens`.
///
/// Privacy (hard rules): `ProjectOnly` sources only feed their own project;
/// pages each project's policy refuses (deny globs, `#encrypted`) never
/// appear; local-only pages and `LocalOnly` sources are flagged
/// `local_only` (and dropped entirely when `view.cloud`). `allow`, when not
/// empty, limits the sources considered.
pub fn cross_context(hub: &Hub, query: &str, view: &View, budget_tokens: usize, allow: &[String]) -> Vec<Snippet> {
    let ts = terms(query);
    if ts.is_empty() || budget_tokens == 0 {
        return vec![];
    }
    let phrase = query.trim().to_lowercase();
    let pinned: HashSet<(String, String)> = match &view.project {
        Some(p) => hub.registry.includes.iter().filter(|i| &i.project_root == p).map(|i| (i.source.clone(), i.page.clone())).collect(),
        None => HashSet::new(),
    };
    let mut cands: Vec<Snippet> = Vec::new();
    for (s, m) in hub.md.iter().enumerate() {
        let Some(src) = hub.source(&m.id) else { continue };
        if !allow.is_empty() && !allow.contains(&m.id) {
            continue;
        }
        if !hub.source_visible(src, view) {
            continue;
        }
        let tier = hub.tier(s, view);
        for (pi, p) in m.pages.iter().enumerate() {
            let acc = hub.access(s, pi, view);
            if !acc.visible() {
                continue;
            }
            let (page_score, _) = score_page(p, &ts, &phrase);
            let is_pinned = pinned.contains(&(m.id.clone(), p.rel.clone()));
            if page_score <= 0.0 && !is_pinned {
                continue;
            }
            // Best section of the page.
            let mut best: Option<(f32, Option<String>, String)> = None;
            for (h, _, text) in sections(p) {
                let lower = text.to_lowercase();
                let mut sc = 0.0;
                for t in &ts {
                    let c = lower.matches(t.as_str()).take(20).count() as f32;
                    sc += c.ln_1p();
                    if h.as_ref().is_some_and(|h| h.to_lowercase().contains(t.as_str())) {
                        sc += 2.0;
                    }
                }
                if best.as_ref().is_none_or(|b| sc > b.0) {
                    best = Some((sc, h, text));
                }
            }
            let Some((sec_score, heading, text)) = best else { continue };
            let mut score = (page_score + sec_score) * tier_weight(tier);
            let mut why = vec![match tier {
                0 => "current project".to_string(),
                1 => format!("shared wiki \"{}\"", src.name),
                _ => format!("project \"{}\"", hub.project_label(s).unwrap_or_else(|| src.name.clone())),
            }];
            if is_pinned {
                score += 8.0;
                why.insert(0, "pinned to this project".into());
            }
            let w = why_terms(&text, &p.title, &ts);
            if !w.is_empty() {
                why.push(w);
            }
            cands.push(Snippet {
                kind: "page",
                source: m.id.clone(),
                source_name: src.name.clone(),
                project: hub.project_label(s),
                page: p.rel.clone(),
                title: p.title.clone(),
                heading,
                text,
                tokens: 0,
                why: why.join(" · "),
                score,
                tier: if is_pinned { 0 } else { tier },
                local_only: acc == Access::LocalOnly,
            });
        }
    }
    // ZIM articles: a few best title matches, lead text through the reader.
    let mut zim_hits = Vec::new();
    for (id, a) in &hub.zims {
        let Some(src) = hub.source(id) else { continue };
        if (!allow.is_empty() && !allow.contains(id)) || !hub.source_visible(src, view) {
            continue;
        }
        let local = src.privacy == Privacy::LocalOnly;
        let mut seen = HashSet::new();
        for q in std::iter::once(query.trim().to_string()).chain(ts.iter().cloned()) {
            for h in a.search_titles(&q, 3) {
                if seen.insert(h.path.clone()) {
                    let tl = h.title.to_lowercase();
                    let sc: f32 = if tl == phrase { 10.0 } else if ts.iter().all(|t| tl.contains(t.as_str())) { 6.0 } else { 2.5 };
                    zim_hits.push((sc, id.clone(), src.name.clone(), local, a.clone(), h));
                }
            }
        }
    }
    zim_hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen_articles = HashSet::new();
    let mut taken = 0;
    for (sc, id, name, local, a, h) in zim_hits {
        if taken >= 3 {
            break;
        }
        let Ok(item) = a.get(&h.path) else { continue };
        // Redirects to the same article count once.
        if !seen_articles.insert((id.clone(), item.path.clone())) {
            continue;
        }
        taken += 1;
        if !item.mime.starts_with("text/html") {
            continue;
        }
        let (_, text) = read_html(&String::from_utf8_lossy(&item.data), &format!("zim://{id}/{}", item.path));
        let mut s = cands_zim_section(&text, &ts);
        if s.trim().is_empty() {
            s = text.clone();
        }
        cands.push(Snippet {
            kind: "zim",
            source: id,
            source_name: name.clone(),
            project: None,
            page: item.path.clone(),
            title: item.title.clone(),
            heading: None,
            text: s,
            tokens: 0,
            why: format!("offline archive \"{name}\" · title match \"{}\"", h.title),
            score: sc * tier_weight(3),
            tier: 3,
            local_only: local,
        });
    }
    cands.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.tier.cmp(&b.tier)));
    // Fill the budget.
    let per = (budget_tokens / 3).clamp(120, 900);
    let mut left = budget_tokens;
    let mut out = Vec::new();
    for mut c in cands {
        if left < 40 {
            break;
        }
        let header = tokens(&c.title) + 8;
        c.text = budget(c.text.trim(), per.min(left.saturating_sub(header)));
        c.tokens = tokens(&c.text) + header;
        if c.tokens > left {
            continue;
        }
        left -= c.tokens;
        out.push(c);
    }
    out
}

/// The paragraph(s) of an article that mention the terms, else its lead.
fn cands_zim_section(text: &str, ts: &[String]) -> String {
    let paras: Vec<&str> = text.split("\n\n").filter(|p| !p.trim().is_empty()).collect();
    let lead: Vec<&str> = paras.iter().copied().filter(|p| !p.starts_with('#')).take(2).collect();
    let hit: Vec<&str> = paras.iter().copied().filter(|p| !p.starts_with('#') && ts.iter().any(|t| p.to_lowercase().contains(t.as_str()))).take(2).collect();
    let mut v = lead;
    for h in hit {
        if !v.contains(&h) {
            v.push(h);
        }
    }
    v.join("\n\n")
}

/// "Related across projects" for an open page: its links and backlinks in
/// other sources first, then `cross_context` on its title and key words.
pub fn related(hub: &Hub, view: &View, page: Option<&PageRef>, title: &str, text: &str, budget_tokens: usize) -> Vec<Snippet> {
    let mut out: Vec<Snippet> = Vec::new();
    let me = page.and_then(|r| hub.lookup(r));
    let mut seen: HashSet<(String, String)> = HashSet::new();
    if let Some(r) = page {
        seen.insert((r.source.clone(), r.path.clone()));
    }
    if let Some((s, p)) = me {
        let mut push = |ts: usize, tp: usize, why: &str| {
            let r = hub.page_ref(ts, tp);
            if !seen.insert((r.source.clone(), r.path.clone())) {
                return;
            }
            let acc = hub.access(ts, tp, view);
            if !acc.visible() {
                return;
            }
            let pg = hub.page(ts, tp);
            let src = hub.source_of(ts);
            let t = budget(crate::reader::shape(&pg.text, crate::reader::Mode::Min, None, 120).unwrap_or_default().trim(), 120);
            out.push(Snippet {
                kind: "page",
                source: r.source.clone(),
                source_name: src.map(|x| x.name.clone()).unwrap_or_default(),
                project: hub.project_label(ts),
                page: r.path,
                title: pg.title.clone(),
                heading: None,
                tokens: tokens(&t),
                text: t,
                why: why.to_string(),
                score: 100.0,
                tier: hub.tier(ts, view),
                local_only: acc == Access::LocalOnly,
            });
        };
        for &e in hub.outlink_edges(s, p) {
            let (ts, tp) = hub.edges[e].to;
            if ts != s {
                push(ts, tp, "linked from this page (other source)");
            }
        }
        for &e in hub.backlink_edges(s, p) {
            let (ts, tp) = hub.edges[e].from;
            if ts != s {
                push(ts, tp, "links to this page (other source)");
            }
        }
    }
    // Key words: title plus the most frequent non-trivial words.
    let mut freq: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for w in crate::util::words(text) {
        if w.len() > 3 && !crate::util::STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()) {
            *freq.entry(w).or_default() += 1;
        }
    }
    let mut top: Vec<(String, usize)> = freq.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let q = std::iter::once(title.to_string()).chain(top.into_iter().take(6).map(|x| x.0)).collect::<Vec<_>>().join(" ");
    let used: usize = out.iter().map(|s| s.tokens).sum();
    for c in cross_context(hub, &q, view, budget_tokens.saturating_sub(used).max(200), &[]) {
        if seen.insert((c.source.clone(), c.page.clone())) && !(c.kind == "page" && name_key(&c.title) == name_key(title) && c.tier == 0 && page.is_some_and(|r| r.source == c.source)) {
            out.push(c);
        }
    }
    let _ = SourceKind::Vault;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Registry, SourceKind};

    fn setup() -> (tempfile::TempDir, Hub, std::path::PathBuf, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("alpha");
        let b = d.path().join("beta");
        let c = d.path().join("gamma");
        let v = d.path().join("vault");
        write(&a, &[("wiki/Motor Driver.md", "# Motor driver\nThe DRV8833 motor driver wiring.\n## Wiring\nmotor pins to AIN1\n"), ("wiki/secret/Keys.md", "# Motor keys\nmotor secret"), (".maker/config.json", r#"{"schema_version":1,"project_name":"alpha","ai":{"context_boundary":{"blacklist":["wiki/secret/"]}}}"#)]);
        write(&b, &[("wiki/Beta Motor.md", "# Beta motor\nmotor driver notes from beta, private\n")]);
        write(&c, &[("wiki/Gamma Motor.md", "# Gamma motor\nmotor driver tuning\n"), ("wiki/Local.md", "# Local motor\nmotor driver local only"), (".maker/config.json", r#"{"schema_version":1,"project_name":"gamma","ai":{"context_boundary":{"local_only":["wiki/Local.md"]}}}"#)]);
        write(&v, &[("Motors.md", "# Motors\nGeneral motor driver guide\n"), ("Unrelated.md", "# Cooking\nsoup")]);
        let mut r = Registry::default();
        r.sources.push(source("alpha", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::ProjectOnly, true));
        r.sources.push(source("beta", SourceKind::ProjectWiki, &b.join("wiki"), Some(&b), Privacy::ProjectOnly, true));
        r.sources.push(source("gamma", SourceKind::ProjectWiki, &c.join("wiki"), Some(&c), Privacy::Shared, true));
        r.sources.push(source("vault", SourceKind::Vault, &v, None, Privacy::Shared, true));
        let h = Hub::new(r);
        (d, h, a, b)
    }

    #[test]
    fn search_ranks_and_scopes() {
        let (_d, h, a, _) = setup();
        let view = View::human(Some(&a));
        let hits = search(&h, &view, "motor driver", &Scope::all(), 20);
        assert_eq!(hits[0].path, "Motor Driver.md", "own project first");
        assert!(hits.iter().any(|x| x.source == "beta"), "a human sees other projects' wikis");
        let own = search(&h, &view, "motor", &Scope::project(), 20);
        assert!(own.iter().all(|x| x.source == "alpha"));
        let only = search(&h, &view, "motor", &Scope::Sources(vec!["vault".into()]), 20);
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].heading.as_deref(), Some("Motors"));
        let s: Scope = serde_json::from_str("\"all\"").unwrap();
        assert_eq!(s, Scope::all());
        let s: Scope = serde_json::from_str("[\"a\",\"b\"]").unwrap();
        assert_eq!(s, Scope::Sources(vec!["a".into(), "b".into()]));
    }

    #[test]
    fn cross_context_privacy_and_order() {
        let (_d, h, a, b) = setup();
        let ctx = cross_context(&h, "motor driver", &View::ai(Some(&a), false), 4000, &[]);
        let ids: Vec<String> = ctx.iter().map(|s| format!("{}:{}", s.source, s.page)).collect();
        assert_eq!(ids[0], "alpha:Motor Driver.md", "current project ranks first: {ids:?}");
        assert!(!ids.iter().any(|x| x.starts_with("beta:")), "ProjectOnly beta never feeds alpha: {ids:?}");
        assert!(!ids.iter().any(|x| x.contains("secret")), "alpha's own policy refuses wiki/secret: {ids:?}");
        let vault_pos = ids.iter().position(|x| x == "vault:Motors.md").unwrap();
        let gamma_pos = ids.iter().position(|x| x == "gamma:Gamma Motor.md").unwrap();
        assert!(vault_pos < gamma_pos, "shared vault before other projects: {ids:?}");
        let local = ctx.iter().find(|s| s.page == "Local.md").expect("gamma's local-only page is included for a local model");
        assert!(local.local_only);
        assert!(ctx.iter().all(|s| !s.why.is_empty() && s.tokens > 0));
        // Cloud model: local-only content dropped entirely.
        let cloud = cross_context(&h, "motor driver", &View::ai(Some(&a), true), 4000, &[]);
        assert!(cloud.iter().all(|s| !s.local_only && s.page != "Local.md"));
        // In beta, beta's own ProjectOnly page appears.
        let in_b = cross_context(&h, "motor driver", &View::ai(Some(&b), false), 4000, &[]);
        assert_eq!(in_b[0].source, "beta");
        assert!(!in_b.iter().any(|s| s.source == "alpha"));
        // Budget is respected; allow-list limits sources.
        let small = cross_context(&h, "motor driver", &View::ai(Some(&a), false), 150, &[]);
        assert!(small.iter().map(|s| s.tokens).sum::<usize>() <= 150);
        let only = cross_context(&h, "motor", &View::ai(Some(&a), false), 4000, &["vault".into()]);
        assert!(only.iter().all(|s| s.source == "vault"));
    }

    #[test]
    fn pinned_pages_and_related() {
        let (_d, mut h, a, _) = setup();
        h.registry.include(&a, "vault", "Unrelated.md").unwrap();
        let ctx = cross_context(&h, "motor", &View::ai(Some(&a), false), 4000, &[]);
        let pinned = ctx.iter().find(|s| s.page == "Unrelated.md").expect("pinned page included even without a match");
        assert!(pinned.why.starts_with("pinned"));
        let r = related(&h, &View::human(Some(&a)), Some(&PageRef::new("alpha", "Motor Driver.md")), "Motor driver", "The DRV8833 motor driver wiring motor pins", 2000);
        assert!(!r.iter().any(|s| s.source == "alpha" && s.page == "Motor Driver.md"), "not itself");
        assert!(r.iter().any(|s| s.source == "vault"));
    }
}
