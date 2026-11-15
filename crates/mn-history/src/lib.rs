//! Local file history ("micro-versioning", roadmap Phase 1) and project
//! snapshots (Backup & Snapshot Manager).
//!
//! Both live outside the project (the app's data dir) so they never end up
//! in version control.

pub mod backup;
pub mod history;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("corrupt history: {0}")]
    Corrupt(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, HistoryError>;

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Short stable id for a path or project root.
pub fn key(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex()[..16].to_string()
}
