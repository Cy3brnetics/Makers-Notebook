//! A strict allowlist HTML sanitizer for showing ZIM articles, and a small
//! HTML-to-text pass (used when mn-web's reader is not compiled in).
//!
//! Output contains no scripts, styles, event handlers, forms, frames or
//! remote URLs: links become `data-zim` (inside the archive), `data-ext`
//! (outside, not followed) or `#zim-…` anchors; images become `data:` URIs
//! from the archive or are dropped. JavaScript-driven pages render static.

use crate::util::html_escape;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok<'a> {
    Text(&'a str),
    /// Content of a raw-text element (`<script>`, `<style>`, `<title>` …).
    Raw(&'a str, &'a str),
    Start { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    End(String),
}

const RAW: &[&str] = &["script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes"];

fn find_ci(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Tokenize HTML leniently. Never panics; malformed markup degrades to text.
pub fn tokenize(html: &str) -> Vec<Tok<'_>> {
    let b = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text_start = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let next = b.get(i + 1).copied().unwrap_or(0);
        let tag_like = next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?';
        if !tag_like {
            i += 1;
            continue;
        }
        if text_start < i {
            out.push(Tok::Text(&html[text_start..i]));
        }
        if html[i..].starts_with("<!--") {
            i = html[i + 4..].find("-->").map(|e| i + 4 + e + 3).unwrap_or(b.len());
            text_start = i;
            continue;
        }
        if next == b'!' || next == b'?' {
            i = html[i..].find('>').map(|e| i + e + 1).unwrap_or(b.len());
            text_start = i;
            continue;
        }
        let close = next == b'/';
        let ns = if close { i + 2 } else { i + 1 };
        let mut j = ns;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-' || b[j] == b':') {
            j += 1;
        }
        let name = html[ns..j].to_ascii_lowercase();
        // Attributes up to `>` (respecting quotes).
        let mut attrs = Vec::new();
        let mut k = j;
        let mut self_closing = false;
        loop {
            while k < b.len() && (b[k].is_ascii_whitespace() || b[k] == b'/') {
                if b[k] == b'/' {
                    self_closing = true;
                }
                k += 1;
            }
            if k >= b.len() {
                break;
            }
            if b[k] == b'>' {
                k += 1;
                break;
            }
            self_closing = false;
            let as_ = k;
            while k < b.len() && !b[k].is_ascii_whitespace() && !matches!(b[k], b'=' | b'>' | b'/') {
                k += 1;
            }
            let an = html[as_..k].to_ascii_lowercase();
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            let mut val = String::new();
            if k < b.len() && b[k] == b'=' {
                k += 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < b.len() && (b[k] == b'"' || b[k] == b'\'') {
                    let q = b[k];
                    let vs = k + 1;
                    let ve = html[vs..].bytes().position(|c| c == q).map(|p| vs + p).unwrap_or(b.len());
                    val = html[vs..ve].to_string();
                    k = (ve + 1).min(b.len());
                } else {
                    let vs = k;
                    while k < b.len() && !b[k].is_ascii_whitespace() && b[k] != b'>' {
                        k += 1;
                    }
                    val = html[vs..k].to_string();
                }
            }
            if !an.is_empty() && attrs.len() < 64 {
                attrs.push((an, val));
            }
            if as_ == k {
                k += 1;
            }
        }
        i = k;
        text_start = i;
        if name.is_empty() {
            continue;
        }
        if close {
            out.push(Tok::End(name));
            continue;
        }
        if RAW.contains(&name.as_str()) && !self_closing {
            let end = find_ci(html, &format!("</{name}"), i).unwrap_or(b.len());
            out.push(Tok::Raw(leak_name(&name), &html[i..end]));
            i = html[end..].find('>').map(|e| end + e + 1).unwrap_or(b.len());
            text_start = i;
            continue;
        }
        out.push(Tok::Start { name, attrs, self_closing });
    }
    if text_start < b.len() {
        out.push(Tok::Text(&html[text_start..]));
    }
    out
}

fn leak_name(n: &str) -> &'static str {
    RAW.iter().find(|r| **r == n).copied().unwrap_or("raw")
}

/// Decode the common entities (named basics and numeric).
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('&') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        let end = after.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &after[..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "times" => Some('×'),
                "deg" => Some('°'),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            }?;
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Keep text entity-encoded, but escape anything that is not a well-formed entity.
fn clean_text(t: &str, out: &mut String) {
    let b = t.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'<' => out.push_str("&lt;"),
            b'>' => out.push_str("&gt;"),
            b'&' => {
                let ent = t[i + 1..].find(';').filter(|&e| e > 0 && e <= 10 && t[i + 1..i + 1 + e].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'#'));
                if ent.is_some() {
                    out.push('&');
                } else {
                    out.push_str("&amp;");
                }
            }
            _ => {
                let ch_len = t[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                out.push_str(&t[i..i + ch_len]);
                i += ch_len;
                continue;
            }
        }
        i += 1;
    }
}

const ALLOWED: &[&str] = &[
    "p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "dl", "dt", "dd", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "colgroup", "col", "a", "img", "b", "i", "em", "strong", "code", "pre", "blockquote", "br", "hr", "sup", "sub", "span", "div", "section", "article", "figure", "figcaption", "small", "abbr", "cite", "q", "s", "u", "mark", "details", "summary", "kbd", "var", "samp", "dfn", "time", "big", "del", "ins", "wbr", "main", "header", "aside",
];
const VOID: &[&str] = &["br", "hr", "img", "wbr", "col"];
const DROP: &[&str] = &["head", "template", "svg", "math", "canvas", "video", "audio", "form", "button", "select", "object", "map", "picture", "datalist", "dialog", "applet", "frameset"];
const DROP_VOID: &[&str] = &["input", "embed", "link", "meta", "base", "source", "track", "param", "area", "keygen", "frame"];

/// What a link becomes.
pub enum LinkOut {
    /// An entry in the archive (`C/Foo`).
    Internal(String),
    External(String),
    /// `#fragment` on this page.
    Anchor(String),
    Drop,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Sanitized {
    pub html: String,
    pub title: String,
    pub internal_links: usize,
    pub external_links: usize,
    pub images: usize,
    pub images_inlined: usize,
}

fn attr<'a>(attrs: &'a [(String, String)], n: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
}

fn prefixed_id(v: &str) -> String {
    let id: String = decode_entities(v).chars().filter(|c| c.is_alphanumeric() || "-_.:".contains(*c)).take(120).collect();
    format!("zim-{id}")
}

/// Sanitize article HTML. `link` maps an href; `image` maps an image src to a `data:` URI.
pub fn sanitize(html: &str, link: &mut dyn FnMut(&str) -> LinkOut, image: &mut dyn FnMut(&str) -> Option<String>) -> Sanitized {
    let mut s = Sanitized::default();
    let mut out = String::with_capacity(html.len() / 2);
    let mut stack: Vec<String> = Vec::new();
    let mut drop: Vec<String> = Vec::new();
    for t in tokenize(html) {
        match t {
            Tok::Raw(name, body) => {
                if name == "title" && s.title.is_empty() {
                    s.title = decode_entities(body.trim());
                }
            }
            Tok::Text(x) => {
                if drop.is_empty() {
                    clean_text(x, &mut out);
                }
            }
            Tok::Start { name, attrs, self_closing } => {
                if !drop.is_empty() {
                    if drop.last() == Some(&name) && !self_closing {
                        drop.push(name);
                    }
                    continue;
                }
                if DROP.contains(&name.as_str()) {
                    if !self_closing {
                        drop.push(name);
                    }
                    continue;
                }
                if DROP_VOID.contains(&name.as_str()) || !ALLOWED.contains(&name.as_str()) {
                    continue;
                }
                let mut a = String::new();
                let mut push = |k: &str, v: &str| {
                    a.push(' ');
                    a.push_str(k);
                    a.push_str("=\"");
                    a.push_str(&html_escape(v));
                    a.push('"');
                };
                if let Some(id) = attr(&attrs, "id") {
                    push("id", &prefixed_id(id));
                }
                for k in ["title", "lang", "dir"] {
                    if let Some(v) = attr(&attrs, k) {
                        push(k, &decode_entities(v));
                    }
                }
                match name.as_str() {
                    "a" => match attr(&attrs, "href").map(|h| decode_entities(h).trim().to_string()).map(|h| {
                        let lower = h.to_ascii_lowercase();
                        let web = lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:");
                        if crate::links::is_external(&h) && !web {
                            LinkOut::Drop
                        } else {
                            link(&h)
                        }
                    }) {
                        Some(LinkOut::Internal(p)) => {
                            s.internal_links += 1;
                            push("href", "#");
                            push("data-zim", &p);
                        }
                        Some(LinkOut::External(u)) => {
                            s.external_links += 1;
                            push("href", "#");
                            push("data-ext", &u);
                            push("class", "ext");
                        }
                        Some(LinkOut::Anchor(f)) => push("href", &format!("#{}", prefixed_id(&f))),
                        Some(LinkOut::Drop) | None => {}
                    },
                    "img" => {
                        s.images += 1;
                        let alt = attr(&attrs, "alt").map(decode_entities).unwrap_or_default();
                        let uri = attr(&attrs, "src").map(decode_entities).and_then(|src| image(&src));
                        match uri {
                            Some(u) if u.starts_with("data:image/") => {
                                s.images_inlined += 1;
                                push("src", &u);
                                push("alt", &alt);
                                for k in ["width", "height"] {
                                    if let Some(v) = attr(&attrs, k).filter(|v| v.bytes().all(|c| c.is_ascii_digit()) && !v.is_empty() && v.len() < 6) {
                                        push(k, v);
                                    }
                                }
                            }
                            _ => {
                                if !alt.trim().is_empty() {
                                    out.push_str(&format!("<span class=\"img-missing\">[{}]</span>", html_escape(&alt)));
                                }
                                continue;
                            }
                        }
                    }
                    "td" | "th" => {
                        for k in ["colspan", "rowspan"] {
                            if let Some(v) = attr(&attrs, k).filter(|v| v.bytes().all(|c| c.is_ascii_digit()) && !v.is_empty() && v.len() < 4) {
                                push(k, v);
                            }
                        }
                    }
                    "ol" => {
                        if let Some(v) = attr(&attrs, "start").filter(|v| v.parse::<i64>().is_ok()) {
                            push("start", v);
                        }
                    }
                    "details" if attr(&attrs, "open").is_some() => push("open", ""),
                    _ => {}
                }
                out.push('<');
                out.push_str(&name);
                out.push_str(&a);
                out.push('>');
                if !VOID.contains(&name.as_str()) && !self_closing {
                    stack.push(name);
                } else if !VOID.contains(&name.as_str()) {
                    out.push_str(&format!("</{name}>"));
                }
            }
            Tok::End(name) => {
                if !drop.is_empty() {
                    if drop.last() == Some(&name) {
                        drop.pop();
                    }
                    continue;
                }
                if let Some(pos) = stack.iter().rposition(|x| *x == name) {
                    while stack.len() > pos {
                        if let Some(n) = stack.pop() {
                            out.push_str(&format!("</{n}>"));
                        }
                    }
                }
            }
        }
    }
    while let Some(n) = stack.pop() {
        out.push_str(&format!("</{n}>"));
    }
    s.html = out;
    s
}

/// Readable Markdown-ish text from HTML (headings, lists, code, paragraphs).
pub fn to_text(html: &str) -> (String, String) {
    let mut title = String::new();
    let mut out = String::new();
    let mut drop: Vec<String> = Vec::new();
    let mut pre = 0usize;
    let nl = |out: &mut String, n: usize| {
        let have = out.len() - out.trim_end_matches('\n').len();
        let trimmed = out.trim_end_matches([' ', '\n']).len();
        if trimmed == 0 {
            out.clear();
            return;
        }
        if have < n {
            out.truncate(out.trim_end_matches(' ').len());
            for _ in have..n {
                out.push('\n');
            }
        }
    };
    for t in tokenize(html) {
        match t {
            Tok::Raw(name, body) => {
                if name == "title" && title.is_empty() {
                    title = decode_entities(body.trim());
                }
            }
            Tok::Text(x) => {
                if !drop.is_empty() {
                    continue;
                }
                let d = decode_entities(x);
                if pre > 0 {
                    out.push_str(&d);
                } else {
                    let c = d.split_whitespace().collect::<Vec<_>>().join(" ");
                    if c.is_empty() {
                        if !out.ends_with([' ', '\n']) && !out.is_empty() && d.chars().any(char::is_whitespace) {
                            out.push(' ');
                        }
                        continue;
                    }
                    if d.starts_with(char::is_whitespace) && !out.ends_with([' ', '\n']) && !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(&c);
                    if d.ends_with(char::is_whitespace) {
                        out.push(' ');
                    }
                }
            }
            Tok::Start { name, self_closing, .. } => {
                if !drop.is_empty() || DROP.contains(&name.as_str()) || name == "nav" || name == "footer" {
                    if !self_closing && (drop.is_empty() || drop.last() == Some(&name)) {
                        drop.push(name);
                    }
                    continue;
                }
                match name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        nl(&mut out, 2);
                        let n = name[1..].parse::<usize>().unwrap_or(2);
                        out.push_str(&"#".repeat(n));
                        out.push(' ');
                    }
                    "p" | "div" | "section" | "table" | "blockquote" | "figure" | "ul" | "ol" | "dl" => nl(&mut out, 2),
                    "tr" | "dt" | "dd" | "figcaption" => nl(&mut out, 1),
                    "br" => out.push('\n'),
                    "li" => {
                        nl(&mut out, 1);
                        out.push_str("- ");
                    }
                    "td" | "th" => out.push_str(" | "),
                    "pre" => {
                        nl(&mut out, 2);
                        out.push_str("```\n");
                        pre += 1;
                    }
                    _ => {}
                }
            }
            Tok::End(name) => {
                if !drop.is_empty() {
                    if drop.last() == Some(&name) {
                        drop.pop();
                    }
                    continue;
                }
                match name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section" | "table" | "ul" | "ol" | "blockquote" => nl(&mut out, 2),
                    "pre" => {
                        pre = pre.saturating_sub(1);
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("```");
                        nl(&mut out, 2);
                    }
                    _ => {}
                }
            }
        }
    }
    if title.is_empty() {
        if let Some(h) = out.lines().find(|l| l.starts_with("# ")) {
            title = h[2..].trim().to_string();
        }
    }
    (title, out.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn san(h: &str) -> String {
        sanitize(
            h,
            &mut |href| if href.starts_with("http") { LinkOut::External(href.into()) } else if let Some(f) = href.strip_prefix('#') { LinkOut::Anchor(f.into()) } else { LinkOut::Internal(format!("C/{href}")) },
            &mut |src| (src == "ok.png").then(|| "data:image/png;base64,AAAA".to_string()),
        )
        .html
    }

    #[test]
    fn strips_dangerous_markup() {
        let h = r##"<html><head><title>T &amp; x</title><style>p{}</style><script>alert(1)</script></head><body onload="x()">
<p onclick="evil()" style="color:red" class="a">Hi <b>there</b> <a href="Other_page">link</a> <a href="https://e.x">ext</a> <a href="javascript:alert(1)">js</a> <a href="#sec">jump</a></p>
<img src="ok.png" alt="ok" width="10" onerror="x"><img src="missing.png" alt="gone"><img src="http://evil/x.png">
<iframe src="x"></iframe><svg><script>x</script></svg><form><input name=a></form><object data=x>fallback</object>
<h2 id="sec">Sec</h2><noscript><p>static</p></noscript><unknown>text</unknown> a < b & c
<table><tr><td colspan="2" style="x">c</td></tr></table><SCRIPT>bad()</SCRIPT></body></html>"##;
        let out = san(h);
        for bad in ["script", "onclick", "onload", "style", "class=\"a\"", "iframe", "svg", "<form", "<input", "javascript", "onerror", "http://evil", "fallback", "alert"] {
            assert!(!out.to_lowercase().contains(&bad.to_lowercase()), "{bad} survived: {out}");
        }
        assert!(out.contains(r##"<a href="#" data-zim="C/Other_page">link</a>"##));
        assert!(out.contains(r##"data-ext="https://e.x""##));
        assert!(out.contains(r##"<a href="#zim-sec">jump</a>"##));
        assert!(out.contains(r#"<h2 id="zim-sec">Sec</h2>"#));
        assert!(out.contains(r#"src="data:image/png;base64,AAAA""#));
        assert!(out.contains("[gone]"));
        assert!(out.contains("<p>static</p>"));
        assert!(out.contains("text"));
        assert!(out.contains("a &lt; b &amp; c"));
        assert!(out.contains(r#"<td colspan="2">c</td>"#));
        let s = sanitize(h, &mut |_| LinkOut::Drop, &mut |_| None);
        assert_eq!(s.title, "T & x");
    }

    #[test]
    fn balances_and_survives_garbage() {
        assert_eq!(san("<p><b>x</p>"), "<p><b>x</b></p>");
        assert_eq!(san("<div><span>open"), "<div><span>open</span></div>");
        for g in ["<", "<a", "<a href=\"", "<!--", "<p a='", "</", "<<<>>>", "<scr<script>ipt>", "&#xFFFFFFFF; &#0;"] {
            let _ = san(g);
            let _ = to_text(g);
        }
    }

    #[test]
    fn text_conversion() {
        let (t, x) = to_text("<title>K</title><h1>Knot</h1><p>A <b>knot</b> is\n tied.</p><ul><li>one</li><li>two</li></ul><pre>a  b</pre><script>no</script>");
        assert_eq!(t, "K");
        assert_eq!(x, "# Knot\n\nA knot is tied.\n\n- one\n- two\n\n```\na  b\n```");
    }
}
