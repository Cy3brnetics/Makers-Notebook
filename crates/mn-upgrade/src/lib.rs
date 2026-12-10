//! Self-upgrade (self-hosting roadmap, S5): the app rebuilds itself from its
//! own source checkout, tests the new binary, switches to it and rolls back
//! when the new one does not come up.
//!
//! Nothing in this crate knows about Tauri, so all of it runs in tests with
//! stand-in binaries in temporary folders:
//!
//! - [`detect`]: is the open project the app's own source, and was the running
//!   executable built from it? Packaged installs never qualify.
//! - [`machine`]: the phases of an upgrade as a pure state machine.
//! - [`store`]: the saved previous build in `.maker/cache/upgrade/previous/`.
//! - [`boot`]: what a freshly started instance reports (self-test result,
//!   health marker) and how that report is judged.
//! - [`engine`]: runs the machine with real processes: build commands,
//!   the self-test child, the detached new instance and the watchdog.
//! - [`live`]: a live-reload session (`npx tauri dev`) next to the running app.
//!
//! An upgrade starts only when the app's own interface asks for it after the
//! user confirmed. There is no tool, key or event that starts one.

pub mod boot;
pub mod detect;
pub mod engine;
pub mod live;
pub mod machine;
pub mod store;

pub use detect::{detect, Checkout, NotOffered};
pub use engine::{Engine, Notice, Setup};
pub use machine::{Mode, Outcome, Phase, State};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
