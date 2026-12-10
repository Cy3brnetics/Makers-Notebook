//! Wiki manager and offline wiki viewer (see `docs/wiki-manager.md`).
//!
//! - [`registry`]: the app-level list of wiki sources (project wikis, shared
//!   vaults, ZIM archives) with privacy levels.
//! - [`hub`]: all enabled sources loaded together; cross-source link
//!   resolution (`[[Page]]` local first, `[[source:Page]]` qualified), the
//!   link graph and visibility rules (human vs AI, own project vs others).
//! - [`checks`], [`rename`], [`index`], [`search`], [`graph`], [`export`],
//!   [`gitsync`]: the manager features.
//! - [`zim`]: a pure-Rust Kiwix ZIM reader with a strict HTML sanitizer.
//! - [`tools`]: AI tool handlers; [`service`]: one function per Tauri command.

pub mod checks;
pub mod export;
pub mod gitsync;
pub mod graph;
pub mod hub;
pub mod index;
pub mod links;
pub mod mdhtml;
pub mod page;
pub mod reader;
pub mod registry;
pub mod rename;
pub mod search;
pub mod service;
pub mod source;
pub mod tools;
pub mod util;
pub mod zim;

pub use hub::{Access, Audience, Hub, PageRef, View};
pub use registry::{Privacy, Registry, Source, SourceKind};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Io(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("changed on disk since the preview: {0}")]
    Conflict(String),
    #[error(transparent)]
    Zim(#[from] zim::ZimError),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}
