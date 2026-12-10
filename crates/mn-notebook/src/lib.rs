//! Executable Markdown notebooks (roadmap Phase 12, ADR 0023).

pub mod caps;
pub mod cells;
pub mod kernel;
pub mod sandbox;
pub mod embed;
pub mod http;
pub mod session;

use std::sync::atomic::{AtomicU64, Ordering};

static ABORT: AtomicU64 = AtomicU64::new(0);

/// Stop everything now (the panic switch): kill every kernel process and
/// interrupt every embedded engine mid-cell. Returns the processes killed.
pub fn abort_all() -> usize {
    ABORT.fetch_add(1, Ordering::SeqCst);
    kernel::kill_all()
}

pub(crate) fn abort_generation() -> u64 {
    ABORT.load(Ordering::SeqCst)
}

pub use session::{RunResult, Session};
