//! One error type for the whole crate. Messages are written for the person
//! using the app: they name the thing, the limit or the reason.

#[derive(Debug, thiserror::Error)]
pub enum SquirrelError {
    /// A value from the UI failed validation (never sent anywhere).
    #[error("{0}")]
    Invalid(String),
    /// The engine answered with an error status.
    #[error("{message} (engine status {status})")]
    Engine { status: u16, message: String },
    #[error("timed out: {0}")]
    Timeout(String),
    #[error("{what} is over the {limit}-byte limit")]
    TooLarge { what: String, limit: usize },
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("cannot connect: {0}")]
    Connect(String),
    #[error("ssh: {0}")]
    Ssh(String),
    /// A safety rule said no (read-only host, missing confirmation, in use…).
    #[error("{0}")]
    Refused(String),
    #[error("bad JSON from the engine: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

impl SquirrelError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        SquirrelError::Invalid(msg.into())
    }

    pub fn refused(msg: impl Into<String>) -> Self {
        SquirrelError::Refused(msg.into())
    }

    /// The engine said the object does not exist.
    pub fn is_not_found(&self) -> bool {
        matches!(self, SquirrelError::Engine { status: 404, .. })
    }
}

pub type Result<T> = std::result::Result<T, SquirrelError>;
