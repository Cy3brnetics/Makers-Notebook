//! # mn-eval: Blade eval (roadmap M0)
//!
//! Golden tasks with deterministic checkers, run on every model tier with the
//! same prompt text. Results go to `eval/<date>/<model>.jsonl` plus a
//! `matrix.md`, and per-model skill cards to `<project>/.maker/ai/skills.json`.
//!
//! - [`task`]: task files, families, tiers, step limits.
//! - [`check`]: transcripts and the deterministic checkers.
//! - [`workspace`]: a fresh fixture copy per task; the chat's file-block convention.
//! - [`runner`]: the [`runner::Driver`] trait and the suite runner.
//! - [`record`]: JSONL records, the matrix table, skill cards from records.
//! - [`cost`]: the spend ledger with a hard cap.
//! - [`skills`]: the skill card format (other crates depend on it).
//! - [`claude`], [`agy`]: the cloud tiers through their CLIs.
//! - [`models`]: the matrix slots on this machine.
//!
//! The local tiers run through the app's own chat service; that driver lives
//! in `src-tauri/src/eval.rs`.

pub mod agy;
pub mod check;
pub mod claude;
pub mod cost;
pub mod models;
pub mod proc;
pub mod record;
pub mod runner;
pub mod skills;
pub mod task;
pub mod workspace;

pub use check::{evaluate, Check, Match, ToolCall, Transcript, Verdict};
pub use runner::{run_suite, Driver, Opts, Progress};
pub use task::{load_tasks, Family, MaxSteps, Task, Tier};

#[cfg(test)]
mod tests;
