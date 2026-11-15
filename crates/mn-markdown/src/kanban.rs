//! Markdown Kanban: `## Heading` → column, top-level list item → card.
//!
//! A card's block is its line plus the indented lines under it (sub-tasks,
//! notes). Moving a card moves the whole block.

use crate::tasks::{display_text, meta, Meta};
use crate::{fence_mask, heading, indent_of, list_item, Doc, EditError};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Card {
    /// 0-based line of the card.
    pub line: usize,
    /// Number of lines in the block (card line plus indented children).
    pub span: usize,
    pub text: String,
    pub title: String,
    pub checked: Option<bool>,
    pub meta: Meta,
    /// (done, total) over checkbox sub-items.
    pub subtasks: (usize, usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Column {
    pub line: usize,
    pub title: String,
    pub cards: Vec<Card>,
    /// Last line that belongs to this column (inclusive).
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Board {
    pub title: Option<String>,
    pub columns: Vec<Column>,
}

pub fn parse(text: &str) -> Board {
    parse_doc(&Doc::parse(text))
}

fn parse_doc(doc: &Doc) -> Board {
    let lines = &doc.lines;
    let mask = fence_mask(lines);
    let mut title = None;
    let mut columns: Vec<Column> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if mask[i] {
            i += 1;
            continue;
        }
        if let Some((level, t)) = heading(&lines[i]) {
            if level == 1 && columns.is_empty() && title.is_none() {
                title = Some(t.to_owned());
            } else if level == 2 {
                if let Some(c) = columns.last_mut() {
                    c.end = i - 1;
                }
                columns.push(Column { line: i, title: t.to_owned(), cards: Vec::new(), end: i });
            } else if level == 1 {
                // A new H1 ends the board.
                if let Some(c) = columns.last_mut() {
                    c.end = i - 1;
                }
                break;
            }
            i += 1;
            continue;
        }
        if let (Some(col), Some(item)) = (columns.last_mut(), list_item(&lines[i])) {
            if item.indent == 0 {
                let mut j = i + 1;
                let (mut done, mut total) = (0, 0);
                while j < lines.len() && !lines[j].trim().is_empty() && indent_of(&lines[j]) > 0 {
                    if let Some(sub) = list_item(&lines[j]) {
                        if let Some(c) = sub.checked {
                            total += 1;
                            done += c as usize;
                        }
                    }
                    j += 1;
                }
                col.cards.push(Card {
                    line: i,
                    span: j - i,
                    text: item.text.to_owned(),
                    title: display_text(item.text),
                    checked: item.checked,
                    meta: meta(item.text),
                    subtasks: (done, total),
                });
                col.end = j - 1;
                i = j;
                continue;
            }
        }
        if let Some(c) = columns.last_mut() {
            c.end = i;
        }
        i += 1;
    }
    // Trailing blank lines do not belong to the last column.
    if let Some(c) = columns.last_mut() {
        while c.end > c.line && lines[c.end].trim().is_empty() {
            c.end -= 1;
        }
    }
    Board { title, columns }
}

/// Where a card inserted at `index` of `col` should go (line number).
fn insert_line(col: &Column, index: usize) -> usize {
    match col.cards.get(index) {
        Some(c) => c.line,
        None => match col.cards.last() {
            Some(c) => c.line + c.span,
            None => col.line + 1,
        },
    }
}

/// Move a card (with its block) to `to_col` at position `to_index`.
pub fn move_card(text: &str, from_col: usize, from_index: usize, to_col: usize, to_index: usize) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let src = board.columns.get(from_col).ok_or(EditError::NoColumn(from_col))?;
    board.columns.get(to_col).ok_or(EditError::NoColumn(to_col))?;
    let card = src.cards.get(from_index).ok_or(EditError::NoCard(from_col, from_index))?.clone();

    let block: Vec<String> = doc.lines.drain(card.line..card.line + card.span).collect();
    // Re-parse after removal so insert positions are correct.
    let board = parse_doc(&doc);
    let dst = &board.columns[to_col];
    let at = insert_line(dst, to_index.min(dst.cards.len()));
    for (k, l) in block.into_iter().enumerate() {
        doc.lines.insert(at + k, l);
    }
    Ok(doc.render())
}

pub fn add_card(text: &str, col: usize, card_text: &str) -> Result<String, EditError> {
    if card_text.contains('\n') {
        return Err(EditError::Invalid("card text must be one line".into()));
    }
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let c = board.columns.get(col).ok_or(EditError::NoColumn(col))?;
    let at = insert_line(c, c.cards.len());
    doc.lines.insert(at, format!("- [ ] {}", card_text.trim()));
    Ok(doc.render())
}

pub fn delete_card(text: &str, col: usize, index: usize) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let c = board.columns.get(col).ok_or(EditError::NoColumn(col))?;
    let card = c.cards.get(index).ok_or(EditError::NoCard(col, index))?;
    doc.lines.drain(card.line..card.line + card.span);
    Ok(doc.render())
}

/// Replace the card's text, keeping its checkbox and sub-items.
pub fn edit_card(text: &str, col: usize, index: usize, new_text: &str) -> Result<String, EditError> {
    if new_text.contains('\n') {
        return Err(EditError::Invalid("card text must be one line".into()));
    }
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let card = board
        .columns
        .get(col)
        .ok_or(EditError::NoColumn(col))?
        .cards
        .get(index)
        .ok_or(EditError::NoCard(col, index))?;
    let line = &doc.lines[card.line];
    let prefix_len = line.len() - card.text.len();
    doc.lines[card.line] = format!("{}{}", &line[..prefix_len], new_text.trim());
    Ok(doc.render())
}

pub fn rename_column(text: &str, col: usize, title: &str) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let c = board.columns.get(col).ok_or(EditError::NoColumn(col))?;
    doc.lines[c.line] = format!("## {}", title.trim());
    Ok(doc.render())
}

pub fn add_column(text: &str, title: &str) -> Result<String, EditError> {
    let mut doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let at = board.columns.last().map(|c| c.end + 1).unwrap_or(doc.lines.len());
    let mut new = vec![format!("## {}", title.trim()), String::new()];
    if at > 0 && !doc.lines[at - 1].trim().is_empty() {
        new.insert(0, String::new());
    }
    for (k, l) in new.into_iter().enumerate() {
        doc.lines.insert(at + k, l);
    }
    Ok(doc.render())
}

/// Move a whole column (heading and everything under it) to a new position.
pub fn move_column(text: &str, from: usize, to: usize) -> Result<String, EditError> {
    let doc = Doc::parse(text);
    let board = parse_doc(&doc);
    let n = board.columns.len();
    if from >= n {
        return Err(EditError::NoColumn(from));
    }
    if to >= n {
        return Err(EditError::NoColumn(to));
    }
    if from == to {
        return Ok(text.to_owned());
    }
    // Region i runs from its heading to the line before the next heading;
    // the last region ends at its last content line.
    let starts: Vec<usize> = board.columns.iter().map(|c| c.line).collect();
    let last_end = board.columns[n - 1].end + 1;
    let mut regions: Vec<Vec<String>> = (0..n)
        .map(|i| {
            let end = starts.get(i + 1).copied().unwrap_or(last_end);
            let mut r: Vec<String> = doc.lines[starts[i]..end].to_vec();
            while r.len() > 1 && r.last().is_some_and(|l| l.trim().is_empty()) {
                r.pop();
            }
            r
        })
        .collect();
    let moved = regions.remove(from);
    regions.insert(to, moved);

    // Separator between columns: one blank line if the file used them.
    let spaced = (1..n).any(|i| doc.lines[starts[i] - 1].trim().is_empty());
    let mut lines: Vec<String> = doc.lines[..starts[0]].to_vec();
    for (i, r) in regions.into_iter().enumerate() {
        if i > 0 && spaced {
            lines.push(String::new());
        }
        lines.extend(r);
    }
    lines.extend_from_slice(&doc.lines[last_end..]);
    Ok(Doc { lines, ..doc }.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = "# Drone v2\n\nIntro text.\n\n## Backlog\n\n- [ ] Frame CAD #cad\n- [ ] ESC firmware !high\n  - [x] flash bootloader\n  - [ ] tune PID\n\n## Doing\n\n- [ ] Battery test @2026-11-20\n\n## Done\n\n- [x] Order motors\n";

    #[test]
    fn parses_columns_cards_and_subtasks() {
        let b = parse(BOARD);
        assert_eq!(b.title.as_deref(), Some("Drone v2"));
        let titles: Vec<_> = b.columns.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Backlog", "Doing", "Done"]);
        let esc = &b.columns[0].cards[1];
        assert_eq!((esc.span, esc.subtasks, esc.meta.priority), (3, (1, 2), Some(1)));
        assert_eq!(esc.title, "ESC firmware");
        assert_eq!(b.columns[1].cards[0].meta.due.as_deref(), Some("2026-11-20"));
    }

    #[test]
    fn moves_card_block_between_columns() {
        let out = move_card(BOARD, 0, 1, 1, 0).unwrap();
        let b = parse(&out);
        assert_eq!(b.columns[0].cards.len(), 1);
        assert_eq!(b.columns[1].cards[0].title, "ESC firmware");
        assert_eq!(b.columns[1].cards[0].subtasks, (1, 2));
        assert_eq!(b.columns[1].cards[1].title, "Battery test");
        assert!(out.starts_with("# Drone v2\n\nIntro text.\n"));
        // Moving it back restores the original text exactly.
        assert_eq!(move_card(&out, 1, 0, 0, 1).unwrap(), BOARD);
    }

    #[test]
    fn moves_into_empty_column_and_to_end() {
        let t = "## A\n- [ ] one\n## B\n";
        let out = move_card(t, 0, 0, 1, 5).unwrap();
        assert_eq!(out, "## A\n## B\n- [ ] one\n");
    }

    #[test]
    fn add_edit_delete_rename() {
        let t = add_card(BOARD, 1, "Prop balance #mech").unwrap();
        let b = parse(&t);
        assert_eq!(b.columns[1].cards[1].title, "Prop balance");
        let t = edit_card(&t, 1, 1, "Prop balance v2").unwrap();
        assert!(t.contains("- [ ] Prop balance v2\n"));
        let t = delete_card(&t, 0, 1).unwrap();
        assert!(!t.contains("tune PID"));
        let t = rename_column(&t, 2, "Shipped").unwrap();
        assert!(t.contains("## Shipped\n"));
        let t = add_column(&t, "Blocked").unwrap();
        assert_eq!(parse(&t).columns.last().unwrap().title, "Blocked");
    }

    #[test]
    fn moves_columns() {
        let t = "## A\n- [ ] a\n\n## B\n- [ ] b\n\n## C\n- [ ] c\n";
        let names = |s: &str| parse(s).columns.iter().map(|c| c.title.clone()).collect::<Vec<_>>();
        assert_eq!(names(&move_column(t, 0, 2).unwrap()), ["B", "C", "A"]);
        assert_eq!(names(&move_column(t, 2, 0).unwrap()), ["C", "A", "B"]);
        assert_eq!(names(&move_column(t, 1, 2).unwrap()), ["A", "C", "B"]);
        let back = move_column(&move_column(t, 0, 2).unwrap(), 2, 0).unwrap();
        assert_eq!(names(&back), ["A", "B", "C"]);
        assert!(parse(&back).columns.iter().all(|c| c.cards.len() == 1));
    }

    #[test]
    fn ignores_headings_in_code() {
        let b = parse("## A\n```\n## not a column\n- [ ] not a card\n```\n- [ ] real\n");
        assert_eq!(b.columns.len(), 1);
        assert_eq!(b.columns[0].cards.len(), 1);
    }
}
