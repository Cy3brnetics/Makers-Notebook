//! Symbol extraction per language: regex and small hand parsers over text
//! whose comments and string interiors have been blanked ([`crate::lex::strip`]).
//! Robust rather than exact; misses are listed in the README.

use crate::lex::{self, block_end, doc_above, split_ident, strip, Family, Lines};
use crate::{SymKind, Symbol};
use regex::Regex;
use std::sync::LazyLock;

/// Languages the index understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    C,
    Python,
    OpenScad,
    Rust,
    Js,
    Markdown,
    Toml,
    Ini,
    Json,
    KicadSch,
    Text,
}

impl Lang {
    pub fn detect(rel: &str) -> Option<Lang> {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let lower = name.to_ascii_lowercase();
        let Some((_, ext)) = lower.rsplit_once('.') else {
            return matches!(lower.as_str(), "readme" | "makefile" | "license" | "changelog" | "todo" | "notes")
                .then_some(Lang::Text);
        };
        Some(match ext {
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ino" | "pde" => Lang::C,
            "py" | "pyw" | "pyi" => Lang::Python,
            "scad" => Lang::OpenScad,
            "rs" => Lang::Rust,
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => Lang::Js,
            "md" | "markdown" | "mdx" => Lang::Markdown,
            "toml" => Lang::Toml,
            "ini" | "cfg" => Lang::Ini,
            "json" => Lang::Json,
            "kicad_sch" => Lang::KicadSch,
            "txt" | "rst" | "yaml" | "yml" | "adoc" | "org" | "csv" => Lang::Text,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Python => "python",
            Lang::OpenScad => "openscad",
            Lang::Rust => "rust",
            Lang::Js => "js",
            Lang::Markdown => "markdown",
            Lang::Toml => "toml",
            Lang::Ini => "ini",
            Lang::Json => "json",
            Lang::KicadSch => "kicad_sch",
            Lang::Text => "text",
        }
    }

    pub fn parse(s: &str) -> Option<Lang> {
        [
            Lang::C, Lang::Python, Lang::OpenScad, Lang::Rust, Lang::Js, Lang::Markdown, Lang::Toml, Lang::Ini,
            Lang::Json, Lang::KicadSch, Lang::Text,
        ]
        .into_iter()
        .find(|l| l.as_str() == s)
    }

    pub fn family(self) -> Family {
        match self {
            Lang::C | Lang::OpenScad => Family::CLike,
            Lang::Rust => Family::Rust,
            Lang::Js => Family::Js,
            Lang::Python => Family::Hash,
            Lang::Toml | Lang::Ini => Family::Ini,
            Lang::Markdown | Lang::Json | Lang::KicadSch | Lang::Text => Family::None,
        }
    }

    /// Source code (chunked by symbol) rather than prose.
    pub fn is_code(self) -> bool {
        matches!(self, Lang::C | Lang::Python | Lang::OpenScad | Lang::Rust | Lang::Js)
    }
}

fn re(s: &str) -> Regex {
    Regex::new(s).expect("static regex")
}

/// Extract symbols. `file` and `local_only` are filled in by the caller.
pub fn extract(lang: Lang, src: &str) -> Vec<Symbol> {
    let mut v = match lang {
        Lang::C => extract_c(src),
        Lang::Python => extract_python(src),
        Lang::OpenScad => extract_rules(src, Family::CLike, &SCAD_RULES),
        Lang::Rust => extract_rules(src, Family::Rust, &RUST_RULES),
        Lang::Js => extract_rules(src, Family::Js, &JS_RULES),
        Lang::Markdown => extract_markdown(src),
        Lang::Toml | Lang::Ini => extract_ini(src),
        Lang::Json => extract_json(src),
        Lang::KicadSch => extract_kicad(src),
        Lang::Text => Vec::new(),
    };
    v.sort_by_key(|s| s.line);
    v
}

fn sym(name: &str, kind: SymKind, line: u32, end_line: u32) -> Symbol {
    Symbol {
        name: name.to_string(),
        kind,
        file: String::new(),
        line,
        end_line: end_line.max(line),
        signature: String::new(),
        doc: String::new(),
        container: None,
        value: None,
        decl_only: false,
        local_only: false,
    }
}

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

fn cap(s: String, n: usize) -> String {
    if s.chars().count() <= n {
        s
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push('…');
        t
    }
}

/// Source text of `from..to`, dropping blanked (comment) tails per line.
fn signature(src: &str, scan: &str, from: usize, to: usize) -> String {
    let to = to.min(src.len()).max(from);
    let mut out = String::new();
    for (sl, cl) in src[from..to].split('\n').zip(scan[from..to].split('\n')) {
        let keep = cl.trim_end().len();
        out.push_str(sl.get(..keep).unwrap_or(sl).trim());
        out.push(' ');
    }
    let s = collapse(&out);
    cap(s.trim_end_matches(['{', ';', ' ']).trim().to_string(), 240)
}

/// Source text for a value range, ending at the last non-blank byte of the scan.
fn value_text(src: &str, scan: &str, from: usize, to: usize) -> Option<String> {
    let seg = &scan[from..to];
    let lead = seg.len() - seg.trim_start().len();
    let body = seg.trim();
    if body.is_empty() {
        return None;
    }
    let s = src.get(from + lead..from + lead + body.len())?;
    Some(cap(collapse(s.trim_end_matches(';')), 120))
}

// ---------------------------------------------------------------- pins

static PIN_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?s)^\(?\s*(?:\d{1,3}[uU]?|A\d{1,2}|D\d{1,2}|GPIO_NUM_\d{1,2}|GPIO\d{1,2}|P[A-K]\d{1,2}|PIN_[A-Z]{1,2}\d{1,2}|LED_BUILTIN|(?:machine\.)?Pin\s*\(.*\)|board\.[A-Za-z0-9_]+)\s*\)?$")
});

/// True when a constant's name and value suggest a GPIO pin assignment.
pub fn is_pin(name: &str, value: Option<&str>) -> bool {
    let parts = split_ident(name);
    let pinish = parts.iter().any(|p| p == "pin" || p == "gpio") || name.to_ascii_lowercase().ends_with("pin");
    let not = parts
        .iter()
        .any(|p| matches!(p.as_str(), "count" | "num" | "mode" | "state" | "mask" | "pins" | "code" | "len" | "size"));
    if !pinish || not {
        return false;
    }
    value.is_none_or(|v| PIN_VALUE.is_match(v.trim()))
}

// ---------------------------------------------------------------- C / C++

static DEFINE: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)^\s*#\s*define\s+([A-Za-z_]\w*)(\([^)]*\))?(.*)$"));
static CONST_EXPR: LazyLock<Regex> =
    LazyLock::new(|| re(r#"^(?:[\s()\d.xXa-fA-FuUlL+\-*/<>|&~^%]+|".*"|'.*'|[\d.]+f?)$"#));
static CLASS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(typedef\s+)?(class|struct|union)\b\s*(?:(?:alignas\s*\([^)]*\)|__attribute__\s*\(\([^)]*\)\)|[A-Z][A-Z0-9_]*_EXPORT)\s*)*([A-Za-z_]\w*)?\s*(?:final\b\s*)?(?::[^(){};]*)?$")
});
static ENUM: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(typedef\s+)?enum\b\s*(?:class\b|struct\b)?\s*([A-Za-z_]\w*)?\s*(?::\s*[\w:\s]+)?$"));
static NAMESPACE: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:inline\s+)?namespace\b\s*([\w:]*)\s*$"));
static EXTERN_C: LazyLock<Regex> = LazyLock::new(|| re(r#"^extern\s*"[^"]*"\s*$"#));
static FN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:operator\s*(?:\(\)|[^\w\s()]+)|(?:[A-Za-z_]\w*(?:<[^<>()]*>)?::)*~?[A-Za-z_]\w*)$")
});
static FN_REST: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?s)^\s*(?:(?:const|volatile|override|final|noexcept(?:\s*\([^()]*\))?|throw\s*\([^()]*\)|&&|&|mutable|IRAM_ATTR|ICACHE_RAM_ATTR)\s*)*(?:->\s*[^;{=]+?)?\s*(?:=\s*(?:0|default|delete)\s*)?(?::.*)?$")
});
static ACCESS: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:public|private|protected)(?:\s+(?:slots|Q_SLOTS))?\s*:|^(?:signals|Q_SIGNALS)\s*:"));
static VAR_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"([A-Za-z_]\w*)\s*(?:\[[^\]]*\]\s*)*$"));

const NOT_FN: &[&str] = &[
    "if", "while", "for", "switch", "return", "sizeof", "catch", "alignof", "decltype", "static_assert", "defined",
    "else", "do", "case", "new", "delete", "throw", "typeof", "void", "int", "char", "bool", "float", "double", "long",
    "short", "unsigned", "signed", "auto", "const", "volatile",
];
const ATTR_CALLS: &[&str] = &["__attribute__", "__declspec", "alignas", "__asm__", "asm"];
const QUALIFIERS: &[&str] = &[
    "static", "inline", "extern", "virtual", "explicit", "friend", "constexpr", "consteval", "constinit",
    "IRAM_ATTR", "ICACHE_RAM_ATTR", "__inline", "__forceinline", "typename",
];
const TYPE_WORDS: &[&str] = &[
    "int", "char", "float", "double", "bool", "long", "short", "unsigned", "signed", "void", "byte", "word",
    "boolean", "size_t", "String", "auto",
];

fn match_paren(b: &[u8], open: usize) -> Option<usize> {
    let mut d = 0i32;
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' => d += 1,
            b')' => {
                d -= 1;
                if d == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// Offset of the first `=` that is an assignment (not `==`, `<=`, `operator=`), at paren depth 0.
fn assign_pos(h: &str) -> Option<usize> {
    let b = h.as_bytes();
    let mut d = 0i32;
    for k in 0..b.len() {
        match b[k] {
            b'(' | b'[' | b'{' => d += 1,
            b')' | b']' | b'}' => d -= 1,
            b'=' if d == 0 => {
                let prev = if k > 0 { b[k - 1] } else { b' ' };
                let next = b.get(k + 1).copied().unwrap_or(b' ');
                if next == b'=' || b"=!<>+-*/%&|^".contains(&prev) || h[..k].trim_end().ends_with("operator") {
                    continue;
                }
                return Some(k);
            }
            _ => {}
        }
    }
    None
}

struct FnHead<'a> {
    name_off: usize,
    name: &'a str,
    prefix: &'a str,
    params: &'a str,
    rest: &'a str,
}

fn fn_head(h: &str) -> Option<FnHead<'_>> {
    let b = h.as_bytes();
    let mut k = 0;
    while k < b.len() {
        if b[k] == b'(' {
            let bt = h[..k].trim_end();
            let m = FN_NAME.find(bt)?;
            let name = m.as_str();
            let last = name.rsplit("::").next().unwrap_or(name);
            let close = match_paren(b, k)?;
            if ATTR_CALLS.contains(&last) {
                k = close + 1;
                continue;
            }
            if NOT_FN.contains(&last) || assign_pos(&bt[..m.start()]).is_some() {
                return None;
            }
            let prefix = bt[..m.start()].trim();
            if prefix.ends_with('.') || prefix.ends_with("->") || prefix.ends_with(',') {
                return None;
            }
            return Some(FnHead { name_off: m.start(), name, prefix, params: &h[k + 1..close], rest: &h[close + 1..] });
        }
        if b[k] == b'=' && assign_pos(&h[..=k]).is_some() {
            return None;
        }
        k += 1;
    }
    None
}

fn has_type(prefix: &str) -> bool {
    let cleaned = prefix.replace(['*', '&'], " ");
    cleaned.split_whitespace().any(|w| !QUALIFIERS.contains(&w))
}

/// Do these parameters read like a declaration (`int a, char *b`) rather than arguments (`9, PIN`)?
fn params_decl_like(p: &str) -> bool {
    let p = p.trim();
    if p.is_empty() || p == "void" || p == "..." {
        return true;
    }
    p.split(',').all(|piece| {
        let piece = piece.split('=').next().unwrap_or("").trim();
        if piece.is_empty() {
            return false;
        }
        let words: Vec<&str> = piece.split_whitespace().collect();
        words.len() >= 2
            || piece.contains(['*', '&', '<'])
            || piece.contains("::")
            || TYPE_WORDS.contains(&piece)
            || piece.ends_with("_t")
            || piece == "..."
            || (piece.chars().next().is_some_and(char::is_uppercase)
                && piece.chars().any(char::is_lowercase)
                && piece.chars().all(|c| c.is_alphanumeric() || c == '_'))
    })
}

/// Strip leading access labels and `template<…>`; returns the offset into `h`.
fn clean_header(h: &str) -> usize {
    let mut off = 0;
    loop {
        let t = &h[off..];
        let ws = t.len() - t.trim_start().len();
        off += ws;
        let t = &h[off..];
        if let Some(m) = ACCESS.find(t) {
            if t.as_bytes().get(m.end()) != Some(&b':') {
                off += m.end();
                continue;
            }
        }
        if t.starts_with("template") && t[8..].trim_start().starts_with('<') {
            let lt = off + 8 + (t[8..].len() - t[8..].trim_start().len());
            let mut d = 0;
            let mut end = None;
            for (k, c) in h.bytes().enumerate().skip(lt) {
                match c {
                    b'<' => d += 1,
                    b'>' => {
                        d -= 1;
                        if d == 0 {
                            end = Some(k + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(e) = end {
                off = e;
                continue;
            }
        }
        return off;
    }
}

#[derive(Clone)]
enum Scope {
    Top,
    Ns(Option<String>),
    Class(String),
    Transparent,
}

struct CState<'a> {
    src: &'a str,
    scan: &'a str,
    lines: Lines,
    src_lines: Vec<&'a str>,
    out: Vec<Symbol>,
    stack: Vec<Scope>,
    /// (symbol index, scope depth at which the typedef name follows)
    pending_typedef: Option<(usize, usize)>,
}

impl CState<'_> {
    fn container(&self) -> Option<String> {
        let names: Vec<&str> = self
            .stack
            .iter()
            .filter_map(|s| match s {
                Scope::Ns(Some(n)) | Scope::Class(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        (!names.is_empty()).then(|| names.join("::"))
    }
    fn in_class(&self) -> Option<&str> {
        match self.stack.last() {
            Some(Scope::Class(n)) => Some(n.as_str()),
            _ => None,
        }
    }
    fn push(&mut self, mut s: Symbol, head_off: usize) -> usize {
        let first_line = self.lines.line_of(head_off);
        if s.doc.is_empty() {
            s.doc = doc_above(&self.src_lines, first_line, Family::CLike);
        }
        self.out.push(s);
        self.out.len() - 1
    }

    /// `{` at declaration level: returns where to continue and whether the
    /// header start resets (false for `= {` initialisers).
    fn open(&mut self, hs: usize, brace: usize) -> (usize, bool, Option<Scope>) {
        let raw = &self.scan[hs..brace];
        let off = clean_header(raw);
        let h = raw[off..].trim_end();
        let base = hs + off;
        let skip = |me: &Self| (lex::match_brace(me.scan.as_bytes(), brace), true, None);
        if h.is_empty() {
            return skip(self);
        }
        if let Some(c) = NAMESPACE.captures(h) {
            let name = c.get(1).map(|m| m.as_str()).filter(|n| !n.is_empty()).map(str::to_string);
            if let Some(n) = &name {
                let end = lex::match_brace(self.scan.as_bytes(), brace);
                let mut s = sym(n, SymKind::Module, self.lines.line_of(base), self.lines.line_of(end));
                s.signature = format!("namespace {n}");
                s.container = self.container();
                self.push(s, base);
            }
            return (brace, true, Some(Scope::Ns(name)));
        }
        if EXTERN_C.is_match(h) {
            return (brace, true, Some(Scope::Transparent));
        }
        if let Some(c) = CLASS.captures(h) {
            let kind = if &c[2] == "class" { SymKind::Class } else { SymKind::Struct };
            let end = lex::match_brace(self.scan.as_bytes(), brace);
            let name = c.get(3).map(|m| m.as_str().to_string());
            let line = c.get(3).map_or(self.lines.line_of(base), |m| self.lines.line_of(base + m.start()));
            let mut s = sym(name.as_deref().unwrap_or(""), kind, line, self.lines.line_of(end));
            s.signature = signature(self.src, self.scan, base, brace);
            s.container = self.container();
            let idx = self.push(s, base);
            if name.is_none() {
                if c.get(1).is_some() {
                    self.pending_typedef = Some((idx, self.stack.len()));
                } else {
                    self.out.pop();
                }
            }
            return (brace, true, Some(Scope::Class(name.unwrap_or_default())));
        }
        if let Some(c) = ENUM.captures(h) {
            let end = lex::match_brace(self.scan.as_bytes(), brace);
            let ename = c.get(2).map(|m| m.as_str().to_string());
            let enum_pinish = ename.as_deref().is_some_and(|n| {
                let p = split_ident(n);
                p.iter().any(|x| x == "pin" || x == "pins" || x == "gpio")
            });
            let mut s = sym(ename.as_deref().unwrap_or(""), SymKind::Enum, self.lines.line_of(base), self.lines.line_of(end));
            s.signature = signature(self.src, self.scan, base, brace);
            s.container = self.container();
            let idx = self.push(s, base);
            if ename.is_none() {
                if c.get(1).is_some() {
                    self.pending_typedef = Some((idx, self.stack.len()));
                } else {
                    self.out.pop();
                }
            }
            // members
            let member_container = ename.clone().or_else(|| self.container());
            let mut start = brace + 1;
            let body_end = end;
            let mut d = 0i32;
            let b = self.scan.as_bytes();
            for k in brace + 1..=body_end {
                let c = b[k];
                match c {
                    b'(' | b'{' | b'[' => d += 1,
                    b')' | b']' => d -= 1,
                    b'}' if d > 0 => d -= 1,
                    _ => {}
                }
                if (c == b',' && d == 0) || k == body_end {
                    let piece = &self.scan[start..k];
                    let lead = piece.len() - piece.trim_start().len();
                    let t = piece.trim();
                    if let Some(m) = VAR_NAME.find(t.split('=').next().unwrap_or("").trim_end()) {
                        let name = m.as_str().trim();
                        let name = name.split(|ch: char| !ch.is_alphanumeric() && ch != '_').next().unwrap_or(name);
                        if !name.is_empty() {
                            let noff = start + lead;
                            let value = t.find('=').and_then(|eq| {
                                value_text(self.src, self.scan, start + lead + eq + 1, start + lead + t.len())
                            });
                            let kind = if is_pin(name, value.as_deref()) || (enum_pinish && value.as_deref().is_none_or(|v| PIN_VALUE.is_match(v)))
                            {
                                SymKind::Pin
                            } else {
                                SymKind::Const
                            };
                            let line = self.lines.line_of(noff);
                            let mut s = sym(name, kind, line, line);
                            s.signature = collapse(self.src_lines.get(line as usize - 1).unwrap_or(&"").trim().trim_end_matches(','));
                            s.value = value;
                            s.container = member_container.clone();
                            s.doc = doc_above(&self.src_lines, line, Family::CLike);
                            self.out.push(s);
                        }
                    }
                    start = k + 1;
                }
            }
            return (end, true, None);
        }
        if assign_pos(h).is_some() {
            // `int a[] = { … };` – let the `;` handler classify it
            return (lex::match_brace(self.scan.as_bytes(), brace), false, None);
        }
        if let Some(f) = fn_head(h) {
            if FN_REST.is_match(f.rest) {
                let end = lex::match_brace(self.scan.as_bytes(), brace);
                self.add_fn(&f, base, brace, end, false);
                return (end, true, None);
            }
        }
        skip(self)
    }

    fn add_fn(&mut self, f: &FnHead, base: usize, head_end: usize, end: usize, decl: bool) {
        let name_off = base + f.name_off;
        let (container, name, method) = match f.name.rsplit_once("::") {
            Some((q, n)) => {
                let outer = self.container();
                let q = match outer {
                    Some(o) => format!("{o}::{q}"),
                    None => q.to_string(),
                };
                (Some(q), n, true)
            }
            None => (self.container(), f.name, self.in_class().is_some()),
        };
        let kind = if method { SymKind::Method } else { SymKind::Function };
        let mut s = sym(name, kind, self.lines.line_of(name_off), self.lines.line_of(end));
        s.signature = signature(self.src, self.scan, base, head_end);
        s.container = container;
        s.decl_only = decl;
        self.push(s, base);
    }

    /// `;` at declaration level.
    fn stmt(&mut self, hs: usize, semi: usize) {
        let raw = &self.scan[hs..semi];
        let off = clean_header(raw);
        let h = raw[off..].trim_end();
        let base = hs + off;
        if let Some((idx, _)) = self.pending_typedef.filter(|p| p.1 == self.stack.len()) {
            self.pending_typedef = None;
            if let Some(m) = VAR_NAME.find(h.split(',').next().unwrap_or("").trim()) {
                if self.out[idx].name.is_empty() {
                    self.out[idx].name = m.as_str().trim().to_string();
                    self.out[idx].signature = format!("typedef {}", self.out[idx].name);
                }
                return;
            }
        }
        if h.is_empty() {
            return;
        }
        let first = h.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
        if matches!(first, "typedef" | "using" | "static_assert" | "friend" | "return" | "goto" | "namespace" | "class" | "struct" | "enum" | "union" | "template")
        {
            return;
        }
        let in_class = self.in_class().map(str::to_string);
        if let Some(f) = fn_head(h) {
            let last = f.name.rsplit("::").next().unwrap_or(f.name);
            let is_ctor = in_class.as_deref().is_some_and(|c| last == c || last.strip_prefix('~') == Some(c));
            if FN_REST.is_match(f.rest) && params_decl_like(f.params) && (has_type(f.prefix) || is_ctor) {
                self.add_fn(&f, base, semi, semi, true);
                return;
            }
            // `Servo myServo(9);` – an object constructed with arguments
            if has_type(f.prefix) && !f.name.contains("::") && f.rest.trim().is_empty() {
                let value = value_text(self.src, self.scan, base + f.name_off + f.name.len() + 1, base + f.name_off + f.name.len() + 1 + f.params.len());
                self.add_var(f.name, f.prefix, value, base, base + f.name_off, semi, in_class.is_some());
            }
            return;
        }
        let (lhs, rhs) = match assign_pos(h) {
            Some(p) => (&h[..p], Some(p + 1)),
            None => (h, None),
        };
        // first declarator only
        let lhs_first = {
            let mut d = 0i32;
            let mut cut = lhs.len();
            for (k, c) in lhs.bytes().enumerate() {
                match c {
                    b'<' | b'(' | b'[' => d += 1,
                    b'>' | b')' | b']' => d -= 1,
                    b',' if d == 0 => {
                        cut = k;
                        break;
                    }
                    _ => {}
                }
            }
            &lhs[..cut]
        };
        let Some(m) = VAR_NAME.find(lhs_first.trim_end()) else { return };
        let name = m.as_str().split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
        let prefix = lhs_first[..m.start()].trim();
        if name.is_empty() || !has_type(prefix) || prefix.ends_with("::") || prefix.ends_with('.') || prefix.contains('(') {
            return;
        }
        let value = rhs.and_then(|p| {
            let end = {
                let t = &h[p..];
                let mut d = 0i32;
                let mut cut = t.len();
                for (k, c) in t.bytes().enumerate() {
                    match c {
                        b'(' | b'[' | b'{' => d += 1,
                        b')' | b']' | b'}' => d -= 1,
                        b',' if d == 0 => {
                            cut = k;
                            break;
                        }
                        _ => {}
                    }
                }
                p + cut
            };
            value_text(self.src, self.scan, base + p, base + end)
        });
        self.add_var(name, prefix, value, base, base + m.start(), semi, in_class.is_some());
    }

    #[allow(clippy::too_many_arguments)]
    fn add_var(&mut self, name: &str, prefix: &str, value: Option<String>, base: usize, name_off: usize, semi: usize, in_class: bool) {
        if NOT_FN.contains(&name) || TYPE_WORDS.contains(&name) {
            return;
        }
        let words: Vec<&str> = prefix.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
        let is_const = words.iter().any(|w| matches!(*w, "const" | "constexpr" | "PROGMEM"));
        let pin = value.is_some() && is_pin(name, value.as_deref());
        if in_class && !(is_const || pin || words.contains(&"static")) {
            return;
        }
        let kind = if pin {
            SymKind::Pin
        } else if is_const {
            SymKind::Const
        } else {
            SymKind::Var
        };
        let mut s = sym(name, kind, self.lines.line_of(name_off), self.lines.line_of(semi));
        s.signature = signature(self.src, self.scan, base, semi);
        s.value = value;
        s.container = self.container();
        s.decl_only = words.contains(&"extern");
        self.push(s, base);
    }
}

fn extract_c(src: &str) -> Vec<Symbol> {
    let mut scan = strip(src, Family::CLike).into_bytes();
    let lines = Lines::new(src);
    let src_lines: Vec<&str> = src.split('\n').collect();
    let mut out = Vec::new();
    let n = scan.len();
    // Preprocessor directives: record #defines, then blank every directive.
    let mut k = 0;
    while k < n {
        let e = scan[k..].iter().position(|&c| c == b'\n').map_or(n, |p| k + p);
        let lead = scan[k..e].iter().take_while(|c| c.is_ascii_whitespace()).count();
        if scan.get(k + lead) == Some(&b'#') {
            let mut end = e;
            while end < n && scan[k..end].trim_ascii_end().ends_with(b"\\") {
                end = scan[end + 1..].iter().position(|&c| c == b'\n').map_or(n, |p| end + 1 + p);
            }
            let text = String::from_utf8_lossy(&scan[k..end]).replace("\\\n", "  ");
            if let Some(c) = DEFINE.captures(&text) {
                let name = &c[1];
                let name_off = k + c.get(1).map_or(0, |m| m.start());
                let line = lines.line_of(name_off);
                let first_src = src_lines.get(line as usize - 1).copied().unwrap_or("");
                let scan_line = std::str::from_utf8(&scan[lines.start(line)..e]).unwrap_or("");
                let sig = collapse(first_src.get(..scan_line.trim_end().len()).unwrap_or(first_src).trim_end_matches('\\'));
                let mut s = sym(name, SymKind::Macro, line, lines.line_of(end));
                s.doc = doc_above(&src_lines, line, Family::CLike);
                s.signature = cap(sig, 240);
                if c.get(2).is_none() {
                    let vr = c.get(3).map_or(0..0, |m| m.range());
                    let scan_text = std::str::from_utf8(&scan[k..end]).unwrap_or("");
                    let value = scan_text
                        .get(vr.clone())
                        .and_then(|_| value_text(&src[k..end], scan_text, vr.start, vr.end));
                    match &value {
                        None => {
                            let guard = name.ends_with("_H") || name.ends_with("_H_") || name.ends_with("_HPP") || name.ends_with("_INCLUDED") || name.starts_with("__");
                            if guard {
                                k = end + 1;
                                continue;
                            }
                        }
                        Some(v) => {
                            if is_pin(name, Some(v)) {
                                s.kind = SymKind::Pin;
                            } else if CONST_EXPR.is_match(v) {
                                s.kind = SymKind::Const;
                            }
                        }
                    }
                    s.value = value;
                }
                out.push(s);
            }
            for c in &mut scan[k..end] {
                if *c != b'\n' {
                    *c = b' ';
                }
            }
            k = end + 1;
            continue;
        }
        k = e + 1;
    }
    let scan = String::from_utf8(scan).unwrap_or_default();
    if scan.len() != src.len() {
        return out;
    }
    let mut st = CState { src, scan: &scan, lines, src_lines, out, stack: vec![Scope::Top], pending_typedef: None };
    let b = scan.as_bytes();
    let mut hs = 0;
    let mut paren = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' => paren += 1,
            b')' => paren = (paren - 1).max(0),
            b';' if paren == 0 => {
                st.stmt(hs, i);
                hs = i + 1;
            }
            b'{' if paren == 0 => {
                let (next, reset, scope) = st.open(hs, i);
                if let Some(sc) = scope {
                    st.stack.push(sc);
                }
                i = next;
                if reset {
                    hs = i + 1;
                }
            }
            b'}' if paren == 0 => {
                if st.stack.len() > 1 {
                    st.stack.pop();
                }
                hs = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    st.out.retain(|s| !s.name.is_empty());
    st.out
}

// ---------------------------------------------------------------- rule engine (Rust, JS/TS, OpenSCAD)

struct Rule {
    re: Regex,
    kind: SymKind,
    /// Opens a scope whose items get this name as container.
    container: bool,
    /// The scope is class-like (functions inside become methods).
    class_like: bool,
    /// Emit a symbol (false for `impl` blocks).
    emit: bool,
    /// Group 2 is a value (ends at `;` or end of line).
    value: bool,
    /// Only directly inside a class-like scope.
    method: bool,
}

fn rule(re_s: &str, kind: SymKind) -> Rule {
    Rule { re: re(re_s), kind, container: false, class_like: false, emit: true, value: false, method: false }
}

static RUST_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let vis = r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?";
    vec![
        rule(&format!(r#"{vis}(?:(?:const|async|unsafe|default)\s+|extern\s+"[^"]*"\s+)*fn\s+([A-Za-z_]\w*)"#), SymKind::Function),
        rule(&format!(r"{vis}(?:struct|union)\s+([A-Za-z_]\w*)"), SymKind::Struct),
        rule(&format!(r"{vis}enum\s+([A-Za-z_]\w*)"), SymKind::Enum),
        Rule { container: true, class_like: true, ..rule(&format!(r"{vis}(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)"), SymKind::Class) },
        Rule {
            container: true,
            class_like: true,
            emit: false,
            ..rule(r"^\s*(?:unsafe\s+)?impl\b(?:\s*<[^{]*?>)?\s+(?:[^{]*?\s+for\s+)?(?:\w+::)*([A-Za-z_]\w*)", SymKind::Class)
        },
        Rule { container: true, ..rule(&format!(r"{vis}mod\s+([A-Za-z_]\w*)"), SymKind::Module) },
        Rule { value: true, ..rule(&format!(r"{vis}(?:const|static(?:\s+mut)?)\s+([A-Za-z_]\w*)\s*:[^=]*=\s*([^;]*)"), SymKind::Const) },
        rule(r"^\s*(?:#\[macro_export\]\s*)?macro_rules!\s*([A-Za-z_]\w*)", SymKind::Macro),
        rule(&format!(r"{vis}type\s+([A-Za-z_]\w*)"), SymKind::Struct),
    ]
});

static JS_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let ex = r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?";
    vec![
        rule(&format!(r"{ex}(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)\s*[<(]"), SymKind::Function),
        Rule { container: true, class_like: true, ..rule(&format!(r"{ex}(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)"), SymKind::Class) },
        rule(&format!(r"{ex}(?:interface|type)\s+([A-Za-z_$][\w$]*)"), SymKind::Struct),
        rule(&format!(r"{ex}(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)"), SymKind::Enum),
        rule(
            &format!(r"{ex}(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]+)?=>|[A-Za-z_$][\w$]*\s*=>)"),
            SymKind::Function,
        ),
        Rule { value: true, ..rule(&format!(r"{ex}const\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(.*)"), SymKind::Const) },
        Rule { value: true, ..rule(&format!(r"{ex}(?:let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(.*)"), SymKind::Var) },
        Rule {
            method: true,
            ..rule(
                r"^\s*(?:(?:public|private|protected|static|async|readonly|override|abstract|get|set)\s+)*\*?(#?[A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\([^)]*\)\s*(?::[^{;]+)?\{",
                SymKind::Method,
            )
        },
    ]
});

static SCAD_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        rule(r"^\s*module\s+([A-Za-z_]\w*)\s*\(", SymKind::Module),
        rule(r"^\s*function\s+([A-Za-z_]\w*)\s*\(", SymKind::Function),
        Rule { value: true, ..rule(r"^\s*([A-Za-z_]\w*)\s*=\s*([^;]*);", SymKind::Param) },
    ]
});

const JS_NOT_METHOD: &[&str] = &["if", "for", "while", "switch", "catch", "function", "return", "constructor_"];

fn extract_rules(src: &str, fam: Family, rules: &[Rule]) -> Vec<Symbol> {
    let scan = strip(src, fam);
    if scan.len() != src.len() {
        return Vec::new();
    }
    let sb = scan.as_bytes();
    let lines = Lines::new(&scan);
    let src_lines: Vec<&str> = src.split('\n').collect();
    let scan_lines: Vec<&str> = scan.split('\n').collect();
    let mut depth_at = Vec::with_capacity(scan_lines.len());
    let mut d = 0i32;
    for l in &scan_lines {
        depth_at.push(d);
        for c in l.bytes() {
            match c {
                b'{' => d += 1,
                b'}' => d -= 1,
                _ => {}
            }
        }
    }
    struct Open {
        name: String,
        end: usize,
        class_like: bool,
        depth: i32,
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut skip_until = 0usize;
    let mut out = Vec::new();
    for (li, text) in scan_lines.iter().enumerate() {
        let line = li as u32 + 1;
        let ls = lines.start(line);
        if ls <= skip_until && skip_until > 0 {
            continue;
        }
        while stack.last().is_some_and(|o| o.end < ls) {
            stack.pop();
        }
        let expected = stack.last().map_or(0, |o| o.depth + 1);
        if depth_at[li] != expected {
            continue;
        }
        for r in rules {
            let top_class = stack.last().is_some_and(|o| o.class_like);
            if r.method && !top_class {
                continue;
            }
            let Some(c) = r.re.captures(text) else { continue };
            let Some(m) = c.get(1) else { continue };
            let name = m.as_str();
            if r.method && JS_NOT_METHOD.contains(&name) {
                continue;
            }
            let name_off = ls + m.start();
            let stmt_start = ls + (text.len() - text.trim_start().len());
            let (end, body, head_end) = if r.value {
                let eol = ls + text.len();
                let semi = text[m.end()..].find(';').map_or(eol, |p| ls + m.end() + p);
                (semi, false, semi)
            } else {
                let (end, body) = block_end(sb, name_off);
                let head_end = if body {
                    scan[name_off..=end].find('{').map_or(end, |p| name_off + p)
                } else {
                    end
                };
                (end, body, head_end)
            };
            let mut kind = r.kind;
            if kind == SymKind::Function && top_class {
                kind = SymKind::Method;
            }
            if r.emit {
                let mut s = sym(name, kind, line, lines.line_of(end));
                s.signature = signature(src, &scan, stmt_start, head_end.max(stmt_start));
                s.doc = doc_above(&src_lines, line, fam);
                if s.doc.is_empty() && fam == Family::CLike {
                    // OpenSCAD customizer: trailing comment on the parameter line
                    if let Some(p) = src_lines[li].find("//") {
                        s.doc = lex::clean_comment(&src_lines[li][p..]);
                    }
                }
                s.container = stack.last().map(|o| o.name.clone());
                if r.value {
                    s.value = c.get(2).and_then(|v| value_text(src, &scan, ls + v.start(), ls + v.end()));
                    if is_pin(name, s.value.as_deref()) {
                        s.kind = SymKind::Pin;
                    }
                }
                // OpenSCAD `function f(x) = …;` has no braces but is a definition
                s.decl_only = matches!(kind, SymKind::Function | SymKind::Method) && !body && fam != Family::CLike;
                out.push(s);
            }
            if r.container && body {
                stack.push(Open { name: name.to_string(), end, class_like: r.class_like, depth: depth_at[li] });
            } else if body {
                skip_until = end;
            }
            break;
        }
    }
    out
}

// ---------------------------------------------------------------- Python

static PY_DEF: LazyLock<Regex> = LazyLock::new(|| re(r"^(\s*)(?:async\s+)?def\s+([A-Za-z_]\w*)\s*\("));
static PY_CLASS: LazyLock<Regex> = LazyLock::new(|| re(r"^(\s*)class\s+([A-Za-z_]\w*)"));
static PY_PIN: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(?:self\.)?([A-Za-z_]\w*)\s*(?::[^=]+)?=\s*((?:machine\.)?Pin\s*\(.*)$"));
static PY_ASSIGN: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z_]\w*)\s*(?::[^=]+)?=\s*([^=].*)$"));

fn extract_python(src: &str) -> Vec<Symbol> {
    let scan = strip(src, Family::Hash);
    let src_lines: Vec<&str> = src.split('\n').collect();
    let scan_lines: Vec<&str> = scan.split('\n').collect();
    let mut out: Vec<Symbol> = Vec::new();
    // (indent, name, is_class, symbol index)
    let mut stack: Vec<(usize, String, bool, usize)> = Vec::new();
    let mut last_nonblank = 0u32;
    let mut paren = 0i32;
    let indent_of = |l: &str| l.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 8 } else { 1 }).sum::<usize>();
    for (li, st) in scan_lines.iter().enumerate() {
        let line = li as u32 + 1;
        let cont = paren > 0;
        for c in st.bytes() {
            match c {
                b'(' | b'[' | b'{' => paren += 1,
                b')' | b']' | b'}' => paren -= 1,
                _ => {}
            }
        }
        if st.trim().is_empty() || cont {
            if !st.trim().is_empty() {
                last_nonblank = line;
            }
            continue;
        }
        let indent = indent_of(st);
        while stack.last().is_some_and(|t| t.0 >= indent) {
            let (_, _, _, idx) = stack.pop().unwrap_or_default();
            out[idx].end_line = last_nonblank.max(out[idx].line);
        }
        last_nonblank = line;
        let container = (!stack.is_empty()).then(|| stack.iter().map(|t| t.1.as_str()).collect::<Vec<_>>().join("."));
        let doc = || doc_above(&src_lines, line, Family::Hash);
        if let Some(c) = PY_DEF.captures(st) {
            let kind = if stack.last().is_some_and(|t| t.2) { SymKind::Method } else { SymKind::Function };
            let mut s = sym(&c[2], kind, line, line);
            s.signature = collapse(src_lines[li].trim().trim_end_matches(':'));
            s.doc = doc();
            if s.doc.is_empty() {
                s.doc = py_docstring(&src_lines, li + 1);
            }
            s.container = container;
            out.push(s);
            stack.push((indent, c[2].to_string(), false, out.len() - 1));
        } else if let Some(c) = PY_CLASS.captures(st) {
            let mut s = sym(&c[2], SymKind::Class, line, line);
            s.signature = collapse(src_lines[li].trim().trim_end_matches(':'));
            s.doc = doc();
            if s.doc.is_empty() {
                s.doc = py_docstring(&src_lines, li + 1);
            }
            s.container = container;
            out.push(s);
            stack.push((indent, c[2].to_string(), true, out.len() - 1));
        } else if let Some(c) = PY_PIN.captures(st) {
            let mut s = sym(&c[1], SymKind::Pin, line, line);
            let off = c.get(2).map_or(0, |m| m.start());
            s.value = src_lines[li].get(off..).map(|v| cap(collapse(v), 120));
            s.signature = collapse(src_lines[li].trim());
            s.doc = doc();
            s.container = container;
            out.push(s);
        } else if stack.is_empty() {
            if let Some(c) = PY_ASSIGN.captures(st) {
                let name = &c[1];
                let off = c.get(2).map_or(0, |m| m.start());
                let value = value_text(src_lines[li], st, off, st.len());
                let upper = name.chars().any(char::is_alphabetic) && !name.chars().any(char::is_lowercase);
                let kind = if is_pin(name, value.as_deref()) {
                    SymKind::Pin
                } else if upper {
                    SymKind::Const
                } else {
                    SymKind::Var
                };
                let mut s = sym(name, kind, line, line);
                s.value = value;
                s.signature = cap(collapse(src_lines[li].trim()), 240);
                s.doc = doc();
                out.push(s);
            }
        }
    }
    while let Some((_, _, _, idx)) = stack.pop() {
        out[idx].end_line = last_nonblank.max(out[idx].line);
    }
    out
}

fn py_docstring(lines: &[&str], from: usize) -> String {
    for l in lines.iter().skip(from).take(3) {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        for q in ["\"\"\"", "'''"] {
            if let Some(rest) = t.strip_prefix(q) {
                let first = rest.split(q).next().unwrap_or("").trim();
                if !first.is_empty() {
                    return cap(first.to_string(), 160);
                }
                // docstring text on the following line
                if let Some(n) = lines.get(from + 1) {
                    return cap(n.trim().trim_end_matches(q).trim().to_string(), 160);
                }
            }
        }
        break;
    }
    String::new()
}

// ---------------------------------------------------------------- Markdown

static MD_HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"^(#{1,6})\s+(.+?)\s*#*\s*$"));
static MD_TASK: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*[-*+]\s+\[([ xX])\]\s+(.+?)\s*$"));
static MD_TAG: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|\s)#([A-Za-z][\w/-]*)"));
static FM_KEY: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z_][\w-]*)\s*:\s*(.*)$"));

/// Heading path for each line: used by chunking too.
pub fn heading_path(stack: &[(usize, String)]) -> String {
    stack.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" > ")
}

fn extract_markdown(src: &str) -> Vec<Symbol> {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out: Vec<Symbol> = Vec::new();
    let mut start = 0;
    let mut seen_tags = std::collections::HashSet::new();
    let mut tag = |out: &mut Vec<Symbol>, name: &str, line: u32, container: Option<String>| {
        let name = name.trim().trim_start_matches('#').trim_matches(['"', '\'']);
        if !name.is_empty() && seen_tags.insert(name.to_lowercase()) {
            let mut s = sym(name, SymKind::Tag, line, line);
            s.signature = format!("#{name}");
            s.container = container;
            out.push(s);
        }
    };
    // front matter
    if lines.first().map(|l| l.trim_end()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| matches!(l.trim_end(), "---" | "...")) {
            let mut in_tags = false;
            for (k, l) in lines[1..=end].iter().enumerate() {
                let line = k as u32 + 2;
                if let Some(c) = FM_KEY.captures(l) {
                    let key = &c[1];
                    let val = c[2].trim();
                    in_tags = matches!(key, "tags" | "tag" | "keywords") && val.is_empty();
                    let mut s = sym(key, SymKind::Var, line, line);
                    s.signature = collapse(l.trim());
                    s.value = (!val.is_empty()).then(|| cap(val.to_string(), 120));
                    s.container = Some("front matter".into());
                    out.push(s);
                    if matches!(key, "tags" | "tag" | "keywords") && !val.is_empty() {
                        for t in val.trim_matches(['[', ']']).split([',', ' ']) {
                            tag(&mut out, t, line, None);
                        }
                    }
                } else if in_tags {
                    if let Some(t) = l.trim().strip_prefix("- ") {
                        tag(&mut out, t, line, None);
                    }
                }
            }
            start = end + 2;
        }
    }
    let mut stack: Vec<(usize, String, usize)> = Vec::new(); // (level, text, symbol idx)
    let mut fence: Option<&str> = None;
    let total = lines.len() as u32;
    for (k, l) in lines.iter().enumerate().skip(start) {
        let line = k as u32 + 1;
        let t = l.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(if t.starts_with("```") { "```" } else { "~~~" });
            continue;
        }
        let path = |stack: &[(usize, String, usize)]| {
            (!stack.is_empty()).then(|| stack.iter().map(|s| s.1.as_str()).collect::<Vec<_>>().join(" > "))
        };
        if let Some(c) = MD_HEADING.captures(l) {
            let level = c[1].len();
            while stack.last().is_some_and(|s| s.0 >= level) {
                let (_, _, idx) = stack.pop().unwrap_or_default();
                out[idx].end_line = line - 1;
            }
            let text = c[2].trim().to_string();
            let mut s = sym(&text, SymKind::Heading, line, line);
            s.signature = collapse(l.trim());
            s.container = path(&stack);
            out.push(s);
            stack.push((level, text, out.len() - 1));
            continue;
        }
        if let Some(c) = MD_TASK.captures(l) {
            let mut s = sym(&c[2], SymKind::Task, line, line);
            s.signature = collapse(l.trim());
            s.value = Some(if &c[1] == " " { "open".into() } else { "done".into() });
            s.container = path(&stack);
            out.push(s);
        }
        if l.contains('#') {
            for c in MD_TAG.captures_iter(l) {
                let name = &c[1];
                if !name.chars().all(|ch| ch.is_ascii_digit()) {
                    tag(&mut out, name, line, path(&stack));
                }
            }
        }
    }
    while let Some((_, _, idx)) = stack.pop() {
        out[idx].end_line = total.max(out[idx].line);
    }
    out
}

// ---------------------------------------------------------------- INI / TOML

static INI_SECTION: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*$"));
static INI_KEY: LazyLock<Regex> = LazyLock::new(|| re(r#"^\s*([A-Za-z_"][\w.\-"]*)\s*[=:]\s*(.*?)\s*$"#));

fn extract_ini(src: &str) -> Vec<Symbol> {
    let scan = strip(src, Family::Ini);
    let src_lines: Vec<&str> = src.split('\n').collect();
    let mut out: Vec<Symbol> = Vec::new();
    let mut section: Option<(String, usize)> = None;
    let mut last = 0u32;
    for (k, l) in scan.split('\n').enumerate() {
        let line = k as u32 + 1;
        if l.trim().is_empty() {
            continue;
        }
        if let Some(c) = INI_SECTION.captures(l) {
            if let Some((_, idx)) = &section {
                out[*idx].end_line = last;
            }
            let name = c[1].to_string();
            let mut s = sym(&name, SymKind::Module, line, line);
            s.signature = collapse(src_lines[k].trim());
            s.doc = doc_above(&src_lines, line, Family::Ini);
            out.push(s);
            section = Some((name, out.len() - 1));
        } else if let Some(c) = INI_KEY.captures(l) {
            if l.starts_with([' ', '\t']) && section.is_none() {
                continue;
            }
            let key = c[1].trim_matches('"');
            let val = c[2].trim();
            let mut s = sym(key, SymKind::Var, line, line);
            s.value = (!val.is_empty()).then(|| cap(val.to_string(), 120));
            if is_pin(key, s.value.as_deref()) {
                s.kind = SymKind::Pin;
            }
            s.signature = cap(collapse(src_lines[k].trim()), 240);
            s.container = section.as_ref().map(|s| s.0.clone());
            out.push(s);
        }
        last = line;
    }
    if let Some((_, idx)) = section {
        out[idx].end_line = last;
    }
    out
}

// ---------------------------------------------------------------- JSON

fn extract_json(src: &str) -> Vec<Symbol> {
    if src.len() > 64 * 1024 {
        return Vec::new();
    }
    let lines = Lines::new(src);
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let after = src.get(j + 1..).unwrap_or("").trim_start();
                if depth == 1 && after.starts_with(':') {
                    if let Some(key) = src.get(i + 1..j.min(b.len())) {
                        let line = lines.line_of(i);
                        let mut s = sym(key, SymKind::Var, line, line);
                        let rest = after[1..].trim_start();
                        let preview: String = rest.chars().take_while(|&c| c != '\n' && c != ',').take(80).collect();
                        s.value = (!preview.is_empty() && !preview.starts_with(['{', '['])).then(|| preview.trim().to_string());
                        s.signature = format!("\"{key}\"");
                        out.push(s);
                    }
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------- KiCad schematic

static KICAD_SYM: LazyLock<Regex> = LazyLock::new(|| re(r#"\(symbol\s+\(lib_id\s+"([^"]+)"\)"#));
static KICAD_REF: LazyLock<Regex> = LazyLock::new(|| re(r#"\(property\s+"Reference"\s+"([^"]+)""#));
static KICAD_VAL: LazyLock<Regex> = LazyLock::new(|| re(r#"\(property\s+"Value"\s+"([^"]*)""#));

fn extract_kicad(src: &str) -> Vec<Symbol> {
    let lines = Lines::new(src);
    let mut out = Vec::new();
    let starts: Vec<(usize, &str)> = KICAD_SYM.captures_iter(src).filter_map(|c| Some((c.get(0)?.start(), c.get(1)?.as_str()))).collect();
    for (k, (off, lib)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map_or(src.len(), |n| n.0).min(off + 8192);
        let Some(seg) = src.get(*off..end) else { continue };
        let Some(r) = KICAD_REF.captures(seg) else { continue };
        let reference = &r[1];
        if reference.starts_with('#') {
            continue;
        }
        let value = KICAD_VAL.captures(seg).map(|v| v[1].to_string());
        let line = lines.line_of(off + r.get(0).map_or(0, |m| m.start()));
        let mut s = sym(reference, SymKind::Part, line, line);
        s.signature = format!("{reference} = {} ({lib})", value.as_deref().unwrap_or("?"));
        s.value = value;
        s.container = Some((*lib).to_string());
        out.push(s);
    }
    out
}
