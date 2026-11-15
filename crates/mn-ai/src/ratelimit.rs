//! Rate-limit header parsing and per-credential telemetry.

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitInfo {
    /// `retry-after`, converted to milliseconds from now.
    pub retry_after_ms: Option<u64>,
    /// Longest vendor reset window (ms from now) from `x-ratelimit-reset-*` /
    /// `anthropic-ratelimit-*-reset`.
    pub reset_ms: Option<u64>,
    pub remaining_requests: Option<u64>,
    pub remaining_tokens: Option<u64>,
    pub limit_requests: Option<u64>,
    pub limit_tokens: Option<u64>,
}

impl RateLimitInfo {
    /// Cooldown suggested by the vendor, if any.
    pub fn cooldown_hint_ms(&self) -> Option<u64> {
        self.retry_after_ms.or(self.reset_ms)
    }
}

/// Parse a duration like `1s`, `6m0s`, `20ms`, `1h2m3.5s` or plain seconds.
pub fn parse_duration_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(secs) = s.parse::<f64>() {
        return (secs >= 0.0).then(|| (secs * 1000.0).ceil() as u64);
    }
    let mut total = 0f64;
    let mut num = String::new();
    let mut chars = s.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        let mult = match c {
            'h' => 3_600_000.0,
            'm' => {
                if chars.peek() == Some(&'s') {
                    chars.next();
                    1.0
                } else {
                    60_000.0
                }
            }
            's' => 1000.0,
            _ => return None,
        };
        total += n * mult;
        any = true;
    }
    (any && num.is_empty()).then(|| total.ceil() as u64)
}

/// Parse an RFC 3339 timestamp (`2026-11-09T12:00:00Z`, optional fraction/offset) to epoch ms.
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    let (date, rest) = s.split_once(['T', 't', ' '])?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let tpos = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(tpos);
    let mut t = time.split(':');
    let hh: u64 = t.next()?.parse().ok()?;
    let mm: u64 = t.next()?.parse().ok()?;
    let sec: f64 = t.next().unwrap_or("0").parse().ok()?;
    let mut ms = crate::clock::days_from_civil(y, m, day) * crate::clock::DAY_MS as i64
        + (hh * 3_600_000 + mm * 60_000) as i64
        + (sec * 1000.0) as i64;
    if zone.len() >= 6 && (zone.starts_with('+') || zone.starts_with('-')) {
        let sign = if zone.starts_with('+') { 1 } else { -1 };
        let oh: i64 = zone[1..3].parse().ok()?;
        let om: i64 = zone[4..6].parse().ok()?;
        ms -= sign * (oh * 3_600_000 + om * 60_000);
    }
    u64::try_from(ms).ok()
}

fn parse_reset(v: &str, now_ms: u64) -> Option<u64> {
    parse_duration_ms(v).or_else(|| parse_rfc3339_ms(v).map(|t| t.saturating_sub(now_ms)))
}

/// Extract telemetry from response headers.
pub fn parse_headers(headers: &HeaderMap, now_ms: u64) -> RateLimitInfo {
    let mut info = RateLimitInfo::default();
    for (name, value) in headers {
        let Ok(v) = value.to_str() else { continue };
        let n = name.as_str().to_ascii_lowercase();
        if n == "retry-after" {
            // HTTP-date form is rare for APIs; only seconds are honored.
            info.retry_after_ms = parse_duration_ms(v);
            continue;
        }
        if !(n.starts_with("x-ratelimit-") || n.starts_with("anthropic-ratelimit-")) {
            continue;
        }
        let tokens = n.contains("token");
        if n.contains("reset") {
            if let Some(ms) = parse_reset(v, now_ms) {
                info.reset_ms = Some(info.reset_ms.map_or(ms, |c| c.max(ms)));
            }
        } else if n.contains("remaining") {
            if let Ok(x) = v.trim().parse::<u64>() {
                let slot = if tokens { &mut info.remaining_tokens } else { &mut info.remaining_requests };
                *slot = Some(slot.map_or(x, |c| c.min(x)));
            }
        } else if n.contains("limit") {
            if let Ok(x) = v.trim().parse::<u64>() {
                let slot = if tokens { &mut info.limit_tokens } else { &mut info.limit_requests };
                *slot = Some(slot.map_or(x, |c| c.min(x)));
            }
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("1s"), Some(1000));
        assert_eq!(parse_duration_ms("6m0s"), Some(360_000));
        assert_eq!(parse_duration_ms("20ms"), Some(20));
        assert_eq!(parse_duration_ms("1h2m3.5s"), Some(3_723_500));
        assert_eq!(parse_duration_ms("7"), Some(7000));
        assert_eq!(parse_duration_ms("abc"), None);
    }

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:10Z"), Some(10_000));
        assert_eq!(parse_rfc3339_ms("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01.500Z"), Some(1500));
    }

    #[test]
    fn header_sets() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", "5".parse().unwrap());
        h.insert("x-ratelimit-remaining-requests", "9".parse().unwrap());
        h.insert("x-ratelimit-remaining-tokens", "1000".parse().unwrap());
        h.insert("x-ratelimit-reset-tokens", "6m0s".parse().unwrap());
        h.insert("anthropic-ratelimit-requests-reset", "1970-01-01T00:00:30Z".parse().unwrap());
        let i = parse_headers(&h, 10_000);
        assert_eq!(i.retry_after_ms, Some(5000));
        assert_eq!(i.remaining_requests, Some(9));
        assert_eq!(i.remaining_tokens, Some(1000));
        assert_eq!(i.reset_ms, Some(360_000));
        assert_eq!(i.cooldown_hint_ms(), Some(5000));
    }
}
