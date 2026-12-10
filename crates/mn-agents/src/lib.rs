//! Agent roster with role assignment.
//!
//! One trait ([`backend::AgentBackend`]) over the app's own models
//! ([`builtin`]), Claude Code ([`claude`], via `mn-claude`), Antigravity
//! ([`antigravity`], `agy`) and Codex ([`codex`]). Each backend builds a
//! shell-free command line with safe defaults, parses its CLI's stream into
//! the common [`event::AgentEvent`]s, and checks availability with zero-cost
//! commands ([`detect`]).
//!
//! Routing: a hard-coded role catalog with an objective contract per role
//! ([`roles`]), per-role ordered agent lists with conditions, budgets,
//! privacy class and the second-opinion rule, resolved by
//! [`route::resolve`]; presets ([`presets`]); `roles.json` storage with
//! migration ([`store`]); quota/rate-limit detection and backoff ([`quota`]).
//!
//! Chat: `@mentions` ([`mentions`]), the brief an external agent gets
//! ([`brief`]), the attributed result folded back into the thread
//! ([`result`]), the unified picker ([`roster`]).
//!
//! Running: [`runner`] spawns a CLI with a scrubbed environment ([`env`]),
//! a per-run baseline (reviewable/rejectable per hunk with `mn_claude::review`),
//! a time limit and process-group Stop. Tauri wiring lives in `src-tauri`.

pub mod antigravity;
pub mod api;
pub mod backend;
pub mod brief;
pub mod builtin;
pub mod claude;
pub mod codex;
pub mod custom;
pub mod detect;
pub mod env;
pub mod event;
pub mod history;
pub mod mentions;
pub mod presets;
pub mod quota;
pub mod result;
pub mod roles;
pub mod roster;
pub mod route;
pub mod runner;
pub mod store;

pub use backend::{AgentBackend, AgentKind, AgentRef, RunMode, RunRequest, Vendor};
pub use event::{AgentEvent, ErrorKind};
pub use roles::{Role, RoleAssignments};
pub use route::{resolve, ResolveCx, Resolution};

/// Status of a finished run.
pub fn outcome_status(out: &runner::RunOutcome) -> history::RunStatus {
    if out.cancelled {
        history::RunStatus::Cancelled
    } else if out.summary.ok == Some(true) {
        history::RunStatus::Ok
    } else {
        history::RunStatus::Error
    }
}
