//! DOM → blocks (headings, paragraphs, lists, code, tables, quotes,
//! definitions) → compact Markdown. Links become `text[n]` with one number per
//! target URL; images become `[img: alt]` only when the alt says something.

use std::collections::HashMap;

use serde::Serialize;
use url::Url;

use super::clean::{class_weight, normalize, Vis};
use super::dom::{Dom, Kind, NodeId};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Link {
    pub n: usize,
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub depth: usize,
    pub marker: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    pub caption: String,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading { level: u8, text: String },
    Para(String),
    List(Vec<Item>),
    Code { lang: String, text: String },
    Table(Table),
    Quote(Vec<Block>),
    Defs(Vec<(String, String)>),
}

// ------------------------------------------------------------------ links

#[derive(Debug, Default)]
pub struct Links {
    pub list: Vec<Link>,
    by_key: HashMap<String, usize>,
}

impl Links {
    /// Number a link target; the same URL (ignoring `#fragment`) keeps its number.
    pub fn add(&mut self, url: &Url, text: &str) -> usize {
        let mut key = url.clone();
        key.set_fragment(None);
        let key = key.to_string();
        if let Some(&n) = self.by_key.get(&key) {
            let l = &mut self.list[n - 1];
            if l.text.is_empty() {
                l.text = text.to_string();
            }
            return n;
        }
        let n = self.list.len() + 1;
        self.list.push(Link { n, text: text.chars().take(120).collect(), url: url.to_string() });
        self.by_key.insert(key, n);
        n
    }
}

/// A followable link target, or `None` for `#anchors` on this page,
/// `javascript:`, `mailto:` and the like.
pub fn link_target(base: &Url, href: &str) -> Option<Url> {
    let h = href.trim();
    if h.is_empty() || h.starts_with('#') {
        return None;
    }
    let lower = h.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        return Url::parse(h).ok();
    }
    let u = base.join(h).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let mut a = u.clone();
    a.set_fragment(None);
    let mut b = base.clone();
    b.set_fragment(None);
    if a == b && u.fragment().is_some() {
        return None;
    }
    Some(u)
}

const BADGE_HOSTS: &[&str] = &["img.shields.io", "shields.io", "badgen.net", "badge.fury.io", "travis-ci.org", "travis-ci.com", "codecov.io", "coveralls.io", "app.codacy.com", "circleci.com", "ci.appveyor.com", "github.com/badges", "api.codeclimate.com", "readthedocs.org/projects", "deps.rs", "docs.rs/", "goreportcard.com", "snyk.io", "app.fossa.com", "www.codefactor.io", "sonarcloud.io", "bestpractices.coreinfrastructure.org", "discordapp.com/api/guilds", "img.youtube.com"];

pub fn is_badge(src: &str) -> bool {
    let mut l = src.to_ascii_lowercase();
    // GitHub proxies README images through camo; the last path segment is the hex-encoded original URL.
    if l.starts_with("https://camo.githubusercontent.com/") {
        if let Some(hex) = l.rsplit('/').next().filter(|h| h.len() % 2 == 0 && h.len() >= 16 && h.chars().all(|c| c.is_ascii_hexdigit())) {
            let bytes: Vec<u8> = (0..hex.len()).step_by(2).filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect();
            l = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        }
    }
    BADGE_HOSTS.iter().any(|h| l.contains(h)) || l.contains("/badge.svg") || l.contains("badge?") || l.ends_with("/badge") || l.contains("/workflows/") && l.ends_with(".svg")
}

const DULL_ALT: &[&str] = &["image", "img", "photo", "picture", "logo", "icon", "avatar", "spacer", "thumbnail", "thumb", "banner", "placeholder", "pixel", "graphic", "figure", "screenshot", "untitled", "null", "undefined", "alt", "loading"];

/// Is this alt text worth showing?
pub fn meaningful_alt(alt: &str) -> bool {
    let a = alt.trim();
    if a.chars().count() < 3 || a.chars().all(|c| !c.is_alphanumeric()) {
        return false;
    }
    let l = a.to_lowercase();
    if DULL_ALT.contains(&l.as_str()) || l.starts_with("image of") && l.len() < 12 {
        return false;
    }
    // A file name or an id, not a description.
    let file_like = l.rsplit_once('.').is_some_and(|(_, ext)| matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "avif" | "bmp"));
    let id_like = !a.contains(' ') && a.chars().filter(|c| c.is_ascii_digit()).count() * 2 > a.len();
    !file_like && !id_like
}

// ------------------------------------------------------------------ inline text

#[derive(Default)]
struct Inline {
    s: String,
    space: bool,
}

impl Inline {
    fn text(&mut self, t: &str) {
        for c in t.chars() {
            if c.is_whitespace() {
                self.space = true;
            } else {
                if self.space && !self.s.is_empty() && !self.s.ends_with([' ', '\n']) {
                    self.s.push(' ');
                }
                self.space = false;
                self.s.push(c);
            }
        }
    }
    /// Text that must stay glued to what came before (`[n]`).
    fn glue(&mut self, t: &str) {
        self.s.push_str(t);
    }
    fn newline(&mut self) {
        while self.s.ends_with(' ') {
            self.s.pop();
        }
        if !self.s.is_empty() && !self.s.ends_with('\n') {
            self.s.push('\n');
        }
        self.space = false;
    }
    fn take(&mut self) -> String {
        self.space = false;
        let s = std::mem::take(&mut self.s);
        s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

// ------------------------------------------------------------------ the renderer

pub struct Renderer<'a> {
    pub dom: &'a Dom,
    pub vis: &'a [Vis],
    /// Boilerplate to skip (empty slice: keep everything).
    pub boiler: &'a [bool],
    pub text_len: &'a [usize],
    pub link_len: &'a [usize],
    pub base: &'a Url,
    pub links: &'a mut Links,
    /// Also drop link-heavy blocks inside the content (main-content modes).
    pub clean: bool,
    /// Extra nodes to drop (site adapters).
    pub dropped: &'a [bool],
    /// Number links (`text[n]`); off for data mode, where links are plain text.
    pub numbered: bool,
}

const MAX_DEPTH: usize = 400;

impl Renderer<'_> {
    fn skip(&self, id: NodeId) -> bool {
        self.vis[id] != Vis::Shown || is_line_number(self.dom, id) || self.boiler.get(id).copied().unwrap_or(false) || self.dropped.get(id).copied().unwrap_or(false) || (self.clean && self.conditional_drop(id))
    }

    fn link_density(&self, id: NodeId) -> f64 {
        let t = self.text_len[id];
        if t == 0 {
            0.0
        } else {
            self.link_len[id] as f64 / t as f64
        }
    }

    /// Readability's "clean conditionally", toned down so docs keep their
    /// link-rich prose: drop link farms, galleries, and anchor-only tables of contents.
    fn conditional_drop(&self, id: NodeId) -> bool {
        let dom = self.dom;
        let Some(tag) = dom.tag(id) else { return false };
        if !matches!(tag, "div" | "section" | "ul" | "ol" | "aside" | "form" | "header" | "footer" | "table") {
            return false;
        }
        if matches!(tag, "ul" | "ol") && self.text_len[id] > 0 {
            // A table of contents: links into this page cover nearly all of the text.
            let mut anchor_text = 0;
            let mut other_links = 0;
            for d in dom.descendants(id) {
                if dom.is(d, "a") {
                    match dom.attr(d, "href") {
                        Some(h) if h.starts_with('#') => anchor_text += self.text_len[d],
                        Some(_) => other_links += 1,
                        None => {}
                    }
                }
            }
            if other_links == 0 && anchor_text * 10 >= self.text_len[id] * 8 && dom.descendants(id).filter(|&d| dom.is(d, "a")).count() >= 3 {
                return true;
            }
        }
        let ld = self.link_density(id);
        if ld < 0.5 {
            return false;
        }
        let mut anchors = 0;
        let mut external = 0;
        let mut pres = 0;
        let mut heads = 0;
        for d in dom.descendants(id) {
            match dom.tag(d) {
                Some("a") => match dom.attr(d, "href") {
                    Some(h) if h.starts_with('#') => anchors += 1,
                    Some(_) => external += 1,
                    None => {}
                },
                Some("pre" | "code") => pres += 1,
                Some("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => heads += 1,
                _ => {}
            }
        }
        if pres > 0 {
            return false;
        }
        if matches!(tag, "ul" | "ol") {
            // A table of contents: every link points into this page.
            return anchors >= 3 && external == 0 && ld > 0.8;
        }
        if tag == "table" {
            return false;
        }
        heads == 0 && (class_weight(dom, id) <= 0.0 || ld > 0.8) && self.text_len[id] < 2000
    }

    /// Render a set of roots into blocks.
    pub fn render(&mut self, roots: &[NodeId]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut inl = Inline::default();
        for &r in roots {
            if self.skip(r) {
                continue;
            }
            self.flow(r, &mut out, &mut inl, 0);
            flush(&mut out, &mut inl);
        }
        tidy(out)
    }

    fn flow(&mut self, id: NodeId, out: &mut Vec<Block>, inl: &mut Inline, depth: usize) {
        let dom = self.dom;
        if let Kind::Text(t) = &dom.nodes[id].kind {
            inl.text(&normalize(t));
            return;
        }
        if depth > MAX_DEPTH {
            inl.text(&normalize(&dom.text_content(id)));
            return;
        }
        let Some(tag) = dom.tag(id) else {
            for &k in dom.children(id) {
                self.flow(k, out, inl, depth + 1);
            }
            return;
        };
        match tag {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                flush(out, inl);
                let text = clean_heading(&self.inline_text(id, false));
                if !text.is_empty() {
                    out.push(Block::Heading { level: tag.as_bytes()[1] - b'0', text });
                }
            }
            "pre" => {
                flush(out, inl);
                let text = self.pre_text(id);
                if !text.trim().is_empty() {
                    out.push(Block::Code { lang: code_lang(dom, id), text });
                }
            }
            "code" if dom.text_content(id).trim_matches('\n').contains('\n') && !self.in_pre(id) => {
                flush(out, inl);
                let text = self.pre_text(id);
                if !text.trim().is_empty() {
                    out.push(Block::Code { lang: code_lang(dom, id), text });
                }
            }
            "ul" | "ol" | "menu" => {
                flush(out, inl);
                let mut items = Vec::new();
                self.list(id, 0, &mut items, out);
                if !items.is_empty() {
                    out.push(Block::List(items));
                }
            }
            "dl" => {
                flush(out, inl);
                self.defs(id, out, depth);
            }
            "table" => {
                flush(out, inl);
                if self.is_layout_table(id) {
                    for &k in dom.children(id) {
                        if !self.skip_any(k) {
                            self.flow(k, out, inl, depth + 1);
                        }
                    }
                    flush(out, inl);
                } else if let Some(t) = self.table(id) {
                    out.push(Block::Table(t));
                }
            }
            "blockquote" => {
                flush(out, inl);
                let mut inner = Vec::new();
                let mut i2 = Inline::default();
                for &k in dom.children(id) {
                    if !self.skip_any(k) {
                        self.flow(k, &mut inner, &mut i2, depth + 1);
                    }
                }
                flush(&mut inner, &mut i2);
                let inner = tidy(inner);
                if !inner.is_empty() {
                    out.push(Block::Quote(inner));
                }
            }
            "br" => inl.newline(),
            "hr" => flush(out, inl),
            "img" => {
                if let Some(alt) = self.img_alt(id) {
                    inl.text(" ");
                    inl.text(&format!("[img: {alt}]"));
                    inl.text(" ");
                }
            }
            "a" => self.anchor(id, inl),
            "code" | "kbd" | "samp" | "tt" if !self.in_pre(id) => {
                let t = self.inline_text(id, false);
                let t = t.trim();
                if !t.is_empty() {
                    let fence = if t.contains('`') { "``" } else { "`" };
                    inl.text(&format!("{fence}{t}{fence}"));
                }
            }
            "sup" | "sub" => {
                let t = self.inline_text(id, true);
                let t = t.trim();
                if t.is_empty() || is_citation(t) || dom.has_class(id, "reference") {
                    return;
                }
                if tag == "sup" && t.chars().count() <= 4 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && inl.s.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                    inl.glue(&format!("^{t}"));
                } else {
                    inl.text(t);
                }
            }
            "q" => {
                let t = self.inline_text(id, true);
                inl.text(&format!("\"{}\"", t.trim()));
            }
            _ => {
                let block = is_block(tag);
                if block {
                    flush(out, inl);
                }
                for &k in dom.children(id) {
                    if !self.skip_any(k) {
                        self.flow(k, out, inl, depth + 1);
                    }
                }
                if block {
                    flush(out, inl);
                }
            }
        }
    }

    fn skip_any(&self, id: NodeId) -> bool {
        self.dom.tag(id).is_some() && self.skip(id)
    }

    fn in_pre(&self, id: NodeId) -> bool {
        self.dom.ancestors(id).take(8).any(|a| self.dom.is(a, "pre"))
    }

    /// The inline text of a node (links numbered unless `plain`).
    fn inline_text(&mut self, id: NodeId, plain: bool) -> String {
        let mut inl = Inline::default();
        let mut sink = Vec::new();
        self.inline_into(id, &mut inl, &mut sink, plain, 0);
        let mut s = inl.take();
        for b in sink {
            // Block content inside an inline context (a heading holding a <p>) folds in.
            let t = block_plain(&b);
            if !t.is_empty() {
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(&t);
            }
        }
        s.replace('\n', " ")
    }

    fn inline_into(&mut self, id: NodeId, inl: &mut Inline, sink: &mut Vec<Block>, plain: bool, depth: usize) {
        for &k in self.dom.children(id) {
            if self.skip_any(k) {
                continue;
            }
            if plain && self.dom.is(k, "a") {
                self.inline_into(k, inl, sink, plain, depth + 1);
            } else if depth > MAX_DEPTH {
                inl.text(&normalize(&self.dom.text_content(k)));
            } else {
                self.flow(k, sink, inl, depth + 1);
            }
        }
    }

    fn anchor(&mut self, id: NodeId, inl: &mut Inline) {
        let dom = self.dom;
        let mut text = self.inline_text(id, true);
        // A heading permalink or "back to top" glyph.
        let href = dom.attr(id, "href").unwrap_or("");
        if href.starts_with('#') && text.chars().filter(|c| c.is_alphanumeric()).count() == 0 {
            return;
        }
        if text.trim().is_empty() {
            text = self.label_of(id);
        }
        let text = text.trim().to_string();
        let raw = dom.text_content(id);
        if raw.starts_with(char::is_whitespace) {
            inl.text(" ");
        }
        let target = link_target(self.base, href);
        match target {
            Some(u) if !text.is_empty() && self.numbered => {
                let n = self.links.add(&u, &text);
                inl.text(&text);
                inl.glue(&format!("[{n}]"));
            }
            _ => inl.text(&text),
        }
        if raw.ends_with(char::is_whitespace) {
            inl.text(" ");
        }
    }

    /// Name for a link with no visible text: sr-only text, aria-label, title, image alt.
    fn label_of(&self, id: NodeId) -> String {
        let dom = self.dom;
        for d in dom.descendants(id) {
            if self.vis[d] == Vis::SrOnly {
                let t = normalize(&dom.text_content(d));
                if !t.trim().is_empty() {
                    return t.split_whitespace().collect::<Vec<_>>().join(" ");
                }
            }
        }
        for a in ["aria-label", "title"] {
            if let Some(v) = dom.attr(id, a).filter(|v| !v.trim().is_empty()) {
                return normalize(v.trim());
            }
        }
        for d in dom.descendants(id) {
            if dom.is(d, "img") && self.vis[d] == Vis::Shown {
                if let Some(alt) = dom.attr(d, "alt").filter(|a| meaningful_alt(a)) {
                    if !dom.attr(d, "src").is_some_and(is_badge) && !dom.attr(d, "data-canonical-src").is_some_and(is_badge) {
                        return normalize(alt.trim());
                    }
                }
            }
        }
        String::new()
    }

    fn img_alt(&self, id: NodeId) -> Option<String> {
        let dom = self.dom;
        let src = dom.attr(id, "src").unwrap_or("");
        if is_badge(src) || dom.attr(id, "data-canonical-src").is_some_and(is_badge) {
            return None;
        }
        let px = |a: &str| dom.attr(id, a).and_then(|v| v.trim_end_matches("px").parse::<u32>().ok());
        if matches!((px("width"), px("height")), (Some(w), Some(h)) if w <= 32 && h <= 32) {
            return None;
        }
        let alt = normalize(dom.attr(id, "alt")?.trim());
        if !meaningful_alt(&alt) {
            return None;
        }
        // Inside a link the alt is the link text; inside a figure the caption may say it already.
        if dom.ancestors(id).take(6).any(|a| dom.is(a, "a")) {
            return None;
        }
        if let Some(fig) = dom.ancestors(id).take(4).find(|&a| dom.is(a, "figure")) {
            if let Some(cap) = dom.descendants(fig).find(|&d| dom.is(d, "figcaption")) {
                let c = normalize(&dom.text_content(cap)).to_lowercase();
                if c.contains(&alt.to_lowercase()) || alt.to_lowercase().contains(c.trim()) && !c.trim().is_empty() {
                    return None;
                }
            }
        }
        Some(alt.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    fn pre_text(&self, id: NodeId) -> String {
        let dom = self.dom;
        let mut s = String::new();
        let mut stack = vec![(id, false)];
        // Iterative so a pathological <pre> cannot overflow the stack.
        while let Some((n, _)) = stack.pop() {
            match &dom.nodes[n].kind {
                Kind::Text(t) => s.push_str(&t.replace(['\u{200B}', '\u{FEFF}', '\u{AD}'], "").replace('\u{A0}', " ")),
                Kind::Element { tag, .. } => {
                    if n != id && (self.vis[n] == Vis::Hidden || is_line_number(dom, n)) {
                        continue;
                    }
                    if tag == "br" {
                        s.push('\n');
                    }
                    for &k in dom.children(n).iter().rev() {
                        stack.push((k, false));
                    }
                }
                Kind::Document => {}
            }
        }
        let lines: Vec<&str> = s.lines().map(str::trim_end).collect();
        let start = lines.iter().position(|l| !l.is_empty()).unwrap_or(lines.len());
        let end = lines.iter().rposition(|l| !l.is_empty()).map(|e| e + 1).unwrap_or(start);
        lines[start..end].join("\n")
    }

    fn list(&mut self, id: NodeId, depth: usize, items: &mut Vec<Item>, out: &mut Vec<Block>) {
        let dom = self.dom;
        let ordered = dom.is(id, "ol");
        let mut n: u32 = dom.attr(id, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
        for &k in dom.children(id) {
            if self.skip_any(k) {
                continue;
            }
            let is_li = dom.is(k, "li");
            if !is_li {
                if let Some(t) = dom.tag(k) {
                    if matches!(t, "ul" | "ol") {
                        self.list(k, depth + 1, items, out);
                        continue;
                    }
                } else if dom.text_of(k).is_some_and(|t| t.trim().is_empty()) {
                    continue;
                }
            }
            if let Some(v) = dom.attr(k, "value").and_then(|v| v.trim().parse().ok()) {
                n = v;
            }
            // The item's own content, with nested lists split out.
            let mut inl = Inline::default();
            let mut blocks = Vec::new();
            let mut nested: Vec<NodeId> = Vec::new();
            if is_li {
                for &c in dom.children(k) {
                    if self.skip_any(c) {
                        continue;
                    }
                    if matches!(dom.tag(c), Some("ul" | "ol")) {
                        nested.push(c);
                    } else {
                        self.flow(c, &mut blocks, &mut inl, 1);
                    }
                }
            } else {
                self.flow(k, &mut blocks, &mut inl, 1);
            }
            let tail = inl.take();
            let mut text = String::new();
            let mut deferred = Vec::new();
            for b in blocks {
                match b {
                    Block::Para(_) | Block::Heading { .. } | Block::Quote(_) | Block::Defs(_) => {
                        let t = block_plain(&b);
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(&t);
                    }
                    Block::List(sub) => {
                        // A list inside a div inside the li.
                        deferred.push(Block::List(sub));
                    }
                    other => deferred.push(other),
                }
            }
            if !tail.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&tail);
            }
            let text = text.replace('\n', " ");
            if !text.trim().is_empty() {
                items.push(Item { depth, marker: ordered.then_some(n), text: text.trim().to_string() });
            }
            n += 1;
            for b in deferred {
                match b {
                    Block::List(sub) => items.extend(sub.into_iter().map(|mut i| {
                        i.depth += depth + 1;
                        i
                    })),
                    other => {
                        // Code or a table inside a list item: end the list here and continue after.
                        if !items.is_empty() {
                            out.push(Block::List(std::mem::take(items)));
                        }
                        out.push(other);
                    }
                }
            }
            for c in nested {
                self.list(c, depth + 1, items, out);
            }
        }
    }

    fn defs(&mut self, id: NodeId, out: &mut Vec<Block>, depth: usize) {
        let dom = self.dom;
        let kids: Vec<NodeId> = dom.element_children(id).filter(|&k| !self.skip(k)).collect();
        // dl > div > dt/dd (HTML allows grouping divs).
        let mut flat = Vec::new();
        for k in kids {
            if dom.is(k, "div") {
                flat.extend(dom.element_children(k).filter(|&c| !self.skip(c)));
            } else {
                flat.push(k);
            }
        }
        let complex = flat.iter().any(|&k| dom.is(k, "dd") && dom.descendants(k).any(|d| matches!(dom.tag(d), Some("p" | "div" | "dl" | "pre" | "ul" | "ol" | "table"))));
        if complex {
            // API docs (Sphinx `dl.function`): the term is a heading-like line, the
            // description renders as normal blocks.
            for k in flat {
                if dom.is(k, "dt") {
                    let t = self.inline_text(k, true);
                    let t = t.trim();
                    if t.is_empty() {
                        continue;
                    }
                    let sig = dom.attr(k, "class").is_some_and(|c| c.contains("sig")) || dom.attr(k, "id").is_some();
                    if sig && !t.contains('`') {
                        out.push(Block::Para(format!("`{t}`")));
                    } else {
                        out.push(Block::Para(t.to_string()));
                    }
                } else {
                    let mut inl = Inline::default();
                    self.flow(k, out, &mut inl, depth + 1);
                    flush(out, &mut inl);
                }
            }
            return;
        }
        let mut pairs: Vec<(String, String)> = Vec::new();
        for k in flat {
            let t = self.inline_text(k, false);
            let t = t.trim().to_string();
            if dom.is(k, "dt") {
                pairs.push((t, String::new()));
            } else if let Some(last) = pairs.last_mut() {
                if !last.1.is_empty() {
                    last.1.push_str("; ");
                }
                last.1.push_str(&t);
            } else if !t.is_empty() {
                pairs.push((String::new(), t));
            }
        }
        pairs.retain(|(a, b)| !a.is_empty() || !b.is_empty());
        if !pairs.is_empty() {
            out.push(Block::Defs(pairs));
        }
    }

    fn rows_of(&self, table: NodeId) -> Vec<(NodeId, bool)> {
        // Rows of this table only (not nested tables), with "in thead".
        let dom = self.dom;
        let mut rows = Vec::new();
        for k in dom.element_children(table) {
            match dom.tag(k) {
                Some("tr") => rows.push((k, false)),
                Some(t @ ("thead" | "tbody" | "tfoot")) => {
                    for r in dom.element_children(k) {
                        if dom.is(r, "tr") && self.vis[r] != Vis::Hidden {
                            rows.push((r, t == "thead"));
                        }
                    }
                }
                _ => {}
            }
        }
        rows
    }

    pub fn is_layout_table(&self, id: NodeId) -> bool {
        let dom = self.dom;
        if matches!(dom.attr(id, "role"), Some("presentation" | "none")) {
            return true;
        }
        let mut cols = 0;
        for (r, _) in self.rows_of(id) {
            cols = cols.max(dom.element_children(r).filter(|c| matches!(dom.tag(*c), Some("td" | "th"))).count());
        }
        if cols <= 1 {
            return true;
        }
        let mut has_th = false;
        let mut blocky = false;
        for d in dom.descendants(id) {
            match dom.tag(d) {
                Some("table" | "pre") => return true,
                Some("th") => has_th = true,
                Some("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "ul" | "ol") => blocky = true,
                _ => {}
            }
        }
        blocky && !has_th
    }

    fn cell_text(&mut self, id: NodeId) -> String {
        let t = self.inline_text(id, false);
        t.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|")
    }

    fn table(&mut self, id: NodeId) -> Option<Table> {
        let dom = self.dom;
        let caption = dom.element_children(id).find(|&k| dom.is(k, "caption")).map(|c| self.inline_text(c, true)).unwrap_or_default();
        let rows = self.rows_of(id);
        // Grid with rowspan/colspan filled in.
        let mut grid: Vec<Vec<Option<String>>> = Vec::new();
        let mut head_rows = 0usize;
        let mut leading_head = true;
        for (ri, (r, in_head)) in rows.iter().enumerate() {
            if grid.len() <= ri {
                grid.push(Vec::new());
            }
            let cells: Vec<NodeId> = dom.element_children(*r).filter(|c| matches!(dom.tag(*c), Some("td" | "th")) && self.vis[*c] != Vis::Hidden).collect();
            let all_th = !cells.is_empty() && cells.iter().all(|c| dom.is(*c, "th"));
            if leading_head && (*in_head || all_th) {
                head_rows += 1;
            } else {
                leading_head = false;
            }
            let mut col = 0;
            for c in cells {
                let text = self.cell_text(c);
                let cs = dom.attr(c, "colspan").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 50);
                let rs = dom.attr(c, "rowspan").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 200);
                while grid[ri].get(col).is_some_and(|x| x.is_some()) {
                    col += 1;
                }
                for dr in 0..rs.min(rows.len() - ri) {
                    while grid.len() <= ri + dr {
                        grid.push(Vec::new());
                    }
                    for dc in 0..cs {
                        let row = &mut grid[ri + dr];
                        if row.len() <= col + dc {
                            row.resize(col + dc + 1, None);
                        }
                        // Spanned cells repeat in every row and column they cover: a
                        // merged "No" across six chips means "No" for each of them.
                        row[col + dc] = Some(text.clone());
                    }
                }
                col += cs;
            }
        }
        let width = grid.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            return None;
        }
        let grid: Vec<Vec<String>> = grid.into_iter().map(|r| (0..width).map(|i| r.get(i).cloned().flatten().unwrap_or_default()).collect()).collect();
        let (head, body) = grid.split_at(head_rows.min(grid.len()));
        // Merge header rows column-wise.
        let mut header: Vec<String> = vec![String::new(); width];
        for row in head {
            for (i, c) in row.iter().enumerate() {
                if !c.is_empty() && !header[i].split(" / ").any(|p| p == c) {
                    if !header[i].is_empty() {
                        header[i].push_str(" / ");
                    }
                    header[i].push_str(c);
                }
            }
        }
        let mut body: Vec<Vec<String>> = body.iter().filter(|r| r.iter().any(|c| !c.is_empty())).cloned().collect();
        // Drop columns with no data.
        let keep: Vec<bool> = (0..width).map(|i| body.iter().any(|r| !r[i].is_empty()) || (body.is_empty() && !header[i].is_empty())).collect();
        if keep.iter().all(|k| !k) {
            return None;
        }
        let pick = |r: &[String]| -> Vec<String> { r.iter().zip(&keep).filter(|(_, k)| **k).map(|(c, _)| c.clone()).collect() };
        let header = if head_rows > 0 { pick(&header) } else { vec![] };
        body = body.iter().map(|r| pick(r)).collect();
        Some(Table { caption: caption.trim().to_string(), header, rows: body })
    }
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside" | "nav" | "figure" | "figcaption" | "details" | "summary" | "address" | "center" | "hgroup" | "fieldset" | "form" | "li" | "dt" | "dd" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "caption" | "legend" | "body" | "html" | "noscript" | "search" | "dialog" | "picture"
    )
}

fn is_line_number(dom: &Dom, id: NodeId) -> bool {
    dom.attr(id, "class").is_some_and(|c| c.split_ascii_whitespace().any(|t| matches!(t, "linenos" | "lineno" | "line-numbers-rows" | "gutter" | "line-number" | "react-line-number" | "blob-num" | "hljs-ln-numbers" | "ln")))
        || dom.attr(id, "data-line-number").is_some() && dom.text_content(id).trim().chars().all(|c| c.is_ascii_digit())
}

fn is_citation(t: &str) -> bool {
    let t = t.trim();
    let inner = t.strip_prefix('[').and_then(|r| r.strip_suffix(']'));
    match inner {
        Some(i) => i.chars().all(|c| c.is_ascii_digit()) || (i.len() == 1 && i.chars().all(|c| c.is_ascii_lowercase())) || i.starts_with("note") || i.starts_with("citation") || i.starts_with("nb ") || i == "?" || i.starts_with("clarification") || i.starts_with("better source"),
        None => false,
    }
}

/// The language of a code block, from classes on it, its `<code>`, or wrappers.
pub fn code_lang(dom: &Dom, id: NodeId) -> String {
    let mut nodes = vec![id];
    nodes.extend(dom.descendants(id).filter(|&d| dom.is(d, "code")).take(1));
    nodes.extend(dom.ancestors(id).take(3));
    for n in nodes {
        if let Some(l) = dom.attr(n, "data-lang").or_else(|| dom.attr(n, "data-language")) {
            let l = l.trim().to_ascii_lowercase();
            if !l.is_empty() && !matches!(l.as_str(), "text" | "plain" | "none" | "default" | "plaintext") {
                return l;
            }
        }
        let Some(class) = dom.attr(n, "class") else { continue };
        for t in class.split_ascii_whitespace() {
            let lang = t
                .strip_prefix("language-")
                .or_else(|| t.strip_prefix("lang-"))
                .or_else(|| t.strip_prefix("highlight-source-"))
                .or_else(|| t.strip_prefix("highlight-"))
                .or_else(|| t.strip_prefix("brush:"))
                .or_else(|| t.strip_prefix("sourceCode-"));
            if let Some(l) = lang {
                let l = l.to_ascii_lowercase();
                if !l.is_empty() && !matches!(l.as_str(), "text" | "plain" | "none" | "default" | "plaintext" | "notranslate" | "source") {
                    return l;
                }
            }
        }
    }
    String::new()
}

fn clean_heading(t: &str) -> String {
    let mut s = t.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let before = s.len();
        for suf in ["¶", "#", "§", "🔗", "[edit]", "[ edit ]", "Permalink"] {
            if let Some(r) = s.strip_suffix(suf) {
                s = r.trim_end().to_string();
            }
        }
        if s.len() == before {
            break;
        }
    }
    s
}

fn flush(out: &mut Vec<Block>, inl: &mut Inline) {
    let t = inl.take();
    if !t.is_empty() {
        out.push(Block::Para(t));
    }
}

/// Merge and drop: empty blocks out, adjacent lists joined, exact repeats removed.
fn tidy(blocks: Vec<Block>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for b in blocks {
        if let Block::Para(t) = &b {
            if t.trim().is_empty() {
                continue;
            }
            // Site-wide blocks repeated on the page (a tagline in header and footer…).
            if t.len() > 30 && !seen.insert(t.clone()) {
                continue;
            }
        }
        if let (Some(Block::List(prev)), Block::List(items)) = (out.last_mut(), &b) {
            prev.extend(items.iter().cloned());
            continue;
        }
        out.push(b);
    }
    out
}

/// A block as one line of plain text (lists and quotes flattened).
pub fn block_plain(b: &Block) -> String {
    match b {
        Block::Heading { text, .. } | Block::Para(text) => text.clone(),
        Block::List(items) => items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join("; "),
        Block::Code { text, .. } => text.clone(),
        Block::Table(t) => t.rows.iter().map(|r| r.join(" ")).collect::<Vec<_>>().join("; "),
        Block::Quote(inner) => inner.iter().map(block_plain).collect::<Vec<_>>().join(" "),
        Block::Defs(p) => p.iter().map(|(a, b)| format!("{a}: {b}")).collect::<Vec<_>>().join("; "),
    }
}

// ------------------------------------------------------------------ markdown out

pub fn table_md(t: &Table) -> String {
    let mut s = String::new();
    if !t.caption.is_empty() {
        s.push_str(&format!("Table: {}\n", t.caption));
    }
    let width = t.header.len().max(t.rows.iter().map(Vec::len).max().unwrap_or(0));
    // A two-column table without a header is a key/value sheet: "key: value" lines are smaller.
    if t.header.is_empty() && width == 2 {
        let lines: Vec<String> = t.rows.iter().map(|r| format!("- {}: {}", r[0], r.get(1).map(String::as_str).unwrap_or(""))).collect();
        s.push_str(&lines.join("\n"));
        return s;
    }
    let row = |r: &[String]| format!("| {} |", (0..width).map(|i| r.get(i).map(String::as_str).unwrap_or("")).collect::<Vec<_>>().join(" | "));
    let (header, rows): (Vec<String>, &[Vec<String>]) = if t.header.is_empty() {
        match t.rows.split_first() {
            Some((h, r)) => (h.clone(), r),
            None => return s.trim_end().to_string(),
        }
    } else {
        (t.header.clone(), &t.rows)
    };
    s.push_str(&row(&header));
    s.push('\n');
    s.push_str(&format!("|{}", "-|".repeat(width)));
    for r in rows {
        s.push('\n');
        s.push_str(&row(r));
    }
    s
}

pub fn block_md(b: &Block) -> String {
    match b {
        Block::Heading { level, text } => format!("{} {}", "#".repeat((*level).clamp(1, 6) as usize), text),
        Block::Para(t) => t.clone(),
        Block::List(items) => items
            .iter()
            .map(|i| {
                let m = match i.marker {
                    Some(n) => format!("{n}."),
                    None => "-".to_string(),
                };
                format!("{}{m} {}", "  ".repeat(i.depth.min(8)), i.text)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Code { lang, text } => format!("```{lang}\n{text}\n```"),
        Block::Table(t) => table_md(t),
        Block::Quote(inner) => blocks_md(inner).lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n"),
        Block::Defs(pairs) => pairs.iter().map(|(a, b)| if a.is_empty() { format!("- {b}") } else if b.is_empty() { format!("- {a}") } else { format!("- {a}: {b}") }).collect::<Vec<_>>().join("\n"),
    }
}

pub fn blocks_md(blocks: &[Block]) -> String {
    blocks.iter().map(block_md).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}
