//! A small Markdown → HTML renderer for the static site export. Raw HTML is
//! escaped (like the app's preview, which disables it). Covers headings
//! (with GitHub anchors), paragraphs, emphasis, code, fences, lists (nested,
//! tasks), block quotes, tables, rules, images, links and wiki links. Links
//! go through a callback so the exporter can rewrite them.

use crate::util::{html_escape, slug};

/// A link the renderer asks about.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkReq<'a> {
    /// `[[target#heading|alias]]` or `![[target]]`.
    Wiki { target: &'a str, heading: Option<&'a str>, embed: bool },
    /// `[text](dest)` or `![alt](dest)`; `dest` is as written (percent-encoded).
    Md { dest: &'a str, image: bool },
}

/// `Some(href)` to link (an image `src` for embeds), `None` for a missing target.
pub type Resolver<'a> = dyn Fn(&LinkReq) -> Option<String> + 'a;

fn is_web(d: &str) -> bool {
    let l = d.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

fn is_image(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp"].iter().any(|e| l.ends_with(e))
}

pub fn render(text: &str, link: &Resolver) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    // Front matter.
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---" || l.trim() == "...") {
            lines.drain(..end + 2);
        }
    }
    blocks(&lines, link)
}

fn list_marker(l: &str) -> Option<(usize, bool, usize)> {
    // (indent, ordered, content offset)
    let indent = l.len() - l.trim_start().len();
    let t = &l[indent..];
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        return Some((indent, false, indent + 2));
    }
    let d = t.bytes().take_while(u8::is_ascii_digit).count();
    if d > 0 && d < 10 && (t[d..].starts_with(". ") || t[d..].starts_with(") ")) {
        return Some((indent, true, indent + d + 2));
    }
    None
}

fn is_rule(t: &str) -> bool {
    let c: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    c.len() >= 3 && (c.chars().all(|x| x == '-') || c.chars().all(|x| x == '*') || c.chars().all(|x| x == '_'))
}

fn table_sep(l: &str) -> bool {
    let t = l.trim().trim_matches('|');
    !t.is_empty() && t.split('|').all(|c| {
        let c = c.trim();
        !c.is_empty() && c.trim_matches(':').chars().all(|x| x == '-') && c.contains('-')
    })
}

fn cells(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    // Split on unescaped pipes outside code and wiki links.
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    let mut wiki = 0;
    let cs: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '\\' && cs.get(i + 1) == Some(&'|') {
            cur.push('|');
            i += 2;
            continue;
        }
        if c == '`' {
            code = !code;
        }
        if c == '[' && cs.get(i + 1) == Some(&'[') {
            wiki += 1;
        }
        if c == ']' && cs.get(i + 1) == Some(&']') && wiki > 0 {
            wiki -= 1;
        }
        if c == '|' && !code && wiki == 0 {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
        i += 1;
    }
    out.push(cur.trim().to_string());
    out
}

fn starts_block(l: &str) -> bool {
    let t = l.trim_start();
    t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') || t.starts_with("```") || t.starts_with("~~~") || t.starts_with('>') || list_marker(l).is_some() || is_rule(t)
}

fn blocks(lines: &[&str], link: &Resolver) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim();
        if t.is_empty() {
            i += 1;
            continue;
        }
        // Fenced code.
        if t.starts_with("```") || t.starts_with("~~~") {
            let fence = &t[..3];
            let lang = t[3..].split_whitespace().next().unwrap_or("");
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                body.push(lines[i]);
                i += 1;
            }
            i += 1;
            let cls = if lang.is_empty() { String::new() } else { format!(" class=\"language-{}\"", html_escape(lang)) };
            out.push_str(&format!("<pre><code{cls}>{}</code></pre>\n", html_escape(&body.join("\n"))));
            continue;
        }
        // Heading.
        let n = t.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&n) && (t.len() == n || t.as_bytes()[n] == b' ') {
            let h = t[n..].trim().trim_end_matches('#').trim();
            out.push_str(&format!("<h{n} id=\"{}\">{}</h{n}>\n", html_escape(&slug(h)), inline(h, link)));
            i += 1;
            continue;
        }
        if is_rule(t) {
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }
        // Block quote (and Obsidian callouts).
        if t.starts_with('>') {
            let mut inner = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let x = lines[i].trim_start()[1..].strip_prefix(' ').unwrap_or(&lines[i].trim_start()[1..]);
                inner.push(x);
                i += 1;
            }
            let (cls, inner) = match inner.first().map(|f| f.trim()) {
                Some(f) if f.starts_with("[!") && f.contains(']') => {
                    let kind = f[2..f.find(']').unwrap_or(2)].to_lowercase();
                    let title = f[f.find(']').map(|x| x + 1).unwrap_or(f.len())..].trim().trim_start_matches(['-', '+']).trim().to_string();
                    let mut rest: Vec<&str> = inner[1..].to_vec();
                    let head = if title.is_empty() { kind.clone() } else { title };
                    let head_line = format!("**{head}**");
                    let owned: Vec<String> = std::iter::once(head_line).chain(rest.drain(..).map(String::from)).collect();
                    (format!(" class=\"callout callout-{}\"", html_escape(&kind)), owned)
                }
                _ => (String::new(), inner.iter().map(|s| s.to_string()).collect()),
            };
            let refs: Vec<&str> = inner.iter().map(String::as_str).collect();
            out.push_str(&format!("<blockquote{cls}>\n{}</blockquote>\n", blocks(&refs, link)));
            continue;
        }
        // Table.
        if t.contains('|') && i + 1 < lines.len() && table_sep(lines[i + 1]) {
            let head = cells(t);
            let aligns: Vec<&str> = cells(lines[i + 1])
                .iter()
                .map(|c| match (c.starts_with(':'), c.ends_with(':')) {
                    (true, true) => " style=\"text-align:center\"",
                    (false, true) => " style=\"text-align:right\"",
                    _ => "",
                })
                .collect();
            out.push_str("<table>\n<thead><tr>");
            for (k, c) in head.iter().enumerate() {
                out.push_str(&format!("<th{}>{}</th>", aligns.get(k).unwrap_or(&""), inline(c, link)));
            }
            out.push_str("</tr></thead>\n<tbody>\n");
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                out.push_str("<tr>");
                for (k, c) in cells(lines[i]).iter().enumerate().take(head.len().max(1)) {
                    out.push_str(&format!("<td{}>{}</td>", aligns.get(k).unwrap_or(&""), inline(c, link)));
                }
                out.push_str("</tr>\n");
                i += 1;
            }
            out.push_str("</tbody>\n</table>\n");
            continue;
        }
        // List.
        if let Some((base, ordered, _)) = list_marker(l) {
            let tag = if ordered { "ol" } else { "ul" };
            out.push_str(&format!("<{tag}>\n"));
            while i < lines.len() {
                let Some((_, _, off)) = list_marker(lines[i]).filter(|m| m.0 == base && m.1 == ordered) else { break };
                let mut item = vec![&lines[i][off.min(lines[i].len())..]];
                i += 1;
                let mut children: Vec<&str> = Vec::new();
                while i < lines.len() {
                    let x = lines[i];
                    let xi = x.len() - x.trim_start().len();
                    if x.trim().is_empty() {
                        // Blank line: continue only if indented content follows.
                        if lines.get(i + 1).is_some_and(|n| n.len() - n.trim_start().len() > base && !n.trim().is_empty()) {
                            children.push("");
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    if xi > base {
                        let strip = (base + 2).min(xi);
                        children.push(&x[strip..]);
                    } else if list_marker(x).is_none() && !starts_block(x) && children.is_empty() {
                        item.push(x.trim()); // lazy continuation
                    } else {
                        break;
                    }
                    i += 1;
                }
                let first = item.join(" ");
                let (check, first) = match first.get(..4) {
                    Some("[ ] ") => ("<input type=\"checkbox\" disabled> ", &first[4..]),
                    Some("[x] ") | Some("[X] ") => ("<input type=\"checkbox\" checked disabled> ", &first[4..]),
                    _ => ("", first.as_str()),
                };
                out.push_str(&format!("<li>{check}{}", inline(first, link)));
                if !children.is_empty() {
                    out.push('\n');
                    out.push_str(&blocks(&children, link));
                }
                out.push_str("</li>\n");
            }
            out.push_str(&format!("</{tag}>\n"));
            continue;
        }
        // Paragraph.
        let mut para = vec![t];
        i += 1;
        while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(lines[i]) && !(lines[i].contains('|') && lines.get(i + 1).is_some_and(|n| table_sep(n))) {
            para.push(lines[i]);
            i += 1;
        }
        out.push_str(&format!("<p>{}</p>\n", inline(&para.join("\n"), link)));
    }
    out
}

fn find_close(s: &str, from: usize, pat: &str) -> Option<usize> {
    s.get(from..)?.find(pat).map(|p| p + from)
}

/// `[text](dest "title")` starting at `i` (the `[`): (text, dest, end).
fn md_link(s: &str, i: usize) -> Option<(&str, &str, usize)> {
    let b = s.as_bytes();
    let mut depth = 0;
    let mut j = i;
    let close = loop {
        if j >= b.len() {
            return None;
        }
        match b[j] {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if b.get(close + 1) != Some(&b'(') {
        return None;
    }
    let mut k = close + 2;
    let (ds, de) = if b.get(k) == Some(&b'<') {
        let e = find_close(s, k + 1, ">")?;
        let r = (k + 1, e);
        k = e + 1;
        r
    } else {
        let st = k;
        let mut d = 0;
        while k < b.len() {
            match b[k] {
                b'(' => d += 1,
                b')' if d == 0 => break,
                b')' => d -= 1,
                c if (c as char).is_whitespace() => break,
                _ => {}
            }
            k += 1;
        }
        (st, k)
    };
    while k < b.len() && b[k] == b' ' {
        k += 1;
    }
    if k < b.len() && (b[k] == b'"' || b[k] == b'\'') {
        let q = b[k] as char;
        k = find_close(s, k + 1, &q.to_string())? + 1;
        while k < b.len() && b[k] == b' ' {
            k += 1;
        }
    }
    if b.get(k) != Some(&b')') {
        return None;
    }
    Some((&s[i + 1..close], &s[ds..de], k + 1))
}

pub fn inline(s: &str, link: &Resolver) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let b = s.as_bytes();
    let mut i = 0;
    let mut text_from = 0;
    let flush = |out: &mut String, from: usize, to: usize| {
        if from < to {
            out.push_str(&html_escape(&s[from..to]));
        }
    };
    while i < b.len() {
        let c = b[i];
        let rest = &s[i..];
        let mut handled: Option<(String, usize)> = None;
        match c {
            b'\\' if b.get(i + 1).is_some_and(|x| x.is_ascii_punctuation()) => handled = Some((html_escape(&s[i + 1..i + 2]), i + 2)),
            b'`' => {
                let n = rest.bytes().take_while(|&x| x == b'`').count();
                let tick = "`".repeat(n);
                if let Some(e) = find_close(s, i + n, &tick) {
                    let inner = &s[i + n..e];
                    let inner = if inner.starts_with(' ') && inner.ends_with(' ') && inner.len() > 1 { &inner[1..inner.len() - 1] } else { inner };
                    handled = Some((format!("<code>{}</code>", html_escape(inner)), e + n));
                }
            }
            b'!' | b'[' if rest.starts_with("![[") || rest.starts_with("[[") => {
                let embed = c == b'!';
                let st = i + if embed { 3 } else { 2 };
                if let Some(e) = find_close(s, st, "]]") {
                    let inner = &s[st..e];
                    if !inner.contains('[') && !inner.trim().is_empty() {
                        let (tp, alias) = match inner.find('|') {
                            Some(p) => (inner[..p].trim_end_matches('\\'), Some(inner[p + 1..].trim())),
                            None => (inner, None),
                        };
                        let (target, heading) = match tp.find('#') {
                            Some(h) => (tp[..h].trim(), Some(tp[h + 1..].trim())),
                            None => (tp.trim(), None),
                        };
                        let label = alias.filter(|a| !a.is_empty()).unwrap_or(if target.is_empty() { heading.unwrap_or("") } else { target });
                        let r = link(&LinkReq::Wiki { target, heading, embed });
                        let html = match (embed && is_image(target), r) {
                            (true, Some(src)) => format!("<img src=\"{}\" alt=\"{}\">", html_escape(&src), html_escape(target)),
                            (_, Some(href)) => format!("<a href=\"{}\">{}</a>", html_escape(&href), html_escape(label)),
                            (_, None) => format!("<span class=\"missing\" title=\"missing page\">{}</span>", html_escape(label)),
                        };
                        handled = Some((html, e + 2));
                    }
                }
            }
            b'!' if b.get(i + 1) == Some(&b'[') => {
                if let Some((alt, dest, end)) = md_link(s, i + 1) {
                    let src = if is_web(dest) { None } else { link(&LinkReq::Md { dest, image: true }) };
                    let html = match src {
                        Some(u) => format!("<img src=\"{}\" alt=\"{}\">", html_escape(&u), html_escape(alt)),
                        None if is_web(dest) => format!("<img src=\"{}\" alt=\"{}\">", html_escape(dest.trim()), html_escape(alt)),
                        None => format!("<span class=\"missing\">[{}]</span>", html_escape(alt)),
                    };
                    handled = Some((html, end));
                }
            }
            b'[' => {
                if let Some((text, dest, end)) = md_link(s, i) {
                    let label = inline(text, link);
                    let html = if dest.starts_with('#') {
                        format!("<a href=\"{}\">{label}</a>", html_escape(dest))
                    } else if is_web(dest) {
                        format!("<a href=\"{}\">{label}</a>", html_escape(dest.trim()))
                    } else if crate::links::is_external(dest) {
                        label // javascript:, data:, file: … dropped
                    } else {
                        match link(&LinkReq::Md { dest, image: false }) {
                            Some(h) => format!("<a href=\"{}\">{label}</a>", html_escape(&h)),
                            None => format!("<span class=\"missing\">{label}</span>"),
                        }
                    };
                    handled = Some((html, end));
                }
            }
            b'<' => {
                if let Some(e) = find_close(s, i + 1, ">") {
                    let u = &s[i + 1..e];
                    if is_web(u) && !u.contains(' ') {
                        handled = Some((format!("<a href=\"{0}\">{0}</a>", html_escape(u)), e + 1));
                    }
                }
            }
            b'*' | b'_' | b'~' | b'=' => {
                let double = b.get(i + 1) == Some(&c);
                let (tag, n) = match (c, double) {
                    (b'*' | b'_', true) => ("strong", 2),
                    (b'*' | b'_', false) => ("em", 1),
                    (b'~', true) => ("del", 2),
                    (b'=', true) => ("mark", 2),
                    _ => ("", 0),
                };
                let word_ok = c != b'_' || i == 0 || !b[i - 1].is_ascii_alphanumeric();
                if n > 0 && word_ok && b.get(i + n).is_some_and(|x| !x.is_ascii_whitespace()) {
                    let d = &s[i..i + n];
                    let mut from = i + n;
                    while let Some(e) = find_close(s, from, d) {
                        let ok_close = e > i + n && !b[e - 1].is_ascii_whitespace() && (n == 2 || b.get(e + 1) != Some(&c)) && (c != b'_' || b.get(e + n).is_none_or(|x| !x.is_ascii_alphanumeric()));
                        if ok_close {
                            handled = Some((format!("<{tag}>{}</{tag}>", inline(&s[i + n..e], link)), e + n));
                            break;
                        }
                        from = e + 1;
                    }
                }
            }
            b'\n' => {
                let hard = i >= 2 && &b[i - 2..i] == b"  ";
                flush(&mut out, text_from, if hard { i - 2 } else { i });
                out.push_str(if hard { "<br>\n" } else { "\n" });
                i += 1;
                text_from = i;
                continue;
            }
            _ => {}
        }
        match handled {
            Some((html, end)) => {
                flush(&mut out, text_from, i);
                out.push_str(&html);
                i = end;
                text_from = i;
            }
            None => {
                i += s[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
        }
    }
    flush(&mut out, text_from, b.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(t: &str) -> String {
        render(t, &|l: &LinkReq| match l {
            LinkReq::Wiki { target, .. } if *target == "Missing" => None,
            LinkReq::Wiki { target, heading, .. } => Some(format!("{target}.html{}", heading.map(|h| format!("#{h}")).unwrap_or_default())),
            LinkReq::Md { dest, .. } => Some(dest.replace(".md", ".html")),
        })
    }

    #[test]
    fn blocks_and_inlines() {
        let t = "---\ntitle: x\n---\n# Hello *world*\n\nA **bold** _em_ ~~del~~ ==mark== `<code>` snake_case_name\nline two  \nbreak\n\n- [ ] task\n- item [[Page|alias]]\n  - nested [md](Other.md#a)\n1. one\n2. two\n\n> [!warning] Careful\n> hot\n\n| A | B |\n|:--|--:|\n| [[X\\|y]] | 2 |\n\n```c\nint x = 1 < 2;\n```\n---\n<script>alert(1)</script> [[Missing]] ![[pic.png]] ![alt](img.png) [js](javascript:alert(1)) <https://e.x>\n";
        let h = r(t);
        assert!(h.starts_with("<h1 id=\"hello-world\">Hello <em>world</em></h1>"), "{h}");
        assert!(h.contains("A <strong>bold</strong> <em>em</em> <del>del</del> <mark>mark</mark> <code>&lt;code&gt;</code> snake_case_name\nline two<br>\nbreak"));
        assert!(h.contains("<li><input type=\"checkbox\" disabled> task</li>"));
        assert!(h.contains("<li>item <a href=\"Page.html\">alias</a>\n<ul>\n<li>nested <a href=\"Other.html#a\">md</a></li>\n</ul>\n</li>"));
        assert!(h.contains("<ol>\n<li>one</li>\n<li>two</li>\n</ol>"));
        assert!(h.contains("<blockquote class=\"callout callout-warning\">\n<p><strong>Careful</strong>\nhot</p>"));
        assert!(h.contains("<th style=\"\">A</th>") || h.contains("<th>A</th>"));
        assert!(h.contains("<td><a href=\"X.html\">y</a></td><td style=\"text-align:right\">2</td>"));
        assert!(h.contains("<pre><code class=\"language-c\">int x = 1 &lt; 2;</code></pre>"));
        assert!(h.contains("<hr>"));
        assert!(h.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!h.contains("<script"));
        assert!(h.contains("<span class=\"missing\" title=\"missing page\">Missing</span>"));
        assert!(h.contains("<img src=\"pic.png.html\" alt=\"pic.png\">"));
        assert!(h.contains("<img src=\"img.png\" alt=\"alt\">"));
        assert!(!h.contains("javascript"));
        assert!(h.contains("<a href=\"https://e.x\">https://e.x</a>"));
    }
}
