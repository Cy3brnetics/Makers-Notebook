//! Minimal iCalendar (RFC 5545) export and import for all-day entries.
//!
//! Export writes one `VTODO` per entry (with `DUE;VALUE=DATE`). Import reads
//! `VEVENT` and `VTODO` components with a date or date-time `DTSTART` / `DUE`
//! / `DTEND`. Times are converted to the viewer's zone: UTC (`Z`), IANA
//! `TZID`s (via chrono-tz) and floating times. Repeating entries are expanded
//! over a bounded window: `RRULE` with FREQ DAILY/WEEKLY/MONTHLY/YEARLY,
//! INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY and BYMONTH, plus `RDATE`,
//! `EXDATE` and moved instances (`RECURRENCE-ID`). Anything else (unknown
//! zones, BYSETPOS, hourly rules, …) is reported as a warning rather than
//! guessed at. Attendees and alarms are ignored.

use crate::{Entry, Source};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use serde::Serialize;
use std::collections::HashMap;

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
        Source::Imported { uid, .. } => return uid.clone(),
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

/// The result of reading an `.ics` file: entries plus anything that could
/// not be read faithfully (shown to the user next to the import).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Imported {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

/// Import with times converted to this computer's time zone. Recurring
/// series are expanded from a year ago to two years ahead.
pub fn import(text: &str) -> Imported {
    let today = chrono::Local::now().date_naive();
    import_in(text, &chrono::Local, today - Duration::days(366), today + Duration::days(2 * 366))
}

/// Import with times converted to `zone`; recurring series are expanded
/// only for occurrences dated `from..=until`.
pub fn import_in<Z: TimeZone>(text: &str, zone: &Z, from: NaiveDate, until: NaiveDate) -> Imported {
    let comps = components(text);
    let mut warnings = Vec::new();
    // Instances moved or cancelled by a RECURRENCE-ID component are left out of the series.
    let mut overridden: HashMap<String, Vec<When>> = HashMap::new();
    for c in &comps {
        if let Some(p) = c.prop("RECURRENCE-ID") {
            if let Some(w) = parse_when(&p.params, &p.value, &mut warnings, &c.label()) {
                overridden.entry(c.uid()).or_default().push(w);
            }
        }
    }
    let mut entries = Vec::new();
    for c in &comps {
        read_component(c, zone, from, until, overridden.get(&c.uid()).map_or(&[][..], |v| v), &mut entries, &mut warnings);
    }
    warnings.dedup();
    if warnings.len() > 50 {
        let more = warnings.len() - 50;
        warnings.truncate(50);
        warnings.push(format!("…and {more} more"));
    }
    Imported { entries, warnings }
}

struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

struct Comp {
    event: bool,
    props: Vec<Prop>,
}

impl Comp {
    fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }
    fn uid(&self) -> String {
        self.prop("UID").map(|p| p.value.clone()).unwrap_or_default()
    }
    fn label(&self) -> String {
        self.prop("SUMMARY").map(|p| format!("'{}'", unescape(&p.value))).unwrap_or_else(|| "an untitled entry".into())
    }
}

fn components(text: &str) -> Vec<Comp> {
    let mut out = Vec::new();
    let mut cur: Option<Comp> = None;
    let mut nested = 0; // VALARM and friends inside an event
    for line in unfold(text) {
        let Some((name_params, value)) = line.split_once(':') else { continue };
        let mut parts = name_params.split(';');
        let name = parts.next().unwrap_or("").to_ascii_uppercase();
        let params = parts.filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_ascii_uppercase(), v.trim_matches('"').to_owned())).collect();
        let is_item = value.eq_ignore_ascii_case("VEVENT") || value.eq_ignore_ascii_case("VTODO");
        match name.as_str() {
            "BEGIN" if is_item && cur.is_none() => cur = Some(Comp { event: value.eq_ignore_ascii_case("VEVENT"), props: Vec::new() }),
            "BEGIN" if cur.is_some() => nested += 1,
            "END" if cur.is_some() && nested > 0 => nested -= 1,
            "END" if is_item => out.extend(cur.take()),
            _ if nested == 0 => {
                if let Some(c) = &mut cur {
                    c.props.push(Prop { name, params, value: value.to_owned() });
                }
            }
            _ => {}
        }
    }
    out
}

/// Where a date-time is anchored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Zone {
    AllDay,
    /// No zone: the same wall time wherever you are.
    Floating,
    Utc,
    Tz(Tz),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct When {
    at: NaiveDateTime,
    zone: Zone,
}

fn lookup_tz(name: &str) -> Option<Tz> {
    if let Ok(tz) = name.parse::<Tz>() {
        return Some(tz);
    }
    // Some writers prefix the IANA name (`/mozilla.org/20050126_1/Europe/Berlin`).
    let segs: Vec<&str> = name.split('/').filter(|s| !s.is_empty()).collect();
    (1..segs.len()).find_map(|i| segs[i..].join("/").parse::<Tz>().ok())
}

fn parse_when(params: &[(String, String)], value: &str, warnings: &mut Vec<String>, label: &str) -> Option<When> {
    let value = value.trim();
    let date = parse_date(value)?;
    let is_date = params.iter().any(|(k, v)| k == "VALUE" && v.eq_ignore_ascii_case("DATE")) || !value.contains('T');
    if is_date {
        return Some(When { at: date.and_hms_opt(0, 0, 0)?, zone: Zone::AllDay });
    }
    let at = NaiveDateTime::parse_from_str(value.get(..15)?, "%Y%m%dT%H%M%S").ok()?;
    if value.ends_with(['Z', 'z']) {
        return Some(When { at, zone: Zone::Utc });
    }
    let zone = match params.iter().find(|(k, _)| k == "TZID") {
        None => Zone::Floating,
        Some((_, name)) => match lookup_tz(name) {
            Some(tz) => Zone::Tz(tz),
            None => {
                warnings.push(format!("Unknown time zone '{name}' on {label}: its times were read as local time."));
                Zone::Floating
            }
        },
    };
    Some(When { at, zone })
}

/// The calendar day an instant falls on in `target`.
fn day_in<Z: TimeZone>(w: When, target: &Z) -> NaiveDate {
    match w.zone {
        Zone::AllDay | Zone::Floating => w.at.date(),
        Zone::Utc => target.from_utc_datetime(&w.at).date_naive(),
        Zone::Tz(tz) => utc_of(w.at, tz).map_or(w.at.date(), |u| target.from_utc_datetime(&u).date_naive()),
    }
}

/// UTC for a wall time in `tz`; a time skipped by a DST jump moves forward an hour.
fn utc_of(at: NaiveDateTime, tz: Tz) -> Option<NaiveDateTime> {
    tz.from_local_datetime(&at).earliest().or_else(|| tz.from_local_datetime(&(at + Duration::hours(1))).earliest()).map(|d| d.naive_utc())
}

fn instant(w: When) -> NaiveDateTime {
    match w.zone {
        Zone::Tz(tz) => utc_of(w.at, tz).unwrap_or(w.at),
        _ => w.at,
    }
}

/// A value converted to the wall clock of `zone` (for UNTIL / EXDATE given in UTC).
fn wall_in(w: When, zone: Zone) -> NaiveDateTime {
    match (w.zone, zone) {
        (Zone::Utc, Zone::Tz(tz)) => Utc.from_utc_datetime(&w.at).with_timezone(&tz).naive_local(),
        (Zone::Tz(from), Zone::Tz(to)) if from != to => utc_of(w.at, from).map_or(w.at, |u| Utc.from_utc_datetime(&u).with_timezone(&to).naive_local()),
        (Zone::Tz(from), Zone::Utc) => utc_of(w.at, from).unwrap_or(w.at),
        _ => w.at,
    }
}

fn read_component<Z: TimeZone>(c: &Comp, zone: &Z, from: NaiveDate, until: NaiveDate, overridden: &[When], out: &mut Vec<Entry>, warnings: &mut Vec<String>) {
    let label = c.label();
    let Some(title) = c.prop("SUMMARY").map(|p| unescape(&p.value)) else { return };
    let when = |name: &str, warnings: &mut Vec<String>| c.prop(name).and_then(|p| parse_when(&p.params, &p.value, warnings, &label));
    let start = when("DTSTART", warnings);
    let due = when("DUE", warnings);
    // DTEND is exclusive: an all-day event ending on the 12th covers up to the 11th.
    let end = due.or_else(|| {
        when("DTEND", warnings).map(|mut e| {
            e.at -= if e.zone == Zone::AllDay { Duration::days(1) } else { Duration::seconds(1) };
            e
        })
    });
    let Some(anchor) = start.or(due) else { return };
    let end = end.filter(|e| instant(*e) >= instant(anchor));
    let span = end.map(|e| instant(e) - instant(anchor));
    let done = c.prop("STATUS").is_some_and(|p| p.value.eq_ignore_ascii_case("COMPLETED"));
    let priority = c.prop("PRIORITY").and_then(|p| p.value.trim().parse::<u8>().ok()).filter(|p| *p > 0).map(|p| match p {
        1..=3 => 1,
        4..=6 => 2,
        _ => 3,
    });
    let uid = c.uid();
    let make = |occ: When, uid: String| {
        let first = day_in(occ, zone);
        let last = span.map_or(first, |d| day_in(When { at: occ.at + d, zone: occ.zone }, zone)).max(first);
        Entry { date: last, start: (start.is_some() && last > first).then_some(first), title: title.clone(), done, priority, source: Source::Imported { uid, event: c.event } }
    };
    let rule = c.prop("RRULE");
    let rdates: Vec<When> = c.props.iter().filter(|p| p.name == "RDATE").flat_map(|p| p.value.split(',').filter_map(|v| parse_when(&p.params, v, warnings, &label)).collect::<Vec<_>>()).collect();
    if rule.is_none() && rdates.is_empty() {
        let is_override = c.prop("RECURRENCE-ID").is_some();
        out.push(make(anchor, if is_override { format!("{uid}#{}", anchor.at.format("%Y%m%d")) } else { uid }));
        return;
    }
    let mut times = vec![anchor.at];
    if let Some(r) = rule {
        match RRule::parse(&r.value, anchor) {
            Ok(rr) => times = rr.expand(anchor.at, until + Duration::days(2)),
            Err(why) => warnings.push(format!("{label} repeats with a rule that isn't supported ({why}); only its first date was imported.")),
        }
    }
    times.extend(rdates.iter().map(|w| wall_in(*w, anchor.zone)));
    let exdates: Vec<When> = c.props.iter().filter(|p| p.name == "EXDATE").flat_map(|p| p.value.split(',').filter_map(|v| parse_when(&p.params, v, warnings, &label)).collect::<Vec<_>>()).chain(overridden.iter().copied()).collect();
    times.retain(|t| !exdates.iter().any(|x| if x.zone == Zone::AllDay { x.at.date() == t.date() } else { wall_in(*x, anchor.zone) == *t }));
    times.sort();
    times.dedup();
    for t in times {
        let e = make(When { at: t, zone: anchor.zone }, format!("{uid}#{}", t.format("%Y%m%d")));
        if e.date >= from && e.start.unwrap_or(e.date) <= until {
            out.push(e);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// The common subset of RFC 5545 §3.3.10 recurrence rules.
#[derive(Debug)]
struct RRule {
    freq: Freq,
    interval: u32,
    count: Option<u32>,
    until: Option<NaiveDateTime>,
    /// (ordinal, weekday); ordinal 0 means every such weekday.
    byday: Vec<(i32, Weekday)>,
    bymonthday: Vec<i32>,
    bymonth: Vec<u32>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

impl RRule {
    fn parse(value: &str, anchor: When) -> Result<RRule, String> {
        let mut r = RRule { freq: Freq::Daily, interval: 1, count: None, until: None, byday: Vec::new(), bymonthday: Vec::new(), bymonth: Vec::new() };
        let mut freq = None;
        let mut wkst_not_monday = false;
        for part in value.split(';').filter(|p| !p.is_empty()) {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("'{part}'"))?;
            let (k, v) = (k.to_ascii_uppercase(), v.to_ascii_uppercase());
            let bad = || format!("{k}={v}");
            match k.as_str() {
                "FREQ" => {
                    freq = Some(match v.as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return Err(bad()),
                    })
                }
                "INTERVAL" => r.interval = v.parse().ok().filter(|n| *n > 0).ok_or_else(bad)?,
                "COUNT" => r.count = Some(v.parse().map_err(|_| bad())?),
                "UNTIL" => {
                    let w = parse_when(&[], &v, &mut Vec::new(), "").ok_or_else(bad)?;
                    // A date-only UNTIL includes that whole day.
                    r.until = Some(if w.zone == Zone::AllDay { w.at + Duration::seconds(86_399) } else { wall_in(w, anchor.zone) });
                }
                "BYDAY" => {
                    for d in v.split(',') {
                        let wd = weekday(d.get(d.len().saturating_sub(2)..).unwrap_or("")).ok_or_else(bad)?;
                        let n = &d[..d.len() - 2];
                        let n: i32 = if n.is_empty() { 0 } else { n.trim_start_matches('+').parse().map_err(|_| bad())? };
                        if n.abs() > 53 {
                            return Err(bad());
                        }
                        r.byday.push((n, wd));
                    }
                }
                "BYMONTHDAY" => {
                    for d in v.split(',') {
                        r.bymonthday.push(d.trim_start_matches('+').parse().ok().filter(|n: &i32| *n != 0 && n.abs() <= 31).ok_or_else(bad)?);
                    }
                }
                "BYMONTH" => {
                    for m in v.split(',') {
                        r.bymonth.push(m.parse().ok().filter(|m| (1..=12).contains(m)).ok_or_else(bad)?);
                    }
                }
                "WKST" => wkst_not_monday = v != "MO",
                _ => return Err(bad()),
            }
        }
        r.freq = freq.ok_or("no FREQ")?;
        let ordinals = r.byday.iter().any(|(n, _)| *n != 0);
        if ordinals && !matches!(r.freq, Freq::Monthly | Freq::Yearly) {
            return Err("numbered BYDAY outside MONTHLY/YEARLY".into());
        }
        if r.freq == Freq::Yearly && !r.byday.is_empty() && r.bymonth.is_empty() {
            return Err("YEARLY BYDAY without BYMONTH".into());
        }
        if wkst_not_monday && r.freq == Freq::Weekly && r.interval > 1 && r.byday.len() > 1 {
            return Err("WKST other than MO".into());
        }
        Ok(r)
    }

    /// Occurrence wall times from `start` (always the first), stopping at
    /// COUNT, UNTIL or once past `limit`.
    fn expand(&self, start: NaiveDateTime, limit: NaiveDate) -> Vec<NaiveDateTime> {
        let mut out = vec![start];
        let time = start.time();
        let sd = start.date();
        let step = self.interval as i64;
        for k in 0..100_000i64 {
            let (base, days): (NaiveDate, Vec<NaiveDate>) = match self.freq {
                Freq::Daily => {
                    let Some(d) = sd.checked_add_signed(Duration::days(k * step)) else { break };
                    (d, vec![d])
                }
                Freq::Weekly => {
                    let week = sd - Duration::days(sd.weekday().num_days_from_monday() as i64);
                    let Some(ws) = week.checked_add_signed(Duration::weeks(k * step)) else { break };
                    let mut wds: Vec<Weekday> = if self.byday.is_empty() { vec![sd.weekday()] } else { self.byday.iter().map(|(_, w)| *w).collect() };
                    wds.sort_by_key(|w| w.num_days_from_monday());
                    (ws, wds.iter().map(|w| ws + Duration::days(w.num_days_from_monday() as i64)).collect())
                }
                Freq::Monthly => {
                    let Some((y, m)) = add_months(sd.year(), sd.month(), k * step) else { break };
                    let Some(first) = NaiveDate::from_ymd_opt(y, m, 1) else { break };
                    (first, self.days_in(y, m, sd.day()))
                }
                Freq::Yearly => {
                    let Some(y) = i32::try_from(sd.year() as i64 + k * step).ok() else { break };
                    let Some(first) = NaiveDate::from_ymd_opt(y, 1, 1) else { break };
                    let months: Vec<u32> = if !self.bymonth.is_empty() {
                        self.bymonth.clone()
                    } else if !self.bymonthday.is_empty() {
                        (1..=12).collect()
                    } else {
                        vec![sd.month()]
                    };
                    (first, months.iter().flat_map(|m| self.days_in(y, *m, sd.day())).collect())
                }
            };
            if base > limit {
                break;
            }
            let mut days = days;
            days.sort();
            for d in days {
                if !self.bymonth.is_empty() && !self.bymonth.contains(&d.month()) {
                    continue;
                }
                if self.freq == Freq::Daily && (!self.byday.is_empty() && !self.byday.iter().any(|(_, w)| *w == d.weekday()) || !self.bymonthday.is_empty() && !self.bymonthday.iter().any(|n| month_day(d.year(), d.month(), *n) == Some(d))) {
                    continue;
                }
                let t = d.and_time(time);
                if t <= start {
                    continue;
                }
                if self.until.is_some_and(|u| t > u) || d > limit {
                    return out;
                }
                if self.count.is_some_and(|c| out.len() as u64 >= c as u64) {
                    return out;
                }
                out.push(t);
            }
            if self.count.is_some_and(|c| out.len() as u64 >= c as u64) {
                break;
            }
        }
        if let Some(c) = self.count {
            out.truncate(c.max(1) as usize);
        }
        out
    }

    /// The matching days of one month (MONTHLY, or a month of a YEARLY rule).
    fn days_in(&self, y: i32, m: u32, default_day: u32) -> Vec<NaiveDate> {
        let by_md: Vec<NaiveDate> = self.bymonthday.iter().filter_map(|n| month_day(y, m, *n)).collect();
        let by_wd: Vec<NaiveDate> = self.byday.iter().flat_map(|(n, w)| nth_weekdays(y, m, *n, *w)).collect();
        match (self.bymonthday.is_empty(), self.byday.is_empty()) {
            (true, true) => NaiveDate::from_ymd_opt(y, m, default_day).into_iter().collect(),
            (false, true) => by_md,
            (true, false) => by_wd,
            (false, false) => by_md.into_iter().filter(|d| by_wd.contains(d)).collect(),
        }
    }
}

fn add_months(y: i32, m: u32, k: i64) -> Option<(i32, u32)> {
    let total = (y as i64).checked_mul(12)? + (m as i64 - 1) + k;
    Some((i32::try_from(total.div_euclid(12)).ok()?, (total.rem_euclid(12) + 1) as u32))
}

fn days_of_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).map_or(28, |d| d.day())
}

/// Day `n` of a month; negative counts from the end (-1 is the last day).
fn month_day(y: i32, m: u32, n: i32) -> Option<NaiveDate> {
    let len = days_of_month(y, m) as i32;
    let d = if n < 0 { len + n + 1 } else { n };
    (1..=len).contains(&d).then(|| NaiveDate::from_ymd_opt(y, m, d as u32)).flatten()
}

/// Every `w` in the month, or only the nth (negative from the end).
fn nth_weekdays(y: i32, m: u32, n: i32, w: Weekday) -> Vec<NaiveDate> {
    let all: Vec<NaiveDate> = (1..=days_of_month(y, m)).filter_map(|d| NaiveDate::from_ymd_opt(y, m, d)).filter(|d| d.weekday() == w).collect();
    match n {
        0 => all,
        n if n > 0 => all.get(n as usize - 1).copied().into_iter().collect(),
        n => all.len().checked_sub(n.unsigned_abs() as usize).and_then(|i| all.get(i).copied()).into_iter().collect(),
    }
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
        let back = import(&text).entries;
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
        assert_eq!(import(&text).entries[0].title, long);
    }

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn cal(body: &str) -> String {
        format!("BEGIN:VCALENDAR\r\n{}END:VCALENDAR\r\n", body.split('\n').filter(|l| !l.is_empty()).map(|l| format!("{l}\r\n")).collect::<String>())
    }

    /// Import in UTC over 2026-2027, returning dates.
    fn dates(body: &str) -> (Vec<NaiveDate>, Vec<String>) {
        let r = import_in(&cal(body), &Utc, d(2026, 1, 1), d(2027, 12, 31));
        (r.entries.iter().map(|e| e.date).collect(), r.warnings)
    }

    #[test]
    fn imports_events_from_other_tools() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:abc\r\nSUMMARY:Maker faire\r\nDTSTART;VALUE=DATE:20270314\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nSUMMARY:no date\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let es = import(ics).entries;
        assert_eq!(es.len(), 1, "undated entries are dropped");
        assert_eq!(es[0].date, d(2027, 3, 14));
        assert_eq!(es[0].source, Source::Imported { uid: "abc".into(), event: true });
    }

    #[test]
    fn daily_rule_expands_with_count_and_exdate() {
        let (ds, w) = dates("BEGIN:VEVENT\nUID:s\nSUMMARY:Standup\nDTSTART:20261110T090000Z\nRRULE:FREQ=DAILY;COUNT=4\nEXDATE:20261111T090000Z\nEND:VEVENT\n");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(ds, vec![d(2026, 11, 10), d(2026, 11, 12), d(2026, 11, 13)]);
    }

    #[test]
    fn open_ended_rule_is_bounded_by_the_window() {
        let r = import_in(&cal("BEGIN:VEVENT\nUID:s\nSUMMARY:Water plants\nDTSTART;VALUE=DATE:20200101\nRRULE:FREQ=DAILY;INTERVAL=2\nEND:VEVENT\n"), &Utc, d(2026, 11, 1), d(2026, 11, 10));
        let ds: Vec<_> = r.entries.iter().map(|e| e.date).collect();
        assert_eq!(ds.first(), Some(&d(2026, 11, 1)));
        assert_eq!(ds.len(), 5);
        assert!(ds.windows(2).all(|p| p[1] - p[0] == Duration::days(2)));
        assert_eq!(r.entries[0].source, Source::Imported { uid: "s#20261101".into(), event: true });
    }

    #[test]
    fn weekly_byday_interval_and_until() {
        // Every other week on Mon and Thu from Mon 2 Nov 2026, until 19 Nov.
        let (ds, _) = dates("BEGIN:VEVENT\nUID:w\nSUMMARY:Club\nDTSTART;VALUE=DATE:20261102\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH;UNTIL=20261119\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 11, 2), d(2026, 11, 5), d(2026, 11, 16), d(2026, 11, 19)]);
    }

    #[test]
    fn monthly_and_yearly_rules() {
        let (ds, _) = dates("BEGIN:VEVENT\nUID:m\nSUMMARY:Rent\nDTSTART;VALUE=DATE:20260131\nRRULE:FREQ=MONTHLY;COUNT=3\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 1, 31), d(2026, 3, 31), d(2026, 5, 31)], "months without a 31st are skipped");
        let (ds, _) = dates("BEGIN:VEVENT\nUID:m\nSUMMARY:Meetup\nDTSTART;VALUE=DATE:20261127\nRRULE:FREQ=MONTHLY;BYDAY=-1FR;COUNT=3\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 11, 27), d(2026, 12, 25), d(2027, 1, 29)]);
        let (ds, _) = dates("BEGIN:VEVENT\nUID:m\nSUMMARY:Backup\nDTSTART;VALUE=DATE:20260101\nRRULE:FREQ=MONTHLY;BYMONTHDAY=1,-1;COUNT=3\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 1, 1), d(2026, 1, 31), d(2026, 2, 1)]);
        let (ds, _) = dates("BEGIN:VEVENT\nUID:y\nSUMMARY:Hamfest\nDTSTART;VALUE=DATE:20260502\nRRULE:FREQ=YEARLY;BYMONTH=5;BYDAY=1SA\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 5, 2), d(2027, 5, 1)]);
    }

    #[test]
    fn tzid_is_converted_to_the_viewers_zone() {
        let body = "BEGIN:VEVENT\nUID:t\nSUMMARY:Call\nDTSTART;TZID=America/Los_Angeles:20261110T200000\nEND:VEVENT\n";
        // 20:00 in Los Angeles is 04:00 the next day in UTC and in Berlin.
        assert_eq!(dates(body).0, vec![d(2026, 11, 11)]);
        let berlin: Tz = "Europe/Berlin".parse().unwrap();
        assert_eq!(import_in(&cal(body), &berlin, d(2026, 1, 1), d(2027, 1, 1)).entries[0].date, d(2026, 11, 11));
        let la: Tz = "America/Los_Angeles".parse().unwrap();
        assert_eq!(import_in(&cal(body), &la, d(2026, 1, 1), d(2027, 1, 1)).entries[0].date, d(2026, 11, 10));
        // Prefixed names and UTC times work too.
        let (ds, w) = dates("BEGIN:VEVENT\nUID:t\nSUMMARY:Call\nDTSTART;TZID=\"/mozilla.org/20050126_1/Asia/Tokyo\":20261110T050000\nEND:VEVENT\n");
        assert_eq!((ds, w.len()), (vec![d(2026, 11, 9)], 0));
    }

    #[test]
    fn unknown_zone_and_unsupported_rule_are_reported() {
        let (ds, w) = dates("BEGIN:VEVENT\nUID:u\nSUMMARY:Sync\nDTSTART;TZID=Mars Standard Time:20261110T090000\nRRULE:FREQ=HOURLY;COUNT=3\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 11, 10)]);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("Mars Standard Time") && w[0].contains("'Sync'"));
        assert!(w[1].contains("FREQ=HOURLY") && w[1].contains("first date"));
        let (_, w) = dates("BEGIN:VEVENT\nUID:u\nSUMMARY:X\nDTSTART;VALUE=DATE:20261110\nRRULE:FREQ=MONTHLY;BYSETPOS=-1;BYDAY=MO,TU\nEND:VEVENT\n");
        assert!(w[0].contains("BYSETPOS"));
    }

    #[test]
    fn moved_instance_replaces_its_occurrence_and_dtend_gives_a_span() {
        let (ds, _) = dates("BEGIN:VEVENT\nUID:r\nSUMMARY:Class\nDTSTART;VALUE=DATE:20261102\nDTEND;VALUE=DATE:20261104\nRRULE:FREQ=WEEKLY;COUNT=3\nEND:VEVENT\nBEGIN:VEVENT\nUID:r\nRECURRENCE-ID;VALUE=DATE:20261109\nSUMMARY:Class (moved)\nDTSTART;VALUE=DATE:20261111\nEND:VEVENT\n");
        assert_eq!(ds, vec![d(2026, 11, 3), d(2026, 11, 17), d(2026, 11, 11)]);
        let r = import_in(&cal("BEGIN:VEVENT\nUID:r\nSUMMARY:Trip\nDTSTART;VALUE=DATE:20261102\nDTEND;VALUE=DATE:20261105\nEND:VEVENT\n"), &Utc, d(2026, 1, 1), d(2027, 1, 1));
        assert_eq!((r.entries[0].start, r.entries[0].date), (Some(d(2026, 11, 2)), d(2026, 11, 4)));
    }

    #[test]
    fn hostile_rules_stay_bounded() {
        let (ds, w) = dates("BEGIN:VEVENT\nUID:h\nSUMMARY:X\nDTSTART;VALUE=DATE:20261102\nRRULE:FREQ=DAILY;INTERVAL=0\nEND:VEVENT\n");
        assert_eq!((ds.len(), w.len()), (1, 1));
        let (ds, _) = dates("BEGIN:VEVENT\nUID:h\nSUMMARY:X\nDTSTART;VALUE=DATE:20261102\nRRULE:FREQ=YEARLY;INTERVAL=4294967295;COUNT=4294967295\nEND:VEVENT\n");
        assert_eq!(ds.len(), 1);
        let (ds, _) = dates("BEGIN:VEVENT\nUID:h\nSUMMARY:X\nDTSTART;VALUE=DATE:20261102\nRRULE:FREQ=MONTHLY;BYMONTHDAY=31;BYMONTH=2\nEND:VEVENT\n");
        assert_eq!(ds.len(), 1, "a rule that never matches ends without hanging");
    }

    #[test]
    fn imported_events_are_never_overdue_but_todos_are() {
        let r = import_in(&cal("BEGIN:VEVENT\nUID:e\nSUMMARY:Meet\nDTSTART;VALUE=DATE:20260102\nEND:VEVENT\nBEGIN:VTODO\nUID:t\nSUMMARY:Order\nDUE;VALUE=DATE:20260102\nEND:VTODO\n"), &Utc, d(2026, 1, 1), d(2027, 1, 1));
        let late = crate::overdue(&r.entries, d(2026, 6, 1));
        assert_eq!(late.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["Order"]);
    }
}
