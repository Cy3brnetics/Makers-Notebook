//! Phase 8e: Layer-2 tool gateway (typed tools, schema validation, safety
//! classes, per-session approvals, device safety profiles, audit trail),
//! an MCP server over JSON-RPC, and an MCP client for external servers.
//! See roadmap section 3.13.2.

pub mod audit;
pub mod builtin;
pub mod checks;
pub mod client;
pub mod controls;
pub mod external;
mod gateway;
pub mod http;
pub mod net;
pub mod profile;
pub mod schema;
pub mod server;
pub mod tool;
pub mod ui;

pub use controls::{ControlsPatch, ModeChange, ModeTarget, ToolControls, ToolMode};
pub use gateway::{ApprovalInfo, ApprovalRequest, Approver, CallOpts, DenyAll, Gateway, DEFAULT_IDLE};
pub use tool::{DeviceRef, Limit, LimitKind, Safety, Session, Source, ToolError, ToolInfo, ToolSpec};

#[cfg(test)]
mod tests;
