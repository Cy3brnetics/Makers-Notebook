//! Engineering calendar (Phase 2): agenda over Markdown tasks, shop
//! maintenance schedules and `.ics` import/export.
//!
//! Spec: `roadmap-detailed.md` §3.7.3–§3.7.4. Tasks sync two-way with a
//! CalDAV server as `VTODO`s ([`caldav`]); `.ics` files are imported and
//! exported with [`ics`] (events, repeats and time zones included). Automated
//! event triggers are enabled per target as it ships, so nothing here
//! executes compile, flash, VCS or SCPI actions: it only reports what is due.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

pub mod caldav;
pub mod ics;
pub mod triggers;

pub use mn_markdown::Task;

#[derive(Debug, thiserror::Error)]
pub enum PlannerError {
    #[error("invalid maintenance file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

/// What a calendar entry came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    /// A `- [ ]` line in a Markdown file (0-based line).
    Task { file: String, line: usize },
    Maintenance { id: String },
    Imported {
        uid: String,
        /// A calendar event (VEVENT) rather than a to-do: never "overdue".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        event: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub date: NaiveDate,
    /// Start of a multi-day span (`start:` chip); `date` is its end (due).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<NaiveDate>,
    pub title: String,
    pub done: bool,
    pub priority: Option<u8>,
    pub source: Source,
}

/// Dated tasks from Markdown files as calendar entries.
pub fn entries_from_tasks(tasks: &[Task]) -> Vec<Entry> {
    tasks
        .iter()
        .filter_map(|t| {
            let date = NaiveDate::parse_from_str(t.meta.due.as_deref()?, "%Y-%m-%d").ok()?;
            let start = t.meta.start.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()).filter(|s| *s <= date);
            Some(Entry {
                date,
                start,
                title: mn_markdown::tasks::display_text(&t.text),
                done: t.done,
                priority: t.meta.priority,
                source: Source::Task { file: t.file.clone(), line: t.line },
            })
        })
        .collect()
}

// ---------------------------------------------------------------- maintenance

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// Due `days` after the last time it was done.
    Interval { days: u32 },
    /// Due on a fixed date (for example a solder paste expiry).
    Expires { on: NaiveDate },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceItem {
    pub id: String,
    pub name: String,
    pub rule: Rule,
    /// Last completion; `None` for an item never done (due immediately).
    #[serde(default)]
    pub last_done: Option<NaiveDate>,
    /// Days before the due date to show it as "due soon".
    #[serde(default = "default_warn")]
    pub warn_days: u32,
    #[serde(default)]
    pub notes: String,
}

fn default_warn() -> u32 {
    7
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    DueSoon,
    Overdue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Due {
    pub id: String,
    pub name: String,
    pub due: NaiveDate,
    pub status: Status,
    /// Negative when overdue.
    pub days_left: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Schedule {
    pub items: Vec<MaintenanceItem>,
}

impl Schedule {
    /// Starter set from §3.7.4. `last_done` is empty so each shows as due
    /// until the user marks it done once.
    pub fn defaults() -> Self {
        let item = |id: &str, name: &str, days: u32| MaintenanceItem {
            id: id.into(),
            name: name.into(),
            rule: Rule::Interval { days },
            last_done: None,
            warn_days: default_warn(),
            notes: String::new(),
        };
        Self {
            items: vec![
                item("printer-lube", "Lubricate printer rails and Z rods", 90),
                item("desiccant-bake", "Bake filament desiccant", 30),
                item("lipo-condition", "Condition and storage-charge LiPo packs", 90),
            ],
        }
    }

    pub fn from_json(text: &str) -> Result<Self, PlannerError> {
        let s: Self = serde_json::from_str(text)?;
        let mut seen = std::collections::HashSet::new();
        for i in &s.items {
            if i.id.trim().is_empty() || !seen.insert(i.id.as_str()) {
                return Err(PlannerError::Invalid(format!("duplicate or empty id {:?}", i.id)));
            }
            if matches!(i.rule, Rule::Interval { days: 0 }) {
                return Err(PlannerError::Invalid(format!("{}: interval must be at least 1 day", i.id)));
            }
        }
        Ok(s)
    }

    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("schedule serializes");
        s.push('\n');
        s
    }

    pub fn due(&self, today: NaiveDate) -> Vec<Due> {
        let mut out: Vec<Due> = self
            .items
            .iter()
            .map(|i| {
                let due = match (i.rule, i.last_done) {
                    (Rule::Expires { on }, _) => on,
                    (Rule::Interval { days }, Some(d)) => d + Duration::days(days as i64),
                    (Rule::Interval { .. }, None) => today,
                };
                let days_left = (due - today).num_days();
                let status = if days_left < 0 {
                    Status::Overdue
                } else if days_left <= i.warn_days as i64 || i.last_done.is_none() && matches!(i.rule, Rule::Interval { .. }) {
                    Status::DueSoon
                } else {
                    Status::Ok
                };
                Due { id: i.id.clone(), name: i.name.clone(), due, status, days_left }
            })
            .collect();
        out.sort_by_key(|d| d.due);
        out
    }

    /// Record completion. Expiry items cannot be "done"; replace their date.
    pub fn mark_done(&mut self, id: &str, on: NaiveDate) -> Result<(), PlannerError> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| PlannerError::Invalid(format!("no item {id}")))?;
        if matches!(item.rule, Rule::Expires { .. }) {
            return Err(PlannerError::Invalid(format!("{id} expires on a fixed date; set a new date instead")));
        }
        item.last_done = Some(on);
        Ok(())
    }

    pub fn entries(&self, today: NaiveDate) -> Vec<Entry> {
        self.due(today)
            .into_iter()
            .map(|d| Entry { date: d.due, start: None, title: d.name, done: false, priority: None, source: Source::Maintenance { id: d.id } })
            .collect()
    }
}

// ---------------------------------------------------------------------- views

pub fn agenda(entries: &[Entry], from: NaiveDate, days: i64) -> Vec<(NaiveDate, Vec<&Entry>)> {
    let to = from + Duration::days(days);
    let mut by_day: std::collections::BTreeMap<NaiveDate, Vec<&Entry>> = std::collections::BTreeMap::new();
    for e in entries.iter().filter(|e| e.date >= from && e.date < to) {
        by_day.entry(e.date).or_default().push(e);
    }
    for v in by_day.values_mut() {
        v.sort_by_key(|e| (e.done, e.priority.unwrap_or(9), e.title.clone()));
    }
    by_day.into_iter().collect()
}

/// Entries with a date before `today` that are not done.
pub fn overdue(entries: &[Entry], today: NaiveDate) -> Vec<&Entry> {
    let mut v: Vec<_> = entries.iter().filter(|e| !e.done && e.date < today && !matches!(e.source, Source::Imported { event: true, .. })).collect();
    v.sort_by_key(|e| e.date);
    v
}

/// Weeks (Monday first) covering a month, as a grid of dates.
pub fn month_grid(year: i32, month: u32) -> Option<Vec<[NaiveDate; 7]>> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1)? } else { NaiveDate::from_ymd_opt(year, month + 1, 1)? };
    let mut weeks = Vec::new();
    let mut d = start;
    while d < next {
        let mut w = [d; 7];
        for (i, slot) in w.iter_mut().enumerate() {
            *slot = d + Duration::days(i as i64);
        }
        weeks.push(w);
        d += Duration::days(7);
    }
    Some(weeks)
}

pub fn week_start(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

pub fn is_weekend(d: NaiveDate) -> bool {
    matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn maintenance_due_and_status() {
        let mut s = Schedule::defaults();
        s.items.push(MaintenanceItem {
            id: "paste".into(),
            name: "Solder paste expires".into(),
            rule: Rule::Expires { on: d("2026-12-01") },
            last_done: None,
            warn_days: 14,
            notes: String::new(),
        });
        let today = d("2026-11-20");
        s.mark_done("desiccant-bake", d("2026-11-01")).unwrap();
        s.mark_done("printer-lube", d("2026-07-01")).unwrap();
        let due = s.due(today);
        let by = |id: &str| due.iter().find(|x| x.id == id).unwrap();
        assert_eq!(by("desiccant-bake").due, d("2026-12-01"));
        assert_eq!(by("desiccant-bake").status, Status::Ok);
        assert_eq!(by("printer-lube").status, Status::Overdue);
        assert!(by("printer-lube").days_left < 0);
        assert_eq!(by("paste").status, Status::DueSoon);
        assert_eq!(by("lipo-condition").status, Status::DueSoon, "never done is due now");
        assert!(due.windows(2).all(|w| w[0].due <= w[1].due));
        assert!(s.mark_done("paste", today).is_err());
    }

    #[test]
    fn schedule_json_round_trip_and_validation() {
        let s = Schedule::defaults();
        assert_eq!(Schedule::from_json(&s.to_json()).unwrap(), s);
        assert!(Schedule::from_json(r#"{"items":[{"id":"a","name":"x","rule":{"interval":{"days":0}}}]}"#).is_err());
        let dup = r#"{"items":[{"id":"a","name":"x","rule":{"interval":{"days":3}}},{"id":"a","name":"y","rule":{"interval":{"days":3}}}]}"#;
        assert!(Schedule::from_json(dup).is_err());
    }

    #[test]
    fn tasks_become_entries_and_agenda_groups_them() {
        let tasks = mn_markdown::tasks::extract("- [ ] Re-flow #pcb @2026-11-12 !high\n- [x] Order @2026-11-12\n- [ ] undated\n- [ ] later @2027-01-01\n");
        let es = entries_from_tasks(&tasks);
        assert_eq!(es.len(), 3);
        let a = agenda(&es, d("2026-11-10"), 7);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].1[0].title, "Re-flow", "open high-priority first, done last");
        assert!(a[0].1[1].done);
        assert_eq!(overdue(&es, d("2026-11-13")).len(), 1);
    }

    #[test]
    fn month_grid_is_monday_first_and_covers_month() {
        let g = month_grid(2026, 11).unwrap();
        assert_eq!(g[0][0].weekday(), Weekday::Mon);
        assert!(g.iter().flatten().any(|x| *x == d("2026-11-30")));
        assert!(g.iter().flatten().all(|x| x.month() != 1 || x.year() != 2026));
        assert_eq!(month_grid(2026, 12).unwrap().last().unwrap()[6].year(), 2027);
        assert!(month_grid(2026, 13).is_none());
        assert_eq!(week_start(d("2026-11-05")), d("2026-11-02"));
    }
}
