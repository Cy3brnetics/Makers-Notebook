//! Two-way CalDAV sync of Markdown tasks as VTODOs (§3.7.3).
//!
//! Pure logic: request bodies, response parsing and the sync plan. The app
//! does the HTTP. Rules, applied per task UID:
//! - a dated local task the server has not seen is uploaded;
//! - a local task changed since the last sync is uploaded (local wins a conflict);
//! - a server item changed since the last sync, whose local task did not, is
//!   written back into the Markdown line (due, start, done);
//! - a server item with no local task is appended to an inbox note;
//! - nothing is deleted on either side.
//!
//! The UID is derived from the file and the task's text without chips, so
//! moving a task to another line keeps it; renaming the task makes a new one.

use crate::ics::{escape, fold, parse_date, unescape, unfold};
use chrono::NaiveDate;
use mn_markdown::tasks::{display_text, Task, TaskEdit};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const REPORT_VTODO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:prop><d:getetag/><c:calendar-data/></d:prop>
  <c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VTODO"/></c:comp-filter></c:filter>
</c:calendar-query>"#;

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

pub fn uid_for(file: &str, text: &str) -> String {
    format!("mn-{:016x}@makers-notebook", fnv(&format!("{file}\u{0}{}", display_text(text).to_lowercase())))
}

/// Hash of the synced fields, to notice local changes.
pub fn task_hash(t: &Task) -> String {
    format!("{:016x}", fnv(&format!("{}|{:?}|{:?}|{}", display_text(&t.text), t.meta.due, t.meta.start, t.done)))
}

fn ics_date(d: &str) -> String {
    d.replace('-', "")
}

/// One VCALENDAR holding the task as a VTODO.
pub fn vtodo(t: &Task, uid: &str, stamp: &str) -> String {
    let mut lines = vec!["BEGIN:VCALENDAR".to_string(), "VERSION:2.0".into(), "PRODID:-//Maker's Notebook//EN".into(), "BEGIN:VTODO".into(), format!("UID:{uid}"), format!("DTSTAMP:{stamp}"), format!("LAST-MODIFIED:{stamp}")];
    lines.push(fold(&format!("SUMMARY:{}", escape(&display_text(&t.text)))));
    if let Some(d) = &t.meta.due {
        lines.push(format!("DUE;VALUE=DATE:{}", ics_date(d)));
    }
    if let Some(s) = &t.meta.start {
        lines.push(format!("DTSTART;VALUE=DATE:{}", ics_date(s)));
    }
    if let Some(p) = t.meta.priority {
        lines.push(format!("PRIORITY:{}", match p { 1 => 1, 2 => 5, _ => 9 }));
    }
    lines.push(format!("STATUS:{}", if t.done { "COMPLETED" } else { "NEEDS-ACTION" }));
    if !t.meta.tags.is_empty() {
        lines.push(fold(&format!("CATEGORIES:{}", t.meta.tags.iter().map(|x| escape(x)).collect::<Vec<_>>().join(","))));
    }
    lines.push(format!("X-MN-SOURCE:{}", escape(&t.file)));
    lines.extend(["END:VTODO".into(), "END:VCALENDAR".into()]);
    lines.join("\r\n") + "\r\n"
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteTodo {
    pub href: String,
    pub etag: String,
    pub uid: String,
    pub summary: String,
    pub due: Option<NaiveDate>,
    pub start: Option<NaiveDate>,
    pub done: bool,
}

/// `(uid, summary, due, start, done)` of a VTODO.
pub type TodoFields = (String, String, Option<NaiveDate>, Option<NaiveDate>, bool);

/// Parse a VTODO out of calendar data.
pub fn parse_vtodo(ics: &str) -> Option<TodoFields> {
    let (mut uid, mut sum, mut due, mut start, mut done, mut inside) = (None, String::new(), None, None, false, false);
    for line in unfold(ics) {
        let Some((np, v)) = line.split_once(':') else { continue };
        let name = np.split(';').next().unwrap_or("").to_ascii_uppercase();
        match name.as_str() {
            "BEGIN" if v == "VTODO" => inside = true,
            "END" if v == "VTODO" => break,
            "UID" if inside => uid = Some(v.to_string()),
            "SUMMARY" if inside => sum = unescape(v),
            "DUE" if inside => due = parse_date(v),
            "DTSTART" if inside => start = parse_date(v),
            "STATUS" if inside => done = v.eq_ignore_ascii_case("COMPLETED"),
            _ => {}
        }
    }
    Some((uid?, sum, due, start, done))
}

fn tag_text<'a>(block: &'a str, local: &str) -> Option<&'a str> {
    // Matches <x:local ...>text</x:local> for any namespace prefix (or none).
    let mut from = 0;
    while let Some(i) = block[from..].find('<').map(|i| i + from) {
        let rest = &block[i + 1..];
        let name_end = rest.find(|c: char| c == '>' || c.is_whitespace() || c == '/')?;
        let name = &rest[..name_end];
        let bare = name.rsplit(':').next().unwrap_or(name);
        if bare == local && !name.starts_with('/') {
            let open_end = i + 1 + rest.find('>')?;
            if block[..=open_end].ends_with("/>") {
                return Some("");
            }
            let close = format!("</{name}>");
            let end = block[open_end + 1..].find(&close)? + open_end + 1;
            return Some(&block[open_end + 1..end]);
        }
        from = i + 1;
    }
    None
}

fn xml_unescape(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(s);
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#13;", "\r").replace("&amp;", "&")
}

/// Parse a `207 Multi-Status` REPORT reply.
pub fn parse_multistatus(xml: &str) -> Vec<RemoteTodo> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = find_open(rest, "response") {
        let after = &rest[start..];
        let Some(end) = find_close(after, "response") else { break };
        let block = &after[..end];
        let href = tag_text(block, "href").map(xml_unescape).unwrap_or_default();
        let etag = tag_text(block, "getetag").map(xml_unescape).unwrap_or_default();
        if let Some(data) = tag_text(block, "calendar-data").map(xml_unescape) {
            if let Some((uid, summary, due, start, done)) = parse_vtodo(&data) {
                out.push(RemoteTodo { href, etag, uid, summary, due, start, done });
            }
        }
        rest = &after[end..];
    }
    out
}

fn find_open(s: &str, local: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find('<').map(|i| i + from) {
        let rest = &s[i + 1..];
        let name: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/').collect();
        if !name.starts_with('/') && name.rsplit(':').next() == Some(local) {
            return Some(i);
        }
        from = i + 1;
    }
    None
}

fn find_close(s: &str, local: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find("</").map(|i| i + from) {
        let rest = &s[i + 2..];
        let name: String = rest.chars().take_while(|c| *c != '>').collect();
        if name.rsplit(':').next() == Some(local) {
            return Some(i + 2 + name.len() + 1);
        }
        from = i + 2;
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemState {
    pub local_hash: String,
    pub etag: String,
    pub href: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    pub items: BTreeMap<String, ItemState>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Upload {
    pub uid: String,
    /// Collection-relative resource name.
    pub name: String,
    pub ics: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalEdit {
    pub file: String,
    pub line: usize,
    #[serde(skip)]
    pub edit: TaskEdit,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Plan {
    pub uploads: Vec<Upload>,
    pub local_edits: Vec<LocalEdit>,
    /// New Markdown task lines for the inbox note.
    pub inbox: Vec<String>,
    /// Both sides changed; local was kept and uploaded.
    pub conflicts: Vec<String>,
}

fn d(o: &Option<NaiveDate>) -> Option<String> {
    o.map(|x| x.format("%Y-%m-%d").to_string())
}

/// Decide what to do. `tasks` are all local tasks (only dated ones sync).
pub fn plan(tasks: &[Task], remote: &[RemoteTodo], state: &SyncState, stamp: &str) -> Plan {
    let mut p = Plan::default();
    let mut seen_local = std::collections::HashSet::new();
    for t in tasks.iter().filter(|t| t.meta.due.is_some()) {
        let uid = uid_for(&t.file, &t.text);
        if !seen_local.insert(uid.clone()) {
            continue; // the same task text twice in one file: sync the first
        }
        let h = task_hash(t);
        let prev = state.items.get(&uid);
        let r = remote.iter().find(|r| r.uid == uid);
        let local_changed = prev.is_none_or(|s| s.local_hash != h);
        let remote_changed = match (prev, r) {
            (Some(s), Some(r)) => s.etag != r.etag,
            _ => false,
        };
        let name = format!("{}.ics", uid.split('@').next().unwrap_or(&uid));
        if remote_changed && !local_changed {
            let r = r.expect("checked");
            p.local_edits.push(LocalEdit {
                file: t.file.clone(),
                line: t.line,
                edit: TaskEdit { due: Some(d(&r.due)), start: Some(d(&r.start)), done: Some(r.done) },
                summary: display_text(&t.text),
            });
        } else if local_changed || r.is_none() {
            if remote_changed {
                p.conflicts.push(display_text(&t.text));
            }
            p.uploads.push(Upload { uid: uid.clone(), name, ics: vtodo(t, &uid, stamp) });
        }
    }
    for r in remote {
        if !seen_local.contains(&r.uid) && !state.items.contains_key(&r.uid) {
            let mut line = format!("- [{}] {}", if r.done { "x" } else { " " }, r.summary.replace('\n', " "));
            if let Some(s) = d(&r.start) {
                line.push_str(&format!(" start:{s}"));
            }
            if let Some(due) = d(&r.due) {
                line.push_str(&format!(" @{due}"));
            }
            p.inbox.push(line);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_markdown::tasks::extract;

    fn tasks(file: &str, md: &str) -> Vec<Task> {
        extract(md).into_iter().map(|mut t| {
            t.file = file.into();
            t
        }).collect()
    }

    #[test]
    fn vtodo_round_trip_and_multistatus() {
        let t = &tasks("plan.md", "- [ ] Print chassis start:2026-11-10 @2026-11-14 #print !1\n")[0];
        let uid = uid_for(&t.file, &t.text);
        let ics = vtodo(t, &uid, "20261112T000000Z");
        assert!(ics.contains("DUE;VALUE=DATE:20261114") && ics.contains("DTSTART;VALUE=DATE:20261110") && ics.contains("SUMMARY:Print chassis"));
        let xml = format!(
            r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav">
<d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop><d:getetag>"e1"</d:getetag><cal:calendar-data>{}</cal:calendar-data></d:prop></d:propstat></d:response>
<d:response><d:href>/cal/b.ics</d:href><d:propstat><d:prop><d:getetag>"e2"</d:getetag><cal:calendar-data><![CDATA[BEGIN:VCALENDAR
BEGIN:VTODO
UID:phone-1
SUMMARY:Buy flux &amp; wick
DUE;VALUE=DATE:20261120
STATUS:COMPLETED
END:VTODO
END:VCALENDAR]]></cal:calendar-data></d:prop></d:propstat></d:response></d:multistatus>"#,
            ics.replace('&', "&amp;").replace('<', "&lt;")
        );
        let r = parse_multistatus(&xml);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].uid.as_str(), r[0].etag.as_str(), r[0].href.as_str()), (uid.as_str(), "\"e1\"", "/cal/a.ics"));
        assert_eq!(r[0].due, NaiveDate::from_ymd_opt(2026, 11, 14));
        assert_eq!((r[1].summary.as_str(), r[1].done), ("Buy flux & wick", true));
    }

    #[test]
    fn sync_rules() {
        let local = tasks("plan.md", "- [ ] A @2026-11-14\n- [ ] B @2026-11-15\n- [ ] undated\n");
        // First sync: both dated tasks upload, the phone's item lands in the inbox.
        let phone = RemoteTodo { href: "/c/p.ics".into(), etag: "p1".into(), uid: "phone-1".into(), summary: "Buy flux".into(), due: NaiveDate::from_ymd_opt(2026, 11, 20), start: None, done: false };
        let p = plan(&local, std::slice::from_ref(&phone), &SyncState::default(), "s");
        assert_eq!(p.uploads.len(), 2);
        assert_eq!(p.inbox, vec!["- [ ] Buy flux @2026-11-20"]);
        // Record state as the app would after a successful sync.
        let mut st = SyncState::default();
        let mut remote = vec![phone];
        for (t, u) in local.iter().zip(&p.uploads) {
            st.items.insert(u.uid.clone(), ItemState { local_hash: task_hash(t), etag: "v1".into(), href: u.name.clone() });
            remote.push(RemoteTodo { href: u.name.clone(), etag: "v1".into(), uid: u.uid.clone(), summary: String::new(), due: t.meta.due.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()), start: None, done: false });
        }
        st.items.insert("phone-1".into(), ItemState { local_hash: String::new(), etag: "p1".into(), href: "/c/p.ics".into() });
        // Nothing changed: nothing to do.
        let p = plan(&local, &remote, &st, "s");
        assert!(p.uploads.is_empty() && p.local_edits.is_empty() && p.inbox.is_empty(), "{p:?}");
        // The phone completed A and moved it: written back into Markdown.
        remote[1].etag = "v2".into();
        remote[1].done = true;
        remote[1].due = NaiveDate::from_ymd_opt(2026, 11, 18);
        let p = plan(&local, &remote, &st, "s");
        assert_eq!(p.local_edits.len(), 1);
        assert_eq!(p.local_edits[0].edit, TaskEdit { due: Some(Some("2026-11-18".into())), start: Some(None), done: Some(true) });
        // Both sides changed B: local wins, reported as a conflict.
        let local2 = tasks("plan.md", "- [ ] A @2026-11-14\n- [x] B @2026-11-15\n");
        remote[2].etag = "v9".into();
        let p = plan(&local2, &remote, &st, "s");
        assert_eq!(p.conflicts, vec!["B"]);
        assert!(p.uploads.iter().any(|u| u.ics.contains("STATUS:COMPLETED")));
    }
}
