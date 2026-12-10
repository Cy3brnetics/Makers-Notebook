//! Plans shared by the human and the AI.
//!
//! A plan says what the AI can do, what the human must do (solder, measure,
//! buy, flash, approve), in which order, and gives each side the context a
//! step needs. Pure Rust: no model calls, no network, no async.
//!
//! - [`model`]: [`Plan`], [`Step`], [`Owner`], [`State`], [`CtxRef`], board items.
//! - [`rules`]: [`classify_owner`], [`next_actions`], [`validate`], [`progress`], [`can_ai_continue`].
//! - [`ops`]: [`Op`] and [`Plan::apply`] with per-actor permissions; every change is logged.
//! - [`handoff`]: deterministic briefings for the AI or the human.
//! - [`outline`]: [`draft_from_outline`] turns a numbered list into a plan.
//! - [`json`]: [`tool_view`] and [`parse_ops`] for tool calls.
//! - [`format`]: Markdown import/export, lossless for hand-edited files.
//! - [`store`]: SQLite at `<project>/.maker/plans.db`, change history and undo, Markdown mirror.
//! - [`views`]: kanban, mind map and whiteboard over the same rows.
//! - [`delegate`]: policy and bookkeeping for sub-agents (local ↔ cloud).

pub mod delegate;
pub mod format;
pub mod handoff;
pub mod json;
pub mod model;
pub mod ops;
pub mod outline;
pub mod rules;
pub mod store;
pub mod views;

pub use format::{export_markdown, import_markdown};
pub use handoff::{handoff, Handoff};
pub use json::{parse_ops, tool_view};
pub use model::*;
pub use ops::{Event, Op, StateArg};
pub use outline::draft_from_outline;
pub use rules::{can_ai_continue, classify_owner, next_actions, progress, topo_order, validate, AiPolicy, Problem, Progress, Readiness, StepRef, ToolMode, Toolbox};
pub use store::{slugify, Store};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum WorkflowError {
    #[error("line {line}: {message}")]
    Parse { line: usize, message: String },
    #[error("there is no step {0}")]
    NoSuchStep(u32),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("not allowed: {0}")]
    Permission(String),
    #[error("dependency cycle: {}", rules::cycle_text(.0))]
    Cycle(Vec<u32>),
    #[error("{0}")]
    Invalid(String),
    #[error("bad ops: {0}")]
    BadOps(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database: {0}")]
    Db(String),
    #[error("io: {0}")]
    Io(String),
}

impl WorkflowError {
    /// Prefix the message with where it happened (for batches).
    pub fn context(self, at: &str) -> Self {
        match self {
            WorkflowError::Permission(m) => WorkflowError::Permission(format!("{at}: {m}")),
            WorkflowError::Invalid(m) => WorkflowError::Invalid(format!("{at}: {m}")),
            WorkflowError::NotFound(m) => WorkflowError::NotFound(format!("{at}: {m}")),
            other => other,
        }
    }
}

impl From<rusqlite::Error> for WorkflowError {
    fn from(e: rusqlite::Error) -> Self {
        WorkflowError::Db(e.to_string())
    }
}

impl From<std::io::Error> for WorkflowError {
    fn from(e: std::io::Error) -> Self {
        WorkflowError::Io(e.to_string())
    }
}

#[cfg(test)]
mod tests;
