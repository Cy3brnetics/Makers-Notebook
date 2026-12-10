//! A small, strict XML DOM for SVG. The parser never expands entities other
//! than the five predefined ones and numeric references, skips (and reports)
//! DOCTYPE and processing instructions, and has depth and size limits.
//! Qualified names are kept exactly as written so output round-trips.

use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    El(Element),
    Text(String),
    Cdata(String),
    Comment(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub decl: bool,
    pub root: Element,
    /// Things skipped while parsing (`doctype`, `processing instruction`).
    pub skipped: Vec<String>,
}

const MAX_DEPTH: usize = 256;
const MAX_NODES: usize = 500_000;
pub const MAX_SVG_BYTES: usize = 20 * 1024 * 1024;

pub fn parse(src: &str) -> Result<Doc, String> {
    if src.len() > MAX_SVG_BYTES {
        return Err("SVG is larger than 20 MB".into());
    }
    let mut p = Parser { s: src.trim_start_matches('\u{feff}').as_bytes(), src: src.trim_start_matches('\u{feff}'), i: 0, nodes: 0 };
    let mut decl = false;
    let mut skipped = Vec::new();
    let root = loop {
        p.ws();
        if p.eof() {
            return Err("no root element".into());
        }
        if p.starts("<?xml ") || p.starts("<?xml?") {
            p.skip_past("?>")?;
            decl = true;
        } else if p.starts("<?") {
            p.skip_past("?>")?;
            skipped.push("processing instruction".into());
        } else if p.starts("<!--") {
            p.i += 4;
            p.skip_past("-->")?;
        } else if p.starts("<!DOCTYPE") || p.starts("<!doctype") {
            p.skip_doctype()?;
            skipped.push("doctype".into());
        } else if p.starts("<") {
            break p.element(0)?;
        } else {
            return Err(format!("unexpected text before the root element at byte {}", p.i));
        }
    };
    loop {
        p.ws();
        if p.eof() {
            break;
        }
        if p.starts("<!--") {
            p.i += 4;
            p.skip_past("-->")?;
        } else if p.starts("<?") {
            p.skip_past("?>")?;
            skipped.push("processing instruction".into());
        } else {
            return Err(format!("content after the root element at byte {}", p.i));
        }
    }
    Ok(Doc { decl, root, skipped })
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    nodes: usize,
}

impl Parser<'_> {
    fn eof(&self) -> bool {
        self.i >= self.s.len()
    }
    fn starts(&self, p: &str) -> bool {
        self.s[self.i..].starts_with(p.as_bytes())
    }
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn find(&self, pat: &str) -> Option<usize> {
        self.src[self.i..].find(pat).map(|k| self.i + k)
    }
    fn skip_past(&mut self, pat: &str) -> Result<(), String> {
        let k = self.find(pat).ok_or_else(|| format!("unterminated construct (missing {pat})"))?;
        self.i = k + pat.len();
        Ok(())
    }
    fn skip_doctype(&mut self) -> Result<(), String> {
        // <!DOCTYPE name ... [ internal subset ] >
        let mut depth = 0i32;
        let mut quote: Option<u8> = None;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(c),
                (None, b'[') => depth += 1,
                (None, b']') => depth -= 1,
                (None, b'>') if depth <= 0 => return Ok(()),
                _ => {}
            }
        }
        Err("unterminated DOCTYPE".into())
    }
    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_whitespace() || matches!(c, b'/' | b'>' | b'=' | b'<' | b'"' | b'\'') {
                break;
            }
            self.i += 1;
        }
        if self.i == start {
            return Err(format!("expected a name at byte {start}"));
        }
        Ok(self.src[start..self.i].to_string())
    }
    fn element(&mut self, depth: usize) -> Result<Element, String> {
        if depth > MAX_DEPTH {
            return Err("SVG nesting is too deep".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("SVG has too many nodes".into());
        }
        self.i += 1; // '<'
        let name = self.name()?;
        let mut el = Element { name, ..Default::default() };
        loop {
            self.ws();
            if self.eof() {
                return Err(format!("unterminated <{}>", el.name));
            }
            if self.starts("/>") {
                self.i += 2;
                return Ok(el);
            }
            if self.starts(">") {
                self.i += 1;
                break;
            }
            let an = self.name()?;
            self.ws();
            if !self.starts("=") {
                return Err(format!("attribute {an} has no value"));
            }
            self.i += 1;
            self.ws();
            let q = *self.s.get(self.i).ok_or("unexpected end")?;
            if q != b'"' && q != b'\'' {
                return Err(format!("attribute {an} value must be quoted"));
            }
            self.i += 1;
            let end = self.src[self.i..].find(q as char).map(|k| self.i + k).ok_or("unterminated attribute value")?;
            let raw = &self.src[self.i..end];
            if raw.contains('<') {
                return Err(format!("'<' in attribute {an}"));
            }
            self.i = end + 1;
            let v = unescape(raw)?;
            if el.attrs.iter().any(|(k, _)| *k == an) {
                return Err(format!("duplicate attribute {an}"));
            }
            el.attrs.push((an, v));
        }
        // children
        loop {
            if self.eof() {
                return Err(format!("unterminated <{}>", el.name));
            }
            if self.starts("</") {
                self.i += 2;
                let n = self.name()?;
                self.ws();
                if !self.starts(">") {
                    return Err(format!("bad end tag </{n}"));
                }
                self.i += 1;
                if n != el.name {
                    return Err(format!("</{n}> does not close <{}>", el.name));
                }
                return Ok(el);
            }
            if self.starts("<!--") {
                self.i += 4;
                let k = self.find("-->").ok_or("unterminated comment")?;
                el.children.push(Node::Comment(self.src[self.i..k].to_string()));
                self.i = k + 3;
            } else if self.starts("<![CDATA[") {
                self.i += 9;
                let k = self.find("]]>").ok_or("unterminated CDATA")?;
                el.children.push(Node::Cdata(self.src[self.i..k].to_string()));
                self.i = k + 3;
            } else if self.starts("<?") {
                self.skip_past("?>")?;
            } else if self.starts("<!") {
                return Err("declarations inside elements are not allowed".into());
            } else if self.starts("<") {
                let c = self.element(depth + 1)?;
                el.children.push(Node::El(c));
            } else {
                let k = self.find("<").unwrap_or(self.s.len());
                let t = unescape(&self.src[self.i..k])?;
                self.i = k;
                self.nodes += 1;
                el.children.push(Node::Text(t));
            }
        }
    }
}

/// Decode the predefined entities and numeric references; refuse others.
pub fn unescape(s: &str) -> Result<String, String> {
    if !s.contains('&') {
        return Ok(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find('&') {
        out.push_str(&rest[..k]);
        rest = &rest[k + 1..];
        let e = rest.find(';').filter(|&e| e <= 12).ok_or("bare '&' (entities must end with ';')")?;
        let ent = &rest[..e];
        match ent {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                let c = u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32).ok_or("bad character reference")?;
                out.push(c);
            }
            _ if ent.starts_with('#') => {
                let c = ent[1..].parse::<u32>().ok().and_then(char::from_u32).ok_or("bad character reference")?;
                out.push(c);
            }
            _ => return Err(format!("entity &{ent}; is not allowed (custom entities are refused)")),
        }
        rest = &rest[e + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn esc_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

pub fn esc_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            c => out.push(c),
        }
    }
}

impl Doc {
    pub fn serialize(&self) -> String {
        let mut s = String::new();
        if self.decl {
            s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        }
        self.root.write(&mut s);
        s.push('\n');
        s
    }
}

impl Element {
    pub fn new(name: &str) -> Self {
        Element { name: name.into(), ..Default::default() }
    }

    /// Name without a namespace prefix, lower-cased.
    pub fn local(&self) -> String {
        self.name.rsplit(':').next().unwrap_or(&self.name).to_ascii_lowercase()
    }

    pub fn prefix(&self) -> Option<&str> {
        self.name.split_once(':').map(|(p, _)| p)
    }

    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, k: &str, v: &str) {
        if let Some(e) = self.attrs.iter_mut().find(|(n, _)| n == k) {
            e.1 = v.to_string();
        } else {
            self.attrs.push((k.to_string(), v.to_string()));
        }
    }

    pub fn remove_attr(&mut self, k: &str) -> bool {
        let n = self.attrs.len();
        self.attrs.retain(|(a, _)| a != k);
        self.attrs.len() != n
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| if let Node::El(e) = c { Some(e) } else { None })
    }

    /// All descendant text, concatenated.
    pub fn text(&self) -> String {
        let mut s = String::new();
        fn go(e: &Element, s: &mut String) {
            for c in &e.children {
                match c {
                    Node::Text(t) | Node::Cdata(t) => s.push_str(t),
                    Node::El(x) => go(x, s),
                    Node::Comment(_) => {}
                }
            }
        }
        go(self, &mut s);
        s
    }

    /// Visit this element and all descendants (pre-order).
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Element)) {
        f(self);
        for c in self.elements() {
            c.walk(f);
        }
    }

    pub fn walk_mut(&mut self, f: &mut dyn FnMut(&mut Element)) {
        f(self);
        for c in self.children.iter_mut() {
            if let Node::El(e) = c {
                e.walk_mut(f);
            }
        }
    }

    pub fn count(&self) -> usize {
        let mut n = 0;
        self.walk(&mut |_| n += 1);
        n
    }

    pub fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attrs {
            let _ = write!(out, " {k}=\"");
            esc_attr(v, out);
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for c in &self.children {
            match c {
                Node::El(e) => e.write(out),
                Node::Text(t) => esc_text(t, out),
                Node::Cdata(t) => {
                    out.push_str("<![CDATA[");
                    out.push_str(&t.replace("]]>", "]]]]><![CDATA[>"));
                    out.push_str("]]>");
                }
                Node::Comment(t) => {
                    out.push_str("<!--");
                    out.push_str(&t.replace("--", "- -"));
                    out.push_str("-->");
                }
            }
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }

    /// Element at a child-index path.
    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut Element> {
        let mut cur = self;
        for &i in path {
            cur = match cur.children.get_mut(i)? {
                Node::El(e) => e,
                _ => return None,
            };
        }
        Some(cur)
    }

    pub fn at(&self, path: &[usize]) -> Option<&Element> {
        let mut cur = self;
        for &i in path {
            cur = match cur.children.get(i)? {
                Node::El(e) => e,
                _ => return None,
            };
        }
        Some(cur)
    }
}

// ---- selectors ------------------------------------------------------------

/// Subset: `#id`, `tag`, `.class`, `tag.class`, `tag#id`, `*`.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    tag: Option<String>,
    id: Option<String>,
    class: Option<String>,
}

impl Selector {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() || s.len() > 200 {
            return Err("selector must be 1-200 characters".into());
        }
        if !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '#' | '*')) {
            return Err(format!("selector {s:?} is not supported (use #id, tag, .class, tag.class or tag#id)"));
        }
        if s == "*" {
            return Ok(Selector { tag: None, id: None, class: None });
        }
        let (tag_part, rest) = match s.find(['#', '.']) {
            Some(k) => (&s[..k], &s[k..]),
            None => (s, ""),
        };
        let tag = (!tag_part.is_empty()).then(|| tag_part.to_ascii_lowercase());
        let (mut id, mut class) = (None, None);
        if let Some(r) = rest.strip_prefix('#') {
            if r.is_empty() || r.contains(['#', '.']) {
                return Err(format!("bad selector {s:?}"));
            }
            id = Some(r.to_string());
        } else if let Some(r) = rest.strip_prefix('.') {
            if r.is_empty() || r.contains(['#', '.']) {
                return Err(format!("bad selector {s:?}"));
            }
            class = Some(r.to_string());
        }
        if tag.as_deref() == Some("*") {
            return Ok(Selector { tag: None, id, class });
        }
        Ok(Selector { tag, id, class })
    }

    pub fn matches(&self, e: &Element) -> bool {
        if let Some(t) = &self.tag {
            if e.local() != *t && e.name.to_ascii_lowercase() != *t {
                return false;
            }
        }
        if let Some(id) = &self.id {
            if e.attr("id") != Some(id.as_str()) {
                return false;
            }
        }
        if let Some(c) = &self.class {
            if !e.attr("class").is_some_and(|v| v.split_whitespace().any(|x| x == c)) {
                return false;
            }
        }
        true
    }
}

/// Child-index paths of all matching elements (root included), pre-order.
pub fn select(root: &Element, sel: &Selector) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    fn go(e: &Element, sel: &Selector, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if sel.matches(e) {
            out.push(path.clone());
        }
        for (i, c) in e.children.iter().enumerate() {
            if let Node::El(x) = c {
                path.push(i);
                go(x, sel, path, out);
                path.pop();
            }
        }
    }
    go(root, sel, &mut Vec::new(), &mut out);
    out
}
