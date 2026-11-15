//! Hard token / dollar caps (`.maker/ai_budget.json`) and the usage ledger
//! (`.maker/ai/usage.jsonl`). Checked before dispatch, updated from usage events.
//! There is no autonomous/unattended mode here: every request is user-initiated.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::clock::{day_start_ms, month_start_ms, Clock};
use crate::types::AiError;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BudgetLimits {
    #[serde(default)]
    pub daily_tokens: Option<u64>,
    #[serde(default)]
    pub monthly_tokens: Option<u64>,
    #[serde(default)]
    pub daily_usd: Option<f64>,
    #[serde(default)]
    pub monthly_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub ts_ms: u64,
    pub credential: String,
    pub provider: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    pub tokens: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BudgetStatus {
    pub day: Totals,
    pub month: Totals,
    pub limits: BudgetLimits,
    /// True once any cap is >= 90% used: agents should switch to wrap-up/synthesis.
    pub wrap_up: bool,
}

/// Check `totals` (+ `extra_tokens` about to be spent) against `limits`.
pub(crate) fn check_limits(
    limits: &BudgetLimits,
    day: &Totals,
    month: &Totals,
    extra_tokens: u64,
) -> Result<(), String> {
    let tok = |name: &str, used: u64, cap: Option<u64>| match cap {
        Some(c) if used >= c || used + extra_tokens > c => {
            Err(format!("{name} token cap reached ({used}/{c})"))
        }
        _ => Ok(()),
    };
    let usd = |name: &str, used: f64, cap: Option<f64>| match cap {
        Some(c) if used >= c => Err(format!("{name} USD cap reached (${used:.4}/${c:.2})")),
        _ => Ok(()),
    };
    tok("daily", day.tokens, limits.daily_tokens)?;
    tok("monthly", month.tokens, limits.monthly_tokens)?;
    usd("daily", day.usd, limits.daily_usd)?;
    usd("monthly", month.usd, limits.monthly_usd)
}

pub struct Budget {
    limits: Mutex<BudgetLimits>,
    ledger_path: Option<PathBuf>,
    /// Entries from the start of the current month onward.
    entries: Mutex<Vec<LedgerEntry>>,
    clock: Arc<dyn Clock>,
}

impl Budget {
    /// Open `<project>/.maker/ai_budget.json` and `<project>/.maker/ai/usage.jsonl`.
    /// Missing files mean "no limits" / empty ledger.
    pub fn open(project_root: &Path, clock: Arc<dyn Clock>) -> Result<Self, AiError> {
        let maker = project_root.join(".maker");
        let limits = match std::fs::read_to_string(maker.join("ai_budget.json")) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| AiError::Config(format!("ai_budget.json: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BudgetLimits::default(),
            Err(e) => return Err(AiError::Config(e.to_string())),
        };
        let ledger_path = maker.join("ai").join("usage.jsonl");
        let month_start = month_start_ms(clock.now_ms());
        let mut entries = Vec::new();
        if let Ok(s) = std::fs::read_to_string(&ledger_path) {
            for line in s.lines() {
                // Skip torn/corrupt lines rather than blocking all AI use.
                if let Ok(e) = serde_json::from_str::<LedgerEntry>(line) {
                    if e.ts_ms >= month_start {
                        entries.push(e);
                    }
                }
            }
        }
        Ok(Self {
            limits: Mutex::new(limits),
            ledger_path: Some(ledger_path),
            entries: Mutex::new(entries),
            clock,
        })
    }

    pub fn in_memory(limits: BudgetLimits, clock: Arc<dyn Clock>) -> Self {
        Self { limits: Mutex::new(limits), ledger_path: None, entries: Mutex::new(Vec::new()), clock }
    }

    pub fn limits(&self) -> BudgetLimits {
        self.limits.lock().unwrap().clone()
    }

    pub fn set_limits(&self, l: BudgetLimits) {
        *self.limits.lock().unwrap() = l;
    }

    /// Totals for day and month, optionally restricted to one credential.
    pub fn totals(&self, credential: Option<&str>) -> (Totals, Totals) {
        let now = self.clock.now_ms();
        let (d0, m0) = (day_start_ms(now), month_start_ms(now));
        let (mut day, mut month) = (Totals::default(), Totals::default());
        for e in self.entries.lock().unwrap().iter() {
            if credential.is_some_and(|c| c != e.credential) {
                continue;
            }
            let t = e.input_tokens + e.output_tokens;
            if e.ts_ms >= m0 {
                month.tokens += t;
                month.usd += e.usd;
            }
            if e.ts_ms >= d0 {
                day.tokens += t;
                day.usd += e.usd;
            }
        }
        (day, month)
    }

    /// Refuse (before dispatch) if the project caps are reached or would be crossed
    /// by `est_tokens`.
    pub fn check(&self, est_tokens: u64) -> Result<(), AiError> {
        let (day, month) = self.totals(None);
        check_limits(&self.limits(), &day, &month, est_tokens).map_err(AiError::BudgetExceeded)
    }

    /// Check a per-credential ceiling set (from pool config).
    pub fn check_credential(&self, credential: &str, limits: &BudgetLimits, est_tokens: u64) -> Result<(), String> {
        let (day, month) = self.totals(Some(credential));
        check_limits(limits, &day, &month, est_tokens)
    }

    pub fn status(&self) -> BudgetStatus {
        let (day, month) = self.totals(None);
        let l = self.limits();
        let frac = |used: f64, cap: Option<f64>| cap.is_some_and(|c| c > 0.0 && used / c >= 0.9);
        let wrap_up = frac(day.tokens as f64, l.daily_tokens.map(|x| x as f64))
            || frac(month.tokens as f64, l.monthly_tokens.map(|x| x as f64))
            || frac(day.usd, l.daily_usd)
            || frac(month.usd, l.monthly_usd);
        BudgetStatus { day, month, limits: l, wrap_up }
    }

    /// Record usage in memory and append to the JSONL ledger.
    pub fn record(&self, mut e: LedgerEntry) {
        e.ts_ms = self.clock.now_ms();
        if let Some(p) = &self.ledger_path {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                if let Ok(line) = serde_json::to_string(&e) {
                    let _ = writeln!(f, "{line}");
                }
            }
        }
        self.entries.lock().unwrap().push(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    fn entry(tokens: u64, usd: f64) -> LedgerEntry {
        LedgerEntry {
            ts_ms: 0,
            credential: "c".into(),
            provider: "p".into(),
            model: "m".into(),
            input_tokens: tokens,
            output_tokens: 0,
            usd,
        }
    }

    #[test]
    fn caps_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".maker")).unwrap();
        std::fs::write(
            dir.path().join(".maker/ai_budget.json"),
            r#"{"daily_tokens":1000,"monthly_usd":1.0}"#,
        )
        .unwrap();
        let clock = Arc::new(ManualClock::new(1_800_000_000_000));
        let b = Budget::open(dir.path(), clock.clone()).unwrap();
        assert!(b.check(500).is_ok());
        b.record(entry(950, 0.1));
        assert!(b.check(100).is_err());
        assert!(b.status().wrap_up);

        // reload from ledger
        let b2 = Budget::open(dir.path(), clock.clone()).unwrap();
        assert_eq!(b2.totals(None).0.tokens, 950);

        // next day resets daily cap
        clock.advance_ms(crate::clock::DAY_MS);
        assert!(b2.check(10).is_ok());
        b2.record(entry(1, 2.0));
        assert!(matches!(b2.check(1), Err(AiError::BudgetExceeded(m)) if m.contains("monthly USD")));
    }
}
