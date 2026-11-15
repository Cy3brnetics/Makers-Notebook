//! File sync between a project folder and a self-hosted hub (ADR 0017).
//!
//! - [`rules`]: what may sync (never-synced paths, VCS ownership, includes).
//! - [`scan`]: hash the local files that pass the rules.
//! - [`plan`]: three-way comparison (local, base, remote) → actions.
//! - [`client`]: run one sync pass against a [`Remote`].
//! - [`store`]: the hub's storage (plain files + revision log + old versions).
//! - [`merge`]: three-way text merge and conflict-copy names.

pub mod client;
#[cfg(feature = "http")]
pub mod http;
pub mod merge;
pub mod plan;
pub mod rules;
pub mod scan;
pub mod store;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use client::{sync_held, sync_once, Report};
pub use rules::{Rules, SyncConfig, VcsKind};
pub use store::Store;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("bad path: {0}")]
    BadPath(String),
    #[error("{0}")]
    Remote(String),
    #[error("{0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// BLAKE3 of the content, lowercase hex.
pub fn hash_bytes(b: &[u8]) -> String {
    blake3::hash(b).to_hex().to_string()
}

/// One file on the hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFile {
    pub hash: String,
    pub size: u64,
    pub rev: u64,
}

/// The hub's current view of a project.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteManifest {
    pub rev: u64,
    pub files: BTreeMap<String, RemoteFile>,
}

/// Outcome of a conditional write on the hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PutResult {
    Ok { rev: u64 },
    /// The hub's current hash differs from the client's base.
    Conflict { current: Option<String> },
    /// Sent without data and the hub has no blob with that hash.
    NeedData,
}

/// What a client needs from the hub. The HTTP client in the app and the
/// in-process [`store::Store`] both implement it.
pub trait Remote {
    fn manifest(&mut self) -> Result<RemoteManifest>;
    fn get(&mut self, path: &str) -> Result<Vec<u8>>;
    /// An old version by hash (for three-way merges); `None` if pruned.
    fn blob(&mut self, hash: &str) -> Result<Option<Vec<u8>>>;
    /// Conditional write. `if_match`: `None` = must not exist, else the
    /// expected current hash. `data: None` asks the hub to reuse a blob it
    /// already has (renames, copies).
    fn put(&mut self, path: &str, hash: &str, data: Option<&[u8]>, if_match: Option<&str>) -> Result<PutResult>;
    fn delete(&mut self, path: &str, if_match: &str) -> Result<PutResult>;
}

/// Check a project-relative path from anywhere (disk or network): forward
/// slashes, no empty, `.` or `..` components, not absolute, no NUL or
/// backslash.
pub fn check_path(p: &str) -> Result<()> {
    let bad = p.is_empty()
        || p.starts_with('/')
        || p.contains('\\')
        || p.contains('\0')
        || p.split('/').any(|c| c.is_empty() || c == "." || c == "..")
        || (p.len() > 1 && p.as_bytes()[1] == b':');
    if bad {
        Err(Error::BadPath(p.to_string()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        for ok in ["a.md", "notes/x y.md", ".maker/config.json"] {
            assert!(check_path(ok).is_ok(), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x", "a/../b", "a//b", "a\\b", "C:/x", "a/./b", "a/"] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
    }
}
