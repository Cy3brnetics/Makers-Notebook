//! OpenSCAD symbol index for editor autocomplete and hover (Phase 7).
//!
//! A small hand-written lexer (strings, `//` and `/* */` comments, nesting)
//! finds top-level `module`, `function` and variable definitions together
//! with the doc comment directly above each. `include <…>` and `use <…>` are
//! followed transitively with a depth and file cap and cycle protection.
//! `use` imports modules and functions only (not variables) and does not
//! re-export what the used file itself `use`s, matching OpenSCAD.
//!
//! Library files are parsed once and cached by modification time and size, so
//! re-indexing a model that includes a big library such as BOSL2 only re-parses
//! the file being edited.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const MAX_DEPTH: usize = 16;
const MAX_FILES: usize = 600;
const MAX_FILE_BYTES: u64 = 4 << 20;
const MAX_DOC_CHARS: usize = 2000;
const MAX_VALUE_CHARS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Module,
    Function,
    Variable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    /// Raw parameter list for modules and functions, comments removed and
    /// whitespace collapsed, e.g. `size=[1,2], center=false`.
    pub params: Option<String>,
    /// Value expression of a variable, truncated.
    pub value: Option<String>,
    /// Doc comment directly above the definition.
    pub doc: String,
    /// Defining file: empty for the file being edited, otherwise relative to
    /// the library directory or the model's directory.
    pub file: String,
    /// 1-based line of the definition.
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ref {
    pub target: String,
    pub is_use: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub symbols: Vec<Symbol>,
    pub refs: Vec<Ref>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Index {
    pub symbols: Vec<Symbol>,
    /// Files read, including the model itself.
    pub files: usize,
    /// The file cap was hit; some libraries were not followed.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident,
    Num,
    Str,
    Punct(char),
    LineComment,
    BlockComment,
    Include { target: String, is_use: bool },
}

#[derive(Debug, Clone)]
struct Token {
    kind: Tok,
    start: usize,
    end: usize,
    line: u32,
    end_line: u32,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

fn lex(text: &str) -> Vec<Token> {
    let b = text.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    let mut line = 1u32;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let start_line = line;
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            toks.push(Token { kind: Tok::LineComment, start, end: i, line: start_line, end_line: start_line });
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                if b[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            i = (i + 2).min(b.len());
            toks.push(Token { kind: Tok::BlockComment, start, end: i, line: start_line, end_line: line });
        } else if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                }
                if b[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            toks.push(Token { kind: Tok::Str, start, end: i, line: start_line, end_line: line });
        } else if is_ident_start(c as char) {
            while i < b.len() && is_ident_char(b[i] as char) {
                i += 1;
            }
            let word = &text[start..i];
            let mut kind = Tok::Ident;
            if word == "include" || word == "use" {
                let mut j = i;
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                    j += 1;
                }
                if b.get(j) == Some(&b'<') {
                    if let Some(len) = text[j + 1..].find(['>', '\n']) {
                        if b[j + 1 + len] == b'>' {
                            kind = Tok::Include { target: text[j + 1..j + 1 + len].trim().to_string(), is_use: word == "use" };
                            i = j + len + 2;
                        }
                    }
                }
            }
            toks.push(Token { kind, start, end: i, line: start_line, end_line: start_line });
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
            toks.push(Token { kind: Tok::Num, start, end: i, line: start_line, end_line: start_line });
        } else {
            let ch = text[i..].chars().next().unwrap_or('?');
            i += ch.len_utf8();
            toks.push(Token { kind: Tok::Punct(ch), start, end: i, line: start_line, end_line: start_line });
        }
    }
    toks
}

fn is_comment(t: &Token) -> bool {
    matches!(t.kind, Tok::LineComment | Tok::BlockComment)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Comment text without delimiters and leading `*` decoration.
fn comment_text(text: &str, t: &Token) -> String {
    let raw = &text[t.start..t.end];
    if t.kind == Tok::LineComment {
        let r = raw.trim_start_matches('/');
        return r.strip_prefix(' ').unwrap_or(r).trim_end().to_string();
    }
    let inner = raw.strip_prefix("/*").unwrap_or(raw);
    let inner = inner.strip_suffix("*/").unwrap_or(inner);
    let inner = inner.strip_prefix('*').unwrap_or(inner);
    let lines: Vec<&str> = inner
        .lines()
        .map(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix('*').unwrap_or(l);
            l.strip_prefix(' ').unwrap_or(l).trim_end()
        })
        .collect();
    lines.join("\n").trim().to_string()
}

/// Source of `toks` (comments dropped) with whitespace collapsed.
fn join_tokens(text: &str, toks: &[Token]) -> String {
    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    for t in toks.iter().filter(|t| !is_comment(t)) {
        if let Some(p) = prev_end {
            if t.start > p {
                out.push(' ');
            }
        }
        out.push_str(&text[t.start..t.end]);
        prev_end = Some(t.end);
    }
    out
}

/// Index of the `)` matching the `(` at `open`.
fn matching_paren(toks: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return (t.kind == Tok::Punct(')')).then_some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// BOSL2 puts a blank line between its `// Module: name()` header block and
/// the definition; accept that gap when the header names the definition.
fn names_block(block: &str, name: &str) -> bool {
    let first = block.lines().next().unwrap_or("");
    let Some((head, rest)) = first.split_once(':') else { return false };
    matches!(head.trim(), "Module" | "Function" | "Function&Module" | "Constant")
        && rest.split(|c: char| !is_ident_char(c)).any(|w| w == name)
}

const NOT_VARIABLES: &[&str] = &["module", "function", "if", "else", "for", "let", "each", "include", "use", "true", "false", "undef", "assert", "echo", "intersection_for"];

/// Parse one OpenSCAD source text. Definitions inside module or function
/// bodies, brackets and comments are ignored.
pub fn parse(text: &str) -> Parsed {
    let toks = lex(text);
    let mut out = Parsed::default();
    let mut depth = 0usize;
    let mut stmt_start = true;
    let mut last_code_line = 0u32;
    let mut docs: Vec<&Token> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if is_comment(t) {
            // A comment on the line of earlier code trails it; it is not a doc.
            if t.line > last_code_line {
                if t.kind == Tok::BlockComment && comment_text(text, t).starts_with('[') {
                    // Customizer tab marker, not documentation.
                } else {
                    if docs.last().is_some_and(|d| d.end_line + 1 < t.line) {
                        docs.clear();
                    }
                    docs.push(t);
                }
            }
            i += 1;
            continue;
        }
        let adjacent = docs.last().is_some_and(|d| d.end_line + 1 >= t.line);
        let block = if docs.is_empty() {
            String::new()
        } else {
            let s = docs.iter().map(|d| comment_text(text, d)).collect::<Vec<_>>().join("\n");
            truncate(s.trim(), MAX_DOC_CHARS)
        };
        docs.clear();
        last_code_line = t.end_line;

        if let Tok::Include { target, is_use } = &t.kind {
            out.refs.push(Ref { target: target.clone(), is_use: *is_use });
            stmt_start = depth == 0;
            i += 1;
            continue;
        }

        if depth == 0 && stmt_start && t.kind == Tok::Ident {
            let word = &text[t.start..t.end];
            if word == "module" || word == "function" {
                if let (Some(name), Some(open)) = (toks.get(i + 1), toks.get(i + 2)) {
                    if name.kind == Tok::Ident && open.kind == Tok::Punct('(') {
                        if let Some(close) = matching_paren(&toks, i + 2) {
                            let name_text = &text[name.start..name.end];
                            let doc = if adjacent || names_block(&block, name_text) { block } else { String::new() };
                            out.symbols.push(Symbol {
                                name: name_text.to_string(),
                                kind: if word == "module" { Kind::Module } else { Kind::Function },
                                params: Some(join_tokens(text, &toks[i + 3..close])),
                                value: None,
                                doc,
                                file: String::new(),
                                line: t.line,
                            });
                            last_code_line = toks[close].end_line;
                            stmt_start = false;
                            i = close + 1;
                            continue;
                        }
                    }
                }
            } else if !NOT_VARIABLES.contains(&word) {
                if let (Some(eq), after) = (toks.get(i + 1), toks.get(i + 2)) {
                    if eq.kind == Tok::Punct('=') && !after.is_some_and(|a| a.kind == Tok::Punct('=')) {
                        let mut d = 0i32;
                        let mut end = toks.len();
                        for (k, x) in toks.iter().enumerate().skip(i + 2) {
                            match x.kind {
                                Tok::Punct('(' | '[' | '{') => d += 1,
                                Tok::Punct(')' | ']' | '}') => d -= 1,
                                Tok::Punct(';') if d <= 0 => {
                                    end = k;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        let doc = if adjacent || names_block(&block, word) { block } else { String::new() };
                        out.symbols.push(Symbol {
                            name: word.to_string(),
                            kind: Kind::Variable,
                            params: None,
                            value: Some(truncate(&join_tokens(text, &toks[i + 2..end]), MAX_VALUE_CHARS)),
                            doc,
                            file: String::new(),
                            line: t.line,
                        });
                    }
                }
            }
        }

        match t.kind {
            Tok::Punct('(' | '[' | '{') => {
                depth += 1;
                stmt_start = false;
            }
            Tok::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                stmt_start = depth == 0 && t.kind == Tok::Punct('}');
            }
            Tok::Punct(';') => stmt_start = depth == 0,
            _ => stmt_start = false,
        }
        i += 1;
    }
    out
}

struct Cached {
    mtime: Option<SystemTime>,
    len: u64,
    parsed: Arc<Parsed>,
}

/// Parses files on demand and remembers library parses by mtime and size.
#[derive(Default)]
pub struct Indexer {
    cache: Mutex<HashMap<PathBuf, Cached>>,
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// OpenSCAD lookup: the including file's directory, then each library dir.
fn resolve(dir: &Path, target: &str, libs: &[PathBuf]) -> Option<PathBuf> {
    let t = Path::new(target);
    if t.is_absolute() || target.is_empty() {
        return None;
    }
    let local = normalize(&dir.join(t));
    if local.is_file() {
        return Some(local);
    }
    libs.iter().map(|l| normalize(&l.join(t))).find(|c| libs.iter().any(|l| c.starts_with(l)) && c.is_file())
}

struct Walk<'a> {
    ix: &'a Indexer,
    libs: &'a [PathBuf],
    base: &'a Path,
    seen: HashSet<(PathBuf, bool)>,
    out: Index,
}

impl Indexer {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&self, path: &Path) -> Option<Arc<Parsed>> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let mtime = meta.modified().ok();
        if let Ok(c) = self.cache.lock() {
            if let Some(e) = c.get(path) {
                if e.mtime == mtime && e.len == meta.len() {
                    return Some(e.parsed.clone());
                }
            }
        }
        let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
        let parsed = Arc::new(parse(&text));
        if let Ok(mut c) = self.cache.lock() {
            c.insert(path.to_path_buf(), Cached { mtime, len: meta.len(), parsed: parsed.clone() });
        }
        Some(parsed)
    }

    /// Symbols visible in the model at `file` whose current text is `source`
    /// (which may be unsaved): its own definitions first, then everything it
    /// includes or uses, transitively.
    pub fn index(&self, file: &Path, source: &str, libs: &[PathBuf]) -> Index {
        let main = parse(source);
        let base = file.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut w = Walk { ix: self, libs, base: &base, seen: HashSet::new(), out: Index { files: 1, ..Index::default() } };
        w.seen.insert((normalize(file), false));
        w.visit(&main, &base, false, "", 0);
        let mut names = HashSet::new();
        let mut index = w.out;
        // First definition wins: the model, then include order.
        index.symbols.retain(|s| names.insert((s.name.clone(), s.kind)));
        index
    }
}

impl Walk<'_> {
    fn display(&self, p: &Path) -> String {
        for l in self.libs {
            if let Ok(r) = p.strip_prefix(l) {
                return r.to_string_lossy().into_owned();
            }
        }
        p.strip_prefix(self.base).unwrap_or(p).to_string_lossy().into_owned()
    }

    fn visit(&mut self, parsed: &Parsed, dir: &Path, via_use: bool, label: &str, depth: usize) {
        for s in &parsed.symbols {
            if via_use && s.kind == Kind::Variable {
                continue;
            }
            let mut s = s.clone();
            s.file = label.to_string();
            self.out.symbols.push(s);
        }
        if depth >= MAX_DEPTH {
            return;
        }
        for r in &parsed.refs {
            // A used file's own `use` lines are private to it.
            if via_use && r.is_use {
                continue;
            }
            let Some(path) = resolve(dir, &r.target, self.libs) else { continue };
            let child_use = via_use || r.is_use;
            // A full include already covers a later use of the same file.
            if self.seen.contains(&(path.clone(), false)) || self.seen.contains(&(path.clone(), child_use)) {
                continue;
            }
            if self.out.files >= MAX_FILES {
                self.out.truncated = true;
                return;
            }
            let Some(p) = self.ix.load(&path) else { continue };
            self.seen.insert((path.clone(), child_use));
            self.out.files += 1;
            let label = self.display(&path);
            let child_dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            self.visit(&p, &child_dir, child_use, &label, depth + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym<'a>(p: &'a Parsed, name: &str) -> &'a Symbol {
        p.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no symbol {name}: {:?}", p.symbols))
    }

    #[test]
    fn modules_functions_variables_with_docs() {
        let p = parse(
            "// Wall thickness in mm.\nwall = 2;\n\n/** Makes a box.\n * Second line.\n */\nmodule box(w, h=10) {\n  cube([w,w,h]);\n}\n// Doubles.\nfunction dbl(x) = x*2;\n$fn = 64;\nflag = true;\n",
        );
        let wall = sym(&p, "wall");
        assert_eq!(wall.kind, Kind::Variable);
        assert_eq!(wall.doc, "Wall thickness in mm.");
        assert_eq!(wall.value.as_deref(), Some("2"));
        let b = sym(&p, "box");
        assert_eq!((b.kind, b.params.as_deref(), b.line), (Kind::Module, Some("w, h=10"), 7));
        assert_eq!(b.doc, "Makes a box.\nSecond line.");
        let d = sym(&p, "dbl");
        assert_eq!((d.kind, d.params.as_deref()), (Kind::Function, Some("x")));
        assert_eq!(d.doc, "Doubles.");
        assert_eq!(sym(&p, "$fn").value.as_deref(), Some("64"));
        assert_eq!(sym(&p, "flag").doc, "");
    }

    #[test]
    fn bosl2_style_signatures_and_nested_defaults() {
        let src = r#"
// Module: cuboid()
// Usage:
//   cuboid(size, [anchor=], [spin=], [orient=]);
module cuboid(
    size=[1,1,1],
    p1, p2,
    chamfer, rounding,
    edges=EDGES_ALL, // trailing note
    except_edges = [[1,2],[3,(4+5)*2]],
    trimcorners=true,
    teardrop=false,
    clip_angle,
    anchor=CENTER, spin=0, orient=UP
) {
    cube(size);
}
function _fn(a=[for (i=[0:2]) i], s="a)b(") = len(a);
function cyl_info(r, d) = let(x = r) x;
"#;
        let p = parse(src);
        let c = sym(&p, "cuboid");
        assert!(c.doc.starts_with("Module: cuboid()\nUsage:"), "{}", c.doc);
        let params = c.params.as_deref().unwrap();
        assert!(params.starts_with("size=[1,1,1], p1, p2, chamfer, rounding, edges=EDGES_ALL, except_edges = [[1,2],[3,(4+5)*2]]"), "{params}");
        assert!(params.ends_with("anchor=CENTER, spin=0, orient=UP"), "{params}");
        assert!(!params.contains("trailing"));
        assert_eq!(sym(&p, "_fn").params.as_deref(), Some(r#"a=[for (i=[0:2]) i], s="a)b(""#));
        assert_eq!(sym(&p, "cyl_info").kind, Kind::Function);
        assert_eq!(p.symbols.len(), 3);
    }

    #[test]
    fn ignores_comments_strings_and_nested_definitions() {
        let src = r#"
// module fake1() {}
/* function fake2(x) = 1;
   fake3 = 4; */
s = "module fake4() {} // not a comment";
module real() {
    inner = 5;
    module nested() { cube(1); }
    function f(x) = x;
}
t = [1, 2,
     3];
if (s == "x") { shadow = 1; }
u = 3; // trailing about u
module after() {}
"#;
        let p = parse(src);
        let names: Vec<_> = p.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["s", "real", "t", "u", "after"]);
        assert_eq!(sym(&p, "s").value.as_deref(), Some(r#""module fake4() {} // not a comment""#));
        // A comment trailing `u = 3;` must not document the next definition.
        assert_eq!(sym(&p, "after").doc, "");
        assert_eq!(sym(&p, "t").value.as_deref(), Some("[1, 2, 3]"));
    }

    #[test]
    fn doc_comment_must_touch_the_definition() {
        let p = parse("// far away\n\nmodule a() {}\n// near\nmodule b() {}\n/* [Tab] */\nmodule c() {}\n// x\ny = 1; module d() {}\n");
        assert_eq!(sym(&p, "a").doc, "");
        assert_eq!(sym(&p, "b").doc, "near");
        assert_eq!(sym(&p, "c").doc, "");
        assert_eq!(sym(&p, "y").doc, "x");
        assert_eq!(sym(&p, "d").doc, "");
    }

    #[test]
    fn bosl2_header_block_with_blank_line() {
        let p = parse("// Module: foo()\n// Usage: foo(a);\n\nmodule foo(a) {}\n// Module: other()\n\nmodule bar() {}\n// plain\n\nmodule baz() {}\n");
        assert_eq!(sym(&p, "foo").doc, "Module: foo()\nUsage: foo(a);");
        assert_eq!(sym(&p, "bar").doc, "");
        assert_eq!(sym(&p, "baz").doc, "");
    }

    #[test]
    fn equality_and_odd_input_do_not_panic() {
        let p = parse("a == 1;\nmodule\nmodule x(\nfunction f(\n\"unterminated\n/* open");
        assert!(p.symbols.is_empty());
        parse("héllo = 1; module ünï() {} // ✓\nz = \"é\";");
        parse("");
    }

    #[test]
    fn include_and_use_refs_found() {
        let p = parse("include <a.scad>\nuse<lib/b.scad>\n// include <c.scad>\ns=\"use <d.scad>\";\ninclude <missing\n");
        let refs: Vec<_> = p.refs.iter().map(|r| (r.target.as_str(), r.is_use)).collect();
        assert_eq!(refs, [("a.scad", false), ("lib/b.scad", true)]);
    }

    fn w(p: &Path, rel: &str, t: &str) {
        let f = p.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }

    #[test]
    fn transitive_include_use_semantics_and_files() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        w(proj.path(), "local.scad", "// local helper\nmodule helper() {}\nhv = 1;\n");
        w(lib.path(), "L/std.scad", "include <L/shapes.scad>\nuse <L/priv.scad>\nstd_var = 3;\nmodule std_mod() {}\n");
        w(lib.path(), "L/shapes.scad", "/** A cube. */\nmodule cuboid(s=1) {}\nshape_var = 2;\n");
        w(lib.path(), "L/priv.scad", "module hidden_mod() {}\nhidden_var = 1;\nuse <L/deep.scad>\n");
        w(lib.path(), "L/deep.scad", "module deep_mod() {}\n");
        let model = proj.path().join("m.scad");
        let src = "include <L/std.scad>\nuse <local.scad>\nmodule mine() {}\n";
        let ix = Indexer::new().index(&model, src, &[lib.path().to_path_buf()]);
        let find = |n: &str| ix.symbols.iter().find(|s| s.name == n);
        assert_eq!(find("mine").unwrap().file, "");
        assert_eq!(find("cuboid").unwrap().file, "L/shapes.scad");
        assert_eq!(find("cuboid").unwrap().doc, "A cube.");
        assert!(find("std_var").is_some() && find("shape_var").is_some());
        // use<> brings modules and functions, not variables, and not nested use<>.
        assert!(find("helper").is_some());
        assert_eq!(find("helper").unwrap().file, "local.scad");
        assert!(find("hv").is_none());
        assert!(find("hidden_mod").is_some());
        assert!(find("hidden_var").is_none());
        assert!(find("deep_mod").is_none());
        assert_eq!(ix.files, 5);
    }

    #[test]
    fn cycles_terminate_and_first_definition_wins() {
        let proj = tempfile::tempdir().unwrap();
        w(proj.path(), "a.scad", "include <b.scad>\nmodule shared() {}\nmodule a_only() {}\n");
        w(proj.path(), "b.scad", "include <a.scad>\ninclude <sub/../b.scad>\nmodule shared() {}\nmodule b_only() {}\n");
        let model = proj.path().join("main.scad");
        let ix = Indexer::new().index(&model, "include <a.scad>\nmodule shared() {}\n", &[]);
        let shared: Vec<_> = ix.symbols.iter().filter(|s| s.name == "shared").collect();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].file, "");
        assert!(ix.symbols.iter().any(|s| s.name == "b_only"));
        // The model including itself is also safe.
        w(proj.path(), "main.scad", "include <main.scad>\n");
        let ix = Indexer::new().index(&model, "include <main.scad>\nmodule z() {}", &[]);
        assert_eq!(ix.symbols.len(), 1);
    }

    #[test]
    fn file_cap_and_depth_cap() {
        let proj = tempfile::tempdir().unwrap();
        // A chain deeper than MAX_DEPTH.
        for n in 0..40 {
            w(proj.path(), &format!("c{n}.scad"), &format!("include <c{}.scad>\nmodule m{n}() {{}}\n", n + 1));
        }
        let ix = Indexer::new().index(&proj.path().join("main.scad"), "include <c0.scad>\n", &[]);
        assert!(ix.symbols.iter().any(|s| s.name == "m0"));
        assert!(!ix.symbols.iter().any(|s| s.name == "m39"));
        // Many siblings hit the file cap.
        let mut main = String::new();
        for n in 0..(MAX_FILES + 50) {
            w(proj.path(), &format!("s{n}.scad"), &format!("module s{n}() {{}}\n"));
            main.push_str(&format!("include <s{n}.scad>\n"));
        }
        let ix = Indexer::new().index(&proj.path().join("main.scad"), &main, &[]);
        assert!(ix.truncated);
        assert_eq!(ix.files, MAX_FILES);
    }

    #[test]
    fn traversal_and_absolute_targets_rejected_for_libraries() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        w(lib.path(), "ok/x.scad", "module okm() {}\n");
        w(proj.path(), "secret.scad", "module sec() {}\n");
        let model = proj.path().join("sub/m.scad");
        let src = format!("include <../../{}/secret.scad>\ninclude <{}/ok/x.scad>\ninclude <ok/x.scad>\n", "nope", lib.path().display());
        let ix = Indexer::new().index(&model, &src, &[lib.path().to_path_buf()]);
        assert!(ix.symbols.iter().any(|s| s.name == "okm"));
        assert!(!ix.symbols.iter().any(|s| s.name == "sec"));
    }

    #[test]
    fn cache_reparses_when_file_changes() {
        let proj = tempfile::tempdir().unwrap();
        let f = proj.path().join("l.scad");
        std::fs::write(&f, "module one() {}\n").unwrap();
        let ixr = Indexer::new();
        let model = proj.path().join("m.scad");
        let a = ixr.index(&model, "include <l.scad>", &[]);
        assert!(a.symbols.iter().any(|s| s.name == "one"));
        std::fs::write(&f, "module one() {}\nmodule two_longer() {}\n").unwrap();
        let b = ixr.index(&model, "include <l.scad>", &[]);
        assert!(b.symbols.iter().any(|s| s.name == "two_longer"));
        // Unchanged file: same parse is reused.
        let p1 = ixr.load(&f).unwrap();
        let p2 = ixr.load(&f).unwrap();
        assert!(Arc::ptr_eq(&p1, &p2));
    }

    #[test]
    fn large_synthetic_library_is_fast() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        let mut std = String::new();
        for f in 0..60 {
            let mut body = String::new();
            for m in 0..120 {
                body.push_str(&format!("// Module: m_{f}_{m}()\n// Usage: m_{f}_{m}(a, b=[1,2,3], c=\"x\");\nmodule m_{f}_{m}(a, b=[1,2,3], c=\"x\") {{\n    cube([a,b[0],1]); // body\n}}\nfunction f_{f}_{m}(x) = x * {m};\n"));
            }
            w(lib.path(), &format!("B/f{f}.scad"), &body);
            std.push_str(&format!("include <B/f{f}.scad>\n"));
        }
        w(lib.path(), "B/std.scad", &std);
        let ixr = Indexer::new();
        let libs = [lib.path().to_path_buf()];
        let t = std::time::Instant::now();
        let a = ixr.index(&proj.path().join("m.scad"), "include <B/std.scad>\n", &libs);
        let cold = t.elapsed();
        let t = std::time::Instant::now();
        let b = ixr.index(&proj.path().join("m.scad"), "include <B/std.scad>\n", &libs);
        let warm = t.elapsed();
        eprintln!("synthetic: {} symbols, {} files, cold {cold:?}, warm {warm:?}", a.symbols.len(), a.files);
        assert_eq!(a.symbols.len(), 60 * 120 * 2);
        assert_eq!(b.symbols.len(), a.symbols.len());
    }
    /// `MN_SCAD_LIBS=/dir/containing/BOSL2 cargo test -p mn-cad real_library -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_library_timing() {
        let Some(dir) = std::env::var_os("MN_SCAD_LIBS") else { return };
        let libs = [PathBuf::from(dir)];
        let ixr = Indexer::new();
        let model = std::env::temp_dir().join("m.scad");
        let src = "include <BOSL2/std.scad>\n";
        let t = std::time::Instant::now();
        let a = ixr.index(&model, src, &libs);
        eprintln!("real: {} symbols, {} files, cold {:?}", a.symbols.len(), a.files, t.elapsed());
        let t = std::time::Instant::now();
        let b = ixr.index(&model, src, &libs);
        eprintln!("real: warm {:?} ({} symbols)", t.elapsed(), b.symbols.len());
        let c = a.symbols.iter().find(|s| s.name == "cuboid").expect("cuboid");
        eprintln!("cuboid: {} {:?} doc {} chars", c.file, c.params, c.doc.len());
    }
}
