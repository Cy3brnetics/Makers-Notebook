//! The page reader: a response in, the smallest faithful text out.
//!
//! Nothing is executed or rendered. HTML is parsed by html5ever into a small
//! arena ([`dom`]); hidden elements and boilerplate are marked ([`clean`]); a
//! site adapter ([`adapters`]) or readability-style scoring ([`extract`]) finds
//! the main content; [`render`] turns it into compact Markdown with numbered
//! links. JSON, CSV, Markdown, plain text and feeds skip the HTML path
//! ([`passthrough`]).
//!
//! Modes ([`ReadMode`]), shared by the AI tool and the Web column:
//! - `min`: main content as compact Markdown, links as `text[n]`.
//! - `outline`: title and heading tree with approximate tokens per section.
//! - `section`: one section (by heading text or index), with its subsections.
//! - `data`: structured facts only ([`data`]).
//! - `query`: only the passages matching the query terms, with heading context.
//! - `links`: the numbered link list (main content, or the whole page with `all`).
//! - `full`: the whole page as text (every visible element), for comparison.
//!
//! Link numbers are the same in `min`, `section`, `query` and `links`, so a
//! model can refer to `[12]` across calls.

pub mod adapters;
pub mod clean;
pub mod data;
pub mod dom;
pub mod extract;
pub mod passthrough;
pub mod render;

use serde::{Deserialize, Serialize};
use url::Url;

use clean::Vis;
use dom::{Dom, Selector};
pub use passthrough::Kind;
use render::{block_md, block_plain, blocks_md, Block, Item, Links, Renderer, Table};
pub use render::Link;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadMode {
    #[default]
    Min,
    Outline,
    Section,
    Data,
    Query,
    Links,
    Full,
}

impl ReadMode {
    pub fn parse(s: &str) -> Option<ReadMode> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "" | "min" | "reader" | "minimal" | "text" => ReadMode::Min,
            "outline" | "toc" => ReadMode::Outline,
            "section" => ReadMode::Section,
            "data" | "facts" => ReadMode::Data,
            "query" | "search" | "find" => ReadMode::Query,
            "links" => ReadMode::Links,
            "full" | "all" => ReadMode::Full,
            _ => return None,
        })
    }

    /// Default `max_chars` per mode (small local models have small windows).
    pub fn default_max(self) -> usize {
        match self {
            ReadMode::Full => 20_000,
            ReadMode::Query => 4_000,
            _ => 6_000,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReadOptions {
    #[serde(default)]
    pub mode: ReadMode,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub section_index: Option<usize>,
    #[serde(default)]
    pub query: Option<String>,
    /// 1-based page over the mode's text.
    #[serde(default)]
    pub page: usize,
    #[serde(default)]
    pub max_chars: Option<usize>,
    /// `links` mode: every link on the page, not only the main content's.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SectionInfo {
    /// 1-based, as `section_index` takes it.
    pub index: usize,
    /// Heading level; 0 for the text before the first heading.
    pub level: u8,
    pub title: String,
    /// Tokens of this section's own text (sums to the page total).
    pub tokens: usize,
    /// Tokens including subsections (what `section` returns).
    pub tokens_with_subsections: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReadResult {
    pub url: String,
    pub title: String,
    pub mode: ReadMode,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<&'static str>,
    /// The text for this mode and page, without the link list.
    pub text: String,
    /// Approximate tokens of [`ReadResult::text_with_links`].
    pub tokens_estimate: usize,
    pub original_bytes: usize,
    pub output_bytes: usize,
    /// How much smaller than the original, e.g. `"97%"`.
    pub reduction: String,
    pub sections: Vec<SectionInfo>,
    /// Links referenced in `text` (in `links` mode: the list itself).
    pub links: Vec<Link>,
    pub truncated: bool,
    pub page: usize,
    pub pages: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl ReadResult {
    /// The text with a `[n] url` list for the links it references: what a model gets.
    pub fn text_with_links(&self) -> String {
        if self.links.is_empty() || self.mode == ReadMode::Links {
            return self.text.clone();
        }
        let list: Vec<String> = self.links.iter().map(|l| format!("[{}] {}", l.n, l.url)).collect();
        format!("{}\n\nLinks:\n{}", self.text, list.join("\n"))
    }
}

/// Approximate tokens: about four characters each.
pub fn tokens(s: &str) -> usize {
    s.chars().count().div_ceil(4)
}

fn human_tokens(n: usize) -> String {
    if n < 1000 {
        format!("~{n}")
    } else {
        format!("~{:.1}k", n as f64 / 1000.0)
    }
}

// ------------------------------------------------------------------ the document

struct Html {
    dom: Dom,
    vis: Vec<Vis>,
    text_len: Vec<usize>,
    link_len: Vec<usize>,
    boiler: Vec<bool>,
}

/// A parsed response, ready to be read in any mode.
pub struct Document {
    url: Url,
    title: String,
    kind: Kind,
    adapter: Option<&'static str>,
    original_bytes: usize,
    body: String,
    main: Vec<Block>,
    links: Vec<Link>,
    html: Option<Html>,
}

/// Blocks of an HTML fragment (raw HTML inside Markdown).
pub(crate) fn html_fragment_blocks(html: &str, base: &Url, links: &mut Links) -> Vec<Block> {
    let dom = Dom::parse(html);
    let vis = clean::visibility(&dom);
    let text_len = clean::text_lengths(&dom, &vis);
    let link_len = extract::link_lengths(&dom, &vis, &text_len);
    let body = dom.body();
    let mut r = Renderer { dom: &dom, vis: &vis, boiler: &[], text_len: &text_len, link_len: &link_len, base, links, clean: false, dropped: &[], numbered: true };
    r.render(&[body])
}

fn page_title(dom: &Dom) -> String {
    let t = dom.find_first("title").map(|t| dom.text_content(t)).unwrap_or_default();
    let t = clean::normalize(&t).split_whitespace().collect::<Vec<_>>().join(" ");
    if !t.is_empty() {
        return t;
    }
    for d in dom.descendants(0) {
        if dom.is(d, "meta") && dom.attr(d, "property") == Some("og:title") {
            if let Some(c) = dom.attr(d, "content") {
                return c.trim().to_string();
            }
        }
    }
    dom.find_first("h1").map(|h| dom.text_content(h).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

fn mark_selectors(dom: &Dom, sels: &[&str]) -> Vec<bool> {
    let mut out = vec![false; dom.nodes.len()];
    for s in sels {
        let sel = Selector::parse(s);
        for n in dom.select(&sel) {
            out[n] = true;
        }
    }
    out
}

/// Headings with nothing under them (their content was dropped: a table of
/// contents, a badge row) go too, deepest first.
fn drop_empty_headings(mut blocks: Vec<Block>) -> Vec<Block> {
    loop {
        let mut drop = None;
        for i in 0..blocks.len() {
            if let Block::Heading { level, .. } = &blocks[i] {
                let empty = match blocks.get(i + 1) {
                    None => true,
                    Some(Block::Heading { level: next, .. }) => next <= level,
                    Some(_) => false,
                };
                if empty {
                    drop = Some(i);
                    break;
                }
            }
        }
        match drop {
            Some(i) => {
                blocks.remove(i);
            }
            None => return blocks,
        }
    }
}

/// Section-level boilerplate: a heading like "Related posts" or "Share this"
/// and everything up to the next heading of the same or a higher level.
fn drop_boiler_sections(blocks: Vec<Block>) -> Vec<Block> {
    const PHRASES: &[&str] = &["related posts", "related articles", "related stories", "related content", "you may also like", "you might also like", "more from", "more stories", "more articles", "popular posts", "popular articles", "trending", "read next", "recommended", "share this", "share on", "follow us", "subscribe to", "sign up for our newsletter", "newsletter", "leave a reply", "leave a comment", "post navigation"];
    let mut out = Vec::with_capacity(blocks.len());
    let mut skipping: Option<u8> = None;
    for b in blocks {
        if let Block::Heading { level, text } = &b {
            if let Some(l) = skipping {
                if *level <= l {
                    skipping = None;
                }
            }
            let t = text.to_lowercase();
            if skipping.is_none() && PHRASES.iter().any(|p| t.starts_with(p)) && t.len() < 60 {
                skipping = Some(*level);
                continue;
            }
        }
        if skipping.is_none() {
            out.push(b);
        }
    }
    out
}

impl Document {
    pub fn new(body: &str, content_type: &str, url: &Url) -> Document {
        let kind = passthrough::detect(content_type, url, body);
        let mut doc = Document { url: url.clone(), title: String::new(), kind, adapter: None, original_bytes: body.len(), body: String::new(), main: vec![], links: vec![], html: None };
        let mut links = Links::default();
        match kind {
            Kind::Html => {
                let dom = Dom::parse(body);
                let vis = clean::visibility(&dom);
                let text_len = clean::text_lengths(&dom, &vis);
                let link_len = extract::link_lengths(&dom, &vis, &text_len);
                let boiler = clean::boilerplate(&dom, &vis, &text_len);
                doc.title = page_title(&dom);
                let adapter = adapters::pick(url, &dom);
                let dropped = adapter.map(|a| mark_selectors(&dom, a.drop())).unwrap_or_default();
                let mut r = Renderer { dom: &dom, vis: &vis, boiler: &boiler, text_len: &text_len, link_len: &link_len, base: url, links: &mut links, clean: true, dropped: &dropped, numbered: true };
                let mut blocks = None;
                if let Some(a) = adapter {
                    // Adapter content is trusted: no generic boilerplate removal inside it.
                    r.boiler = &[];
                    blocks = a.extract(&dom, &mut r).or_else(|| a.roots(&dom).map(|roots| r.render(&roots)));
                    if blocks.as_ref().is_some_and(|b| b.is_empty()) {
                        blocks = None;
                    } else {
                        doc.adapter = Some(a.name());
                    }
                    r.boiler = &boiler;
                }
                let blocks = match blocks {
                    Some(b) => b,
                    None => {
                        let ctx = extract::Ctx { dom: &dom, vis: &vis, boiler: &boiler, text_len: &text_len, link_len: &link_len };
                        let roots = extract::main_content(&ctx);
                        r.render(&roots)
                    }
                };
                doc.main = drop_empty_headings(drop_boiler_sections(blocks));
                doc.html = Some(Html { dom, vis, text_len, link_len, boiler });
            }
            Kind::Markdown => {
                doc.main = passthrough::markdown_blocks(body, url, &mut links);
                doc.title = doc.main.iter().find_map(|b| match b {
                    Block::Heading { text, .. } => Some(text.clone()),
                    _ => None,
                }).unwrap_or_default();
            }
            Kind::Text => doc.main = passthrough::text_blocks(body),
            Kind::Feed => {
                let (t, b) = passthrough::feed_blocks(body, url, &mut links);
                doc.title = t;
                doc.main = b;
            }
            Kind::Json | Kind::Csv => doc.body = body.to_string(),
        }
        if doc.title.is_empty() {
            doc.title = url.path_segments().and_then(|mut p| p.next_back().map(str::to_string)).filter(|t| !t.is_empty()).unwrap_or_else(|| url.to_string());
        }
        doc.links = links.list;
        doc
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The main content's blocks (the `min` view before pagination).
    pub fn blocks(&self) -> &[Block] {
        &self.main
    }

    fn full_blocks(&self, links: &mut Links) -> Vec<Block> {
        match &self.html {
            Some(h) => {
                let body = h.dom.body();
                let mut r = Renderer { dom: &h.dom, vis: &h.vis, boiler: &[], text_len: &h.text_len, link_len: &h.link_len, base: &self.url, links, clean: false, dropped: &[], numbered: true };
                r.render(&[body])
            }
            None => self.main.clone(),
        }
    }

    fn csv_blocks(&self, limit: Option<usize>) -> Vec<Block> {
        let rows = passthrough::csv_rows(&self.body);
        let Some((head, rest)) = rows.split_first() else { return vec![] };
        let total = rest.len();
        let n = limit.unwrap_or(total).min(total);
        let mut out = vec![Block::Table(Table { caption: String::new(), header: head.clone(), rows: rest[..n].to_vec() })];
        if n < total {
            out.push(Block::Para(format!("{total} rows × {} columns; first {n} shown. Use query to filter rows, or mode=full for all.", head.len())));
        }
        out
    }

    /// Blocks a mode works over: the main content (HTML) or everything (other kinds).
    fn source_blocks(&self) -> Vec<Block> {
        match self.kind {
            Kind::Csv => self.csv_blocks(None),
            _ => self.main.clone(),
        }
    }

    pub fn read(&self, opts: &ReadOptions) -> ReadResult {
        let max = opts.max_chars.unwrap_or(opts.mode.default_max()).max(200);
        let page = opts.page.max(1);
        let mut note: Option<String> = None;
        let mut sections_for = self.main.clone();
        let mut links_out: Option<Vec<Link>> = None;
        let text = match (opts.mode, self.kind) {
            (ReadMode::Min, Kind::Json) => json_min(&self.body),
            (ReadMode::Full, Kind::Json) => self.body.trim().to_string(),
            (ReadMode::Data, Kind::Json) => json_data(&self.body, None),
            (ReadMode::Query, Kind::Json) => json_data(&self.body, opts.query.as_deref()),
            (ReadMode::Outline | ReadMode::Section, Kind::Json) => {
                let blocks = json_sections(&self.body);
                sections_for = blocks.clone();
                if opts.mode == ReadMode::Outline {
                    outline_text(&self.title, &blocks)
                } else {
                    self.section_text(&blocks, opts, &mut note)
                }
            }
            (ReadMode::Min | ReadMode::Data, Kind::Csv) => blocks_md(&self.csv_blocks(Some(50))),
            (ReadMode::Full, Kind::Csv) => blocks_md(&self.csv_blocks(None)),
            (ReadMode::Min, _) => blocks_md(&self.main),
            (ReadMode::Full, _) => {
                let mut l = Links::default();
                let b = self.full_blocks(&mut l);
                links_out = Some(l.list);
                sections_for = b.clone();
                blocks_md(&b)
            }
            (ReadMode::Outline, _) => {
                let src = self.source_blocks();
                sections_for = src.clone();
                outline_text(&self.title, &src)
            }
            (ReadMode::Section, _) => {
                let src = self.source_blocks();
                sections_for = src.clone();
                self.section_text(&src, opts, &mut note)
            }
            (ReadMode::Data, _) => blocks_md(&self.data_blocks()),
            (ReadMode::Query, _) => {
                let src = self.source_blocks();
                query_text(&self.title, &src, opts.query.as_deref().unwrap_or(""), max, &mut note)
            }
            (ReadMode::Links, _) => {
                let list = if opts.all {
                    let mut l = Links::default();
                    self.full_blocks(&mut l);
                    l.list
                } else {
                    self.links.clone()
                };
                let text = if list.is_empty() { "(no links)".to_string() } else { list.iter().map(|l| format!("[{}] {} — {}", l.n, if l.text.is_empty() { "(no text)" } else { &l.text }, l.url)).collect::<Vec<_>>().join("\n") };
                links_out = Some(list);
                text
            }
        };
        let pages_v = paginate(&text, max);
        let pages = pages_v.len().max(1);
        let page = page.min(pages);
        let body = pages_v.get(page - 1).cloned().unwrap_or_default();
        let truncated = page < pages;
        let all_links = links_out.unwrap_or_else(|| self.links.clone());
        let links = if opts.mode == ReadMode::Links { paged_links(&all_links, &body) } else { referenced(&all_links, &body) };
        let next = if truncated {
            Some(match opts.mode {
                ReadMode::Section | ReadMode::Query => format!("page {page} of {pages}: call again with page={}", page + 1),
                ReadMode::Outline => format!("page {page} of {pages}: page={}", page + 1),
                _ => format!("page {page} of {pages}: call again with page={}, or use mode=outline then section=<heading> to read one part", page + 1),
            })
        } else {
            note
        };
        let sections = section_infos(&sections_for);
        let mut out = ReadResult {
            url: self.url.to_string(),
            title: self.title.clone(),
            mode: opts.mode,
            kind: self.kind,
            adapter: self.adapter,
            text: body,
            tokens_estimate: 0,
            original_bytes: self.original_bytes,
            output_bytes: 0,
            reduction: String::new(),
            sections,
            links,
            truncated,
            page,
            pages,
            next,
        };
        let full = out.text_with_links();
        out.output_bytes = full.len();
        out.tokens_estimate = tokens(&full);
        out.reduction = reduction(self.original_bytes, out.output_bytes);
        out
    }

    fn data_blocks(&self) -> Vec<Block> {
        let mut out = Vec::new();
        let Some(h) = &self.html else {
            let kv = data::label_values(&self.main);
            if !kv.is_empty() {
                out.push(Block::Defs(kv));
            }
            out.extend(self.main.iter().filter(|b| matches!(b, Block::Table(_) | Block::Defs(_))).cloned());
            if out.is_empty() {
                out.push(Block::Para("(no structured data)".into()));
            }
            return out;
        };
        let mut meta = vec![("title".to_string(), self.title.clone()), ("url".to_string(), self.url.to_string())];
        meta.extend(data::meta_facts(&h.dom));
        out.push(Block::Defs(meta.clone()));
        // Values already given (a JSON-LD description repeating the meta one) are not repeated.
        let mut given: Vec<String> = meta.iter().map(|(_, v)| v.chars().take(80).collect()).collect();
        for (ty, facts) in data::json_ld(&h.dom) {
            let facts: Vec<(String, String)> = facts
                .into_iter()
                .filter(|(_, v)| {
                    let head: String = v.chars().take(80).collect();
                    if v.chars().count() > 40 && given.contains(&head) {
                        return false;
                    }
                    given.push(head);
                    true
                })
                .collect();
            if !facts.is_empty() {
                out.push(Block::Heading { level: 2, text: ty });
                out.push(Block::Defs(facts));
            }
        }
        let micro = data::microdata(&h.dom, &h.vis);
        if !micro.is_empty() {
            out.push(Block::Heading { level: 2, text: "Microdata".into() });
            out.push(Block::Defs(micro));
        }
        let mut facts = data::label_values(&self.main);
        for b in &self.main {
            if let Block::Defs(p) = b {
                facts.extend(p.iter().filter(|(k, v)| !k.is_empty() && !v.is_empty() && v.chars().count() <= 200).cloned());
            }
        }
        let mut seen = std::collections::HashSet::new();
        facts = facts.into_iter().map(|(k, v)| (data::strip_markers(&k), data::strip_markers(&v))).collect();
        facts.retain(|f| seen.insert(f.clone()));
        if !facts.is_empty() {
            out.push(Block::Heading { level: 2, text: "Facts".into() });
            out.push(Block::Defs(facts.into_iter().take(80).collect()));
        }
        let mut throwaway = Links::default();
        let mut r = Renderer { dom: &h.dom, vis: &h.vis, boiler: &[], text_len: &h.text_len, link_len: &h.link_len, base: &self.url, links: &mut throwaway, clean: false, dropped: &[], numbered: false };
        let mut n = 0;
        let mut tables_seen: Vec<Table> = Vec::new();
        for t in data::tables_in(&h.dom, &h.vis, &h.boiler) {
            if r.is_layout_table(t) {
                continue;
            }
            let Some(Block::Table(mut table)) = r.render(&[t]).into_iter().find(|b| matches!(b, Block::Table(_))) else { continue };
            // The same table twice (mobile and desktop copies).
            if tables_seen.contains(&table) {
                continue;
            }
            tables_seen.push(table.clone());
            n += 1;
            if n > 20 {
                break;
            }
            let label = if table.caption.is_empty() { format!("Table {n}") } else { format!("Table {n}: {}", table.caption) };
            out.push(Block::Heading { level: 2, text: label });
            if let Some(kv) = data::kv_pairs(&table) {
                out.push(Block::Defs(kv.into_iter().take(100).collect()));
            } else {
                let total = table.rows.len();
                table.rows.truncate(60);
                table.caption.clear();
                out.push(Block::Table(table));
                if total > 60 {
                    out.push(Block::Para(format!("({} more rows)", total - 60)));
                }
            }
        }
        out
    }

    fn section_text(&self, blocks: &[Block], opts: &ReadOptions, note: &mut Option<String>) -> String {
        let secs = sections(blocks);
        let found = match (&opts.section_index, &opts.section) {
            (Some(i), _) => secs.get(i.saturating_sub(1)),
            (None, Some(name)) => find_section(&secs, name),
            (None, None) => None,
        };
        match found {
            Some(s) => blocks_md(&blocks[s.start..s.all_end]),
            None => {
                let want = opts.section.clone().or_else(|| opts.section_index.map(|i| format!("#{i}"))).unwrap_or_else(|| "(none given)".into());
                *note = Some(format!("no section {want:?}; pick one from the outline"));
                format!("No section matching {want:?}.\n\n{}", outline_text(&self.title, blocks))
            }
        }
    }
}

/// Read a response in one go.
pub fn read_page(body: &str, content_type: &str, url: &Url, opts: &ReadOptions) -> ReadResult {
    Document::new(body, content_type, url).read(opts)
}

fn reduction(original: usize, out: usize) -> String {
    if original == 0 || out >= original {
        return "0%".into();
    }
    let r = 100.0 * (1.0 - out as f64 / original as f64);
    if r >= 99.95 {
        "99.9%".into()
    } else if r >= 10.0 {
        format!("{}%", r.floor() as u64)
    } else {
        format!("{r:.1}%")
    }
}

/// Links whose `[n]` appears in the text (outside code, where `buf[3]` is an index).
fn referenced(all: &[Link], text: &str) -> Vec<Link> {
    let mut used = vec![false; all.len() + 1];
    let b = text.as_bytes();
    let mut i = 0;
    let mut fenced = false;
    let mut inline = false;
    while i < b.len() {
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            if run >= 3 && (i == 0 || b[i - 1] == b'\n') {
                fenced = !fenced;
            } else if !fenced {
                inline = !inline;
            }
            i += run;
            continue;
        }
        if b[i] == b'\n' {
            inline = false;
        }
        if fenced || inline {
            i += 1;
            continue;
        }
        if b[i] == b'[' {
            let j = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if j > 0 && j < 6 && b.get(i + 1 + j) == Some(&b']') {
                if let Ok(n) = text[i + 1..i + 1 + j].parse::<usize>() {
                    if n >= 1 && n <= all.len() {
                        used[n] = true;
                    }
                }
                i += j + 2;
                continue;
            }
        }
        i += 1;
    }
    all.iter().filter(|l| used[l.n]).cloned().collect()
}

/// In `links` mode, the links listed on this page of the text.
fn paged_links(all: &[Link], text: &str) -> Vec<Link> {
    let ns: Vec<usize> = text.lines().filter_map(|l| l.strip_prefix('[').and_then(|r| r.split(']').next()).and_then(|n| n.parse().ok())).collect();
    all.iter().filter(|l| ns.contains(&l.n)).cloned().collect()
}

/// Split text into pages of at most `max` characters, at block boundaries
/// when possible, then at lines, then at characters.
pub fn paginate(text: &str, max: usize) -> Vec<String> {
    let mut pages = Vec::new();
    let mut cur = String::new();
    let push_piece = |piece: &str, sep: &str, cur: &mut String, pages: &mut Vec<String>| {
        let need = piece.chars().count() + if cur.is_empty() { 0 } else { sep.len() };
        if cur.chars().count() + need > max && !cur.is_empty() {
            pages.push(std::mem::take(cur));
        }
        if !cur.is_empty() {
            cur.push_str(sep);
        }
        cur.push_str(piece);
    };
    for block in text.split("\n\n") {
        if block.chars().count() <= max {
            push_piece(block, "\n\n", &mut cur, &mut pages);
            continue;
        }
        for line in block.split('\n') {
            if line.chars().count() <= max {
                push_piece(line, "\n", &mut cur, &mut pages);
                continue;
            }
            let chars: Vec<char> = line.chars().collect();
            for chunk in chars.chunks(max) {
                let s: String = chunk.iter().collect();
                push_piece(&s, "\n", &mut cur, &mut pages);
            }
        }
    }
    if !cur.is_empty() || pages.is_empty() {
        pages.push(cur);
    }
    pages
}

// ------------------------------------------------------------------ sections and outline

struct Sec {
    start: usize,
    own_end: usize,
    all_end: usize,
    level: u8,
    title: String,
}

fn sections(blocks: &[Block]) -> Vec<Sec> {
    let heads: Vec<(usize, u8, String)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match b {
            Block::Heading { level, text } => Some((i, *level, text.clone())),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    let first = heads.first().map(|h| h.0).unwrap_or(blocks.len());
    if first > 0 {
        out.push(Sec { start: 0, own_end: first, all_end: first, level: 0, title: "(intro)".into() });
    }
    for (k, (i, level, title)) in heads.iter().enumerate() {
        let own_end = heads.get(k + 1).map(|h| h.0).unwrap_or(blocks.len());
        let all_end = heads[k + 1..].iter().find(|h| h.1 <= *level).map(|h| h.0).unwrap_or(blocks.len());
        out.push(Sec { start: *i, own_end, all_end, level: *level, title: title.clone() });
    }
    out
}

fn section_infos(blocks: &[Block]) -> Vec<SectionInfo> {
    sections(blocks).iter().enumerate().map(|(i, s)| SectionInfo { index: i + 1, level: s.level, title: s.title.clone(), tokens: tokens(&blocks_md(&blocks[s.start..s.own_end])), tokens_with_subsections: tokens(&blocks_md(&blocks[s.start..s.all_end])) }).collect()
}

fn find_section<'a>(secs: &'a [Sec], name: &str) -> Option<&'a Sec> {
    let n = name.trim().trim_start_matches('#').trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    let t = |s: &Sec| s.title.to_lowercase();
    secs.iter().find(|s| t(s) == n).or_else(|| secs.iter().find(|s| t(s).starts_with(&n))).or_else(|| secs.iter().find(|s| t(s).contains(&n)))
}

fn outline_text(title: &str, blocks: &[Block]) -> String {
    let infos = section_infos(blocks);
    let total: usize = infos.iter().map(|s| s.tokens).sum();
    let mut s = format!("# {title}\n{} sections, {} tokens in all. Read one with mode=section and section=<title> or section_index=<n>.\n", infos.len(), human_tokens(total));
    let min_level = infos.iter().filter(|i| i.level > 0).map(|i| i.level).min().unwrap_or(1);
    for i in &infos {
        let indent = "  ".repeat(i.level.saturating_sub(min_level) as usize);
        let sub = if i.tokens_with_subsections > i.tokens { format!(" (+subsections {})", human_tokens(i.tokens_with_subsections)) } else { String::new() };
        s.push_str(&format!("\n{}. {indent}{} {}{sub}", i.index, i.title, human_tokens(i.tokens)));
    }
    s
}

// ------------------------------------------------------------------ query

const STOP: &[&str] = &["the", "a", "an", "of", "to", "in", "on", "for", "and", "or", "is", "are", "what", "how", "with", "by", "at", "from", "does", "do", "i", "my", "it", "this", "that", "be", "can", "which", "when", "where", "why", "who", "as", "into", "about", "use", "using", "vs"];

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_' || c == '-' || c == '+' || c == '#')).map(|w| w.trim_matches(['.', '-', '+', '_']).to_string()).filter(|w| !w.is_empty()).collect()
}

pub fn query_terms(q: &str) -> Vec<String> {
    let mut t: Vec<String> = words(q).into_iter().filter(|w| !STOP.contains(&w.as_str()) && (w.chars().count() >= 2 || w.chars().all(|c| c.is_ascii_digit()))).collect();
    t.dedup();
    t
}

fn word_matches(word: &str, term: &str) -> bool {
    if word == term {
        return true;
    }
    // "gpio3" must not match "gpio34"; "gpio" must not match "gpio34".
    if term.ends_with(|c: char| c.is_ascii_digit()) {
        return word.strip_prefix(term).is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit()) && !r.starts_with(|c: char| c.is_alphanumeric()) || r.is_empty());
    }
    const SUFFIX: &[&str] = &["s", "es", "ed", "d", "ing", "er", "ers", "ly"];
    let stem = |long: &str, short: &str| short.chars().count() >= 3 && long.strip_prefix(short).is_some_and(|r| SUFFIX.contains(&r) || r.starts_with(['_', '-', '.']));
    stem(word, term) || stem(term, word)
}

/// Occurrences of each term in a text.
fn term_counts(text: &str, terms: &[String]) -> Vec<usize> {
    let ws = words(text);
    terms.iter().map(|t| ws.iter().filter(|w| word_matches(w, t)).count()).collect()
}

/// (distinct terms matched, occurrences)
fn match_score(text: &str, terms: &[String]) -> (usize, usize) {
    let c = term_counts(text, terms);
    (c.iter().filter(|&&n| n > 0).count(), c.iter().map(|&n| n.min(5)).sum())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unit {
    Block(usize),
    Item(usize, usize),
    Row(usize, usize),
    Def(usize, usize),
}

fn unit_text(blocks: &[Block], u: Unit) -> String {
    match u {
        Unit::Block(b) => block_plain(&blocks[b]),
        Unit::Item(b, i) => match &blocks[b] {
            Block::List(items) => items[i].text.clone(),
            _ => String::new(),
        },
        Unit::Row(b, r) => match &blocks[b] {
            Block::Table(t) => t.rows[r].join(" "),
            _ => String::new(),
        },
        Unit::Def(b, i) => match &blocks[b] {
            Block::Defs(p) => format!("{}: {}", p[i].0, p[i].1),
            _ => String::new(),
        },
    }
}

fn query_text(title: &str, blocks: &[Block], q: &str, max: usize, note: &mut Option<String>) -> String {
    let terms = query_terms(q);
    if terms.is_empty() {
        *note = Some("query mode needs query terms".into());
        return format!("No query given.\n\n{}", outline_text(title, blocks));
    }
    // Heading path for each block, and its nearest heading.
    let mut path: Vec<(u8, String)> = Vec::new();
    let mut paths: Vec<String> = Vec::with_capacity(blocks.len());
    let mut nearest: Vec<Option<usize>> = Vec::with_capacity(blocks.len());
    let mut near = None;
    for (i, b) in blocks.iter().enumerate() {
        if let Block::Heading { level, text } = b {
            while path.last().is_some_and(|(l, _)| *l >= *level) {
                path.pop();
            }
            path.push((*level, text.clone()));
            near = Some(i);
        }
        paths.push(path.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" > "));
        nearest.push(near);
    }
    // The page-title heading (the only one at the top level) is context for everything, so it scores nothing.
    let top = blocks.iter().filter_map(|b| if let Block::Heading { level, .. } = b { Some(*level) } else { None }).min();
    let tops = blocks.iter().filter(|b| matches!(b, Block::Heading { level, .. } if Some(*level) == top)).count();
    let mut all_units: Vec<Unit> = Vec::new();
    for (bi, b) in blocks.iter().enumerate() {
        match b {
            Block::Heading { .. } => {}
            Block::List(items) => all_units.extend((0..items.len()).map(|i| Unit::Item(bi, i))),
            Block::Table(t) => all_units.extend((0..t.rows.len()).map(|r| Unit::Row(bi, r))),
            Block::Defs(p) => all_units.extend((0..p.len()).map(|i| Unit::Def(bi, i))),
            _ => all_units.push(Unit::Block(bi)),
        }
    }
    let counts: Vec<Vec<usize>> = all_units.iter().map(|u| term_counts(&unit_text(blocks, *u), &terms)).collect();
    // Rare terms weigh more (idf over the page's passages).
    let n = all_units.len().max(1) as f64;
    let weight: Vec<f64> = (0..terms.len()).map(|t| {
        let df = counts.iter().filter(|c| c[t] > 0).count() as f64;
        (1.0 + (n / (1.0 + df)).ln()).max(0.3)
    }).collect();
    let mut units: Vec<(Unit, f64)> = Vec::new();
    for (k, u) in all_units.iter().enumerate() {
        let bi = unit_block(*u);
        let head = nearest[bi].and_then(|h| match &blocks[h] {
            Block::Heading { level, text } if !(Some(*level) == top && tops == 1) => Some(text.clone()),
            _ => None,
        });
        let hc = head.map(|h| term_counts(&h, &terms)).unwrap_or_else(|| vec![0; terms.len()]);
        let c = &counts[k];
        let mut s = 0.0;
        let mut hit = 0;
        for t in 0..terms.len() {
            if c[t] > 0 {
                hit += 1;
                s += weight[t] * (1.0 + 0.3 * (c[t].min(4) - 1) as f64);
            } else if hc[t] > 0 {
                hit += 1;
                s += weight[t] * 0.75;
            }
        }
        if s == 0.0 {
            continue;
        }
        if hit == terms.len() && terms.len() > 1 {
            s *= 1.5;
        }
        units.push((*u, s));
    }
    // Weak matches (one common word) only when nothing better exists.
    let best = units.iter().map(|u| u.1).fold(0.0, f64::max);
    units.retain(|u| u.1 >= best * 0.15);
    let matched = units.len();
    if matched == 0 {
        *note = Some(format!("nothing matched {q:?}"));
        return format!("No passages match {q:?}.\n\n{}", outline_text(title, blocks));
    }
    // Rank, then keep the best within the budget, then print in page order.
    let mut ranked = units.clone();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(unit_key(a.0).cmp(&unit_key(b.0))));
    let mut picked: Vec<Unit> = Vec::new();
    let mut used = title.len() + q.len() + 40;
    for (u, _) in &ranked {
        let cost = unit_text(blocks, *u).chars().count() + 8 + paths[unit_block(*u)].len() / 3;
        if used + cost > max && !picked.is_empty() {
            continue;
        }
        used += cost;
        picked.push(*u);
    }
    picked.sort_by_key(|u| unit_key(*u));
    let shown = picked.len();
    let mut out = format!("# {title}\nQuery: {q} ({shown} of {matched} matching passages, in page order)");
    let mut last_path = String::new();
    let mut i = 0;
    while i < picked.len() {
        let bi = unit_block(picked[i]);
        if !paths[bi].is_empty() && paths[bi] != last_path {
            out.push_str(&format!("\n\n## {}", paths[bi]));
            last_path = paths[bi].clone();
        }
        // Group the units of one block.
        let mut j = i;
        while j < picked.len() && unit_block(picked[j]) == bi {
            j += 1;
        }
        let group = &picked[i..j];
        let md = match &blocks[bi] {
            Block::List(items) => block_md(&Block::List(group.iter().filter_map(|u| if let Unit::Item(_, k) = u { Some(Item { depth: 0, ..items[*k].clone() }) } else { None }).collect())),
            Block::Table(t) => block_md(&Block::Table(Table { caption: t.caption.clone(), header: t.header.clone(), rows: group.iter().filter_map(|u| if let Unit::Row(_, r) = u { Some(t.rows[*r].clone()) } else { None }).collect() })),
            Block::Defs(p) => block_md(&Block::Defs(group.iter().filter_map(|u| if let Unit::Def(_, k) = u { Some(p[*k].clone()) } else { None }).collect())),
            b => block_md(b),
        };
        out.push_str("\n\n");
        out.push_str(&md);
        i = j;
    }
    if shown < matched {
        *note = Some(format!("{} more matching passages did not fit; raise max_chars or narrow the query", matched - shown));
    }
    out
}

/// Page order: block, then position inside it.
fn unit_key(u: Unit) -> (usize, usize) {
    match u {
        Unit::Block(b) => (b, 0),
        Unit::Item(b, i) | Unit::Row(b, i) | Unit::Def(b, i) => (b, i),
    }
}

fn unit_block(u: Unit) -> usize {
    match u {
        Unit::Block(b) | Unit::Item(b, _) | Unit::Row(b, _) | Unit::Def(b, _) => b,
    }
}

// ------------------------------------------------------------------ JSON views

fn json_min(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => passthrough::json_prune(v).map(|v| v.to_string()).unwrap_or_default(),
        Err(_) => body.trim().to_string(),
    }
}

fn json_data(body: &str, query: Option<&str>) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return body.trim().to_string() };
    let Some(v) = passthrough::json_prune(v) else { return String::new() };
    let mut lines = Vec::new();
    passthrough::json_lines(&v, "", &mut lines, 0);
    let terms = query.map(query_terms).unwrap_or_default();
    lines.into_iter().filter(|(k, val)| terms.is_empty() || match_score(&format!("{k} {val}"), &terms).0 > 0).map(|(k, val)| if k.is_empty() { val } else { format!("{k}: {val}") }).collect::<Vec<_>>().join("\n")
}

fn json_sections(body: &str) -> Vec<Block> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return vec![Block::Para(body.trim().to_string())] };
    match passthrough::json_prune(v) {
        Some(serde_json::Value::Object(o)) => o.into_iter().flat_map(|(k, v)| [Block::Heading { level: 1, text: k }, Block::Code { lang: "json".into(), text: v.to_string() }]).collect(),
        Some(v) => vec![Block::Code { lang: "json".into(), text: v.to_string() }],
        None => vec![],
    }
}

#[cfg(test)]
mod tests;
