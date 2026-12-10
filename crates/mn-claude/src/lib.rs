//! Self-hosting roadmap S2: Claude Code as an agent the app understands.
//!
//! This crate is the pure part: how the `claude` command line is built
//! ([`args`]), how its `--output-format stream-json` lines become events
//! ([`events`]), what is remembered about a run ([`history`]) and the MCP
//! tool that answers its permission requests ([`permission`]). Spawning the
//! process and talking to the UI live in `src-tauri/src/claude.rs`.
//!
//! S3 adds review per run: [`baseline`] records the project before a run
//! and what differs after it, and [`review`] turns that into a diff whose
//! hunks can be rejected.

//!
//! S6 adds the guardrails: [`firewall`] turns the project's privacy policy
//! into deny rules for a run, [`budget`] holds the spending caps, [`audit`]
//! is the log of runs, and [`verify`] decides whether a run is verified by
//! the project's checks.

pub mod args;
pub mod audit;
pub mod baseline;
pub mod budget;
pub mod events;
pub mod firewall;
pub mod history;
pub mod permission;
pub mod review;
pub mod verify;
