//! # mn-assistant
//!
//! The workshop assistant for Maker's Notebook. Everything here is pure and
//! deterministic: no model calls, no network, no audio, no clock reads. The
//! caller passes the time ([`Now`]) and implements the effect traits
//! ([`memory::SecretCheck`], [`audit`] storage is a file
//! path it chooses).
//!
//! Pipeline:
//!
//! ```text
//! enabled sources ─▶ ambient::SourceRegistry ─▶ proactive::Engine ─▶ constitution::review
//!                                                                     │
//!                       audit::AuditLog ◀── user response / action ◀──┘
//! ```
//!
//! The constitution ([`constitution::PRINCIPLES`]) is compiled in. Nothing in
//! [`constitution::Settings`] can switch a hard rule off.

pub mod ambient;
pub mod audit;
pub mod briefing;
pub mod constitution;
pub mod intent;
pub mod memory;
pub mod persona;
pub mod proactive;
pub mod speech;

use serde::{Deserialize, Serialize};

/// The current time, supplied by the caller (the crate never reads a clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Now {
    /// Seconds since the Unix epoch (UTC).
    pub unix: u64,
    /// The user's local UTC offset in seconds (for quiet hours and briefings).
    pub utc_offset_secs: i32,
}

impl Now {
    pub fn new(unix: u64, utc_offset_secs: i32) -> Self {
        Self {
            unix,
            utc_offset_secs,
        }
    }

    /// Minutes since local midnight, 0..1440.
    pub fn local_minute(&self) -> u16 {
        local_minute(self.unix, self.utc_offset_secs)
    }

    pub fn plus(&self, secs: u64) -> Self {
        Self {
            unix: self.unix + secs,
            ..*self
        }
    }
}

pub(crate) fn local_minute(unix: u64, offset: i32) -> u16 {
    let local = unix as i64 + offset as i64;
    (local.rem_euclid(86_400) / 60) as u16
}

/// `HH:MM` in the user's local time.
pub fn fmt_hhmm(unix: u64, offset: i32) -> String {
    let m = local_minute(unix, offset);
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Local day number (days since epoch in local time), for "today" checks.
pub fn local_day(unix: u64, offset: i32) -> i64 {
    (unix as i64 + offset as i64).div_euclid(86_400)
}

/// How urgent something is. Ordered: `Low < Normal < High < Critical`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    /// Inbox / digest only. Never interrupts.
    Low,
    /// May interrupt within the budget, not during focus or quiet hours.
    Normal,
    /// Interrupts during focus; respects quiet hours and the budget.
    High,
    /// Safety (thermal runaway, smoke, out-of-range on a live rig). Always delivered.
    Critical,
}

impl Urgency {
    pub fn demote(self) -> Self {
        match self {
            Urgency::Critical => Urgency::Critical,
            Urgency::High => Urgency::Normal,
            _ => Urgency::Low,
        }
    }
}

/// Model size class, mirrors `mn_context::SizeClass` (kept local so this
/// crate stays dependency-light).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeClass {
    Tiny,
    Small,
    Medium,
    Large,
}

impl SizeClass {
    pub const ALL: [SizeClass; 4] = [
        SizeClass::Tiny,
        SizeClass::Small,
        SizeClass::Medium,
        SizeClass::Large,
    ];
}

/// Rough token estimate (chars / 4, rounded up), same rule as `mn-privacy`.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Truncate to at most `max` chars on a char boundary, adding `…`.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_helpers() {
        // 2026-11-19 07:30 UTC
        let t = 1_795_073_400u64 - (1_795_073_400 % 86_400) + 7 * 3600 + 30 * 60;
        assert_eq!(fmt_hhmm(t, 0), "07:30");
        assert_eq!(fmt_hhmm(t, -8 * 3600), "23:30");
        assert_eq!(Now::new(t, 3600).local_minute(), 8 * 60 + 30);
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(estimate_tokens("abcde"), 2);
        assert!(Urgency::Low < Urgency::Critical);
        assert_eq!(Urgency::Critical.demote(), Urgency::Critical);
    }
}
