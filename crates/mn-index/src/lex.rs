//! Lexer-ish helpers: comment/string blanking that preserves byte offsets,
//! line lookup, identifier splitting, brace matching and doc comments.

/// Comment and string syntax family of a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// C, C++, Arduino, OpenSCAD: `//`, `/* */`, `"…"`, `'c'`, C++ raw strings.
    CLike,
    /// Rust: nested block comments, raw strings, lifetimes.
    Rust,
    /// JS/TS: `'…'` is a string, template literals.
    Js,
    /// Python: `#` comments, triple-quoted strings.
    Hash,
    /// INI/TOML: `#` or `;` at line start.
    Ini,
    /// No stripping (Markdown, JSON, plain text).
    None,
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn eol(b: &[u8], i: usize) -> usize {
    b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p)
}

/// Blank `from..to` (exclusive), keeping newlines.
fn blank(out: &mut [u8], from: usize, to: usize) {
    let to = to.min(out.len());
    for c in out.iter_mut().take(to).skip(from) {
        if *c != b'\n' {
            *c = b' ';
        }
    }
}

/// End (exclusive, after the closing quote) of a quoted string starting at `i`.
fn quoted_end(b: &[u8], i: usize, q: u8, multiline: bool) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            b'\n' if !multiline => return j,
            _ => j += 1,
        }
    }
    b.len()
}

/// Replace comments with spaces and string interiors with spaces (quotes are
/// kept), so offsets and line numbers match the source exactly.
pub fn strip(src: &str, fam: Family) -> String {
    if fam == Family::None {
        return src.to_string();
    }
    let b = src.as_bytes();
    let n = b.len();
    let mut out = b.to_vec();
    let mut i = 0;
    let mut line_start = true;
    while i < n {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or(0);
        let prev = if i > 0 { b[i - 1] } else { b'\n' };
        match fam {
            Family::CLike | Family::Rust | Family::Js => {
                if c == b'/' && next == b'/' {
                    let e = eol(b, i);
                    blank(&mut out, i, e);
                    i = e;
                    continue;
                }
                if c == b'/' && next == b'*' {
                    let mut depth = 1;
                    let mut j = i + 2;
                    while j < n && depth > 0 {
                        if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                            depth -= 1;
                            j += 2;
                        } else if fam == Family::Rust && b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                            depth += 1;
                            j += 2;
                        } else {
                            j += 1;
                        }
                    }
                    blank(&mut out, i, j);
                    i = j;
                    continue;
                }
                // C++ raw string R"delim( … )delim"
                if fam == Family::CLike && c == b'R' && next == b'"' && !is_ident(prev) {
                    if let Some(p) = b[i + 2..].iter().take(18).position(|&x| x == b'(') {
                        let delim = &src[i + 2..i + 2 + p];
                        let close = format!("){delim}\"");
                        if let Some(e) = src[i + 3 + p..].find(&close) {
                            let end = i + 3 + p + e + close.len();
                            blank(&mut out, i + 2, end - 1);
                            i = end;
                            continue;
                        }
                    }
                }
                // Rust raw string r"…" / r#"…"#
                if fam == Family::Rust && c == b'r' && (next == b'"' || next == b'#') && !is_ident(prev) {
                    let hashes = b[i + 1..].iter().take_while(|&&x| x == b'#').count();
                    if b.get(i + 1 + hashes) == Some(&b'"') {
                        let close = format!("\"{}", "#".repeat(hashes));
                        let body = i + 2 + hashes;
                        let end = src[body..].find(&close).map_or(n, |e| body + e + close.len());
                        blank(&mut out, body, end.saturating_sub(1 + hashes));
                        i = end;
                        continue;
                    }
                }
                if c == b'"' {
                    let e = quoted_end(b, i, b'"', fam == Family::Rust);
                    blank(&mut out, i + 1, e.saturating_sub(1).max(i + 1));
                    i = e;
                    continue;
                }
                if c == b'`' && fam == Family::Js {
                    let e = quoted_end(b, i, b'`', true);
                    blank(&mut out, i + 1, e.saturating_sub(1).max(i + 1));
                    i = e;
                    continue;
                }
                if c == b'\'' {
                    if fam == Family::Js {
                        let e = quoted_end(b, i, b'\'', false);
                        blank(&mut out, i + 1, e.saturating_sub(1).max(i + 1));
                        i = e;
                        continue;
                    }
                    if fam == Family::CLike && prev.is_ascii_hexdigit() && is_ident(prev) {
                        // digit separator 1'000'000 (or an identifier; either way not a literal)
                        i += 1;
                        continue;
                    }
                    // char literal: closing quote within a few bytes on the same line
                    let lit_end = if next == b'\\' {
                        b[i + 2..].iter().take(10).position(|&x| x == b'\'').map(|p| i + 2 + p)
                    } else {
                        let len = src[i + 1..].chars().next().map_or(1, char::len_utf8);
                        (b.get(i + 1 + len) == Some(&b'\'') && next != b'\n').then_some(i + 1 + len)
                    };
                    if let Some(e) = lit_end {
                        blank(&mut out, i + 1, e);
                        i = e + 1;
                        continue;
                    }
                    // Rust lifetime / stray quote
                    i += 1;
                    continue;
                }
            }
            Family::Hash => {
                if c == b'#' {
                    let e = eol(b, i);
                    blank(&mut out, i, e);
                    i = e;
                    continue;
                }
                if c == b'"' || c == b'\'' {
                    if b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c) {
                        let tri = [c, c, c];
                        let body = i + 3;
                        let end = b[body..].windows(3).position(|w| w == tri).map_or(n, |p| body + p + 3);
                        blank(&mut out, i + 1, end.saturating_sub(1).max(i + 1));
                        i = end;
                        continue;
                    }
                    let e = quoted_end(b, i, c, false);
                    blank(&mut out, i + 1, e.saturating_sub(1).max(i + 1));
                    i = e;
                    continue;
                }
            }
            Family::Ini => {
                if line_start && (c == b'#' || c == b';') {
                    let e = eol(b, i);
                    blank(&mut out, i, e);
                    i = e;
                    continue;
                }
            }
            Family::None => {}
        }
        if c == b'\n' {
            line_start = true;
        } else if !c.is_ascii_whitespace() {
            line_start = false;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}

/// Byte offset → 1-based line number.
pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(s: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(s.bytes().enumerate().filter(|(_, c)| *c == b'\n').map(|(i, _)| i + 1));
        Lines { starts }
    }
    pub fn line_of(&self, off: usize) -> u32 {
        (self.starts.partition_point(|&s| s <= off)).max(1) as u32
    }
    pub fn start(&self, line: u32) -> usize {
        self.starts.get(line.saturating_sub(1) as usize).copied().unwrap_or(usize::MAX)
    }
    pub fn count(&self) -> usize {
        self.starts.len()
    }
}

/// Split an identifier into lowercase parts: `setServo` → `set servo`,
/// `LED_PIN` → `led pin`, `HTTPServer` → `http server`, `env:esp32` → `env esp32`.
pub fn split_ident(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut parts = Vec::new();
    let mut cur = String::new();
    for (k, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if !cur.is_empty() && c.is_uppercase() {
            let p = chars[k - 1];
            let nx = chars.get(k + 1).copied();
            if p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && nx.is_some_and(char::is_lowercase)) {
                parts.push(std::mem::take(&mut cur));
            }
        }
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Index of the `}` matching the `{` at `open` (or the last byte).
pub fn match_brace(scan: &[u8], open: usize) -> usize {
    let mut depth = 0i32;
    for (k, &c) in scan.iter().enumerate().skip(open) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    scan.len().saturating_sub(1)
}

/// From `from`, the first `{` or `;` outside parentheses/brackets.
/// Returns `(offset of the end, has_body)`; with a body the end is the matching `}`.
pub fn block_end(scan: &[u8], from: usize) -> (usize, bool) {
    let mut depth = 0i32;
    for k in from..scan.len() {
        match scan[k] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'{' if depth <= 0 => return (match_brace(scan, k), true),
            b';' if depth <= 0 => return (k, false),
            _ => {}
        }
    }
    (scan.len().saturating_sub(1), false)
}

fn comment_line(t: &str, fam: Family) -> bool {
    match fam {
        Family::CLike | Family::Rust | Family::Js => {
            t.starts_with("//") || t.starts_with("/*") || t.starts_with('*')
        }
        Family::Hash => t.starts_with('#') && !t.starts_with("#!"),
        Family::Ini => t.starts_with('#') || t.starts_with(';'),
        Family::None => false,
    }
}

/// First line (1-based) of the comment block directly above `line`, if any.
pub fn doc_start(src_lines: &[&str], line: u32, fam: Family) -> Option<u32> {
    let mut k = line as usize - 1; // index of the declaration line
    let mut top = None;
    while k > 0 {
        let t = src_lines[k - 1].trim();
        // attributes / decorators between the doc and the item
        let attr = t.starts_with("#[") || (fam == Family::Hash && t.starts_with('@'));
        if comment_line(t, fam) {
            top = Some(k as u32);
        } else if !attr {
            break;
        }
        k -= 1;
    }
    top
}

/// First meaningful line of the comment block above `line`.
pub fn doc_above(src_lines: &[&str], line: u32, fam: Family) -> String {
    let Some(top) = doc_start(src_lines, line, fam) else { return String::new() };
    for l in &src_lines[top as usize - 1..line as usize - 1] {
        let t = clean_comment(l);
        if !t.is_empty() {
            return t;
        }
    }
    String::new()
}

/// Strip comment markers from one line.
pub fn clean_comment(l: &str) -> String {
    let t = l.trim().trim_start_matches(['/', '*', '!', '#', ';', '-']).trim();
    let t = t.trim_end_matches("*/").trim();
    let t = t.strip_prefix("@brief").or_else(|| t.strip_prefix("\\brief")).unwrap_or(t).trim();
    if t.starts_with("#[") {
        return String::new();
    }
    t.chars().take(160).collect()
}

/// Levenshtein distance, bailing out early above `max`.
pub fn edit_distance(a: &str, b: &str, max: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            row_min = row_min.min(cur[j]);
        }
        if row_min > max {
            return max + 1;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}
