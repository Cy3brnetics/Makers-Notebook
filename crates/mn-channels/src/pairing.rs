//! Pairing by a one-time code shown in the app.
//!
//! - 8 characters from an alphabet without look-alikes, shown as `ABCD-EFGH`.
//! - Expires after 10 minutes; used once; a new code replaces the old one.
//! - Five wrong guesses burn the code (the app shows a new one on request).
//! - Compared in constant time.

use rand::Rng;

pub const CODE_TTL_MS: u64 = 10 * 60 * 1000;
pub const MAX_BAD_GUESSES: u32 = 5;
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Paired,
    /// Wrong, expired, used, or no code: the sender gets no reply.
    Rejected,
}

#[derive(Debug, Default, Clone)]
pub struct Pairing {
    code: Option<(String, u64)>,
    bad: u32,
}

fn normalise(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Pairing {
    /// Make a new code (replacing any old one). Returns it as `ABCD-EFGH`.
    pub fn issue(&mut self, now_ms: u64) -> String {
        let mut rng = rand::rngs::OsRng;
        let raw: String = (0..8).map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char).collect();
        self.code = Some((raw.clone(), now_ms + CODE_TTL_MS));
        self.bad = 0;
        format!("{}-{}", &raw[..4], &raw[4..])
    }

    /// The live code and when it expires, for the app to show.
    pub fn current(&self, now_ms: u64) -> Option<(String, u64)> {
        self.code.as_ref().filter(|(_, exp)| now_ms < *exp).map(|(c, exp)| (format!("{}-{}", &c[..4], &c[4..]), *exp))
    }

    pub fn cancel(&mut self) {
        self.code = None;
    }

    /// Try a code a sender typed. Single use: a match consumes it.
    pub fn redeem(&mut self, typed: &str, now_ms: u64) -> Outcome {
        let Some((code, exp)) = self.code.clone() else { return Outcome::Rejected };
        if now_ms >= exp {
            self.code = None;
            return Outcome::Rejected;
        }
        if ct_eq(normalise(typed).as_bytes(), code.as_bytes()) {
            self.code = None;
            self.bad = 0;
            return Outcome::Paired;
        }
        self.bad += 1;
        if self.bad >= MAX_BAD_GUESSES {
            self.code = None;
        }
        Outcome::Rejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_shape_and_single_use() {
        let mut p = Pairing::default();
        let c = p.issue(0);
        assert_eq!(c.len(), 9);
        assert_eq!(&c[4..5], "-");
        assert!(c.chars().all(|ch| ch == '-' || ALPHABET.contains(&(ch as u8))));
        assert_eq!(p.redeem(&c.to_lowercase().replace('-', " "), 1000), Outcome::Paired);
        assert_eq!(p.redeem(&c, 2000), Outcome::Rejected, "used once");
    }

    #[test]
    fn expires_after_ten_minutes() {
        let mut p = Pairing::default();
        let c = p.issue(0);
        assert!(p.current(CODE_TTL_MS - 1).is_some());
        assert!(p.current(CODE_TTL_MS).is_none());
        assert_eq!(p.redeem(&c, CODE_TTL_MS), Outcome::Rejected);
    }

    #[test]
    fn wrong_guesses_burn_the_code() {
        let mut p = Pairing::default();
        let c = p.issue(0);
        for _ in 0..MAX_BAD_GUESSES {
            assert_eq!(p.redeem("AAAA-AAAA", 1), Outcome::Rejected);
        }
        assert_eq!(p.redeem(&c, 2), Outcome::Rejected);
    }

    #[test]
    fn a_new_code_replaces_the_old_one() {
        let mut p = Pairing::default();
        let old = p.issue(0);
        let new = p.issue(1);
        if old != new {
            assert_eq!(p.redeem(&old, 2), Outcome::Rejected);
        }
        assert_eq!(p.redeem(&new, 3), Outcome::Paired);
    }
}
