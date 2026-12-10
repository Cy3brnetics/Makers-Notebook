//! # mn-tune
//!
//! Hard-coded machinery that gets the most out of small local models
//! (Qwen 3.5 2B/9B, Gemma 4, ...) served by llama.cpp's `llama-server`.
//!
//! Everything here is pure: no model calls, no network, no async. Callers do
//! the I/O; the only file access is the two small stores ([`fewshot`] and
//! [`scorecard`]) that read/write a path the caller supplies.
//!
//! | module | what it does |
//! |---|---|
//! | [`grammar`] | GBNF grammars for tool calls / JSON schema / plan outlines, tolerant tool-call parsing, argument repair |
//! | [`gbnf`] | small GBNF parser, checker and matcher (validates what [`grammar`] emits) |
//! | [`profile`] | per-model-family template, sampling, stop strings, tool style |
//! | [`layout`] | cache-friendly prompt assembly, prefix hashing/diffing, llama-server extra body |
//! | [`edits`] | search/replace edit blocks: parse and apply with graded fuzziness |
//! | [`router`] | keyword/shape task router, direct (no-model) answers, tier escalation |
//! | [`retry`] | check-and-retry state machine and compiler error extraction |
//! | [`cache`] | short-TTL, byte-bounded LRU for read-only tool results |
//! | [`fewshot`] | JSONL store of successful examples and similarity pick |
//! | [`scorecard`] | per-model tool statistics and advice |
//! | [`spec`] | speculative-decoding draft model pairing |

pub mod cache;
pub mod edits;
pub mod fewshot;
pub mod gbnf;
pub mod grammar;
pub mod layout;
pub mod profile;
pub mod retry;
pub mod router;
pub mod scorecard;
pub mod spec;
mod util;

use serde::{Deserialize, Serialize};

/// What the model is being asked to do; drives sampling and output caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Chat,
    Code,
    ToolUse,
    Extract,
    Plan,
}

/// How a model writes a tool call when it emits one as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStyle {
    /// `<tool_call>{"name":…,"arguments":{…}}</tool_call>` (Hermes / Qwen).
    Hermes,
    /// A plain JSON object `{"name":…,"arguments":{…}}`.
    Json,
    /// `[TOOL_CALLS][{"name":…,"arguments":{…}}]` (Mistral).
    Mistral,
}

/// Model size tier, smallest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Tiny,
    Small,
    Large,
    Cloud,
}

/// A tool as offered to the model. Mirrors `mn_ai::ToolDef` (same field
/// names, so the two convert with a trivial map) without depending on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// JSON Schema object for the arguments.
    #[serde(default)]
    pub parameters: serde_json::Value,
}

impl ToolSchema {
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: serde_json::Value) -> Self {
        Self { name: name.into(), description: description.into(), parameters }
    }
}

/// Rough token estimate (chars / 4, rounded up) — the same rule as
/// `mn_privacy::estimate_tokens`, duplicated to keep this crate dependency-free.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(4)
}

pub use util::canonical_json;
