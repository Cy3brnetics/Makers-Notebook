//! Self-hosting roadmap S6: spending caps for agent runs.
//!
//! Per-run and per-day limits in dollars and turns. A run's limits go to
//! the CLI (`--max-turns`, `--max-budget-usd`), which enforces them while
//! the run is going; the runner keeps a per-project ledger of what each
//! finished run reported, refuses to start once the day's total is at a
//! cap, and stops a run whose reported cost has passed its limit.
//!
//! The API-provider chat has its own budget (`mn_ai::budget`): tokens per
//! credential and month, kept in the project. It does not fit runs, which
//! report dollars and turns and whose ledger must not sit where a run can
//! edit it, so this one is separate and small.

use serde::{Deserialize, Serialize};

/// Days of usage kept in the ledger.
pub const KEEP_DAYS: usize = 90;
pub const MAX_TURNS: u32 = 500;
pub const MAX_USD: f64 = 10_000.0;
const DAY_MS: i64 = 86_400_000;

/// The user's limits. `None` is "no limit".
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Caps {
    #[serde(default)]
    pub run_usd: Option<f64>,
    #[serde(default)]
    pub run_turns: Option<u32>,
    #[serde(default)]
    pub day_usd: Option<f64>,
    #[serde(default)]
    pub day_turns: Option<u32>,
}

impl Caps {
    /// Drop values that are not limits (zero, negative, not a number) and
    /// clamp the rest, so a tampered file cannot turn a cap into nonsense.
    pub fn clean(self) -> Self {
        let usd = |v: Option<f64>| v.filter(|x| x.is_finite() && *x > 0.0).map(|x| x.min(MAX_USD));
        let turns = |v: Option<u32>| v.filter(|x| *x > 0).map(|x| x.min(MAX_TURNS));
        Self { run_usd: usd(self.run_usd), run_turns: turns(self.run_turns), day_usd: usd(self.day_usd), day_turns: turns(self.day_turns) }
    }

    pub fn any(&self) -> bool {
        self.run_usd.is_some() || self.run_turns.is_some() || self.day_usd.is_some() || self.day_turns.is_some()
    }
}

/// What one day's runs added up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct DayUsage {
    /// Days since 1970-01-01 in the user's time zone.
    pub day: i64,
    #[serde(default)]
    pub usd: f64,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub runs: u32,
}

/// Per-project usage, newest day last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub days: Vec<DayUsage>,
}

/// The local calendar day of a Unix time, given the zone's offset from UTC.
pub fn day_of(ms: u64, utc_offset_secs: i32) -> i64 {
    (ms as i64 + utc_offset_secs as i64 * 1000).div_euclid(DAY_MS)
}

impl Ledger {
    pub fn usage(&self, day: i64) -> DayUsage {
        self.days.iter().find(|d| d.day == day).copied().unwrap_or(DayUsage { day, ..Default::default() })
    }

    /// Count a finished run. A run without a reported cost still counts its turns.
    pub fn add(&mut self, day: i64, usd: Option<f64>, turns: u32) {
        let usd = usd.filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
        match self.days.iter_mut().find(|d| d.day == day) {
            Some(d) => {
                d.usd += usd;
                d.turns = d.turns.saturating_add(turns);
                d.runs += 1;
            }
            None => self.days.push(DayUsage { day, usd, turns, runs: 1 }),
        }
        self.days.sort_by_key(|d| d.day);
        if self.days.len() > KEEP_DAYS {
            self.days.drain(..self.days.len() - KEEP_DAYS);
        }
    }
}

/// The limits one run starts with: its own caps, cut down to what is left
/// of the day.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RunLimits {
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_usd: Option<f64>,
}

fn money(usd: f64) -> String {
    format!("${usd:.2}")
}

/// May a run start, and with which limits? `Err` is the reason shown to
/// the user when the day's total is already at a cap.
pub fn decide_start(caps: &Caps, today: &DayUsage) -> Result<RunLimits, String> {
    let caps = caps.clean();
    let mut limits = RunLimits { max_turns: caps.run_turns, max_usd: caps.run_usd };
    if let Some(cap) = caps.day_usd {
        let left = cap - today.usd;
        // Less than a cent left is nothing left.
        if left < 0.01 {
            return Err(format!("Today's budget for agent runs in this project is used up ({} of {}). Raise the daily limit under Limits, or continue tomorrow.", money(today.usd), money(cap)));
        }
        limits.max_usd = Some(limits.max_usd.map_or(left, |r| r.min(left)));
    }
    if let Some(cap) = caps.day_turns {
        let left = cap.saturating_sub(today.turns);
        if left == 0 {
            return Err(format!("Today's turn limit for agent runs in this project is used up ({} of {cap}). Raise the daily limit under Limits, or continue tomorrow.", today.turns));
        }
        limits.max_turns = Some(limits.max_turns.map_or(left, |r| r.min(left)));
    }
    Ok(limits)
}

/// Why a run must stop now, when what it has reported is over its limit.
/// The CLI normally stops first; this is the runner's own check.
pub fn exceeded(limits: &RunLimits, cost_usd: Option<f64>) -> Option<String> {
    let (cap, cost) = (limits.max_usd?, cost_usd?);
    (cost > cap).then(|| format!("Stopped: the run cost {} and its limit was {}.", money(cost), money(cap)))
}

/// One line for the UI: what today has used and what is allowed.
pub fn describe(caps: &Caps, today: &DayUsage) -> String {
    let caps = caps.clean();
    let runs = format!("{} {}", today.runs, if today.runs == 1 { "run" } else { "runs" });
    let usd = match caps.day_usd {
        Some(c) => format!("{} of {}", money(today.usd), money(c)),
        None => money(today.usd),
    };
    let turns = match caps.day_turns {
        Some(c) => format!("{} of {c} turns", today.turns),
        None => format!("{} {}", today.turns, if today.turns == 1 { "turn" } else { "turns" }),
    };
    format!("Today: {runs}, {usd}, {turns}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(usd: f64, turns: u32) -> DayUsage {
        DayUsage { day: 1, usd, turns, runs: 2 }
    }

    #[test]
    fn without_caps_a_run_starts_unlimited() {
        assert_eq!(decide_start(&Caps::default(), &day(900.0, 9_000)), Ok(RunLimits::default()));
        assert!(!Caps::default().any());
    }

    #[test]
    fn a_run_gets_its_own_caps_cut_to_what_the_day_has_left() {
        let caps = Caps { run_usd: Some(2.0), run_turns: Some(40), day_usd: Some(5.0), day_turns: Some(100) };
        assert_eq!(decide_start(&caps, &day(0.0, 0)), Ok(RunLimits { max_turns: Some(40), max_usd: Some(2.0) }));
        let l = decide_start(&caps, &day(4.25, 90)).unwrap();
        assert_eq!(l.max_turns, Some(10));
        assert!((l.max_usd.unwrap() - 0.75).abs() < 1e-9);
        // Only daily caps: the run may use all that is left.
        let l = decide_start(&Caps { day_usd: Some(5.0), day_turns: Some(100), ..Default::default() }, &day(1.0, 30)).unwrap();
        assert_eq!((l.max_turns, l.max_usd), (Some(70), Some(4.0)));
    }

    #[test]
    fn a_used_up_day_refuses_the_start_and_says_why() {
        let caps = Caps { day_usd: Some(5.0), day_turns: Some(100), ..Default::default() };
        let e = decide_start(&caps, &day(5.0, 3)).unwrap_err();
        assert!(e.contains("$5.00 of $5.00"), "{e}");
        assert!(decide_start(&caps, &day(7.5, 3)).is_err());
        assert!(decide_start(&caps, &day(4.995, 3)).is_err(), "less than a cent is nothing");
        let e = decide_start(&caps, &day(0.5, 100)).unwrap_err();
        assert!(e.contains("turn limit") && e.contains("100 of 100"), "{e}");
        assert!(decide_start(&caps, &day(4.98, 99)).is_ok());
    }

    #[test]
    fn a_run_over_its_limit_is_stopped_only_when_the_cost_is_known() {
        let l = RunLimits { max_turns: Some(5), max_usd: Some(1.0) };
        assert_eq!(exceeded(&l, None), None);
        assert_eq!(exceeded(&l, Some(1.0)), None);
        assert_eq!(exceeded(&l, Some(1.31)).unwrap(), "Stopped: the run cost $1.31 and its limit was $1.00.");
        assert_eq!(exceeded(&RunLimits::default(), Some(99.0)), None);
    }

    #[test]
    fn nonsense_caps_are_dropped_and_large_ones_clamped() {
        let c = Caps { run_usd: Some(f64::NAN), run_turns: Some(0), day_usd: Some(-3.0), day_turns: Some(9_999) }.clean();
        assert_eq!(c, Caps { run_usd: None, run_turns: None, day_usd: None, day_turns: Some(MAX_TURNS) });
        assert_eq!(Caps { run_usd: Some(1e12), ..Default::default() }.clean().run_usd, Some(MAX_USD));
        // Old settings files have no caps at all.
        assert_eq!(serde_json::from_str::<Caps>("{}").unwrap(), Caps::default());
    }

    #[test]
    fn the_ledger_adds_up_per_local_day_and_forgets_old_days() {
        let mut l = Ledger::default();
        l.add(10, Some(0.25), 4);
        l.add(10, None, 3);
        l.add(10, Some(f64::NAN), 1);
        l.add(11, Some(1.0), 2);
        assert_eq!(l.usage(10), DayUsage { day: 10, usd: 0.25, turns: 8, runs: 3 });
        assert_eq!(l.usage(11).runs, 1);
        assert_eq!(l.usage(12), DayUsage { day: 12, ..Default::default() });
        for d in 20..(20 + KEEP_DAYS as i64 + 5) {
            l.add(d, Some(0.01), 1);
        }
        assert_eq!(l.days.len(), KEEP_DAYS);
        assert_eq!(l.usage(10).runs, 0);
        let back: Ledger = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
    }

    #[test]
    fn days_follow_the_local_clock() {
        // 2026-11-17T23:30:00Z is already the 18th at UTC+1 and still the 17th at UTC-5.
        let ms = 20_774u64 * 86_400_000 + 23 * 3_600_000 + 30 * 60_000;
        assert_eq!(day_of(ms, 0), 20_774);
        assert_eq!(day_of(ms, 3_600), 20_775);
        assert_eq!(day_of(ms, -5 * 3_600), 20_774);
        assert_eq!(day_of(0, -3_600), -1);
    }

    #[test]
    fn the_usage_line_reads_well() {
        assert_eq!(describe(&Caps::default(), &DayUsage { day: 1, usd: 0.0, turns: 1, runs: 1 }), "Today: 1 run, $0.00, 1 turn");
        assert_eq!(describe(&Caps { day_usd: Some(5.0), day_turns: Some(200), ..Default::default() }, &day(1.234, 31)), "Today: 2 runs, $1.23 of $5.00, 31 of 200 turns");
    }
}
