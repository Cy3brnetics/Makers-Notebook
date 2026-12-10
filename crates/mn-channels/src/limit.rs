//! Rate limiting per sender, and backoff for the long-poll loop.

use std::collections::{BTreeMap, VecDeque};

/// Sliding window: at most `max` messages per `window_ms` per sender.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    max: usize,
    window_ms: u64,
    seen: BTreeMap<String, VecDeque<u64>>,
    warned: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rate {
    Ok,
    /// First message over the limit in this window: tell the sender once.
    Warn,
    /// Over the limit again: stay silent.
    Drop,
}

impl RateLimiter {
    pub fn new(max: usize, window_ms: u64) -> Self {
        RateLimiter { max: max.max(1), window_ms, seen: BTreeMap::new(), warned: BTreeMap::new() }
    }

    pub fn check(&mut self, sender: &str, now_ms: u64) -> Rate {
        if self.seen.len() > 10_000 {
            let w = self.window_ms;
            self.seen.retain(|_, q| q.back().is_some_and(|t| now_ms.saturating_sub(*t) < w));
        }
        let q = self.seen.entry(sender.to_string()).or_default();
        while q.front().is_some_and(|t| now_ms.saturating_sub(*t) >= self.window_ms) {
            q.pop_front();
        }
        if q.len() < self.max {
            q.push_back(now_ms);
            self.warned.remove(sender);
            return Rate::Ok;
        }
        match self.warned.get(sender) {
            Some(t) if now_ms.saturating_sub(*t) < self.window_ms => Rate::Drop,
            _ => {
                self.warned.insert(sender.to_string(), now_ms);
                Rate::Warn
            }
        }
    }
}

/// Exponential backoff: `base`, 2×, 4×, … capped at `max`. Reset on success.
#[derive(Debug, Clone)]
pub struct Backoff {
    base_ms: u64,
    max_ms: u64,
    failures: u32,
}

impl Backoff {
    pub fn new(base_ms: u64, max_ms: u64) -> Self {
        Backoff { base_ms: base_ms.max(1), max_ms: max_ms.max(base_ms), failures: 0 }
    }

    /// Record a failure; returns how long to wait before the next try.
    pub fn fail(&mut self) -> u64 {
        let d = self.base_ms.saturating_mul(1u64 << self.failures.min(30)).min(self.max_ms);
        self.failures = self.failures.saturating_add(1);
        d
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_per_sender_and_warns_once() {
        let mut r = RateLimiter::new(3, 60_000);
        for i in 0..3 {
            assert_eq!(r.check("a", i), Rate::Ok);
        }
        assert_eq!(r.check("a", 10), Rate::Warn);
        assert_eq!(r.check("a", 11), Rate::Drop);
        assert_eq!(r.check("b", 12), Rate::Ok, "others are not affected");
        assert_eq!(r.check("a", 60_001), Rate::Ok, "window slides");
    }

    #[test]
    fn backoff_doubles_caps_and_resets() {
        let mut b = Backoff::new(1000, 8000);
        let seq: Vec<u64> = (0..6).map(|_| b.fail()).collect();
        assert_eq!(seq, [1000, 2000, 4000, 8000, 8000, 8000]);
        b.reset();
        assert_eq!(b.fail(), 1000);
    }
}
