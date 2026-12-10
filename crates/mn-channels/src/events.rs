//! A short log of channel events for the Settings panel. Text is clipped and
//! secrets are masked by the guard before it is stored.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const KEEP: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: u64,
    pub channel: String,
    /// `in`, `out`, `dropped`, `system`.
    pub dir: String,
    pub sender: Option<String>,
    pub text: String,
}

#[derive(Debug, Default, Clone)]
pub struct EventLog {
    items: VecDeque<Event>,
}

pub fn mask(text: &str) -> String {
    let p = mn_guard::inbound(text, &mn_guard::Source::User, &mn_guard::Settings::default());
    crate::clip(&p.text.replace('\n', " "), 140)
}

impl EventLog {
    pub fn push(&mut self, at_ms: u64, channel: &str, dir: &str, sender: Option<&str>, text: &str) {
        if self.items.len() >= KEEP {
            self.items.pop_front();
        }
        self.items.push_back(Event { at_ms, channel: channel.into(), dir: dir.into(), sender: sender.map(str::to_string), text: mask(text) });
    }

    /// Newest first.
    pub fn last(&self, n: usize) -> Vec<Event> {
        self.items.iter().rev().take(n).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_and_masks_secrets() {
        let mut l = EventLog::default();
        for i in 0..(KEEP + 5) {
            l.push(i as u64, "telegram", "in", Some("42"), &format!("m{i}"));
        }
        assert_eq!(l.last(20).len(), 20);
        assert_eq!(l.last(1)[0].text, format!("m{}", KEEP + 4));
        l.push(0, "telegram", "in", None, "key sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        assert!(!l.last(1)[0].text.contains("AAAAAAAAAAAAAAAA"), "{}", l.last(1)[0].text);
    }
}
