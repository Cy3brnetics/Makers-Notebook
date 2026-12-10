//! What never renders (hidden or non-content elements), what is boilerplate
//! (navigation, banners, share bars, cookie notices…), and text normalisation.
//!
//! Hidden content is dropped in every mode: `hidden`, `aria-hidden="true"`,
//! inline `display:none` / `visibility:hidden` / `font-size:0` / `opacity:0`,
//! `<template>`, closed `<dialog>`, and off-screen classes (`sr-only`,
//! `visually-hidden`, …). Screen-reader-only text is the one exception, and
//! only as a label: when a link has no visible text (an icon link), its
//! `sr-only` text, then `aria-label`, then `title` names it. Everywhere else
//! `sr-only` text is dropped, because sighted readers never see it and pages
//! use it for things like "Skip to content".

use super::dom::{Dom, Kind, NodeId};

/// Elements whose content is never page text.
const NEVER: &[&str] = &[
    "script", "style", "template", "svg", "math", "iframe", "object", "embed", "canvas", "video", "audio", "source", "track", "map", "area", "head", "link", "meta", "base", "input", "select", "option", "optgroup", "textarea", "button", "datalist", "output", "progress", "meter", "frame", "frameset", "noembed", "noframes", "applet", "param", "title",
];

/// Exact class names that hide an element.
const HIDDEN_CLASSES: &[&str] = &["hidden", "is-hidden", "d-none", "hide", "invisible", "u-hidden", "display-none", "visually-hidden", "visuallyhidden", "sr-only", "screen-reader-text", "screen-reader-only", "screenreader-only", "sr-text", "a11y-hidden", "offscreen", "off-screen", "element-invisible", "show-on-focus", "skip-link", "skiplink", "skip-to-content"];

/// Off-screen-but-read-aloud classes (a subset of the above), also matched
/// inside generated class names such as `prc-VisuallyHidden-VisuallyHidden-Q0qSB`.
fn is_sr_only_class(c: &str) -> bool {
    let l = c.to_ascii_lowercase();
    l == "sr-only" || l.contains("visuallyhidden") || l.contains("visually-hidden") || l.contains("screen-reader") || l.contains("screenreader") || l == "sr-text" || l == "offscreen" || l == "off-screen"
}

/// Negative hints, matched against class/id tokens (split on `-`, `_`, spaces).
const NEGATIVE: &[&str] = &[
    "nav", "navbar", "navigation", "menu", "menubar", "footer", "sidebar", "sidenav", "comment", "comments", "share", "sharing", "social", "related", "promo", "promotion", "ad", "ads", "advert", "advertisement", "adsense", "sponsor", "sponsored", "banner", "cookie", "cookies", "consent", "gdpr", "newsletter", "subscribe", "subscription", "signup", "breadcrumb", "breadcrumbs", "pagination", "pager", "popup", "modal", "overlay", "toolbar", "masthead", "widget", "skip", "toc", "outbrain", "taboola", "disqus", "noprint", "feedback", "survey", "login", "signin", "cart", "search", "jump", "tabbar", "topbar", "header", "flyout", "dropdown", "hatnote", "navbox", "catlinks", "mw-jump", "editsection",
];
/// Prefixes that are negative whatever follows (`relatedposts`, `sharebar`, `cookiebanner`).
const NEGATIVE_PREFIX: &[&str] = &["advert", "sponsor", "newsletter", "cookie", "consent", "promo", "social", "share", "related", "breadcrumb", "sidebar", "comment", "navbar", "footer"];
const POSITIVE: &[&str] = &["article", "content", "main", "post", "entry", "body", "markdown", "readme", "docs", "doc", "document", "prose", "story", "text", "blog", "answer", "question", "articlebody"];

/// Class and id split into lowercase tokens.
pub fn hint_tokens(dom: &Dom, id: NodeId) -> Vec<String> {
    let mut out = Vec::new();
    for a in ["class", "id"] {
        if let Some(v) = dom.attr(id, a) {
            for t in v.split(|c: char| !c.is_ascii_alphanumeric()) {
                if !t.is_empty() {
                    out.push(t.to_ascii_lowercase());
                }
            }
        }
    }
    out
}

pub fn is_negative(tokens: &[String]) -> bool {
    tokens.iter().any(|t| NEGATIVE.contains(&t.as_str()) || NEGATIVE_PREFIX.iter().any(|p| t.starts_with(p)))
}

pub fn is_positive(tokens: &[String]) -> bool {
    tokens.iter().any(|t| POSITIVE.contains(&t.as_str()))
}

/// +25 for a positive class or id, -25 for a negative one (readability's weight).
pub fn class_weight(dom: &Dom, id: NodeId) -> f64 {
    let mut w = 0.0;
    for a in ["class", "id"] {
        if let Some(v) = dom.attr(id, a) {
            let toks: Vec<String> = v.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(|t| t.to_ascii_lowercase()).collect();
            if is_negative(&toks) {
                w -= 25.0;
            }
            if is_positive(&toks) {
                w += 25.0;
            }
        }
    }
    w
}

fn style_hides(style: &str) -> bool {
    let s: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    s.split(';').any(|d| {
        matches!(d, "display:none" | "visibility:hidden" | "visibility:collapse" | "opacity:0" | "font-size:0" | "font-size:0px" | "font-size:0em" | "font-size:0rem" | "font-size:0pt" | "display:none!important" | "visibility:hidden!important")
    })
}

/// Responsive utility classes (`d-none d-md-block`, `hidden md:block`) mean
/// "hidden on small screens only": not hidden for a reader.
fn responsive_show(class: &str) -> bool {
    class.split_ascii_whitespace().any(|t| {
        (t.starts_with("d-") && (t.ends_with("-block") || t.ends_with("-flex") || t.ends_with("-inline") || t.ends_with("-inline-block") || t.ends_with("-grid") || t.ends_with("-table")) && t != "d-block")
            || (t.contains(':') && ["block", "flex", "inline", "grid", "table", "inline-block", "visible"].iter().any(|s| t.ends_with(&format!(":{s}"))))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Vis {
    #[default]
    Shown,
    /// Never rendered.
    Hidden,
    /// Screen-reader-only text: only used to name an otherwise empty link.
    SrOnly,
}

/// Visibility of each node, given its own attributes (ancestors are handled
/// by the walkers, which stop at a hidden element).
pub fn visibility(dom: &Dom) -> Vec<Vis> {
    let mut v = vec![Vis::Shown; dom.nodes.len()];
    for (id, n) in dom.nodes.iter().enumerate() {
        let Kind::Element { tag, .. } = &n.kind else { continue };
        let tag = tag.as_str();
        if NEVER.contains(&tag) || (tag == "dialog" && dom.attr(id, "open").is_none()) {
            v[id] = Vis::Hidden;
            continue;
        }
        if tag == "noscript" {
            // Parsed as markup (scripting off). Keep it only when it is real content,
            // not "please enable JavaScript" or a tracking pixel.
            let t = dom.text_content(id);
            let l = t.to_ascii_lowercase();
            if t.trim().len() < 200 || l.contains("enable javascript") || l.contains("javascript is disabled") || l.contains("javascript is required") || l.contains("requires javascript") {
                v[id] = Vis::Hidden;
            }
            continue;
        }
        if dom.attr(id, "hidden").is_some() || dom.attr(id, "aria-hidden").is_some_and(|a| a.eq_ignore_ascii_case("true")) || dom.attr(id, "style").is_some_and(style_hides) {
            v[id] = Vis::Hidden;
            continue;
        }
        if let Some(class) = dom.attr(id, "class") {
            let sr = class.split_ascii_whitespace().any(is_sr_only_class);
            let hidden = class.split_ascii_whitespace().any(|c| HIDDEN_CLASSES.contains(&c.to_ascii_lowercase().as_str()));
            if sr {
                v[id] = Vis::SrOnly;
            } else if hidden && !responsive_show(class) {
                v[id] = Vis::Hidden;
            }
        }
        if v[id] == Vis::Shown && dom.attr(id, "type").is_some_and(|t| t.eq_ignore_ascii_case("application/ld+json")) {
            v[id] = Vis::Hidden;
        }
    }
    v
}

const LANDMARK_DROP_ROLES: &[&str] = &["navigation", "banner", "contentinfo", "complementary", "search", "menu", "menubar", "toolbar", "dialog", "alertdialog", "tablist", "tooltip", "status", "alert"];

/// Boilerplate flags for main-content modes. `protect` marks nodes that hold
/// the main content (or most of the text) and so are never dropped as a whole.
pub fn boilerplate(dom: &Dom, vis: &[Vis], text_len: &[usize]) -> Vec<bool> {
    let body = dom.body();
    let total = text_len[body].max(1);
    let mut has_main = vec![false; dom.nodes.len()];
    for (id, _) in dom.nodes.iter().enumerate() {
        let is_main = matches!(dom.tag(id), Some("main" | "article")) || dom.attr(id, "role") == Some("main") || matches!(dom.attr(id, "itemprop"), Some("articleBody" | "mainEntity"));
        if is_main {
            for a in dom.ancestors(id) {
                if has_main[a] {
                    break;
                }
                has_main[a] = true;
            }
        }
    }
    let mut out = vec![false; dom.nodes.len()];
    for (id, n) in dom.nodes.iter().enumerate() {
        let Kind::Element { tag, .. } = &n.kind else { continue };
        if vis[id] == Vis::Hidden || id == body {
            continue;
        }
        let tag = tag.as_str();
        if matches!(tag, "html" | "body" | "main" | "article") {
            continue;
        }
        // A wrapper around the main content (`div.page-with-sidebar`) is not boilerplate.
        let wrapper = has_main[id] || text_len[id] * 2 > total;
        let role = dom.attr(id, "role").unwrap_or("");
        let toks = hint_tokens(dom, id);
        let quote_like = toks.iter().any(|t| matches!(t.as_str(), "quote" | "note" | "admonition" | "callout" | "tip" | "warning" | "important" | "caution" | "alert" | "infobox"));
        let drop = match tag {
            "nav" => true,
            "footer" => !inside(dom, id, &["article"]) || is_negative(&toks),
            "aside" => !quote_like,
            "header" => role == "banner" || (!inside(dom, id, &["article", "main"]) && !wrapper),
            _ => false,
        } || LANDMARK_DROP_ROLES.contains(&role)
            || (is_negative(&toks) && !is_positive(&toks) && !quote_like && !wrapper)
            || (matches!(tag, "div" | "section" | "aside" | "dialog" | "form") && !wrapper && notice_text(dom, id, text_len[id]));
        if drop && !(wrapper && matches!(tag, "header" | "div" | "section")) {
            out[id] = true;
        }
    }
    out
}

fn inside(dom: &Dom, id: NodeId, tags: &[&str]) -> bool {
    dom.ancestors(id).any(|a| dom.tag(a).is_some_and(|t| tags.contains(&t)) || dom.attr(a, "role") == Some("main"))
}

/// A short block that is a cookie/consent notice or a newsletter sign-up.
fn notice_text(dom: &Dom, id: NodeId, len: usize) -> bool {
    if len == 0 || len > 600 {
        return false;
    }
    let t = dom.text_content(id).to_lowercase();
    (t.contains("cookie") && (t.contains("accept") || t.contains("consent") || t.contains("we use") || t.contains("agree") || t.contains("privacy")))
        || (len < 300 && (t.contains("newsletter") || t.contains("subscribe")) && (t.contains("email") || t.contains("sign up") || t.contains("inbox")))
}

// ------------------------------------------------------------------ text

/// Normalise one run of text: soft hyphens and zero-width characters out,
/// odd spaces to plain spaces, typographic quotes to ASCII.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{AD}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}' => {}
            '\u{A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => out.push(' '),
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => out.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => out.push('"'),
            _ => out.push(c),
        }
    }
    out
}

/// Visible text length below each node (hidden subtrees count zero), computed bottom-up.
pub fn text_lengths(dom: &Dom, vis: &[Vis]) -> Vec<usize> {
    let mut len = vec![0usize; dom.nodes.len()];
    // Children always have larger ids than their parent (preorder-ish arena), so go backwards.
    for id in (0..dom.nodes.len()).rev() {
        if vis[id] != Vis::Shown {
            len[id] = 0;
            continue;
        }
        let own = match &dom.nodes[id].kind {
            Kind::Text(t) => t.split_whitespace().map(|w| w.chars().count() + 1).sum::<usize>(),
            _ => 0,
        };
        len[id] += own;
        if let Some(p) = dom.parent(id) {
            len[p] += len[id];
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_boilerplate() {
        let d = Dom::parse(r#"<body><div hidden>a</div><p aria-hidden="true">b</p><span style="display: none">c</span><span class="sr-only">d</span><div class="d-none d-md-block">e</div><div class="overflow-hidden">f</div><nav>g</nav><main><p>main text</p></main><div class="cookie-banner">We use cookies</div></body>"#);
        let v = visibility(&d);
        let find = |t: &str| d.descendants(0).find(|&n| d.text_of(n) == Some(t)).and_then(|n| d.parent(n)).unwrap();
        assert_eq!(v[find("a")], Vis::Hidden);
        assert_eq!(v[find("b")], Vis::Hidden);
        assert_eq!(v[find("c")], Vis::Hidden);
        assert_eq!(v[find("d")], Vis::SrOnly);
        assert_eq!(v[find("e")], Vis::Shown);
        assert_eq!(v[find("f")], Vis::Shown);
        let tl = text_lengths(&d, &v);
        let b = boilerplate(&d, &v, &tl);
        assert!(b[find("g")]);
        assert!(b[find("We use cookies")]);
        assert!(!b[find("main text")]);
    }

    #[test]
    fn normalises_text() {
        assert_eq!(normalize("co\u{AD}op\u{200B} \u{A0}“q” ‘s’"), "coop  \"q\" 's'");
    }
}
