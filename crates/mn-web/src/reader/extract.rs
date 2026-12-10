//! Main-content extraction, readability style: score the containers of
//! paragraph-like text (length, commas, class/id hints, `<main>`/`<article>`),
//! damp by link density, pick the best and merge siblings that score close to
//! it. Deterministic: ties go to the earlier node.

use super::clean::{class_weight, Vis};
use super::dom::{Dom, NodeId};

pub struct Ctx<'a> {
    pub dom: &'a Dom,
    pub vis: &'a [Vis],
    pub boiler: &'a [bool],
    pub text_len: &'a [usize],
    pub link_len: &'a [usize],
}

/// Link text length below each node (links to `#anchors` count 30%).
pub fn link_lengths(dom: &Dom, vis: &[Vis], text_len: &[usize]) -> Vec<usize> {
    let mut out = vec![0usize; dom.nodes.len()];
    for id in (0..dom.nodes.len()).rev() {
        if vis[id] != Vis::Shown {
            continue;
        }
        if dom.is(id, "a") {
            let w = if dom.attr(id, "href").is_some_and(|h| h.starts_with('#')) { 0.3 } else { 1.0 };
            out[id] = (text_len[id] as f64 * w) as usize;
        }
        if let Some(p) = dom.parent(id) {
            let add = out[id];
            out[p] += add;
        }
    }
    out
}

impl Ctx<'_> {
    pub fn link_density(&self, id: NodeId) -> f64 {
        let t = self.text_len[id];
        if t == 0 {
            0.0
        } else {
            (self.link_len[id] as f64 / t as f64).min(1.0)
        }
    }

    fn skipped(&self, id: NodeId) -> bool {
        self.vis[id] != Vis::Shown || self.boiler[id]
    }

    /// Is this node or any ancestor hidden or boilerplate?
    fn excluded(&self, id: NodeId) -> bool {
        self.skipped(id) || self.dom.ancestors(id).any(|a| self.skipped(a))
    }
}

const BLOCKISH: &[&str] = &["p", "div", "section", "article", "main", "table", "ul", "ol", "dl", "pre", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6", "figure", "form", "header", "footer", "aside", "nav", "details"];

fn base_score(dom: &Dom, id: NodeId) -> f64 {
    let tag = dom.tag(id).unwrap_or("");
    let mut s = match tag {
        "div" | "section" => 5.0,
        "article" => 30.0,
        "main" => 20.0,
        "pre" | "td" | "blockquote" => 3.0,
        "address" | "ol" | "ul" | "dl" | "dd" | "dt" | "li" | "form" => -3.0,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "th" => -5.0,
        _ => 0.0,
    };
    if dom.attr(id, "role") == Some("main") {
        s += 20.0;
    }
    if matches!(dom.attr(id, "itemprop"), Some("articleBody" | "text")) {
        s += 25.0;
    }
    s + class_weight(dom, id)
}

/// The main-content roots, in document order. Falls back to `<body>`.
pub fn main_content(c: &Ctx) -> Vec<NodeId> {
    let dom = c.dom;
    let body = dom.body();
    let n = dom.nodes.len();
    let mut score: Vec<Option<f64>> = vec![None; n];
    let mut order: Vec<NodeId> = Vec::new();
    for id in dom.descendants(body) {
        let Some(tag) = dom.tag(id) else { continue };
        let para_like = matches!(tag, "p" | "pre" | "td" | "blockquote" | "dd")
            || (matches!(tag, "div" | "section" | "li") && !dom.element_children(id).any(|k| dom.tag(k).is_some_and(|t| BLOCKISH.contains(&t))));
        if !para_like || c.text_len[id] < 25 || c.excluded(id) {
            continue;
        }
        let text = dom.text_content(id);
        let commas = text.matches([',', '，', '、']).count() as f64;
        let s = 1.0 + commas + (c.text_len[id] as f64 / 100.0).min(3.0);
        for (level, a) in dom.ancestors(id).take(5).enumerate() {
            if dom.tag(a).is_none() || a == 0 {
                break;
            }
            let slot = &mut score[a];
            if slot.is_none() {
                *slot = Some(base_score(dom, a));
                order.push(a);
            }
            let div = match level {
                0 => 1.0,
                1 => 2.0,
                l => l as f64 * 3.0,
            };
            *slot.as_mut().unwrap() += s / div;
            if a == body {
                break;
            }
        }
    }
    let mut best: Option<(NodeId, f64)> = None;
    let mut finals: Vec<(NodeId, f64)> = Vec::new();
    for &id in &order {
        let s = score[id].unwrap_or(0.0) * (1.0 - c.link_density(id));
        finals.push((id, s));
        if best.is_none_or(|(_, b)| s > b) {
            best = Some((id, s));
        }
    }
    let Some((mut top, top_score)) = best else { return vec![body] };
    if top_score <= 0.0 {
        return vec![body];
    }
    // Several near-best candidates under one ancestor: that ancestor holds the article.
    let alts: Vec<NodeId> = finals.iter().filter(|(id, s)| *id != top && *s >= top_score * 0.75).map(|(id, _)| *id).collect();
    if alts.len() >= 3 {
        let mut anc = dom.parent(top);
        while let Some(a) = anc {
            if a == body || a == 0 {
                break;
            }
            if alts.iter().filter(|&&x| dom.is_ancestor(a, x)).count() >= 3 {
                top = a;
                break;
            }
            anc = dom.parent(a);
        }
    }
    // A parent that adds little besides the top candidate (a heading row, an
    // only-child wrapper) is the real container; climbing lets siblings merge.
    while let Some(p) = dom.parent(top) {
        if p == body || p == 0 || c.skipped(p) || c.text_len[p] * 4 > c.text_len[top] * 5 {
            break;
        }
        top = p;
    }
    let top_s = finals.iter().find(|(id, _)| *id == top).map(|(_, s)| *s).unwrap_or(top_score);
    let Some(parent) = dom.parent(top) else { return vec![top] };
    let threshold = (top_s * 0.2).max(10.0);
    // Siblings of the same kind (`section.prod-accordion-content`) get a bonus.
    let top_class = dom.attr(top, "class").and_then(|c| c.split_ascii_whitespace().next()).unwrap_or("");
    let mut roots = Vec::new();
    for sib in dom.element_children(parent) {
        if sib == top {
            roots.push(sib);
            continue;
        }
        if c.skipped(sib) || c.text_len[sib] == 0 {
            continue;
        }
        let mut s = finals.iter().find(|(id, _)| *id == sib).map(|(_, s)| *s).unwrap_or(f64::MIN);
        // The same-kind bonus does not carry a link list (distributors, "see also").
        if c.link_density(sib) < 0.5 && !top_class.is_empty() && dom.attr(sib, "class").and_then(|c| c.split_ascii_whitespace().next()) == Some(top_class) && dom.tag(sib) == dom.tag(top) {
            s += top_s * 0.2;
        }
        let ok = s >= threshold || {
            let len = c.text_len[sib];
            let ld = c.link_density(sib);
            let is_p = matches!(dom.tag(sib), Some("p" | "pre" | "blockquote" | "ul" | "ol" | "table" | "h2" | "h3" | "h4"));
            is_p && ((len > 80 && ld < 0.25) || (len > 0 && ld == 0.0 && dom.text_content(sib).trim_end().ends_with('.')))
        };
        if ok {
            roots.push(sib);
        }
    }
    let got: usize = roots.iter().map(|r| c.text_len[*r]).sum();
    let all = c.text_len[body];
    // Too little picked from a page with plenty of text: the scoring missed; read the body.
    if got < 200 && all > 1000 {
        return vec![body];
    }
    roots
}
