//! Markdown-native workspaces (Phase 2): Kanban boards, mindmap outlines
//! and the task aggregator. Spec: `roadmap-detailed.md` §3.7.
//!
//! Every operation takes the file text and returns new text. The Markdown
//! file stays the source of truth; nothing here keeps state. Edits touch
//! only the lines they must, so a round trip through the board or mindmap
//! never reformats the rest of the file.

use serde::Serialize;

pub mod kanban;
pub mod links;
pub mod outline;
pub mod ops;
pub mod tasks;

pub use kanban::{Board, Card, Column};
pub use outline::{Node, NodeKind};
pub use tasks::{Meta, Task};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EditError {
    #[error("no column at index {0}")]
    NoColumn(usize),
    #[error("no card at index {1} in column {0}")]
    NoCard(usize, usize),
    #[error("no node on line {0}")]
    NoNode(usize),
    #[error("cannot move a node into itself or its own descendants")]
    Cycle,
    #[error("{0}")]
    Invalid(String),
}

/// Lines of a document, remembering whether it ended with a newline and
/// which line ending it used, so edits can be written back faithfully.
#[derive(Debug, Clone)]
pub(crate) struct Doc {
    pub lines: Vec<String>,
    trailing_newline: bool,
    eol: &'static str,
}

impl Doc {
    pub fn parse(text: &str) -> Self {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let trailing_newline = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        let body = body.strip_suffix('\r').unwrap_or(body);
        let lines = if text.is_empty() {
            Vec::new()
        } else {
            body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned()).collect()
        };
        Self { lines, trailing_newline: trailing_newline || text.is_empty(), eol }
    }

    pub fn render(&self) -> String {
        let mut s = self.lines.join(self.eol);
        if self.trailing_newline && !self.lines.is_empty() {
            s.push_str(self.eol);
        }
        s
    }
}

pub(crate) fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// `(level, title)` for an ATX heading (`#`..`######`).
pub(crate) fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_end();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && (t.len() == hashes || t[hashes..].starts_with(' ')) {
        Some((hashes, t[hashes..].trim().trim_end_matches('#').trim_end()))
    } else {
        None
    }
}

/// A list item: indent, optional checkbox state, and text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ListItem<'a> {
    pub indent: usize,
    pub checked: Option<bool>,
    pub text: &'a str,
}

pub(crate) fn list_item(line: &str) -> Option<ListItem<'_>> {
    let indent = indent_of(line);
    let rest = line.trim_start();
    let after = if let Some(r) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ ")) {
        r
    } else {
        // Ordered: "1. " or "1) "
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let r = &rest[digits..];
        r.strip_prefix(". ").or_else(|| r.strip_prefix(") "))?
    };
    let (checked, text) = if let Some(t) = after.strip_prefix("[ ] ") {
        (Some(false), t)
    } else if let Some(t) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
        (Some(true), t)
    } else if after == "[ ]" {
        (Some(false), "")
    } else if after == "[x]" || after == "[X]" {
        (Some(true), "")
    } else {
        (None, after)
    };
    Some(ListItem { indent, checked, text })
}

/// True while inside a fenced code block, so `#` and `- ` in code are ignored.
pub(crate) fn fence_mask(lines: &[String]) -> Vec<bool> {
    let mut in_fence: Option<&str> = None;
    lines
        .iter()
        .map(|l| {
            let t = l.trim_start();
            let marker = if t.starts_with("```") {
                Some("```")
            } else if t.starts_with("~~~") {
                Some("~~~")
            } else {
                None
            };
            match (in_fence, marker) {
                (None, Some(m)) => {
                    in_fence = Some(m);
                    true
                }
                (Some(f), Some(m)) if f == m => {
                    in_fence = None;
                    true
                }
                (Some(_), _) => true,
                (None, None) => false,
            }
        })
        .collect()
}

/// Replace the checkbox on `line` (0-based) with `checked`.
pub fn set_checked(text: &str, line: usize, checked: bool) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let l = doc.lines.get(line).ok_or(EditError::NoNode(line))?;
    let item = list_item(l).ok_or(EditError::NoNode(line))?;
    if item.checked.is_none() {
        return Err(EditError::Invalid(format!("line {} has no checkbox", line + 1)));
    }
    let pos = l.find("[ ]").or_else(|| l.find("[x]")).or_else(|| l.find("[X]")).expect("checkbox present");
    let mut s = l.clone();
    s.replace_range(pos..pos + 3, if checked { "[x]" } else { "[ ]" });
    doc.lines[line] = s;
    Ok(doc.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_round_trips_line_endings() {
        for t in ["a\nb\n", "a\r\nb\r\n", "a\nb", "", "\n"] {
            assert_eq!(Doc::parse(t).render(), t, "{t:?}");
        }
    }

    #[test]
    fn parses_list_items() {
        assert_eq!(list_item("  - [x] done").unwrap().checked, Some(true));
        assert_eq!(list_item("- plain").unwrap().checked, None);
        assert_eq!(list_item("12. ordered").unwrap().text, "ordered");
        assert!(list_item("-no space").is_none());
        assert!(list_item("1234567890. too long").is_none());
    }

    #[test]
    fn toggles_checkbox_in_place() {
        let t = "- [ ] a\n  - [X] b\n";
        assert_eq!(set_checked(t, 0, true).unwrap(), "- [x] a\n  - [X] b\n");
        assert_eq!(set_checked(t, 1, false).unwrap(), "- [ ] a\n  - [ ] b\n");
        assert!(set_checked("- plain", 0, true).is_err());
    }

    #[test]
    fn headings_and_fences() {
        assert_eq!(heading("## Doing ##"), Some((2, "Doing")));
        assert_eq!(heading("#tag"), None);
        let lines: Vec<String> = ["a", "```", "# no", "```", "# yes"].iter().map(|s| s.to_string()).collect();
        assert_eq!(fence_mask(&lines), [false, true, true, true, false]);
    }
}
