//! Output capture with a byte cap: the first quarter and the last three
//! quarters are kept, with a marker for what was dropped in between. Reading
//! continues past the cap, so a chatty command never blocks on a full pipe.

use crate::util::strip_ansi;
use serde::Serialize;
use std::collections::VecDeque;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Output {
    /// UTF-8 (lossy), colour codes removed.
    pub text: String,
    /// Bytes were dropped from the middle.
    pub truncated: bool,
    /// Everything the command wrote, in bytes.
    pub total_bytes: u64,
}

pub struct CappedOutput {
    head_cap: usize,
    tail_cap: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total: u64,
}

impl CappedOutput {
    pub fn new(cap: usize) -> CappedOutput {
        let cap = cap.max(64);
        let head_cap = cap / 4;
        CappedOutput { head_cap, tail_cap: cap - head_cap, head: Vec::new(), tail: VecDeque::new(), total: 0 }
    }

    pub fn push(&mut self, mut bytes: &[u8]) {
        self.total += bytes.len() as u64;
        if self.head.len() < self.head_cap {
            let take = (self.head_cap - self.head.len()).min(bytes.len());
            self.head.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
        if bytes.len() >= self.tail_cap {
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - self.tail_cap..]);
            return;
        }
        let overflow = (self.tail.len() + bytes.len()).saturating_sub(self.tail_cap);
        self.tail.drain(..overflow);
        self.tail.extend(bytes);
    }

    pub fn finish(self) -> Output {
        let kept = (self.head.len() + self.tail.len()) as u64;
        let omitted = self.total.saturating_sub(kept);
        let tail: Vec<u8> = self.tail.into_iter().collect();
        let text = if omitted == 0 {
            let mut all = self.head;
            all.extend_from_slice(&tail);
            strip_ansi(&String::from_utf8_lossy(&all))
        } else {
            format!("{}\n… {omitted} bytes omitted …\n{}", strip_ansi(&String::from_utf8_lossy(&self.head)), strip_ansi(&String::from_utf8_lossy(&tail)))
        };
        Output { text, truncated: omitted > 0, total_bytes: self.total }
    }
}
