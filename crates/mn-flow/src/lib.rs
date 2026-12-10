//! # mn-flow
//!
//! Visual automation flows for Maker's Notebook: n8n / Node-RED style node
//! graphs (and a Scratch-style block view of the same flow in the frontend)
//! that compose AI loops, gateway tools, human checkpoints and events.
//!
//! - [`model`]: the flow file (`flows/<name>.flow.json`): versioned, sorted,
//!   one line per node/edge where it fits, so git diffs read well.
//! - [`catalog`]: the hard-coded node catalog (params, typed ports, block
//!   shapes, sample payloads) and the loop recipes.
//! - [`caps`] / [`grants`]: capabilities (roadmap §3.18.3a). New and imported
//!   flows start with none; only the user grants; grants are bound to this
//!   machine by a ledger; unattended runs never actuate.
//! - [`exec`]: the executor. Pure and deterministic: tools, models, clock,
//!   notifications, approvals, scripts and delegation sit behind traits.
//!   Event-driven activation queue, structured scopes for loops/try/retry,
//!   timers, limits, cancellation, debugger records, journal replay.
//! - [`triggers`]: event matching, cron schedules (local time), webhook gate,
//!   per-flow trigger queue.
//! - [`ops`] / [`validate`]: typed edits for AI builders with nearest-name
//!   suggestions, the compact schema for small models, the flow summary.
//! - [`starters`]: ready-made flows. [`store`]: files and run records.
//! - [`expr`]: the closed expression/template language (no eval).
//! - [`view`]: what the editor shows for a flow (grants, report, problems).
//!
//! No network, no async, no model calls of its own.

pub mod caps;
pub mod catalog;
pub mod exec;
pub mod expr;
pub mod grants;
pub mod json;
pub mod model;
pub mod ops;
pub mod starters;
pub mod store;
pub mod testing;
pub mod triggers;
pub mod validate;
pub mod view;

mod names;

// Linked only for the contract test (feature `mn-loop-contract`); the
// library never calls mn-loop (models sit behind `exec::ModelRunner`).
#[cfg(feature = "mn-loop-contract")]
use mn_loop as _;

pub use caps::{Capabilities, Capability};
pub use catalog::{Safety, ToolMeta};
pub use model::{export_flow, import_flow, Edge, Flow, Limits, Node, PortRef, SubFlow, FLOW_EXT, FLOW_SCHEMA_VERSION};
