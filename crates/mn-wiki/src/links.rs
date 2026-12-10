//! Link parsing with byte spans, so links can be rewritten in place.
//!
//! Forms: `[[Page]]`, `[[Page|alias]]`, `[[Page#Heading]]`, `[[src:Page]]`
//! (cross-source), `![[embed]]`, `[text](Other-Page.md)`, `![alt](img.png)`,
//! and reference definitions `[ref]: Page.md`. Nothing inside fenced or
//! indented code blocks, inline code spans or HTML comments counts.
//!
//! GitHub wikis write the alias first (`[[Link text|Page-Name]]`); pass
//! `github = true` to read them that way.

use serde::Serialize;

use crate::util::percent_decode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Wiki,
    Markdown,
    Reference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub kind: LinkKind,
    /// `![[…]]` or `![alt](…)`.
    pub embed: bool,
    /// Byte span of the whole link.
    pub start: usize,
    pub end: usize,
    /// Byte span of the target as written (qualifier included, `#heading`,
    /// `|alias` and Markdown titles excluded). Rewrites replace this span.
    pub target_start: usize,
    pub target_end: usize,
    /// `src` in `[[src:Page]]` (resolution decides whether it names a source).
    pub qualifier: Option<String>,
    /// Decoded target without qualifier, heading or alias.
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    /// Link text of a Markdown link.
    pub text: Option<String>,
    /// 0-based line.
    pub line: usize,
    /// Markdown destination written as `<…>`.
    pub angle: bool,
}

impl Link {
    pub fn raw_target<'a>(&self, text: &'a str) -> &'a str {
        &text[self.target_start..self.target_end]
    }
    /// The target including its qualifier (`src:Page`), as resolution sees it unqualified.
    pub fn full_target(&self) -> String {
        match &self.qualifier {
            Some(q) => format!("{q}:{}", self.target),
            None => self.target.clone(),
        }
    }
}

/// True for `https:`, `mailto:`, `//host` and other non-local destinations.
pub fn is_external(dest: &str) -> bool {
    let d = dest.trim();
    if d.starts_with("//") {
        return true;
    }
    let mut chars = d.char_indices();
    match chars.next() {
        Some((_, c)) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for (i, c) in chars {
        if c == ':' {
            // A one-letter scheme is a Windows drive, not a URL.
            return i > 1;
        }
        if !(c.is_ascii_alphanumeric() || "+.-".contains(c)) {
            return false;
        }
    }
    false
}

fn plausible_qualifier(q: &str) -> bool {
    let mut cs = q.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphanumeric()) && cs.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Byte ranges of inline code spans in one line (CommonMark backtick runs).
fn code_spans(line: &str) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] != b'`' {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && b[i] == b'`' {
            i += 1;
        }
        let n = i - s;
        // Find a closing run of exactly n backticks.
        let mut j = i;
        let mut closed = None;
        while j < b.len() {
            if b[j] == b'`' {
                let r = j;
                while j < b.len() && b[j] == b'`' {
                    j += 1;
                }
                if j - r == n {
                    closed = Some(j);
                    break;
                }
            } else {
                j += 1;
            }
        }
        if let Some(e) = closed {
            out.push((s, e));
            i = e;
        }
    }
    out
}

fn fence_open(line: &str) -> Option<(u8, usize)> {
    let t = line.trim_start_matches([' ', '\t', '>']);
    let c = *t.as_bytes().first()?;
    if c != b'`' && c != b'~' {
        return None;
    }
    let n = t.bytes().take_while(|&x| x == c).count();
    if n < 3 || (c == b'`' && t[n..].contains('`')) {
        return None;
    }
    Some((c, n))
}

fn fence_close(line: &str, c: u8, n: usize) -> bool {
    let t = line.trim_start_matches([' ', '\t', '>']);
    let m = t.bytes().take_while(|&x| x == c).count();
    m >= n && t[m..].trim().is_empty()
}

fn list_item(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") || {
        let d = t.bytes().take_while(u8::is_ascii_digit).count();
        d > 0 && (t[d..].starts_with(". ") || t[d..].starts_with(") "))
    }
}

/// Every link in `text`, in order.
pub fn parse(text: &str, github: bool) -> Vec<Link> {
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut comment = false;
    let mut prev_blank = true;
    let mut listy = false;
    let mut indented = false;
    let mut off = 0usize;
    for (ln, raw) in text.split_inclusive('\n').enumerate() {
        let base = off;
        off += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        if let Some((c, n)) = fence {
            if fence_close(line, c, n) {
                fence = None;
            }
            continue;
        }
        if let Some(f) = fence_open(line) {
            fence = Some(f);
            prev_blank = false;
            continue;
        }
        let blank = line.trim().is_empty();
        let ind = line.starts_with("    ") || line.starts_with('\t');
        if indented && !blank && !ind {
            indented = false;
        }
        if !indented && ind && prev_blank && !listy && !blank {
            indented = true;
        }
        if !blank {
            if !ind {
                listy = list_item(line);
            } else if list_item(line) {
                listy = true;
            }
        }
        prev_blank = blank;
        if indented || blank {
            continue;
        }
        // Masked ranges in this line: code spans and HTML comments.
        let mut masked = code_spans(line);
        let mut i = 0;
        let lb = line.as_bytes();
        let mut cstart = if comment { Some(0) } else { None };
        while i < lb.len() {
            if cstart.is_some() {
                if lb[i..].starts_with(b"-->") {
                    masked.push((cstart.take().unwrap(), i + 3));
                    i += 3;
                    continue;
                }
            } else if lb[i..].starts_with(b"<!--") && !masked.iter().any(|&(a, b)| i >= a && i < b) {
                cstart = Some(i);
                i += 4;
                continue;
            }
            i += 1;
        }
        comment = cstart.is_some();
        if let Some(s) = cstart {
            masked.push((s, lb.len()));
        }
        let in_mask = |p: usize| masked.iter().any(|&(a, b)| p >= a && p < b);
        parse_line(line, base, ln, github, &in_mask, &mut out);
    }
    out
}

fn parse_line(line: &str, base: usize, ln: usize, github: bool, in_mask: &dyn Fn(usize) -> bool, out: &mut Vec<Link>) {
    let b = line.as_bytes();
    // Reference definition: `[label]: dest`.
    let lead = line.len() - line.trim_start_matches(' ').len();
    if lead <= 3 && b.get(lead) == Some(&b'[') && b.get(lead + 1) != Some(&b'^') && b.get(lead + 1) != Some(&b'[') {
        if let Some(close) = line[lead..].find("]:") {
            let after = lead + close + 2;
            let rest = &line[after..];
            let ws = rest.len() - rest.trim_start().len();
            let ds = after + ws;
            if ds < line.len() {
                let (s, e, angle) = if b[ds] == b'<' {
                    match line[ds + 1..].find('>') {
                        Some(k) => (ds + 1, ds + 1 + k, true),
                        None => (ds, ds, false),
                    }
                } else {
                    let k = line[ds..].find(char::is_whitespace).unwrap_or(line.len() - ds);
                    (ds, ds + k, false)
                };
                if e > s {
                    push_md(line, base, ln, s, e, angle, LinkKind::Reference, false, lead, line.len(), None, out);
                }
                return;
            }
        }
    }
    let mut i = 0;
    while i < b.len() {
        if in_mask(i) {
            i += 1;
            continue;
        }
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] != b'[' {
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'[') {
            if let Some(n) = wiki_at(line, base, ln, i, github, out) {
                i = n;
                continue;
            }
            i += 2;
            continue;
        }
        md_at(line, base, ln, i, in_mask, out);
        i += 1;
    }
}

fn wiki_at(line: &str, base: usize, ln: usize, i: usize, github: bool, out: &mut Vec<Link>) -> Option<usize> {
    let inner_start = i + 2;
    let close = line[inner_start..].find("]]")? + inner_start;
    let inner = &line[inner_start..close];
    if inner.trim().is_empty() || inner.contains('[') {
        return None;
    }
    let embed = i > 0 && line.as_bytes()[i - 1] == b'!';
    // Split at the first `|` (or `\|` inside tables).
    let (head, alias_part) = match inner.find('|') {
        Some(p) => {
            let h_end = if p > 0 && inner.as_bytes()[p - 1] == b'\\' { p - 1 } else { p };
            ((0, h_end), Some((p + 1, inner.len())))
        }
        None => ((0, inner.len()), None),
    };
    let (tgt, alias) = match (github, alias_part) {
        (true, Some(a)) => (a, Some(head)),
        (_, a) => (head, a),
    };
    let tpart = &inner[tgt.0..tgt.1];
    let (tp, heading) = match tpart.find('#') {
        Some(h) => (&tpart[..h], Some(tpart[h + 1..].trim().to_string()).filter(|s| !s.is_empty())),
        None => (tpart, None),
    };
    let lead = tp.len() - tp.trim_start().len();
    let trimmed = tp.trim();
    let ts = inner_start + tgt.0 + lead;
    let te = ts + trimmed.len();
    let (qualifier, target) = match trimmed.find(':') {
        Some(c) if plausible_qualifier(&trimmed[..c]) && !trimmed[c + 1..].trim().is_empty() => (Some(trimmed[..c].to_string()), trimmed[c + 1..].trim().to_string()),
        _ => (None, trimmed.to_string()),
    };
    if target.is_empty() && heading.is_none() {
        return None;
    }
    out.push(Link {
        kind: LinkKind::Wiki,
        embed,
        start: base + if embed { i - 1 } else { i },
        end: base + close + 2,
        target_start: base + ts,
        target_end: base + te,
        qualifier,
        target,
        heading,
        alias: alias.map(|(a, b)| inner[a..b].trim().to_string()).filter(|s| !s.is_empty()),
        text: None,
        line: ln,
        angle: false,
    });
    Some(close + 2)
}

fn md_at(line: &str, base: usize, ln: usize, i: usize, in_mask: &dyn Fn(usize) -> bool, out: &mut Vec<Link>) {
    let b = line.as_bytes();
    // Matching `]`.
    let mut depth = 0i32;
    let mut j = i;
    let close = loop {
        if j >= b.len() {
            return;
        }
        if in_mask(j) {
            j += 1;
            continue;
        }
        match b[j] {
            b'\\' => {
                j += 2;
                continue;
            }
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
        return;
    }
    let mut k = close + 2;
    while k < b.len() && b[k] == b' ' {
        k += 1;
    }
    let (ds, de, angle) = if b.get(k) == Some(&b'<') {
        let Some(e) = line[k + 1..].find('>') else { return };
        (k + 1, k + 1 + e, true)
    } else {
        let s = k;
        let mut d = 0i32;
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
        (s, k, false)
    };
    // Optional title, then `)`.
    let mut k = if angle { de + 1 } else { de };
    while k < b.len() && b[k] == b' ' {
        k += 1;
    }
    if k < b.len() && matches!(b[k], b'"' | b'\'' | b'(') {
        let q = if b[k] == b'(' { b')' } else { b[k] };
        let Some(e) = line[k + 1..].bytes().position(|c| c == q) else { return };
        k = k + 1 + e + 1;
        while k < b.len() && b[k] == b' ' {
            k += 1;
        }
    }
    if b.get(k) != Some(&b')') {
        return;
    }
    let embed = i > 0 && b[i - 1] == b'!';
    let start = if embed { i - 1 } else { i };
    push_md(line, base, ln, ds, de, angle, LinkKind::Markdown, embed, start, k + 1, Some(line[i + 1..close].to_string()), out);
}

#[allow(clippy::too_many_arguments)]
fn push_md(line: &str, base: usize, ln: usize, ds: usize, de: usize, angle: bool, kind: LinkKind, embed: bool, start: usize, end: usize, text: Option<String>, out: &mut Vec<Link>) {
    let dest = &line[ds..de];
    if dest.is_empty() || dest.starts_with('#') || is_external(dest) {
        return;
    }
    let (path, frag) = match dest.find('#') {
        Some(h) => (&dest[..h], Some(percent_decode(&dest[h + 1..])).filter(|s| !s.is_empty())),
        None => (dest, None),
    };
    let path = path.split('?').next().unwrap_or(path);
    out.push(Link {
        kind,
        embed,
        start: base + start,
        end: base + end,
        target_start: base + ds,
        target_end: base + ds + path.len(),
        qualifier: None,
        target: percent_decode(path),
        heading: frag,
        alias: None,
        text,
        line: ln,
        angle,
    });
}

/// Replace byte spans (non-overlapping) with new text.
pub fn splice(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(text.len() + 64);
    let mut at = 0;
    for (s, e, r) in edits {
        if s < at || e > text.len() {
            continue;
        }
        out.push_str(&text[at..s]);
        out.push_str(&r);
        at = e;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(t: &str) -> Vec<String> {
        parse(t, false).into_iter().map(|l| l.full_target()).collect()
    }

    #[test]
    fn every_link_form() {
        let t = "See [[Motor Driver]], [[plan|the plan]], [[Wiring#Power rails]], ![[photo.png|300]], ![[Spec]]\n\
                 and [[proj-b:Sensors#I2C|sensors]] plus [Other](Other-Page.md) ![pic](img/a.png) [Rel](../x/My%20Note.md#Top \"t\")\n\
                 [web](https://x.y/a.md) [anchor](#here) [mail](mailto:a@b)\n\
                 [ref]: Ref-Page.md\n";
        let l = parse(t, false);
        let tg: Vec<_> = l.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(tg, ["Motor Driver", "plan", "Wiring", "photo.png", "Spec", "Sensors", "Other-Page.md", "img/a.png", "../x/My Note.md", "Ref-Page.md"]);
        assert_eq!(l[1].alias.as_deref(), Some("the plan"));
        assert_eq!(l[2].heading.as_deref(), Some("Power rails"));
        assert!(l[3].embed && l[4].embed && l[7].embed);
        assert_eq!(l[5].qualifier.as_deref(), Some("proj-b"));
        assert_eq!(l[5].heading.as_deref(), Some("I2C"));
        assert_eq!(l[5].raw_target(t), "proj-b:Sensors");
        assert_eq!(l[8].heading.as_deref(), Some("Top"));
        assert_eq!(l[8].raw_target(t), "../x/My%20Note.md");
        assert_eq!(l[6].text.as_deref(), Some("Other"));
        assert_eq!(l[9].kind, LinkKind::Reference);
        assert_eq!(l[6].line, 1);
        assert_eq!(&t[l[0].start..l[0].end], "[[Motor Driver]]");
        assert_eq!(&t[l[3].start..l[3].end], "![[photo.png|300]]");
    }

    #[test]
    fn github_alias_order() {
        let l = parse("[[Read this first|Getting-Started]]", true);
        assert_eq!(l[0].target, "Getting-Started");
        assert_eq!(l[0].alias.as_deref(), Some("Read this first"));
        let t = "[[Read this first|Getting-Started]]";
        assert_eq!(l[0].raw_target(t), "Getting-Started");
    }

    #[test]
    fn nothing_inside_code() {
        let t = "```\n[[fenced]]\n```\n~~~md\n[x](fenced.md)\n~~~\nInline `[[code]]` and ``[y](code.md)`` but [[Real]]\n\n    [[indented]]\n\n<!-- [[commented]] -->\n- item\n    [[List Continuation]]\n";
        assert_eq!(targets(t), ["Real", "List Continuation"]);
    }

    #[test]
    fn table_pipes_and_nested_images() {
        let t = "| [[Page\\|alias]] | x |\n[![badge](b.png)](Target.md)\n";
        let l = parse(t, false);
        assert_eq!(l[0].target, "Page");
        assert_eq!(l[0].alias.as_deref(), Some("alias"));
        let tg: Vec<_> = l.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(tg, ["Page", "Target.md", "b.png"]);
    }

    #[test]
    fn drive_letters_and_urls() {
        assert!(is_external("https://a"));
        assert!(is_external("mailto:x"));
        assert!(!is_external("C:/x.md"));
        assert!(!is_external("Page.md"));
        // `a b:c` is not a qualifier.
        assert_eq!(parse("[[a b:c]]", false)[0].qualifier, None);
    }

    #[test]
    fn no_panics_on_unicode_soup() {
        let atoms = ["[[", "]]", "[", "]", "(", ")", "<!--", "-->", "`", "```", "→", "é", "日本", "|", "#", "!", "\\", " ", "\n", "a.md", ":", "<", ">", "    ", "- ", "*", "_", "~~", "=="];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..3000 {
            let mut s = String::new();
            for _ in 0..(seed % 40) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push_str(atoms[(seed % atoms.len() as u64) as usize]);
            }
            for l in parse(&s, seed.is_multiple_of(2)) {
                assert!(l.start <= l.end && l.end <= s.len() && s.is_char_boundary(l.target_start) && s.is_char_boundary(l.target_end));
            }
            let _ = crate::mdhtml::render(&s, &|_| Some("x".into()));
            let _ = crate::page::Page::new("a.md".into(), s.clone(), 0, false, crate::page::Verdict::Allowed);
            let _ = crate::index::insert_toc(&s);
            let _ = crate::zim::html::to_text(&s);
        }
    }

    #[test]
    fn splice_replaces_spans() {
        assert_eq!(splice("abcdef", vec![(4, 5, "X".into()), (1, 2, "YY".into())]), "aYYcdXf");
    }
}
