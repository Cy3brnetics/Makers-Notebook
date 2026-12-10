//! Squirrel: a container manager for the human (Portainer/Dockge/Lazydocker
//! class) inside Maker's Notebook.
//!
//! **No AI anywhere.** Everything here is deterministic code: no model
//! calls, and nothing is registered as an AI gateway tool, so agents cannot
//! see or control containers through Squirrel.
//!
//! - [`http`]: hand-written HTTP/1.1 (chunked both ways, upgrades, caps, timeouts)
//! - [`transport`], [`ssh`]: local unix socket / Podman socket / named pipe;
//!   SSH stream-local channel or `docker system dial-stdio` over SSH
//! - [`engine`]: version-negotiated Engine API client
//! - [`mux`]: multiplexed stdout/stderr log frames and log lines
//! - [`validate`]: allow-list validation of every identifier
//! - [`hub`]: hosts, actions, streams, confirmations, audit — the one entry
//!   point the app shell calls (`Hub::call(cmd, args)`)

pub mod alerts;
pub mod audit;
pub mod cleanup;
pub mod compose;
pub mod confirm;
pub mod containers;
pub mod engine;
pub mod error;
pub mod hub;
pub mod http;
pub mod images;
pub mod model;
pub mod mux;
pub mod registry;
pub mod security;
pub mod ssh;
pub mod storage;
pub mod stats;
pub mod time;
pub mod transport;
pub mod validate;

pub use error::{Result, SquirrelError};
pub use hub::{EventSink, Hub, HubConfig, SshProfiles, SshTarget};
