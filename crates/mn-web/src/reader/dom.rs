//! A small read-only DOM built by html5ever (the WHATWG parsing algorithm:
//! implied end tags, foster parenting, raw-text `<script>`/`<style>`, the full
//! named-entity table), flattened into an arena that the reader walks.
//!
//! The parser runs with scripting off, so `<noscript>` content is parsed as
//! markup, the way a browser without JavaScript shows it. `<template>`
//! contents never reach the tree.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{parse_document, Attribute, ParseOpts, QualName};

pub type NodeId = usize;

/// Deeper than this, the rest of the input is not parsed (see [`Dom::parse`]).
pub const MAX_TREE_DEPTH: usize = 1000;

#[derive(Debug, Clone)]
pub enum Kind {
    Document,
    Element { tag: String, attrs: Vec<(String, String)> },
    Text(String),
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

#[derive(Debug, Clone)]
pub struct Dom {
    pub nodes: Vec<Node>,
}

// ------------------------------------------------------------------ html5ever sink

enum BKind {
    Doc,
    Elem(QualName),
    Text,
    Other,
}

struct BNode {
    kind: BKind,
    attrs: RefCell<Vec<Attribute>>,
    text: RefCell<String>,
    children: RefCell<Vec<Rc<BNode>>>,
    parent: RefCell<Weak<BNode>>,
    template: Option<Rc<BNode>>,
    depth: Cell<usize>,
}

impl BNode {
    fn new(kind: BKind) -> Rc<BNode> {
        Rc::new(BNode { kind, attrs: RefCell::new(vec![]), text: RefCell::new(String::new()), children: RefCell::new(vec![]), parent: RefCell::new(Weak::new()), template: None, depth: Cell::new(0) })
    }
    fn is_text(&self) -> bool {
        matches!(self.kind, BKind::Text)
    }
}

fn detach(node: &Rc<BNode>) {
    let parent = node.parent.borrow().upgrade();
    if let Some(p) = parent {
        p.children.borrow_mut().retain(|c| !Rc::ptr_eq(c, node));
    }
    *node.parent.borrow_mut() = Weak::new();
}

struct Sink {
    doc: Rc<BNode>,
    /// The deepest element appended so far (shared with [`Dom::parse`]).
    max_depth: Rc<Cell<usize>>,
}

impl Sink {
    fn placed(&self, n: &Rc<BNode>, parent: &Rc<BNode>) {
        let d = parent.depth.get() + 1;
        n.depth.set(d);
        if d > self.max_depth.get() {
            self.max_depth.set(d);
        }
    }

    fn text_node(t: &str) -> Rc<BNode> {
        let n = BNode::new(BKind::Text);
        n.text.borrow_mut().push_str(t);
        n
    }
}

/// A placeholder name for non-elements; html5ever only asks for element names.
static EMPTY_NAME: std::sync::LazyLock<QualName> = std::sync::LazyLock::new(|| QualName::new(None, html5ever::Namespace::from(""), html5ever::LocalName::from("")));

impl TreeSink for Sink {
    type Handle = Rc<BNode>;
    type Output = Rc<BNode>;
    type ElemName<'a> = &'a QualName;

    fn finish(self) -> Rc<BNode> {
        self.doc
    }
    fn parse_error(&self, _msg: Cow<'static, str>) {}
    fn get_document(&self) -> Rc<BNode> {
        self.doc.clone()
    }
    fn elem_name<'a>(&'a self, target: &'a Rc<BNode>) -> &'a QualName {
        match &target.kind {
            BKind::Elem(n) => n,
            _ => &EMPTY_NAME,
        }
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Rc<BNode> {
        let template = if flags.template { Some(BNode::new(BKind::Doc)) } else { None };
        Rc::new(BNode { kind: BKind::Elem(name), attrs: RefCell::new(attrs), text: RefCell::new(String::new()), children: RefCell::new(vec![]), parent: RefCell::new(Weak::new()), template, depth: Cell::new(0) })
    }
    fn create_comment(&self, _text: StrTendril) -> Rc<BNode> {
        BNode::new(BKind::Other)
    }
    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Rc<BNode> {
        BNode::new(BKind::Other)
    }
    fn append(&self, parent: &Rc<BNode>, child: NodeOrText<Rc<BNode>>) {
        match child {
            NodeOrText::AppendText(t) => {
                if let Some(last) = parent.children.borrow().last() {
                    if last.is_text() {
                        last.text.borrow_mut().push_str(&t);
                        return;
                    }
                }
                let n = Sink::text_node(&t);
                *n.parent.borrow_mut() = Rc::downgrade(parent);
                parent.children.borrow_mut().push(n);
            }
            NodeOrText::AppendNode(n) => {
                detach(&n);
                self.placed(&n, parent);
                *n.parent.borrow_mut() = Rc::downgrade(parent);
                parent.children.borrow_mut().push(n);
            }
        }
    }
    fn append_based_on_parent_node(&self, element: &Rc<BNode>, prev_element: &Rc<BNode>, child: NodeOrText<Rc<BNode>>) {
        if element.parent.borrow().upgrade().is_some() {
            self.append_before_sibling(element, child)
        } else {
            self.append(prev_element, child)
        }
    }
    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {}
    fn get_template_contents(&self, target: &Rc<BNode>) -> Rc<BNode> {
        // Template contents live outside the tree, so they are never read.
        target.template.clone().unwrap_or_else(|| BNode::new(BKind::Doc))
    }
    fn same_node(&self, x: &Rc<BNode>, y: &Rc<BNode>) -> bool {
        Rc::ptr_eq(x, y)
    }
    fn set_quirks_mode(&self, _mode: QuirksMode) {}
    fn append_before_sibling(&self, sibling: &Rc<BNode>, new_node: NodeOrText<Rc<BNode>>) {
        let Some(parent) = sibling.parent.borrow().upgrade() else { return };
        let mut kids = parent.children.borrow_mut();
        let Some(i) = kids.iter().position(|c| Rc::ptr_eq(c, sibling)) else { return };
        match new_node {
            NodeOrText::AppendText(t) => {
                if i > 0 && kids[i - 1].is_text() {
                    kids[i - 1].text.borrow_mut().push_str(&t);
                    return;
                }
                let n = Sink::text_node(&t);
                *n.parent.borrow_mut() = Rc::downgrade(&parent);
                kids.insert(i, n);
            }
            NodeOrText::AppendNode(n) => {
                drop(kids);
                detach(&n);
                let mut kids = parent.children.borrow_mut();
                let i = kids.iter().position(|c| Rc::ptr_eq(c, sibling)).unwrap_or(kids.len());
                self.placed(&n, &parent);
                *n.parent.borrow_mut() = Rc::downgrade(&parent);
                kids.insert(i, n);
            }
        }
    }
    fn add_attrs_if_missing(&self, target: &Rc<BNode>, attrs: Vec<Attribute>) {
        let mut have = target.attrs.borrow_mut();
        for a in attrs {
            if !have.iter().any(|h| h.name == a.name) {
                have.push(a);
            }
        }
    }
    fn remove_from_parent(&self, target: &Rc<BNode>) {
        detach(target);
    }
    fn reparent_children(&self, node: &Rc<BNode>, new_parent: &Rc<BNode>) {
        let kids = std::mem::take(&mut *node.children.borrow_mut());
        for k in kids {
            self.placed(&k, new_parent);
            *k.parent.borrow_mut() = Rc::downgrade(new_parent);
            new_parent.children.borrow_mut().push(k);
        }
    }
}

// ------------------------------------------------------------------ the arena

impl Dom {
    /// Parse a whole document. Never panics on malformed input.
    ///
    /// The tree builder's scope checks cost time in proportion to the nesting
    /// depth, so a hostile page of 100 000 nested `<div>`s would take minutes.
    /// Input is fed in chunks and parsing stops (keeping what was read) once
    /// the tree is deeper than any real page gets.
    pub fn parse(html: &str) -> Dom {
        const CHUNK: usize = 16 * 1024;
        let opts = ParseOpts { tree_builder: TreeBuilderOpts { scripting_enabled: false, ..Default::default() }, ..Default::default() };
        let max_depth = Rc::new(Cell::new(0));
        let mut parser = parse_document(Sink { doc: BNode::new(BKind::Doc), max_depth: max_depth.clone() }, opts);
        let mut rest = html;
        while !rest.is_empty() {
            let mut cut = rest.len().min(CHUNK);
            while !rest.is_char_boundary(cut) {
                cut += 1;
            }
            parser.process(StrTendril::from_slice(&rest[..cut]));
            rest = &rest[cut..];
            if max_depth.get() > MAX_TREE_DEPTH {
                break;
            }
        }
        Dom::flatten(parser.finish())
    }

    /// Iterative, and empties the Rc tree as it goes, so very deep documents
    /// neither overflow the stack here nor when the tree is dropped.
    fn flatten(root: Rc<BNode>) -> Dom {
        let mut nodes: Vec<Node> = vec![Node { kind: Kind::Document, parent: None, children: vec![] }];
        let mut stack: Vec<(Rc<BNode>, NodeId)> = vec![(root, 0)];
        while let Some((b, id)) = stack.pop() {
            let kids = std::mem::take(&mut *b.children.borrow_mut());
            let mut ids = Vec::with_capacity(kids.len());
            for k in kids {
                let kind = match &k.kind {
                    BKind::Elem(name) => {
                        let attrs = k.attrs.borrow().iter().map(|a| (a.name.local.to_string(), a.value.to_string())).collect();
                        Kind::Element { tag: name.local.to_string(), attrs }
                    }
                    BKind::Text => Kind::Text(std::mem::take(&mut *k.text.borrow_mut())),
                    BKind::Doc | BKind::Other => continue,
                };
                let nid = nodes.len();
                nodes.push(Node { kind, parent: Some(id), children: vec![] });
                ids.push(nid);
                stack.push((k, nid));
            }
            nodes[id].children = ids;
        }
        Dom { nodes }
    }

    pub fn tag(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id].kind {
            Kind::Element { tag, .. } => Some(tag),
            _ => None,
        }
    }

    pub fn is(&self, id: NodeId, tag: &str) -> bool {
        self.tag(id) == Some(tag)
    }

    pub fn text_of(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id].kind {
            Kind::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        match &self.nodes[id].kind {
            Kind::Element { attrs, .. } => attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    pub fn has_class(&self, id: NodeId, class: &str) -> bool {
        self.attr(id, "class").is_some_and(|c| c.split_ascii_whitespace().any(|t| t == class))
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.nodes[id].children
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent
    }

    pub fn element_children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes[id].children.iter().copied().filter(|c| self.tag(*c).is_some())
    }

    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut cur = self.nodes[id].parent;
        std::iter::from_fn(move || {
            let c = cur?;
            cur = self.nodes[c].parent;
            Some(c)
        })
    }

    pub fn is_ancestor(&self, anc: NodeId, of: NodeId) -> bool {
        self.ancestors(of).any(|a| a == anc)
    }

    /// Preorder descendants (not including `id`), iterative.
    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        let mut stack: Vec<NodeId> = self.nodes[id].children.clone();
        stack.reverse();
        Descendants { dom: self, stack }
    }

    /// All text below `id`, raw.
    pub fn text_content(&self, id: NodeId) -> String {
        let mut s = String::new();
        if let Some(t) = self.text_of(id) {
            s.push_str(t);
        }
        for d in self.descendants(id) {
            if let Some(t) = self.text_of(d) {
                s.push_str(t);
            }
        }
        s
    }

    pub fn find_first(&self, tag: &str) -> Option<NodeId> {
        self.descendants(0).find(|&d| self.is(d, tag))
    }

    pub fn body(&self) -> NodeId {
        self.find_first("body").unwrap_or(0)
    }

    pub fn select(&self, sel: &Selector) -> Vec<NodeId> {
        self.descendants(0).filter(|&d| sel.matches(self, d)).collect()
    }

    pub fn select_in(&self, root: NodeId, sel: &Selector) -> Vec<NodeId> {
        self.descendants(root).filter(|&d| sel.matches(self, d)).collect()
    }

    pub fn select_first_in(&self, root: NodeId, sel: &Selector) -> Option<NodeId> {
        self.descendants(root).find(|&d| sel.matches(self, d))
    }
}

pub struct Descendants<'a> {
    dom: &'a Dom,
    stack: Vec<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let id = self.stack.pop()?;
        self.stack.extend(self.dom.nodes[id].children.iter().rev());
        Some(id)
    }
}

// ------------------------------------------------------------------ a tiny selector

/// `tag#id.class[attr][attr=value]`, with descendant combinators (spaces).
/// Enough for the site adapters; no pseudo-classes, no `>`.
#[derive(Debug, Clone, Default)]
pub struct Selector {
    parts: Vec<Compound>,
}

#[derive(Debug, Clone, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
}

impl Compound {
    fn parse(s: &str) -> Compound {
        let mut c = Compound::default();
        let mut rest = s;
        let take = |r: &str| -> (String, usize) {
            let end = r.find(['.', '#', '[']).unwrap_or(r.len());
            (r[..end].to_string(), end)
        };
        let (t, n) = take(rest);
        if !t.is_empty() && t != "*" {
            c.tag = Some(t.to_ascii_lowercase());
        }
        rest = &rest[n..];
        while let Some(ch) = rest.chars().next() {
            match ch {
                '.' | '#' => {
                    let (v, n) = take(&rest[1..]);
                    if ch == '.' {
                        c.classes.push(v);
                    } else {
                        c.id = Some(v);
                    }
                    rest = &rest[1 + n..];
                }
                '[' => {
                    let end = rest.find(']').unwrap_or(rest.len());
                    let inner = &rest[1..end];
                    let (k, v) = match inner.split_once('=') {
                        Some((k, v)) => (k.trim().to_ascii_lowercase(), Some(v.trim().trim_matches(['"', '\'']).to_string())),
                        None => (inner.trim().to_ascii_lowercase(), None),
                    };
                    c.attrs.push((k, v));
                    rest = rest.get(end + 1..).unwrap_or("");
                }
                _ => break,
            }
        }
        c
    }

    fn matches(&self, dom: &Dom, id: NodeId) -> bool {
        let Some(tag) = dom.tag(id) else { return false };
        if self.tag.as_deref().is_some_and(|t| t != tag) {
            return false;
        }
        if self.id.as_deref().is_some_and(|want| dom.attr(id, "id") != Some(want)) {
            return false;
        }
        if !self.classes.iter().all(|c| dom.has_class(id, c)) {
            return false;
        }
        self.attrs.iter().all(|(k, v)| match (dom.attr(id, k), v) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(have), Some(want)) => have == want,
        })
    }
}

impl Selector {
    pub fn parse(s: &str) -> Selector {
        Selector { parts: s.split_whitespace().map(Compound::parse).collect() }
    }

    pub fn matches(&self, dom: &Dom, id: NodeId) -> bool {
        let Some((last, before)) = self.parts.split_last() else { return false };
        if !last.matches(dom, id) {
            return false;
        }
        let mut want = before.iter().rev().peekable();
        for a in dom.ancestors(id) {
            match want.peek() {
                Some(c) if c.matches(dom, a) => {
                    want.next();
                }
                Some(_) => {}
                None => break,
            }
        }
        want.peek().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_implied_tags_entities_and_raw_text() {
        let d = Dom::parse("<ul><li>a<li>b &amp; &hellip; &eacute;&nbsp;</ul><p>one<p>two<table><tr><td>x<td>y</table><script>if (a<b) {}</script><template><p>never</p></template>");
        let lis: Vec<_> = d.descendants(0).filter(|&n| d.is(n, "li")).collect();
        assert_eq!(lis.len(), 2);
        assert_eq!(d.text_content(lis[1]), "b & … é\u{a0}");
        assert_eq!(d.descendants(0).filter(|&n| d.is(n, "p")).count(), 2);
        assert_eq!(d.descendants(0).filter(|&n| d.is(n, "td")).count(), 2);
        let s = d.find_first("script").unwrap();
        assert_eq!(d.text_content(s), "if (a<b) {}");
        assert!(!d.text_content(0).contains("never"));
    }

    #[test]
    fn selectors() {
        let d = Dom::parse(r#"<div id="main" class="a b"><article class="markdown-body" itemprop="text"><p>x</p></article></div><p class="b">y</p>"#);
        assert_eq!(d.select(&Selector::parse("article.markdown-body")).len(), 1);
        assert_eq!(d.select(&Selector::parse("#main p")).len(), 1);
        assert_eq!(d.select(&Selector::parse("div.a.b [itemprop=text]")).len(), 1);
        assert_eq!(d.select(&Selector::parse(".b")).len(), 2);
        assert_eq!(d.select(&Selector::parse("section p")).len(), 0);
    }

    #[test]
    fn deep_nesting_is_cut_off_quickly() {
        let html = "<p>start</p>".to_string() + &"<div>".repeat(200_000) + "deep" + &"</div>".repeat(200_000);
        let t = std::time::Instant::now();
        let d = Dom::parse(&html);
        assert!(d.text_content(0).contains("start"));
        assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
        // Real nesting below the cap is kept whole.
        let ok = "<div>".repeat(500) + "inner" + &"</div>".repeat(500);
        assert!(Dom::parse(&ok).text_content(0).contains("inner"));
    }
}
