//! Deterministic bench calculators (L1 hard logic) and the T0 intent gate.
//!
//! [`intent::answer`] is what the chat column calls before any model: when a
//! message is clearly one of a few calculator questions it is answered here
//! with zero tokens. The matcher is deliberately conservative. A message that
//! does not match a whole pattern goes to the model unchanged.
//!
//! Phase 10's calculator panel is expected to grow these modules.

pub mod electronics;
pub mod eng;
pub mod intent;
pub mod radix;
pub mod units;

pub use intent::{answer, Answer};
