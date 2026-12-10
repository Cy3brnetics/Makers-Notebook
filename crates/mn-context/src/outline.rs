//! Cheap, regex-based structure of a file: symbols (functions, modules,
//! headings) with their line ranges, references to other files, open tasks.
//! Heuristics, not parsers; a miss only costs ranking quality.

use crate::intent::{ext_of, file_name};
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    C,
    Rust,
    Python,
    Js,
    Scad,
    Markdown,
    Ini,
    Go,
    Yaml,
    Other,
}

pub(crate) fn lang_of(rel: &str) -> Lang {
    let lower = rel.to_ascii_lowercase();
    match ext_of(&lower) {
        "c" | "cpp" | "cc" | "cxx" | "h" | "hpp" | "hh" | "ino" | "java" => Lang::C,
        "rs" => Lang::Rust,
        "py" => Lang::Python,
        "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" | "svelte" | "vue" => Lang::Js,
        "scad" => Lang::Scad,
        "md" | "markdown" => Lang::Markdown,
        "ini" | "toml" | "cfg" | "conf" => Lang::Ini,
        "go" => Lang::Go,
        "yml" | "yaml" => Lang::Yaml,
        _ => Lang::Other,
    }
}

/// Short language name, for code fences and `ContentKind::Code`.
pub(crate) fn lang_name(rel: &str) -> &'static str {
    let lower = rel.to_ascii_lowercase();
    if file_name(&lower) == "makefile" {
        return "make";
    }
    match ext_of(&lower) {
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "ino" => "cpp",
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "js",
        "ts" | "tsx" => "ts",
        "scad" => "scad",
        "go" => "go",
        "yml" | "yaml" => "yaml",
        "ini" => "ini",
        "toml" => "toml",
        "sh" => "sh",
        "mk" => "make",
        _ => "",
    }
}

/// One symbol. Lines are 1-based and inclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sym {
    pub line: u32,
    pub end: u32,
    pub name: String,
    /// The signature or heading as written, trimmed.
    pub label: String,
    /// Nesting hint for the outline (0..=3).
    pub depth: u8,
    /// False for one-line things (`#define`, a top-level assignment).
    pub block: bool,
}

const MAX_SYMS: usize = 400;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).expect("static regex"))
        }
    };
}

re!(c_fn, r"^\s{0,4}(?:[A-Za-z_][\w:<>,\*&\[\]\s]*?[\s\*&])?([A-Za-z_~][\w:~]*)\s*\([^;]*$");
re!(c_type, r"^\s*(?:typedef\s+)?(?:class|struct|enum(?:\s+class)?|union|namespace)\s+([A-Za-z_]\w*)[^;]*$");
re!(c_define, r"^\s*#\s*define\s+([A-Za-z_]\w*)");
re!(c_var, r"^(?:(?:static|const|constexpr|volatile|unsigned|signed|extern)\s+)*[A-Za-z_][\w:<>]*[\s\*&]+([A-Za-z_]\w*)\s*(?:\[[^\]]*\])?\s*=[^=]");
re!(rust_item, r#"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:(?:async|const|unsafe|extern(?:\s+"[^"]*")?)\s+)*(fn|struct|enum|trait|mod|type|union|const|static|macro_rules!)\s+(?:mut\s+)?([A-Za-z_]\w*)"#);
re!(rust_impl, r"^(\s*)(?:unsafe\s+)?impl\b(?:<[^>]*>)?\s*([^{]*)");
re!(py_item, r"^(\s*)(?:async\s+)?(def|class)\s+([A-Za-z_]\w*)");
re!(py_const, r"^([A-Z_][A-Z0-9_]*)\s*(?::[^=]+)?=[^=]");
re!(js_fn, r"^(\s*)(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)");
re!(js_class, r"^(\s*)(?:export\s+)?(?:default\s+)?(?:abstract\s+)?(class|interface|enum|type)\s+([A-Za-z_$][\w$]*)");
re!(js_arrow, r"^(\s*)(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=>");
re!(scad_item, r"^\s*(module|function)\s+([A-Za-z_$]\w*)\s*\(");
re!(scad_var, r"^([A-Za-z_$]\w*)\s*=[^=][^;]*;");
re!(ini_section, r"^\s*\[+([^\]]+)\]+\s*$");
re!(go_item, r"^(?:func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)|type\s+([A-Za-z_]\w*))");
re!(md_task, r"^\s*(?:[-*+]|\d+[.)])\s+\[ \]\s+(.+)$");
re!(c_include, r#"^\s*#\s*include\s*[<"]([^>"]+)[>"]"#);
re!(scad_include, r"^\s*(?:include|use)\s*<([^>]+)>");
re!(rust_mod, r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;");
re!(rust_use, r"^\s*(?:pub\s+)?use\s+(?:crate|super|self)::([A-Za-z_]\w*)");
re!(py_import, r"^\s*(?:from\s+([\w.]+)\s+import|import\s+([\w.]+))");
re!(js_import, r#"(?:from\s+|require\(\s*|import\s*\(?\s*)['"](\.{1,2}/[^'"]+)['"]"#);
re!(md_wiki, r"\[\[([^\]|#]+)");
re!(md_link, r"\]\(([^)#\s]+)");

fn is_c_keyword(name: &str) -> bool {
    matches!(name, "if" | "for" | "while" | "switch" | "else" | "return" | "do" | "catch" | "sizeof" | "defined" | "case" | "new" | "delete" | "throw")
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn label(line: &str) -> String {
    let t = line.trim().trim_end_matches('{').trim_end();
    if t.chars().count() > 96 {
        let cut: String = t.chars().take(95).collect();
        format!("{cut}…")
    } else {
        t.to_string()
    }
}

/// Where the `{ ... }` block opening at or after `start` ends (0-based line).
/// `None` when a `;` comes first (a declaration or a one-liner) or no brace
/// opens within a few lines. Skips strings, char literals and comments.
pub(crate) fn brace_end(lines: &[&str], start: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut paren = 0i32;
    let mut opened = false;
    let mut in_block_comment = false;
    for (li, line) in lines.iter().enumerate().skip(start) {
        if !opened && li > start + 6 {
            return None;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if in_block_comment {
                if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    in_block_comment = false;
                    i += 1;
                }
                i += 1;
                continue;
            }
            match b[i] {
                b'/' if b.get(i + 1) == Some(&b'/') => break,
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    in_block_comment = true;
                    i += 1;
                }
                q @ (b'"' | b'`') => {
                    i += 1;
                    while i < b.len() && b[i] != q {
                        if b[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                b'\'' => {
                    // 'x' or '\n'; a lone quote is a Rust lifetime.
                    if b.get(i + 2) == Some(&b'\'') {
                        i += 2;
                    } else if b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'') {
                        i += 3;
                    }
                }
                b'(' => paren += 1,
                b')' => paren -= 1,
                b';' if !opened && paren <= 0 => return None,
                b'{' => {
                    depth += 1;
                    opened = true;
                }
                b'}' => {
                    depth -= 1;
                    if opened && depth <= 0 {
                        return Some(li);
                    }
                    if !opened {
                        return None;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    None
}

/// Last line of the indented block under `start` (Python).
fn indent_end(lines: &[&str], start: usize) -> usize {
    let ind = indent_of(lines[start]);
    let mut last = start;
    for (i, l) in lines.iter().enumerate().skip(start + 1) {
        if l.trim().is_empty() {
            continue;
        }
        if indent_of(l) <= ind {
            break;
        }
        last = i;
    }
    last
}

fn push(out: &mut Vec<Sym>, line: usize, end: usize, name: &str, text: &str, depth: usize, block: bool) {
    if out.len() < MAX_SYMS {
        out.push(Sym { line: line as u32 + 1, end: end as u32 + 1, name: name.to_string(), label: label(text), depth: depth.min(3) as u8, block });
    }
}

/// Symbols of a file, in line order.
pub(crate) fn symbols(lines: &[&str], lang: Lang) -> Vec<Sym> {
    let mut out = Vec::new();
    match lang {
        Lang::Markdown => markdown(lines, &mut out),
        Lang::Python => {
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = py_item().captures(l) {
                    push(&mut out, i, indent_end(lines, i), &c[3], l, c[1].len() / 4, true);
                } else if let Some(c) = py_const().captures(l) {
                    push(&mut out, i, i, &c[1], l, 0, false);
                }
            }
        }
        Lang::Ini => {
            let heads: Vec<(usize, String)> =
                lines.iter().enumerate().filter_map(|(i, l)| ini_section().captures(l).map(|c| (i, c[1].trim().to_string()))).collect();
            for (k, (i, name)) in heads.iter().enumerate() {
                let end = trim_blank_end(lines, *i, heads.get(k + 1).map_or(lines.len(), |h| h.0) - 1);
                push(&mut out, *i, end, name, lines[*i], 0, true);
            }
        }
        Lang::C => {
            let mut skip_until = 0usize;
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = c_define().captures(l) {
                    push(&mut out, i, i, &c[1], l, 0, false);
                    continue;
                }
                if l.trim_start().starts_with("//") || l.trim_start().starts_with('*') || l.trim_start().starts_with("/*") {
                    continue;
                }
                if let Some(c) = c_type().captures(l) {
                    if let Some(e) = brace_end(lines, i) {
                        push(&mut out, i, e, &c[1], l, indent_of(l) / 2, true);
                        continue;
                    }
                }
                if i < skip_until {
                    continue;
                }
                if let Some(c) = c_fn().captures(l) {
                    let name = c[1].rsplit("::").next().unwrap_or(&c[1]).to_string();
                    if !is_c_keyword(&c[1]) && !is_c_keyword(l.split_whitespace().next().unwrap_or("").trim_end_matches('(')) {
                        if let Some(e) = brace_end(lines, i) {
                            push(&mut out, i, e, &name, l, indent_of(l) / 2, true);
                            skip_until = e + 1;
                            continue;
                        }
                    }
                }
                if let Some(c) = c_var().captures(l) {
                    push(&mut out, i, i, &c[1], l, 0, false);
                }
            }
        }
        Lang::Rust => {
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = rust_item().captures(l) {
                    let one_line = matches!(&c[2], "const" | "static" | "type");
                    // `const fn` is caught as `fn` by the prefix group; a bare `const` is one line.
                    let end = if one_line { None } else { brace_end(lines, i) };
                    if one_line && c[1].len() > 4 {
                        continue;
                    }
                    push(&mut out, i, end.unwrap_or(i), &c[3], l, c[1].len() / 4, end.is_some());
                } else if let Some(c) = rust_impl().captures(l) {
                    if let Some(e) = brace_end(lines, i) {
                        let ty = c[2].trim();
                        let name = ty.rsplit(" for ").next().unwrap_or(ty).trim();
                        push(&mut out, i, e, name, l, c[1].len() / 4, true);
                    }
                }
            }
        }
        Lang::Js => {
            for (i, l) in lines.iter().enumerate() {
                let hit = js_fn().captures(l).map(|c| (c[1].len(), c[2].to_string()))
                    .or_else(|| js_class().captures(l).map(|c| (c[1].len(), c[3].to_string())))
                    .or_else(|| js_arrow().captures(l).map(|c| (c[1].len(), c[2].to_string())));
                if let Some((ind, name)) = hit {
                    let end = brace_end(lines, i);
                    push(&mut out, i, end.unwrap_or(i), &name, l, ind / 2, end.is_some());
                }
            }
        }
        Lang::Scad => {
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = scad_item().captures(l) {
                    let end = if &c[1] == "module" { brace_end(lines, i) } else { None };
                    push(&mut out, i, end.unwrap_or(i), &c[2], l, 0, end.is_some());
                } else if let Some(c) = scad_var().captures(l) {
                    push(&mut out, i, i, &c[1], l, 0, false);
                }
            }
        }
        Lang::Go => {
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = go_item().captures(l) {
                    let name = c.get(1).or(c.get(2)).map_or("", |m| m.as_str());
                    let end = brace_end(lines, i);
                    push(&mut out, i, end.unwrap_or(i), name, l, 0, end.is_some());
                }
            }
        }
        Lang::Yaml | Lang::Other => {}
    }
    out
}

fn trim_blank_end(lines: &[&str], start: usize, mut end: usize) -> usize {
    while end > start && lines[end].trim().is_empty() {
        end -= 1;
    }
    end
}

fn markdown(lines: &[&str], out: &mut Vec<Sym>) {
    let mut heads: Vec<(usize, usize)> = Vec::new();
    let mut fence = false;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let level = t.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&level) && t.as_bytes().get(level) == Some(&b' ') {
            heads.push((i, level));
        }
    }
    for (k, (i, level)) in heads.iter().enumerate() {
        let next = heads[k + 1..].iter().find(|(_, l)| l <= level).map_or(lines.len(), |h| h.0);
        let end = trim_blank_end(lines, *i, next - 1);
        let name = lines[*i].trim().trim_start_matches('#').trim();
        push(out, *i, end, name, lines[*i], level - 1, true);
    }
}

/// Raw targets this file points at: includes, imports, wiki links.
pub(crate) fn refs(lines: &[&str], lang: Lang) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !s.is_empty() && !out.contains(&s) && out.len() < 64 {
            out.push(s);
        }
    };
    for l in lines {
        match lang {
            Lang::C => {
                if let Some(c) = c_include().captures(l) {
                    add(c[1].to_string());
                }
            }
            Lang::Scad => {
                if let Some(c) = scad_include().captures(l) {
                    add(c[1].trim().to_string());
                }
            }
            Lang::Rust => {
                if let Some(c) = rust_mod().captures(l) {
                    add(format!("{}.rs", &c[1]));
                    add(format!("{}/mod.rs", &c[1]));
                } else if let Some(c) = rust_use().captures(l) {
                    add(format!("{}.rs", &c[1]));
                }
            }
            Lang::Python => {
                if let Some(c) = py_import().captures(l) {
                    let m = c.get(1).or(c.get(2)).map_or("", |m| m.as_str());
                    add(format!("{}.py", m.trim_start_matches('.').replace('.', "/")));
                }
            }
            Lang::Js => {
                for c in js_import().captures_iter(l) {
                    add(c[1].to_string());
                }
            }
            Lang::Markdown => {
                for c in md_wiki().captures_iter(l) {
                    add(c[1].trim().to_string());
                }
                for c in md_link().captures_iter(l) {
                    if !c[1].contains("://") && !c[1].starts_with("mailto:") {
                        add(c[1].to_string());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Open `- [ ]` tasks of a Markdown file: (1-based line, text).
pub(crate) fn tasks(lines: &[&str]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let mut fence = false;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        } else if !fence && out.len() < 100 {
            if let Some(c) = md_task().captures(l) {
                out.push((i as u32 + 1, c[1].trim().to_string()));
            }
        }
    }
    out
}

/// The outline as text, one symbol per line with its line range, cut at
/// `max_chars`. Returns the text and how many symbols it lists.
pub(crate) fn outline_text(syms: &[Sym], max_chars: usize) -> (String, usize) {
    let mut out = String::new();
    let mut n = 0;
    for s in syms {
        let pad = "  ".repeat(s.depth as usize);
        let line = if s.block && s.end > s.line {
            format!("{pad}{}-{}: {}\n", s.line, s.end, s.label)
        } else {
            format!("{pad}{}: {}\n", s.line, s.label)
        };
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
        n += 1;
    }
    if n < syms.len() && n > 0 {
        out.push_str(&format!("(+{} more)\n", syms.len() - n));
    }
    (out.trim_end().to_string(), n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syms(src: &str, lang: Lang) -> Vec<(String, u32, u32)> {
        let lines: Vec<&str> = src.split('\n').collect();
        symbols(&lines, lang).into_iter().map(|s| (s.name, s.line, s.end)).collect()
    }

    #[test]
    fn c_functions_defines_and_vars() {
        let src = "#include <Servo.h>\n#define LED_PIN 2\nconst int SERVO_PIN = 9;\nServo arm;\n\nvoid setup() {\n  if (x) {\n    foo(1);\n  }\n  Serial.println(\"}\");\n}\n\nint readSensor(int a,\n               int b)\n{\n  return a + b;\n}\n\nvoid Arm::moveTo(int angle) {\n  char c = '{';\n}\nint proto(int a);\n";
        let got = syms(src, Lang::C);
        assert_eq!(got, vec![
            ("LED_PIN".into(), 2, 2), ("SERVO_PIN".into(), 3, 3), ("setup".into(), 6, 11), ("readSensor".into(), 13, 17), ("moveTo".into(), 19, 21),
        ]);
        let lines: Vec<&str> = src.split('\n').collect();
        assert_eq!(refs(&lines, Lang::C), vec!["Servo.h"]);
    }

    #[test]
    fn scad_modules_and_parameters() {
        let src = "include <lib/screws.scad>\nuse <fan.scad>\nwall = 2;\nlid_height = 12; // mm\n\nmodule lid(h = lid_height) {\n  difference() {\n    cube([10, 10, h]);\n  }\n}\n\nfunction inner(w) = w - 2 * wall;\nmodule peg() cylinder(d = 3, h = 4);\n";
        let got = syms(src, Lang::Scad);
        assert_eq!(got, vec![("wall".into(), 3, 3), ("lid_height".into(), 4, 4), ("lid".into(), 6, 10), ("inner".into(), 12, 12), ("peg".into(), 13, 13)]);
        let lines: Vec<&str> = src.split('\n').collect();
        assert_eq!(refs(&lines, Lang::Scad), vec!["lib/screws.scad", "fan.scad"]);
    }

    #[test]
    fn markdown_sections_tasks_links() {
        let src = "# Build log\n\nintro [[wiring]] and [[notes/parts|Parts]]\n\n## Servo\n\n- [ ] add a capacitor\n- [x] done\n\n```\n# not a heading\n- [ ] not a task\n```\n\n### Detail\ntext\n\n## Next\nsee [plan](plan.md) and [web](https://x.org)\n";
        let got = syms(src, Lang::Markdown);
        assert_eq!(got, vec![("Build log".into(), 1, 19), ("Servo".into(), 5, 16), ("Detail".into(), 15, 16), ("Next".into(), 18, 19)]);
        let lines: Vec<&str> = src.split('\n').collect();
        assert_eq!(tasks(&lines), vec![(7, "add a capacitor".to_string())]);
        assert_eq!(refs(&lines, Lang::Markdown), vec!["wiring", "notes/parts", "plan.md"]);
    }

    #[test]
    fn rust_python_js_ini() {
        let rs = "use crate::scan::Project;\nmod plan;\npub struct A<'a> {\n    x: &'a str,\n}\n\nimpl<'a> A<'a> {\n    pub fn get(&self) -> &'a str {\n        self.x\n    }\n}\nconst N: usize = 3;\n";
        assert_eq!(syms(rs, Lang::Rust), vec![("plan".into(), 2, 2), ("A".into(), 3, 5), ("A<'a>".into(), 7, 11), ("get".into(), 8, 10), ("N".into(), 12, 12)]);
        let py = "import machine\nLED = 2\n\nclass Arm:\n    def move(self, a):\n        return a\n\n    def stop(self):\n        pass\n\ndef main():\n    Arm()\n";
        assert_eq!(syms(py, Lang::Python), vec![("LED".into(), 2, 2), ("Arm".into(), 4, 9), ("move".into(), 5, 6), ("stop".into(), 8, 9), ("main".into(), 11, 12)]);
        let js = "import { a } from './util';\nexport function go(x) {\n  return x;\n}\nconst add = (a, b) => {\n  return a + b;\n};\n";
        assert_eq!(syms(js, Lang::Js), vec![("go".into(), 2, 4), ("add".into(), 5, 7)]);
        let ini = "[platformio]\ndefault_envs = esp32dev\n\n[env:esp32dev]\nboard = esp32dev\n";
        assert_eq!(syms(ini, Lang::Ini), vec![("platformio".into(), 1, 2), ("env:esp32dev".into(), 4, 5)]);
    }

    #[test]
    fn outline_lists_ranges() {
        let lines: Vec<&str> = "#define A 1\nvoid f() {\n}\n".split('\n').collect();
        let s = symbols(&lines, Lang::C);
        assert_eq!(outline_text(&s, 1000).0, "1: #define A 1\n2-3: void f()");
        let (cut, n) = outline_text(&s, 16);
        assert_eq!((cut.as_str(), n), ("1: #define A 1\n(+1 more)", 1));
    }
}
