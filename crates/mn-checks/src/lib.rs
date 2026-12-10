//! Named project checks (self-hosting roadmap, S4).
//!
//! A check is a command line the user saved in `.maker/config.json`
//! ([`mn_config::Check`]). This crate has the parts that need no app:
//!
//! - [`suggest`]: propose checks from the files a project has. Suggestions are
//!   only ever shown; nothing runs until the user saves them into the config.
//! - [`parse`]: turn the output of common tools (`tsc`, `svelte-check`,
//!   `vitest`, `cargo`/`rustc`, anything GCC-shaped) into
//!   [`mn_build::Diagnostic`]s. The line-based formats and the user's
//!   `error_regex` go through `mn-build`'s parser.
//! - [`run`]: run one check with a timeout and cancellation, one run per check
//!   at a time, and keep the last result of each check for the session.

pub mod parse;
pub mod run;
pub mod suggest;

pub use mn_build::{Diagnostic, Severity};
pub use mn_config::Check;
pub use run::{CheckResult, Event, RunError, Runner, RunningInfo, Status};
pub use suggest::{missing, suggest};
