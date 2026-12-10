//! Cron schedules in local time: `minute hour day-of-month month weekday`,
//! with `*`, `a-b`, `a,b`, `*/n`, `a-b/n`, month and weekday names, and the
//! shortcuts `@hourly`, `@daily` (`@midnight`), `@weekly`, `@monthly`,
//! `@yearly` (`@annually`). When both day-of-month and weekday are
//! restricted, either may match (the classic cron rule).
//!
//! Times are `chrono::NaiveDateTime` in the user's local time; the caller
//! converts. A time that does not exist locally (a DST jump) fires at the
//! first tick after it.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    minutes: u64,
    hours: u32,
    dom: u32,
    months: u16,
    dow: u8,
    dom_star: bool,
    dow_star: bool,
    pub text: String,
}

const MONTHS: &[&str] = &["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: &[&str] = &["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn value(s: &str, what: &str, lo: u32, hi: u32, names: &[&str], name_base: u32) -> Result<u32, String> {
    let l = s.to_ascii_lowercase();
    if let Some(i) = names.iter().position(|n| *n == l) {
        return Ok(i as u32 + name_base);
    }
    let v: u32 = s.parse().map_err(|_| {
        if names.is_empty() {
            format!("{what} '{s}' is not a number")
        } else {
            format!("{what} '{s}' is not a number or a name ({})", names.join(", "))
        }
    })?;
    if v < lo || v > hi {
        return Err(format!("{what} {v} is out of range ({lo}-{hi})"));
    }
    Ok(v)
}

fn field(s: &str, what: &str, lo: u32, hi: u32, names: &[&str], name_base: u32) -> Result<u64, String> {
    let mut bits = 0u64;
    for part in s.split(',') {
        if part.is_empty() {
            return Err(format!("{what}: empty list item"));
        }
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => {
                let n: u32 = st.parse().map_err(|_| format!("{what}: step '{st}' is not a number"))?;
                if n == 0 {
                    return Err(format!("{what}: step must be at least 1"));
                }
                (r, n)
            }
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((x, y)) = range.split_once('-') {
            let (a, b) = (value(x, what, lo, hi, names, name_base)?, value(y, what, lo, hi, names, name_base)?);
            if a > b {
                return Err(format!("{what}: range {a}-{b} goes backwards"));
            }
            (a, b)
        } else {
            let a = value(range, what, lo, hi, names, name_base)?;
            (a, if step > 1 { hi } else { a })
        };
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok(bits)
}

impl Schedule {
    pub fn parse(s: &str) -> Result<Schedule, String> {
        let text = s.trim();
        let expanded = match text.to_ascii_lowercase().as_str() {
            "@yearly" | "@annually" => "0 0 1 1 *".to_string(),
            "@monthly" => "0 0 1 * *".to_string(),
            "@weekly" => "0 0 * * 0".to_string(),
            "@daily" | "@midnight" => "0 0 * * *".to_string(),
            "@hourly" => "0 * * * *".to_string(),
            t if t.starts_with('@') => return Err(format!("unknown schedule '{text}': use @hourly, @daily, @weekly, @monthly, @yearly or five fields")),
            _ => text.to_string(),
        };
        let f: Vec<&str> = expanded.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!("a schedule has five fields (minute hour day month weekday), got {}: '{text}'", f.len()));
        }
        let mut dow = field(f[4], "weekday", 0, 7, DAYS, 0)? as u8;
        if dow & 0x80 != 0 {
            dow = (dow & 0x7f) | 1; // 7 is Sunday too
        }
        Ok(Schedule {
            minutes: field(f[0], "minute", 0, 59, &[], 0)?,
            hours: field(f[1], "hour", 0, 23, &[], 0)? as u32,
            dom: field(f[2], "day", 1, 31, &[], 0)? as u32,
            months: field(f[3], "month", 1, 12, MONTHS, 1)? as u16,
            dow,
            dom_star: f[2].starts_with('*'),
            dow_star: f[4].starts_with('*'),
            text: text.to_string(),
        })
    }

    fn day_ok(&self, d: NaiveDate) -> bool {
        let dom = self.dom & (1 << d.day()) != 0;
        let dow = self.dow & (1 << d.weekday().num_days_from_sunday()) != 0;
        match (self.dom_star, self.dow_star) {
            (false, false) => dom || dow,
            _ => dom && dow,
        }
    }

    pub fn matches(&self, t: NaiveDateTime) -> bool {
        self.months & (1 << t.month()) != 0 && self.day_ok(t.date()) && self.hours & (1 << t.hour()) != 0 && self.minutes & (1 << t.minute()) != 0
    }

    /// The first matching minute strictly after `t` (within 5 years).
    pub fn next_after(&self, t: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut c = t.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        let end = t + Duration::days(5 * 366);
        while c <= end {
            if self.months & (1 << c.month()) == 0 {
                let (y, m) = if c.month() == 12 { (c.year() + 1, 1) } else { (c.year(), c.month() + 1) };
                c = NaiveDate::from_ymd_opt(y, m, 1)?.and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.day_ok(c.date()) {
                c = (c.date() + Duration::days(1)).and_hms_opt(0, 0, 0)?;
                continue;
            }
            if self.hours & (1 << c.hour()) == 0 {
                c = c.with_minute(0)? + Duration::hours(1);
                continue;
            }
            if self.minutes & (1 << c.minute()) == 0 {
                c += Duration::minutes(1);
                continue;
            }
            return Some(c);
        }
        None
    }

    /// The latest matching minute in `(from, to]`, if any.
    pub fn latest_in(&self, from: NaiveDateTime, to: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut last = None;
        let mut cur = from;
        for _ in 0..200_000 {
            match self.next_after(cur) {
                Some(n) if n <= to => {
                    last = Some(n);
                    cur = n;
                }
                _ => break,
            }
        }
        last
    }
}
