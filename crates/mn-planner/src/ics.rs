//! Minimal iCalendar (RFC 5545) export and import for all-day entries.
//!
//! Export writes one `VTODO` per entry (with `DUE;VALUE=DATE`). Import reads
//! `VEVENT` and `VTODO` components with a date or date-time `DTSTART` / `DUE`.
//! Recurrence rules, time zones and attendees are not interpreted; they are
//! ignored on import rather than guessed at.

use crate::{Entry, Source};
use chrono::NaiveDate;

pub(crate) fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace('\n', "\\n").replace('\r', "")
}

pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Fold lines longer than 75 octets (RFC 5545 §3.1), never inside a UTF-8 character.
pub(crate) fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0;
    for ch in line.chars() {
        let n = ch.len_utf8();
        if len + n > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(ch);
        len += n;
    }
    out
}

fn uid(e: &Entry) -> String {
    let key = match &e.source {
        Source::Task { file, line } => format!("task-{}-{}", file.replace(['/', ' '], "_"), line),
        Source::Maintenance { id } => format!("maint-{id}"),
        Source::Imported { uid } => return uid.clone(),
    };
    format!("{key}@makers-notebook")
}

pub fn export(entries: &[Entry], stamp: &str) -> String {
    let mut out = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        "PRODID:-//Maker's Notebook//EN".to_owned(),
        "CALSCALE:GREGORIAN".to_owned(),
    ];
    for e in entries {
        out.push("BEGIN:VTODO".into());
        out.push(format!("UID:{}", uid(e)));
        out.push(format!("DTSTAMP:{stamp}"));
        out.push(format!("SUMMARY:{}", escape(&e.title)));
        out.push(format!("DUE;VALUE=DATE:{}", e.date.format("%Y%m%d")));
        out.push(format!("STATUS:{}", if e.done { "COMPLETED" } else { "NEEDS-ACTION" }));
        if let Some(p) = e.priority {
            // iCalendar: 1 is highest, 9 lowest. Map our 1/2/3 to 1/5/9.
            out.push(format!("PRIORITY:{}", match p { 1 => 1, 2 => 5, _ => 9 }));
        }
        out.push("END:VTODO".into());
    }
    out.push("END:VCALENDAR".into());
    out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

pub(crate) fn parse_date(v: &str) -> Option<NaiveDate> {
    let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() < 8 {
        return None;
    }
    NaiveDate::parse_from_str(&digits[..8], "%Y%m%d").ok()
}

/// Unfold continuation lines (a line starting with a space or tab).
pub(crate) fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let (Some(rest), Some(last)) = (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            last.push_str(rest);
        } else {
            lines.push(raw.to_owned());
        }
    }
    lines
}

#[derive(Default)]
struct Partial {
    summary: Option<String>,
    start: Option<NaiveDate>,
    due: Option<NaiveDate>,
    done: bool,
    priority: Option<u8>,
    uid: String,
}

pub fn import(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    for line in unfold(text) {
        let Some((name_params, value)) = line.split_once(':') else { continue };
        let name = name_params.split(';').next().unwrap_or("").to_ascii_uppercase();
        match (name.as_str(), &mut cur) {
            ("BEGIN", _) if value == "VEVENT" || value == "VTODO" => {
                cur = Some(Partial::default());
            }
            ("END", Some(_)) if value == "VEVENT" || value == "VTODO" => {
                if let Some(p) = cur.take() {
                    if let (Some(title), Some(date)) = (p.summary, p.due.or(p.start)) {
                        out.push(Entry { date, start: p.start.filter(|s| p.due.is_some_and(|d| *s < d)), title, done: p.done, priority: p.priority, source: Source::Imported { uid: p.uid } });
                    }
                }
            }
            ("SUMMARY", Some(c)) => c.summary = Some(unescape(value)),
            ("DTSTART", Some(c)) => c.start = parse_date(value),
            ("DUE", Some(c)) => c.due = parse_date(value),
            ("STATUS", Some(c)) => c.done = value.eq_ignore_ascii_case("COMPLETED"),
            ("UID", Some(c)) => c.uid = value.to_owned(),
            ("PRIORITY", Some(c)) => {
                c.priority = value.parse::<u8>().ok().filter(|p| *p > 0).map(|p| match p { 1..=3 => 1, 4..=6 => 2, _ => 3 });
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, date: &str, done: bool, p: Option<u8>) -> Entry {
        Entry {
            date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            start: None,
            title: title.into(),
            done,
            priority: p,
            source: Source::Task { file: "notes/bench log.md".into(), line: 4 },
        }
    }

    #[test]
    fn export_then_import_round_trips() {
        let es = vec![
            entry("Re-flow J3, check; \"paste\"", "2026-11-12", false, Some(1)),
            entry("Order motors\nfrom shop", "2026-12-01", true, None),
        ];
        let text = export(&es, "20261105T000000Z");
        assert!(text.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(text.contains("UID:task-notes_bench_log.md-4@makers-notebook"));
        let back = import(&text);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].title, es[0].title);
        assert_eq!((back[0].date, back[0].priority, back[0].done), (es[0].date, Some(1), false));
        assert_eq!(back[1].title, "Order motors\nfrom shop");
        assert!(back[1].done);
    }

    #[test]
    fn folds_long_lines_on_char_boundaries() {
        let long = "é".repeat(100);
        let text = export(&[entry(&long, "2026-11-12", false, None)], "20261105T000000Z");
        assert!(text.lines().all(|l| l.len() <= 76));
        assert_eq!(import(&text)[0].title, long);
    }

    #[test]
    fn imports_events_from_other_tools() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:abc\r\nSUMMARY:Maker faire\r\nDTSTART;VALUE=DATE:20270314\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nSUMMARY:Standup\r\nDTSTART;TZID=Europe/Berlin:20261110T090000\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nSUMMARY:no date\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let es = import(ics);
        assert_eq!(es.len(), 2, "undated entries are dropped");
        assert_eq!(es[0].date, NaiveDate::from_ymd_opt(2027, 3, 14).unwrap());
        assert_eq!(es[1].date, NaiveDate::from_ymd_opt(2026, 11, 10).unwrap());
        assert_eq!(es[0].source, Source::Imported { uid: "abc".into() });
    }
}
