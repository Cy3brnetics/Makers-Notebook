//! Token budget for one request and the model size classes.

use serde::{Deserialize, Serialize};

/// Size class of the model's context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeClass {
    /// Up to 4k tokens.
    Tiny,
    /// Up to 8k tokens.
    Small,
    /// Up to 32k tokens.
    Medium,
    Large,
}

impl SizeClass {
    pub fn for_window(context_tokens: u32) -> Self {
        match context_tokens {
            0..=4096 => SizeClass::Tiny,
            4097..=8192 => SizeClass::Small,
            8193..=32768 => SizeClass::Medium,
            _ => SizeClass::Large,
        }
    }
}

/// How a context window is split. `available()` is what is left for the
/// smart context (and anything else the caller has not reserved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub context_tokens: u32,
    pub reserve_reply: u32,
    pub system_tokens: u32,
    pub tools_tokens: u32,
}

impl Budget {
    /// Sensible reserves for a window of `context_tokens`.
    pub fn for_window(context_tokens: u32) -> Self {
        let c = context_tokens;
        let (reserve_reply, system_tokens, tools_tokens) = match SizeClass::for_window(c) {
            SizeClass::Tiny => (c / 4, (c / 10).min(300), (c / 8).min(400)),
            SizeClass::Small => (c / 5, 500, 800),
            SizeClass::Medium => ((c / 6).min(4096), 800, 2000),
            SizeClass::Large => (8192, 1500, 4000),
        };
        Budget { context_tokens, reserve_reply, system_tokens, tools_tokens }
    }

    /// Tokens left after the reply, system prompt and tool schemas.
    pub fn available(&self) -> u32 {
        self.context_tokens
            .saturating_sub(self.reserve_reply)
            .saturating_sub(self.system_tokens)
            .saturating_sub(self.tools_tokens)
    }

    pub fn class(&self) -> SizeClass {
        SizeClass::for_window(self.context_tokens)
    }

    /// The same budget with `extra` more tokens taken out of `available()`
    /// (chat history, the user's message). The class does not change.
    pub fn reserving(&self, extra: u32) -> Self {
        Budget { system_tokens: self.system_tokens.saturating_add(extra), ..*self }
    }

    /// Suggested share of `available()` for chat history; the rest is for the
    /// smart context and the user's message.
    pub fn history_tokens(&self) -> u32 {
        let pct = match self.class() {
            SizeClass::Tiny => 30,
            SizeClass::Small => 35,
            SizeClass::Medium | SizeClass::Large => 40,
        };
        self.available() / 100 * pct + self.available() % 100 * pct / 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_and_reserves() {
        assert_eq!(Budget::for_window(2048).class(), SizeClass::Tiny);
        assert_eq!(Budget::for_window(4096).class(), SizeClass::Tiny);
        assert_eq!(Budget::for_window(8192).class(), SizeClass::Small);
        assert_eq!(Budget::for_window(32768).class(), SizeClass::Medium);
        assert_eq!(Budget::for_window(128_000).class(), SizeClass::Large);
        for w in [0, 500, 2048, 4096, 8192, 16384, 32768, 200_000] {
            let b = Budget::for_window(w);
            assert!(b.available() <= w);
            assert!(b.history_tokens() <= b.available());
            if w >= 2048 {
                assert!(b.available() >= w / 3, "{w}: {}", b.available());
            }
        }
        let b = Budget::for_window(8192);
        assert_eq!(b.reserving(1000).available(), b.available() - 1000);
        assert_eq!(b.reserving(1_000_000).available(), 0);
    }
}
