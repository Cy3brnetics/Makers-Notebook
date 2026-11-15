//! Task extraction: every `- [ ]` line with its metadata chips.
//!
//! Chips recognised in task text:
//! - `#tag`
//! - due date: `@2026-11-12`, `due:2026-11-12` or `📅 2026-11-12`
//! - start date (for spans): `start:2026-11-10` or `🛫 2026-11-10`
//! - priority: `!high` / `!medium` / `!low`, or `!!!` / `!!` / `!`

use crate::{fence_mask, list_item, Doc};
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Meta {
    pub tags: Vec<String>,
    pub due: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// 1 = high, 2 = medium, 3 = low.
    pub priority: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Task {
    /// Set by the caller when aggregating across files.
    pub file: String,
    /// 0-based line.
    pub line: usize,
    pub text: String,
    pub done: bool,
    pub depth: usize,
    pub meta: Meta,
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && (1..=12).contains(&s[5..7].parse::<u8>().unwrap_or(0))
        && (1..=31).contains(&s[8..10].parse::<u8>().unwrap_or(0))
}

pub fn meta(text: &str) -> Meta {
    let mut m = Meta::default();
    let words: Vec<&str> = text.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let w = w.trim_end_matches([',', '.', ';', ')']);
        if let Some(tag) = w.strip_prefix('#') {
            if !tag.is_empty() && tag.chars().all(|c| c.is_alphanumeric() || "-_/".contains(c)) {
                m.tags.push(tag.to_owned());
            }
        } else if let Some(d) = w.strip_prefix('@').or_else(|| w.strip_prefix("due:")) {
            if is_date(d) {
                m.due = Some(d.to_owned());
            }
        } else if let Some(d) = w.strip_prefix("start:") {
            if is_date(d) {
                m.start = Some(d.to_owned());
            }
        } else if w == "📅" || w == "🛫" {
            if let Some(d) = words.get(i + 1).filter(|d| is_date(d)) {
                if w == "📅" {
                    m.due = Some((*d).to_owned());
                } else {
                    m.start = Some((*d).to_owned());
                }
            }
        } else if w.starts_with('!') {
            m.priority = match w {
                "!high" | "!!!" | "!1" => Some(1),
                "!medium" | "!!" | "!2" => Some(2),
                "!low" | "!" | "!3" => Some(3),
                _ => m.priority,
            };
        }
    }
    m
}

/// Strip metadata chips for display.
pub fn display_text(text: &str) -> String {
    let mut out = Vec::new();
    let mut skip_next = false;
    for w in text.split_whitespace() {
        if skip_next {
            skip_next = false;
            continue;
        }
        let bare = w.trim_end_matches([',', '.', ';', ')']);
        let is_chip = (bare.starts_with('#') && bare.len() > 1)
            || bare.strip_prefix('@').or_else(|| bare.strip_prefix("due:")).or_else(|| bare.strip_prefix("start:")).is_some_and(is_date)
            || matches!(bare, "!high" | "!medium" | "!low" | "!!!" | "!!" | "!" | "!1" | "!2" | "!3");
        if w == "📅" || w == "🛫" {
            skip_next = true;
            continue;
        }
        if !is_chip {
            out.push(w);
        }
    }
    out.join(" ")
}

/// A change to one task line, applied in place (calendar drag, Day view checkbox).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct TaskEdit {
    /// `Some(None)` removes the chip; `Some(Some(d))` sets it.
    #[serde(default, with = "opt_opt")]
    pub due: Option<Option<String>>,
    #[serde(default, with = "opt_opt")]
    pub start: Option<Option<String>>,
    #[serde(default)]
    pub done: Option<bool>,
}

mod opt_opt {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
        Ok(Some(Option::<String>::deserialize(d)?))
    }
}

/// Replace (or add, or remove) one chip kind in task text.
fn set_chip(text: &str, kind: &str, value: Option<&str>) -> String {
    let words: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::new();
    let mut skip = false;
    let emoji = if kind == "due" { "📅" } else { "🛫" };
    for (i, w) in words.iter().enumerate() {
        if skip {
            skip = false;
            continue;
        }
        let bare = w.trim_end_matches([',', '.', ';', ')']);
        let hit = if kind == "due" {
            bare.strip_prefix('@').or_else(|| bare.strip_prefix("due:")).is_some_and(is_date)
        } else {
            bare.strip_prefix("start:").is_some_and(is_date)
        };
        if hit {
            continue;
        }
        if *w == emoji && words.get(i + 1).is_some_and(|d| is_date(d)) {
            skip = true;
            continue;
        }
        out.push((*w).to_string());
    }
    while out.last().is_some_and(|w| w.is_empty()) {
        out.pop();
    }
    if let Some(v) = value {
        out.push(if kind == "due" { format!("@{v}") } else { format!("start:{v}") });
    }
    out.join(" ")
}

/// Apply `edit` to the task on 0-based `line`. Errors when that line is not a task.
pub fn edit_line(text: &str, line: usize, edit: &TaskEdit) -> Result<String, String> {
    for d in [edit.due.clone().flatten(), edit.start.clone().flatten()].into_iter().flatten() {
        if !is_date(&d) {
            return Err(format!("'{d}' is not a YYYY-MM-DD date"));
        }
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let l = *lines.get(line).ok_or("line out of range")?;
    let item = list_item(l).filter(|i| i.checked.is_some()).ok_or(format!("line {} is not a task", line + 1))?;
    let prefix_len = l.len() - item.text.len();
    let mut prefix = l[..prefix_len].to_string();
    let mut body = item.text.to_string();
    if let Some(due) = &edit.due {
        body = set_chip(&body, "due", due.as_deref());
    }
    if let Some(start) = &edit.start {
        body = set_chip(&body, "start", start.as_deref());
    }
    if let Some(done) = edit.done {
        let mark = if done { "[x]" } else { "[ ]" };
        for from in ["[ ]", "[x]", "[X]"] {
            if let Some(i) = prefix.find(from) {
                prefix.replace_range(i..i + 3, mark);
                break;
            }
        }
    }
    let new = format!("{prefix}{body}");
    lines[line] = &new;
    Ok(lines.join("\n"))
}

/// Every checkbox task in `text`, outside code fences.
pub fn extract(text: &str) -> Vec<Task> {
    let doc = Doc::parse(text);
    let mask = fence_mask(&doc.lines);
    doc.lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !mask[*i])
        .filter_map(|(i, l)| {
            let item = list_item(l)?;
            let done = item.checked?;
            Some(Task {
                file: String::new(),
                line: i,
                text: item.text.to_owned(),
                done,
                depth: item.indent / 2,
                meta: meta(item.text),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_tasks_with_chips() {
        let t = "# Bench\n- [ ] Re-flow J3 #pcb @2026-11-12 !high\n  - [x] order paste\n- not a task\n```\n- [ ] in code\n```\n- [ ] Lube Z rods 📅 2026-12-01 !\n";
        let tasks = extract(t);
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].meta, Meta { tags: vec!["pcb".into()], due: Some("2026-11-12".into()), start: None, priority: Some(1) });
        assert_eq!((tasks[1].done, tasks[1].depth, tasks[1].line), (true, 1, 2));
        assert_eq!(tasks[2].meta.due.as_deref(), Some("2026-12-01"));
        assert_eq!(tasks[2].meta.priority, Some(3));
    }

    #[test]
    fn start_dates_and_in_place_edits() {
        let m = meta("Print chassis start:2026-11-10 @2026-11-14");
        assert_eq!((m.start.as_deref(), m.due.as_deref()), (Some("2026-11-10"), Some("2026-11-14")));
        assert_eq!(meta("x 🛫 2026-11-01 📅 2026-11-02").start.as_deref(), Some("2026-11-01"));
        assert_eq!(display_text("Print start:2026-11-10 @2026-11-14 #p"), "Print");
        let doc = "# Plan\n- [ ] Print chassis @2026-11-14 #print\n  - [X] Order filament 📅 2026-11-01\ntext";
        let e = |due: Option<Option<&str>>, start: Option<Option<&str>>, done: Option<bool>| TaskEdit { due: due.map(|d| d.map(String::from)), start: start.map(|d| d.map(String::from)), done };
        let a = edit_line(doc, 1, &e(Some(Some("2026-11-20")), Some(Some("2026-11-16")), None)).unwrap();
        assert_eq!(a.lines().nth(1).unwrap(), "- [ ] Print chassis #print @2026-11-20 start:2026-11-16");
        let b = edit_line(doc, 2, &e(Some(None), None, Some(false))).unwrap();
        assert_eq!(b.lines().nth(2).unwrap(), "  - [ ] Order filament");
        let c = edit_line(doc, 1, &e(None, None, Some(true))).unwrap();
        assert!(c.lines().nth(1).unwrap().starts_with("- [x] Print chassis @2026-11-14"));
        assert!(edit_line(doc, 3, &e(None, None, Some(true))).is_err());
        assert!(edit_line(doc, 1, &e(Some(Some("tomorrow")), None, None)).is_err());
        assert_eq!(edit_line(doc, 1, &TaskEdit::default()).unwrap(), doc);
    }

    #[test]
    fn rejects_bad_dates_and_strips_chips() {
        assert_eq!(meta("x @2026-13-01").due, None);
        assert_eq!(meta("email me@host.com").due, None);
        assert_eq!(display_text("Re-flow J3 #pcb @2026-11-12 !high"), "Re-flow J3");
        assert_eq!(display_text("Lube 📅 2026-12-01 rods"), "Lube rods");
    }

    #[test]
    fn numeric_priority_aliases() {
        assert_eq!(meta("x !1").priority, Some(1));
        assert_eq!(meta("x !3").priority, Some(3));
        assert_eq!(display_text("Order motors @2026-11-06 #parts !1"), "Order motors");
    }
}
