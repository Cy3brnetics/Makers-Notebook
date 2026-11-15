//! Context radius: how much of a file around the cursor goes into a prompt.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Radius {
    Line,
    Block,
    #[default]
    File,
    /// The target file whole, plus every open file (expanded by the payload).
    OpenFiles,
}

impl Radius {
    pub fn parse(s: &str) -> Option<Radius> {
        match s {
            "line" => Some(Radius::Line),
            "block" => Some(Radius::Block),
            "file" => Some(Radius::File),
            "open_files" => Some(Radius::OpenFiles),
            _ => None,
        }
    }
}

/// A slice of a file; lines are 1-based and inclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slice {
    pub content: String,
    pub start_line: usize,
    pub end_line: usize,
}

/// Slice `text` around `cursor_line` (1-based, clamped). `Block` is the
/// innermost brace-balanced block containing the line, else the blank-line
/// delimited paragraph. `File` and `OpenFiles` return the whole text.
pub fn context_slice(text: &str, cursor_line: usize, radius: Radius) -> Slice {
    let lines: Vec<&str> = text.split('\n').collect();
    let n = lines.len();
    let cur = cursor_line.clamp(1, n) - 1;
    let (s, e) = match radius {
        Radius::Line => (cur, cur),
        Radius::File | Radius::OpenFiles => (0, n - 1),
        Radius::Block => brace_block(&lines, cur).unwrap_or_else(|| paragraph(&lines, cur)),
    };
    Slice { content: lines[s..=e].join("\n"), start_line: s + 1, end_line: e + 1 }
}

fn paragraph(lines: &[&str], cur: usize) -> (usize, usize) {
    if lines[cur].trim().is_empty() {
        return (cur, cur);
    }
    let mut s = cur;
    while s > 0 && !lines[s - 1].trim().is_empty() {
        s -= 1;
    }
    let mut e = cur;
    while e + 1 < lines.len() && !lines[e + 1].trim().is_empty() {
        e += 1;
    }
    (s, e)
}

/// Innermost `{ ... }` pair spanning `cur`. Skips braces in strings, char
/// literals and `//` comments (simple heuristic, not a parser).
fn brace_block(lines: &[&str], cur: usize) -> Option<(usize, usize)> {
    let mut stack: Vec<usize> = Vec::new();
    let mut best: Option<(usize, usize)> = None;
    for (li, line) in lines.iter().enumerate() {
        let mut quote: Option<char> = None;
        let mut prev = '\0';
        for c in line.chars() {
            if let Some(q) = quote {
                if c == q && prev != '\\' {
                    quote = None;
                }
                prev = if prev == '\\' && c == '\\' { '\0' } else { c };
                continue;
            }
            match c {
                '"' | '\'' => quote = Some(c),
                '/' if prev == '/' => break,
                '{' => stack.push(li),
                '}' => {
                    if let Some(open) = stack.pop() {
                        if open <= cur && cur <= li && best.is_none_or(|(bs, be)| open >= bs && li <= be) {
                            best = Some((open, li));
                        }
                    }
                }
                _ => {}
            }
            prev = c;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "int x;\n\nvoid f() {\n  if (a) {\n    b();\n  }\n  c(\"}\");\n}\n\nint y;";

    #[test]
    fn line_and_file() {
        let s = context_slice(SRC, 5, Radius::Line);
        assert_eq!((s.content.as_str(), s.start_line, s.end_line), ("    b();", 5, 5));
        let f = context_slice(SRC, 5, Radius::File);
        assert_eq!((f.start_line, f.end_line), (1, 10));
        assert_eq!(f.content, SRC);
        assert_eq!(context_slice(SRC, 999, Radius::Line).content, "int y;");
        assert_eq!(context_slice(SRC, 0, Radius::Line).content, "int x;");
    }

    #[test]
    fn block_is_innermost_braces() {
        let s = context_slice(SRC, 5, Radius::Block);
        assert_eq!((s.start_line, s.end_line), (4, 6));
        let outer = context_slice(SRC, 7, Radius::Block);
        assert_eq!((outer.start_line, outer.end_line), (3, 8));
        assert!(outer.content.contains("c(\"}\")"));
    }

    #[test]
    fn block_falls_back_to_paragraph() {
        let md = "# T\n\npara one\nstill one\n\npara two";
        let s = context_slice(md, 4, Radius::Block);
        assert_eq!((s.start_line, s.end_line), (3, 4));
        assert_eq!(context_slice(md, 5, Radius::Block).content, "");
        assert_eq!(context_slice(md, 6, Radius::Block).content, "para two");
    }

    #[test]
    fn comment_braces_ignored() {
        let t = "// {\n\nfoo();";
        assert_eq!(context_slice(t, 3, Radius::Block).content, "foo();");
    }

    #[test]
    fn parse() {
        assert_eq!(Radius::parse("open_files"), Some(Radius::OpenFiles));
        assert_eq!(Radius::parse("x"), None);
    }
}
