//! Confirm buttons for state-changing commands.
//!
//! Each pending confirmation is bound to one sender and one exact intent,
//! has a random id, expires after [`CONFIRM_TTL_MS`] (the constitution's
//! confirmation window) and is used once.

use crate::router::Intent;
use rand::Rng;
use std::collections::BTreeMap;

pub const CONFIRM_TTL_MS: u64 = mn_assistant::constitution::CONFIRMATION_TTL_SECS * 1000;
const MAX_PENDING: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub id: String,
    pub sender: String,
    pub chat: String,
    pub intent: Intent,
    pub describe: String,
    pub expires_ms: u64,
    /// The message carrying the buttons, to clear them later.
    pub message_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Take {
    Ok(Pending),
    Expired(Pending),
    /// Unknown id, already used, or pressed by someone else.
    Unknown,
}

#[derive(Debug, Default)]
pub struct Confirms {
    pending: BTreeMap<String, Pending>,
}

impl Confirms {
    pub fn create(&mut self, sender: &str, chat: &str, intent: Intent, describe: String, now_ms: u64) -> Pending {
        self.sweep(now_ms);
        while self.pending.len() >= MAX_PENDING {
            let oldest = self.pending.values().min_by_key(|p| p.expires_ms).map(|p| p.id.clone());
            if let Some(o) = oldest {
                self.pending.remove(&o);
            }
        }
        let mut b = [0u8; 8];
        rand::rngs::OsRng.fill(&mut b);
        let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let p = Pending { id: id.clone(), sender: sender.into(), chat: chat.into(), intent, describe, expires_ms: now_ms + CONFIRM_TTL_MS, message_id: None };
        self.pending.insert(id, p.clone());
        p
    }

    pub fn set_message(&mut self, id: &str, message_id: Option<i64>) {
        if let Some(p) = self.pending.get_mut(id) {
            p.message_id = message_id;
        }
    }

    /// Take a pending confirmation for this sender. Single use.
    pub fn take(&mut self, id: &str, sender: &str, now_ms: u64) -> Take {
        match self.pending.get(id) {
            Some(p) if p.sender == sender => {
                let p = self.pending.remove(id).expect("present");
                if now_ms >= p.expires_ms {
                    Take::Expired(p)
                } else {
                    Take::Ok(p)
                }
            }
            _ => Take::Unknown,
        }
    }

    /// Drop expired entries; returns them so their buttons can be cleared.
    pub fn sweep(&mut self, now_ms: u64) -> Vec<Pending> {
        let gone: Vec<String> = self.pending.values().filter(|p| now_ms >= p.expires_ms).map(|p| p.id.clone()).collect();
        gone.into_iter().filter_map(|id| self.pending.remove(&id)).collect()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_to_sender_single_use_and_expiring() {
        let mut c = Confirms::default();
        let p = c.create("42", "42", Intent::Approve(1), "x".into(), 0);
        assert_eq!(c.take(&p.id, "43", 1), Take::Unknown, "someone else");
        assert!(matches!(c.take(&p.id, "42", 1), Take::Ok(_)));
        assert_eq!(c.take(&p.id, "42", 2), Take::Unknown, "used once");
        let q = c.create("42", "42", Intent::Deny(2), "y".into(), 0);
        assert!(matches!(c.take(&q.id, "42", CONFIRM_TTL_MS), Take::Expired(_)));
        let r = c.create("42", "42", Intent::Deny(3), "z".into(), 0);
        assert_eq!(c.sweep(CONFIRM_TTL_MS).len(), 1);
        assert_eq!(c.take(&r.id, "42", 1), Take::Unknown);
    }
}
