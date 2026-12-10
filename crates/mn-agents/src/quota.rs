//! Recognising quota, rate-limit and login failures in whatever an agent CLI
//! prints, and remembering them so routing can skip an agent until it is
//! likely to work again.

use crate::event::{one_line, AgentEvent, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub kind: ErrorKind,
    pub retry_after_ms: Option<u64>,
}

impl Failure {
    pub fn event(self, text: &str) -> AgentEvent {
        AgentEvent::Error { error: self.kind, message: one_line(text, 600), retry_after_ms: self.retry_after_ms }
    }
}

/// `152h30m38s`, `2m`, `45s`, `1h`, `500ms`, `3d` → milliseconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim().trim_end_matches(['.', ',', ')']);
    if s.is_empty() {
        return None;
    }
    let (mut total, mut num, mut any) = (0u64, String::new(), false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        let unit = match c {
            'd' => 86_400_000.0,
            'h' => 3_600_000.0,
            'm' if chars.peek() == Some(&'s') => {
                chars.next();
                1.0
            }
            'm' => 60_000.0,
            's' => 1000.0,
            _ => return None,
        };
        total = total.saturating_add((n * unit) as u64);
        any = true;
    }
    if !num.is_empty() {
        // A bare number is seconds (`Retry-After: 30`).
        total = total.saturating_add((num.parse::<f64>().ok()? * 1000.0) as u64);
        any = true;
    }
    any.then_some(total)
}

/// The wait an error message names: "Resets in 152h30m38s", "try again in
/// 20s", "retry after 30 seconds".
pub fn retry_after(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    for key in ["resets in ", "reset in ", "try again in ", "retry after ", "retry-after: ", "retry in "] {
        if let Some(i) = lower.find(key) {
            let rest = &lower[i + key.len()..];
            let word: String = rest.split_whitespace().next().unwrap_or("").to_string();
            if let Some(ms) = parse_duration(&word) {
                // "30 seconds" / "5 minutes"
                let next = rest.split_whitespace().nth(1).unwrap_or("");
                if word.chars().all(|c| c.is_ascii_digit()) {
                    let n: u64 = word.parse().ok()?;
                    let mult = if next.starts_with("min") {
                        60_000
                    } else if next.starts_with("hour") {
                        3_600_000
                    } else {
                        1000
                    };
                    return Some(n * mult);
                }
                return Some(ms);
            }
        }
    }
    None
}

/// Classify one message. `None` when it does not look like a failure that
/// routing cares about.
pub fn classify(text: &str) -> Option<Failure> {
    let t = text.to_ascii_lowercase();
    if t.trim().is_empty() {
        return None;
    }
    let has = |ks: &[&str]| ks.iter().any(|k| t.contains(k));
    let kind = if has(&["resource_exhausted", "quota reached", "quota exceeded", "exceeded your current quota", "usage limit", "hit your limit", "out of credits", "insufficient_quota", "credit balance is too low"]) {
        ErrorKind::Quota
    } else if has(&["rate limit", "rate_limit", "too many requests", " 429", "(429", "code 429", "overloaded"]) {
        ErrorKind::RateLimit
    } else if has(&["401 unauthorized", "unauthorized", "not logged in", "please log in", "please login", "invalid api key", "authentication", "missing bearer", "login required", "/login", "token expired", "invalid_grant"]) {
        ErrorKind::Auth
    } else if has(&["econnrefused", "enotfound", "network is unreachable", "connection refused", "dns error", "failed to connect", "could not resolve host", "timed out connecting"]) {
        ErrorKind::Network
    } else if has(&["model not found", "unknown model", "model is not available", "not supported for this account", "unknown flag", "flag provided but not defined"]) {
        ErrorKind::Unsupported
    } else {
        return None;
    };
    Some(Failure { kind, retry_after_ms: retry_after(text) })
}

/// Backoff when the message names no wait.
pub fn default_backoff_ms(kind: ErrorKind, strikes: u32) -> u64 {
    match kind {
        ErrorKind::Quota => 60 * 60_000,
        ErrorKind::RateLimit => (30_000u64 << strikes.min(5)).min(15 * 60_000),
        ErrorKind::Network => (10_000u64 << strikes.min(4)).min(5 * 60_000),
        // Until the user logs in and the roster re-detects.
        ErrorKind::Auth | ErrorKind::Unsupported => 24 * 3_600_000,
        _ => 0,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cooldown {
    pub kind: ErrorKind,
    pub until_ms: u64,
    pub message: String,
    pub strikes: u32,
}

/// Per agent: why and until when it is skipped. Keyed by the agent's
/// backend key (`claude-code`, `antigravity`, `codex`, `model:<ref>`), since
/// a quota covers the whole account, not one model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaBook {
    pub entries: BTreeMap<String, Cooldown>,
}

impl QuotaBook {
    pub fn note(&mut self, key: &str, kind: ErrorKind, retry_after_ms: Option<u64>, message: &str, now_ms: u64) {
        let strikes = self.entries.get(key).filter(|c| c.kind == kind).map_or(0, |c| c.strikes + 1);
        let wait = retry_after_ms.unwrap_or_else(|| default_backoff_ms(kind, strikes));
        if wait == 0 {
            return;
        }
        self.entries.insert(key.to_string(), Cooldown { kind, until_ms: now_ms.saturating_add(wait), message: one_line(message, 300), strikes });
    }

    /// A successful run or a fresh detect clears the entry.
    pub fn clear(&mut self, key: &str) {
        self.entries.remove(key);
    }

    pub fn blocked(&self, key: &str, now_ms: u64) -> Option<&Cooldown> {
        self.entries.get(key).filter(|c| c.until_ms > now_ms)
    }

    pub fn prune(&mut self, now_ms: u64) {
        self.entries.retain(|_, c| c.until_ms > now_ms);
    }
}

/// "in 2 h 5 min" for a wait.
pub fn describe_wait(ms: u64) -> String {
    let mins = ms.div_ceil(60_000);
    match mins {
        0..=1 => "in a minute".into(),
        2..=59 => format!("in {mins} min"),
        _ if mins < 48 * 60 && mins.is_multiple_of(60) => format!("in {} h", mins / 60),
        _ if mins < 48 * 60 => format!("in {} h {} min", mins / 60, mins % 60),
        _ => format!("in {} days", mins / (24 * 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("152h30m38s."), Some(((152 * 60 + 30) * 60 + 38) * 1000));
        assert_eq!(parse_duration("45s"), Some(45_000));
        assert_eq!(parse_duration("2m"), Some(120_000));
        assert_eq!(parse_duration("500ms"), Some(500));
        assert_eq!(parse_duration("30"), Some(30_000));
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn antigravity_quota_line_from_the_cli_log() {
        let lines = include_str!("../testdata/agy_quota.txt");
        for l in lines.lines() {
            let f = classify(l).unwrap();
            assert_eq!(f.kind, ErrorKind::Quota);
            assert_eq!(f.retry_after_ms, Some(((152 * 60 + 30) * 60 + 38) * 1000));
        }
    }

    #[test]
    fn other_vendors_messages() {
        assert_eq!(classify("unexpected status 401 Unauthorized: Missing bearer or basic authentication in header").unwrap().kind, ErrorKind::Auth);
        assert_eq!(classify("You've hit your usage limit. Try again in 3h").unwrap(), Failure { kind: ErrorKind::Quota, retry_after_ms: Some(3 * 3_600_000) });
        assert_eq!(classify("stream error: exceeded retry limit, last status: 429 Too Many Requests").unwrap().kind, ErrorKind::RateLimit);
        assert_eq!(classify("API Error: 529 overloaded, retry after 30 seconds").unwrap(), Failure { kind: ErrorKind::RateLimit, retry_after_ms: Some(30_000) });
        assert_eq!(classify("Invalid API key · Please run /login").unwrap().kind, ErrorKind::Auth);
        assert_eq!(classify("connect ECONNREFUSED 127.0.0.1:1234").unwrap().kind, ErrorKind::Network);
        assert_eq!(classify("flag provided but not defined: -mode").unwrap().kind, ErrorKind::Unsupported);
        assert_eq!(classify("Reading src/main.rs"), None);
        assert_eq!(classify(""), None);
    }

    #[test]
    fn book_backs_off_and_clears() {
        let mut b = QuotaBook::default();
        b.note("antigravity", ErrorKind::Quota, Some(5_000), "quota", 1_000);
        assert!(b.blocked("antigravity", 5_999).is_some());
        assert!(b.blocked("antigravity", 6_000).is_none());
        b.note("codex", ErrorKind::RateLimit, None, "429", 0);
        let first = b.entries["codex"].until_ms;
        b.note("codex", ErrorKind::RateLimit, None, "429", 0);
        assert!(b.entries["codex"].until_ms > first, "second strike waits longer");
        b.note("x", ErrorKind::Crash, None, "boom", 0);
        assert!(!b.entries.contains_key("x"), "a crash is not a reason to skip the agent");
        b.clear("codex");
        b.prune(10_000);
        assert!(b.entries.is_empty());
        assert_eq!(describe_wait(90 * 60_000), "in 1 h 30 min");
        assert_eq!(describe_wait(10_000), "in a minute");
    }
}
