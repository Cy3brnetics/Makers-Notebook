//! Privacy Firewall (spec `roadmap-detailed.md` §3.13.6, invariant in
//! `prompt.md` §2.2).
//!
//! Every AI request is assembled here, before any provider is called:
//!
//! 1. [`policy`]: deny-wins path boundary, hard denies, `#encrypted` notes,
//!    symlink/escape refusal, local-only rules.
//! 2. [`scan`]: secret detection and masking inside allowed text.
//! 3. [`context`]: context radius (`line | block | file | open_files`).
//! 4. [`payload`]: the inspectable [`Payload`] and the final `render()`.
//!
//! Pure Rust, no network. Scope: this crate guards what *this application*
//! puts into a prompt. It cannot stop the user pasting a secret into free text
//! that the scanner does not recognise (the scanner is heuristic).

pub mod context;
pub mod local;
pub mod payload;
pub mod policy;
pub mod scan;

pub use context::{context_slice, Radius, Slice};
pub use payload::{
    BlockKind, BlockReason, Destination, ItemKind, ItemRequest, Payload, PayloadItem, PrivacyError,
};
pub use local::{ensure_maker_gitignore, has_private_key, is_secret_path, MAKER_GITIGNORE};
pub use policy::{has_encrypted_tag, Boundary, PathVerdict, Policy, PolicyError, Refusal, HARD_DENY};
pub use scan::{scan_text, Finding, Redactor, ScanResult};

/// Rough token estimate (4 chars per token); same rule as `mn-template`.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(4)
}
