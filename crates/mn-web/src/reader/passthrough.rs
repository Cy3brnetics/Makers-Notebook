//! Responses that are not HTML are not HTML-parsed: Markdown and plain text
//! become blocks directly (so outline, section and query still work), JSON is
//! minified with nulls and empties pruned, CSV becomes a table, and RSS/Atom
//! feeds become a list of entries.

use serde_json::Value;
use url::Url;

use super::render::{is_badge, meaningful_alt, Block, Item, Links, Table};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Html,
    Markdown,
    Text,
    Json,
    Csv,
    Feed,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Html => "html",
            Kind::Markdown => "markdown",
            Kind::Text => "text",
            Kind::Json => "json",
            Kind::Csv => "csv",
            Kind::Feed => "feed",
        }
    }
}

/// What a response is, from its content type, URL and first bytes.
pub fn detect(content_type: &str, url: &Url, body: &str) -> Kind {
    let ct = content_type.to_ascii_lowercase();
    let path = url.path().to_ascii_lowercase();
    let head: String = body.trim_start().chars().take(400).collect::<String>().to_ascii_lowercase();
    let ext = |e: &[&str]| e.iter().any(|x| path.ends_with(x));
    if ct.contains("json") || (ct.is_empty() || ct.starts_with("text/plain")) && (head.starts_with('{') || head.starts_with('[')) && serde_json::from_str::<Value>(body).is_ok() {
        return Kind::Json;
    }
    if ct.contains("rss") || ct.contains("atom") || (ct.contains("xml") && (head.contains("<rss") || head.contains("<feed") || head.contains("<rdf:rdf"))) {
        return Kind::Feed;
    }
    if ct.contains("html") || ct.contains("xhtml") {
        return Kind::Html;
    }
    if ct.contains("csv") || ct.contains("tab-separated") || ext(&[".csv", ".tsv"]) {
        return Kind::Csv;
    }
    if ct.contains("markdown") || ext(&[".md", ".markdown", ".mdx", ".mkd"]) {
        return Kind::Markdown;
    }
    if head.starts_with("<!doctype html") || head.starts_with("<html") || (ct.is_empty() && head.contains("<body")) {
        return Kind::Html;
    }
    if head.starts_with("<?xml") && (head.contains("<rss") || head.contains("<feed")) {
        return Kind::Feed;
    }
    // README-ish plain text served as text/plain (raw.githubusercontent.com does this).
    if ct.starts_with("text/plain") && ext(&["readme", ".rst", ".txt"]) {
        return if body.lines().any(|l| l.starts_with("# ") || l.starts_with("## ")) { Kind::Markdown } else { Kind::Text };
    }
    Kind::Text
}

// ------------------------------------------------------------------ markdown

/// Inline Markdown → compact text: links numbered, images to `[img: alt]`
/// (badges dropped), `**`/`__` emphasis and inline HTML tags removed.
pub fn md_inline(s: &str, base: &Url, links: &mut Links, defs: &[(String, String)]) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Inline code: copy verbatim.
        if c == '`' {
            let run = chars[i..].iter().take_while(|&&x| x == '`').count();
            let fence: String = "`".repeat(run);
            let rest: String = chars[i + run..].iter().collect();
            if let Some(end) = rest.find(&fence) {
                out.push_str(&fence);
                out.push_str(&rest[..end]);
                out.push_str(&fence);
                i += run + rest[..end].chars().count() + run;
                continue;
            }
        }
        if c == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some((alt, target, used)) = bracket_link(&chars[i + 1..], defs) {
                let src = target.split_whitespace().next().unwrap_or("");
                if !is_badge(src) && meaningful_alt(&alt) {
                    out.push_str(&format!("[img: {}]", alt.trim()));
                }
                i += 1 + used;
                continue;
            }
        }
        if c == '[' {
            if let Some((text, target, used)) = bracket_link(&chars[i..], defs) {
                let inner = md_inline(&text, base, links, defs);
                let href = target.split_whitespace().next().unwrap_or("").trim_matches(['<', '>']);
                let inner = inner.trim();
                match super::render::link_target(base, href) {
                    Some(u) if !inner.is_empty() => {
                        let n = links.add(&u, inner);
                        out.push_str(inner);
                        out.push_str(&format!("[{n}]"));
                    }
                    _ => out.push_str(inner),
                }
                i += used;
                continue;
            }
        }
        if c == '<' {
            let rest: String = chars[i..chars.len().min(i + 400)].iter().collect();
            if let Some(end) = rest.find('>') {
                let tag = &rest[1..end];
                let is_tag = tag.starts_with('/') || tag.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if tag.starts_with("http://") || tag.starts_with("https://") {
                    // An autolink.
                    if let Some(u) = super::render::link_target(base, tag) {
                        let n = links.add(&u, tag);
                        out.push_str(&format!("{tag}[{n}]"));
                    }
                    i += tag.chars().count() + 2;
                    continue;
                }
                if is_tag && !tag.contains('\n') {
                    let lower = tag.to_ascii_lowercase();
                    if lower.starts_with("img") {
                        if let Some(alt) = html_attr(tag, "alt") {
                            if meaningful_alt(&alt) && !html_attr(tag, "src").is_some_and(|s| is_badge(&s)) {
                                out.push_str(&format!("[img: {}]", alt.trim()));
                            }
                        }
                    } else if lower == "br" || lower == "br/" || lower == "br /" {
                        out.push(' ');
                    }
                    i += tag.chars().count() + 2;
                    continue;
                }
            }
        }
        if (c == '*' || c == '_') && chars.get(i + 1) == Some(&c) {
            i += 2;
            continue;
        }
        if c == '\\' && chars.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    super::clean::normalize(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `[text](target)` or `[text][ref]` at the start of `c`: (text, target, chars used).
fn bracket_link(c: &[char], defs: &[(String, String)]) -> Option<(String, String, usize)> {
    let mut depth = 0;
    let mut end = None;
    for (j, &ch) in c.iter().enumerate() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(j);
                    break;
                }
            }
            '\n' if j > 300 => return None,
            _ => {}
        }
    }
    let end = end?;
    let text: String = c[1..end].iter().collect();
    match c.get(end + 1) {
        Some('(') => {
            let mut d = 0;
            for (j, &ch) in c[end + 1..].iter().enumerate() {
                match ch {
                    '(' => d += 1,
                    ')' => {
                        d -= 1;
                        if d == 0 {
                            let target: String = c[end + 2..end + 1 + j].iter().collect();
                            return Some((text, target, end + 2 + j));
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        Some('[') => {
            let close = c[end + 2..].iter().position(|&x| x == ']')?;
            let r: String = c[end + 2..end + 2 + close].iter().collect();
            let key = if r.is_empty() { text.to_lowercase() } else { r.to_lowercase() };
            let target = defs.iter().find(|(k, _)| *k == key)?.1.clone();
            Some((text, target, end + 3 + close))
        }
        _ => {
            let key = text.to_lowercase();
            defs.iter().find(|(k, _)| *k == key).map(|(_, t)| (text.clone(), t.clone(), end + 1))
        }
    }
}

fn html_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        let before = lower[..at].chars().last().unwrap_or(' ');
        let after = tag[at + name.len()..].trim_start();
        if before.is_whitespace() && after.starts_with('=') {
            let v = after[1..].trim_start();
            let (q, body) = match v.chars().next() {
                Some(c @ ('"' | '\'')) => (Some(c), &v[1..]),
                _ => (None, v),
            };
            let end = match q {
                Some(c) => body.find(c).unwrap_or(body.len()),
                None => body.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(body.len()),
            };
            return Some(body[..end].to_string());
        }
        from = at + name.len();
    }
    None
}

fn is_table_sep(l: &str) -> bool {
    let t = l.trim().trim_matches('|');
    !t.is_empty() && t.contains('-') && t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' '))
}

fn split_row(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in t.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            cur.push(c);
            esc = true;
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn list_marker(l: &str) -> Option<(usize, Option<u32>, &str)> {
    let indent = l.len() - l.trim_start().len();
    let t = l.trim_start();
    for m in ["- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some((indent, None, r));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 10 {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((indent, t[..digits].parse().ok(), r));
        }
    }
    None
}

/// Markdown → blocks. HTML blocks inside it go through the HTML renderer.
pub fn markdown_blocks(src: &str, base: &Url, links: &mut Links) -> Vec<Block> {
    let lines: Vec<&str> = src.lines().collect();
    // Reference definitions: `[ref]: url "title"`.
    let mut defs: Vec<(String, String)> = Vec::new();
    let mut is_def = vec![false; lines.len()];
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with('[') && !t.starts_with("[^") {
            if let Some(close) = t.find("]:") {
                let key = t[1..close].to_lowercase();
                let url = t[close + 2..].split_whitespace().next().unwrap_or("").trim_matches(['<', '>']).to_string();
                if !url.is_empty() {
                    defs.push((key, url));
                    is_def[i] = true;
                }
            }
        }
    }
    let mut out: Vec<Block> = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    let flush_para = |para: &mut Vec<&str>, out: &mut Vec<Block>, links: &mut Links| {
        if !para.is_empty() {
            let t = md_inline(&para.join(" "), base, links, &defs);
            if !t.is_empty() {
                out.push(Block::Para(t));
            }
            para.clear();
        }
    };
    let flush_items = |items: &mut Vec<Item>, out: &mut Vec<Block>| {
        if !items.is_empty() {
            out.push(Block::List(std::mem::take(items)));
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim();
        if is_def[i] {
            i += 1;
            continue;
        }
        // Fenced code.
        let fence = if t.starts_with("```") { Some("```") } else if t.starts_with("~~~") { Some("~~~") } else { None };
        if let Some(f) = fence {
            flush_para(&mut para, &mut out, links);
            flush_items(&mut items, &mut out);
            let lang = t.trim_start_matches(['`', '~']).split([' ', '{', ',']).next().unwrap_or("").trim().to_ascii_lowercase();
            let indent = l.len() - l.trim_start().len();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(f) {
                let cl = lines[i];
                let strip = cl.len() - cl.trim_start().len();
                code.push(&cl[strip.min(indent)..]);
                i += 1;
            }
            i += 1;
            out.push(Block::Code { lang, text: code.join("\n").trim_end().to_string() });
            continue;
        }
        if t.is_empty() {
            flush_para(&mut para, &mut out, links);
            i += 1;
            continue;
        }
        // ATX heading.
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush_para(&mut para, &mut out, links);
            flush_items(&mut items, &mut out);
            let text = md_inline(t[hashes..].trim().trim_end_matches('#').trim(), base, links, &defs);
            if !text.is_empty() {
                out.push(Block::Heading { level: hashes as u8, text });
            }
            i += 1;
            continue;
        }
        // Setext heading.
        if !para.is_empty() && items.is_empty() && (t.chars().all(|c| c == '=') || (t.chars().all(|c| c == '-') && t.len() >= 2)) && para.len() == 1 {
            let level = if t.starts_with('=') { 1 } else { 2 };
            let text = md_inline(para[0].trim(), base, links, &defs);
            para.clear();
            out.push(Block::Heading { level, text });
            i += 1;
            continue;
        }
        // Table.
        if t.contains('|') && lines.get(i + 1).is_some_and(|n| is_table_sep(n)) {
            flush_para(&mut para, &mut out, links);
            flush_items(&mut items, &mut out);
            let header: Vec<String> = split_row(t).iter().map(|c| md_inline(c, base, links, &defs).replace('|', "\\|")).collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_row(lines[i]).iter().map(|c| md_inline(c, base, links, &defs).replace('|', "\\|")).collect());
                i += 1;
            }
            out.push(Block::Table(Table { caption: String::new(), header, rows }));
            continue;
        }
        // Thematic break.
        if t.len() >= 3 && (t.chars().all(|c| c == '-' || c == ' ') || t.chars().all(|c| c == '*' || c == ' ') || t.chars().all(|c| c == '_' || c == ' ')) {
            flush_para(&mut para, &mut out, links);
            flush_items(&mut items, &mut out);
            i += 1;
            continue;
        }
        // Quote.
        if let Some(q) = t.strip_prefix('>') {
            flush_para(&mut para, &mut out, links);
            flush_items(&mut items, &mut out);
            let mut ql = vec![q.strip_prefix(' ').unwrap_or(q).to_string()];
            i += 1;
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let r = lines[i].trim_start()[1..].to_string();
                ql.push(r.strip_prefix(' ').map(str::to_string).unwrap_or(r));
                i += 1;
            }
            let inner = markdown_blocks(&ql.join("\n"), base, links);
            if !inner.is_empty() {
                out.push(Block::Quote(inner));
            }
            continue;
        }
        // List item.
        if let Some((indent, marker, rest)) = list_marker(l) {
            flush_para(&mut para, &mut out, links);
            let mut text = rest.to_string();
            i += 1;
            // Lazy continuation lines.
            while i < lines.len() {
                let n = lines[i];
                if n.trim().is_empty() || list_marker(n).is_some() || n.trim_start().starts_with("```") || n.trim_start().starts_with('#') {
                    break;
                }
                text.push(' ');
                text.push_str(n.trim());
                i += 1;
            }
            let text = md_inline(&text, base, links, &defs);
            if !text.is_empty() {
                items.push(Item { depth: indent / 2, marker, text });
            }
            continue;
        }
        // A block of raw HTML (README banners, <details>, tables).
        if t.starts_with('<') && para.is_empty() {
            flush_items(&mut items, &mut out);
            let mut html = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                html.push(lines[i]);
                i += 1;
            }
            out.extend(super::html_fragment_blocks(&html.join("\n"), base, links));
            continue;
        }
        if !items.is_empty() && l.starts_with(' ') {
            // Continuation paragraph of a list item.
            if let Some(last) = items.last_mut() {
                last.text.push(' ');
                last.text.push_str(&md_inline(t, base, links, &defs));
            }
            i += 1;
            continue;
        }
        flush_items(&mut items, &mut out);
        para.push(t);
        i += 1;
    }
    flush_para(&mut para, &mut out, links);
    flush_items(&mut items, &mut out);
    out
}

/// Plain text: paragraphs split on blank lines, whitespace collapsed (but
/// indented or wide-spaced blocks keep their shape as code).
pub fn text_blocks(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    for p in src.split("\n\n") {
        let p = p.trim_matches('\n');
        if p.trim().is_empty() {
            continue;
        }
        let shaped = p.lines().filter(|l| l.starts_with("    ") || l.starts_with('\t') || l.contains("   ")).count() * 2 > p.lines().count();
        if shaped {
            out.push(Block::Code { lang: String::new(), text: p.trim_end().to_string() });
        } else {
            out.push(Block::Para(super::clean::normalize(p).split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    out
}

// ------------------------------------------------------------------ JSON

/// Remove nulls, empty strings, empty arrays and empty objects, recursively.
pub fn json_prune(v: Value) -> Option<Value> {
    match v {
        Value::Null => None,
        Value::String(s) if s.trim().is_empty() => None,
        Value::Array(a) => {
            let a: Vec<Value> = a.into_iter().filter_map(json_prune).collect();
            (!a.is_empty()).then_some(Value::Array(a))
        }
        Value::Object(o) => {
            let o: serde_json::Map<String, Value> = o.into_iter().filter_map(|(k, v)| json_prune(v).map(|v| (k, v))).collect();
            (!o.is_empty()).then_some(Value::Object(o))
        }
        other => Some(other),
    }
}

/// `path: value` lines for a JSON value (arrays capped).
pub fn json_lines(v: &Value, prefix: &str, out: &mut Vec<(String, String)>, depth: usize) {
    if out.len() >= 2000 || depth > 12 {
        return;
    }
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                json_lines(x, &p, out, depth + 1);
            }
        }
        Value::Array(a) => {
            if a.iter().all(|x| !x.is_object() && !x.is_array()) {
                let s: Vec<String> = a.iter().take(30).map(scalar).collect();
                let more = if a.len() > 30 { format!(", … ({} items)", a.len()) } else { String::new() };
                out.push((prefix.to_string(), format!("{}{more}", s.join(", "))));
            } else {
                for (i, x) in a.iter().enumerate().take(200) {
                    json_lines(x, &format!("{prefix}[{i}]"), out, depth + 1);
                }
                if a.len() > 200 {
                    out.push((prefix.to_string(), format!("… {} items in all", a.len())));
                }
            }
        }
        x => out.push((prefix.to_string(), scalar(x))),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ------------------------------------------------------------------ CSV

pub fn csv_rows(src: &str) -> Vec<Vec<String>> {
    let first = src.lines().next().unwrap_or("");
    let delim = [',', '\t', ';', '|'].into_iter().max_by_key(|d| first.matches(*d).count()).unwrap_or(',');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => quoted = true,
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                if row.iter().any(|c: &String| !c.trim().is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            c if c == delim => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.into_iter().map(|r| r.into_iter().map(|c| c.trim().replace('|', "\\|").replace('\n', " ")).collect()).collect()
}

// ------------------------------------------------------------------ feeds

fn xml_inner<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = s[from..].find(&open) {
        let at = from + i;
        let after = &s[at + open.len()..];
        if after.starts_with(['>', ' ', '/', '\n', '\t']) {
            let gt = after.find('>')?;
            if after[..gt].ends_with('/') {
                return Some("");
            }
            let body = &after[gt + 1..];
            let close = format!("</{tag}>");
            let end = body.find(&close)?;
            return Some(&body[..end]);
        }
        from = at + open.len();
    }
    None
}

fn xml_text(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).unwrap_or(s);
    // Entity-decoded, tags stripped (descriptions are often escaped HTML).
    let decoded = super::dom::Dom::parse(&format!("<body>{s}</body>")).text_content(0);
    let again = if decoded.contains('<') { super::dom::Dom::parse(&format!("<body>{decoded}</body>")).text_content(0) } else { decoded };
    super::clean::normalize(&again).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn feed_blocks(src: &str, base: &Url, links: &mut Links) -> (String, Vec<Block>) {
    let title = xml_inner(src, "title").map(xml_text).unwrap_or_default();
    let tag = if src.contains("<item") { "item" } else { "entry" };
    let mut out = Vec::new();
    let mut rest = src;
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    while let Some(i) = rest.find(&open) {
        let Some(e) = rest[i..].find(&close) else { break };
        let item = &rest[i..i + e];
        rest = &rest[i + e + close.len()..];
        let t = xml_inner(item, "title").map(xml_text).unwrap_or_default();
        let link = xml_inner(item, "link").map(xml_text).filter(|l| !l.is_empty()).or_else(|| item.find("<link").and_then(|p| html_attr(&item[p..p + item[p..].find('>').unwrap_or(0)], "href")));
        let date = ["pubDate", "published", "updated", "dc:date"].iter().find_map(|d| xml_inner(item, d)).map(xml_text).unwrap_or_default();
        let desc = ["description", "summary", "content", "content:encoded"].iter().find_map(|d| xml_inner(item, d)).map(xml_text).unwrap_or_default();
        let mut head = if t.is_empty() { "(untitled)".to_string() } else { t };
        if let Some(u) = link.and_then(|l| super::render::link_target(base, &l)) {
            let n = links.add(&u, &head);
            head.push_str(&format!("[{n}]"));
        }
        out.push(Block::Heading { level: 2, text: head });
        let mut body = String::new();
        if !date.is_empty() {
            body.push_str(&date);
            body.push_str(". ");
        }
        body.push_str(&desc.chars().take(600).collect::<String>());
        if !body.trim().is_empty() {
            out.push(Block::Para(body.trim().to_string()));
        }
        if out.len() > 400 {
            break;
        }
    }
    (title, out)
}
