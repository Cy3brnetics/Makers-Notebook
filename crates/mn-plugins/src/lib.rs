//! Plugins for Maker's Notebook (ADR 0026).
//!
//! - [`manifest`]: `plugin.json` types, the capability list and validation.
//! - [`discover`]: project and user plugin folders, content hashes.
//! - [`approval`]: pinned approvals, dev mode and the quarantine state machine.
//! - [`runtime`]: the QuickJS logic tier and the capability-checked [`runtime::dispatch`]
//!   shared with the UI bridge.
//! - [`scaffold`]: working skeletons for new plugins.
//! - [`skills`]: the `maker-plugin` agent skill and project skills.
//! - [`ui_shim`]: `/_mn/ui.js` and the iframe message types.
//! - [`evolve`]: plugins Blade writes and improves: the per-plugin test harness,
//!   proposals with diffs, versioned history with rollback, usage signals and
//!   the "find one small thing" suggestion finders.

pub mod approval;
pub mod discover;
pub mod evolve;
pub mod manifest;
pub mod runtime;
pub mod scaffold;
pub mod skills;
pub mod ui_shim;

pub use approval::{ApprovalStore, PluginState};
pub use discover::{discover, PluginRecord, Scope};
pub use manifest::{describe_cap, Manifest, ValidationError};
pub use runtime::{dispatch, Caps, Host, Runtime, CALL_TIMEOUT, TOOL_TIMEOUT};
