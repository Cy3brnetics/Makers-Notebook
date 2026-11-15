//! Calendar and event triggers (§3.7.4): run a safe action on a schedule or
//! when an event fires. Actions are enabled per target as it ships:
//! compile (Phase 5), project snapshot, commit all VCS routes (Phase 6) and
//! a desktop notification. Flashing, power, heater, motor and relay actions
//! are refused: nothing changes hardware state unattended (prompt.md §2.2).

use chrono::{Datelike, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum When {
    /// Every day at `time` (`HH:MM`, local), optionally only on some weekdays (1 = Monday … 7 = Sunday).
    Daily { time: String, #[serde(default)] weekdays: Vec<u8> },
    /// Every `minutes` (5 or more).
    Interval { minutes: u32 },
    /// When an event-bus topic fires (`on_file_save`, `on_vcs_commit`, …), optionally only for files matching `glob`.
    Event { topic: String, #[serde(default)] glob: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Compile,
    Snapshot,
    CommitAll { message: String },
    Notify { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    pub id: String,
    pub name: String,
    pub when: When,
    pub action: Action,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerFile {
    #[serde(default)]
    pub triggers: Vec<Trigger>,
}

/// Actions that are never allowed in a trigger, whatever the config says.
pub const REFUSED: &[&str] = &["flash", "upload", "power", "heater", "motor", "relay", "scpi_output"];

fn hhmm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

impl Trigger {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("give the trigger a name".into());
        }
        match &self.when {
            When::Daily { time, weekdays } => {
                hhmm(time).ok_or(format!("'{time}' is not HH:MM"))?;
                if weekdays.iter().any(|d| !(1..=7).contains(d)) {
                    return Err("weekdays are 1 (Monday) to 7 (Sunday)".into());
                }
            }
            When::Interval { minutes } if *minutes < 5 => return Err("the shortest interval is 5 minutes".into()),
            When::Event { topic, .. } if !topic.starts_with("on_") => return Err(format!("'{topic}' is not an event topic")),
            _ => {}
        }
        if let Action::CommitAll { message } = &self.action {
            if message.trim().is_empty() {
                return Err("a commit trigger needs a message".into());
            }
        }
        Ok(())
    }

    /// Is a time-based trigger due at `now`, given when it last ran?
    /// Daily triggers fire once per day at or after their time (catching up after sleep);
    /// event triggers are never due by time.
    pub fn due(&self, now: NaiveDateTime, last: Option<NaiveDateTime>) -> bool {
        if !self.enabled {
            return false;
        }
        match &self.when {
            When::Daily { time, weekdays } => {
                let Some((h, m)) = hhmm(time) else { return false };
                let wd = now.weekday().number_from_monday() as u8;
                if !weekdays.is_empty() && !weekdays.contains(&wd) {
                    return false;
                }
                let at = now.date().and_hms_opt(h, m, 0).expect("valid");
                now >= at && last.is_none_or(|l| l < at)
            }
            When::Interval { minutes } => last.is_none_or(|l| (now - l).num_minutes() >= *minutes as i64),
            When::Event { .. } => false,
        }
    }

    /// Does an event match this trigger? `file` is the event's project-relative path, if any.
    pub fn matches_event(&self, topic: &str, file: Option<&str>) -> bool {
        match &self.when {
            When::Event { topic: t, glob } if self.enabled && t == topic => match (glob.as_deref().filter(|g| !g.is_empty()), file) {
                (None, _) => true,
                (Some(g), Some(f)) => glob_match(g, f),
                (Some(_), None) => false,
            },
            _ => false,
        }
    }
}

/// `*` within a path segment, `**` across segments.
pub fn glob_match(glob: &str, path: &str) -> bool {
    fn go(g: &[u8], p: &[u8]) -> bool {
        match g.first() {
            None => p.is_empty(),
            Some(b'*') if g.get(1) == Some(&b'*') => {
                let rest = if g.get(2) == Some(&b'/') { &g[3..] } else { &g[2..] };
                (0..=p.len()).any(|i| go(rest, &p[i..]))
            }
            Some(b'*') => (0..=p.len()).take_while(|&i| i == 0 || p[i - 1] != b'/').any(|i| go(&g[1..], &p[i..])),
            Some(c) => p.first() == Some(c) && go(&g[1..], &p[1..]),
        }
    }
    go(glob.as_bytes(), path.as_bytes())
}

/// Render `{date}` / `{time}` in commit messages and notifications.
pub fn render(text: &str, now: NaiveDateTime) -> String {
    text.replace("{date}", &now.format("%Y-%m-%d").to_string()).replace("{time}", &format!("{:02}:{:02}", now.hour(), now.minute()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    fn t(when: When) -> Trigger {
        Trigger { id: "t".into(), name: "n".into(), when, action: Action::Snapshot, enabled: true }
    }

    #[test]
    fn daily_catches_up_once() {
        let tr = t(When::Daily { time: "02:30".into(), weekdays: vec![] });
        assert!(!tr.due(at(12, 2, 0), None));
        assert!(tr.due(at(12, 2, 30), None));
        assert!(tr.due(at(12, 9, 0), Some(at(11, 2, 30))), "missed while asleep: runs later that day");
        assert!(!tr.due(at(12, 9, 0), Some(at(12, 2, 31))), "already ran today");
        // 2026-11-14 is a Saturday (6).
        let weekdays = t(When::Daily { time: "08:00".into(), weekdays: vec![1, 2, 3, 4, 5] });
        assert!(!weekdays.due(at(14, 9, 0), None));
        assert!(weekdays.due(at(13, 9, 0), None));
    }

    #[test]
    fn interval_events_and_validation() {
        let iv = t(When::Interval { minutes: 30 });
        assert!(iv.due(at(12, 9, 0), None));
        assert!(!iv.due(at(12, 9, 20), Some(at(12, 9, 0))));
        assert!(iv.due(at(12, 9, 30), Some(at(12, 9, 0))));
        let ev = t(When::Event { topic: "on_file_save".into(), glob: Some("firmware/**/*.cpp".into()) });
        assert!(ev.matches_event("on_file_save", Some("firmware/src/main.cpp")));
        assert!(!ev.matches_event("on_file_save", Some("notes/a.md")));
        assert!(!ev.matches_event("on_vcs_commit", Some("firmware/src/main.cpp")));
        assert!(!ev.due(at(12, 9, 0), None));
        assert!(t(When::Interval { minutes: 1 }).validate().is_err());
        assert!(t(When::Daily { time: "25:00".into(), weekdays: vec![] }).validate().is_err());
        assert!(Trigger { action: Action::CommitAll { message: " ".into() }, ..t(When::Interval { minutes: 60 }) }.validate().is_err());
        let off = Trigger { enabled: false, ..iv };
        assert!(!off.due(at(12, 9, 0), None));
        assert!(glob_match("*.md", "plan.md") && !glob_match("*.md", "notes/plan.md") && glob_match("**/*.md", "notes/plan.md"));
        assert_eq!(render("auto snapshot {date} {time}", at(12, 2, 5)), "auto snapshot 2026-11-12 02:05");
    }

    #[test]
    fn refused_actions_do_not_deserialize() {
        assert!(serde_json::from_str::<Action>(r#"{"type":"flash"}"#).is_err());
        assert!(serde_json::from_str::<Action>(r#"{"type":"compile"}"#).is_ok());
    }
}
