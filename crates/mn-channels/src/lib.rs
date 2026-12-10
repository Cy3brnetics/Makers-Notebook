//! # mn-channels
//!
//! Reach BLADE from a phone: Telegram, Matrix ([`matrix`]), Signal through
//! signal-cli ([`signal`]) and an email digest over SMTP ([`email`]), all
//! behind the same [`Channel`] trait. Channels without buttons share
//! [`later`] (buttons as text replies).
//!
//! - [`Channel`]: poll for messages, send text with buttons, answer a
//!   button press, download a file. One implementation per service.
//! - [`telegram`]: the Bot API over long polling (`ureq`). The token is
//!   passed in by the host (it lives in the key vault) and is scrubbed from
//!   every error message.
//! - [`router::Router`]: the security core. Strangers get nothing
//!   ([`allow`]), pairing uses a one-time code ([`pairing`]), every
//!   state-changing command needs a confirm button that expires
//!   ([`confirm`]), free text goes through the same guard and constitution
//!   as chat ([`screen`]), and senders are rate limited ([`limit`]).
//! - [`command`]: the hard-coded command table (no model needed).
//! - [`driver`]: the long-poll loop with backoff on errors.
//! - [`localhttp`]: a tiny HTTP/1.1 server for loopback APIs and tests.
//! - [`testing`]: a mock Telegram server for tests (no real network).
//!
//! Time is always passed in (`now_ms`), so tests are deterministic.

pub mod allow;
pub mod command;
pub mod confirm;
pub mod driver;
pub mod email;
pub mod events;
pub mod later;
pub mod limit;
pub mod localhttp;
pub mod matrix;
pub mod pairing;
pub mod router;
pub mod screen;
pub mod signal;
pub mod telegram;
pub mod testing;

use serde::{Deserialize, Serialize};

pub use router::{ChatReply, ChatRequest, Host, Intent, Router, Transcriber, WantedTool};

/// One button under a message. `data` comes back in [`Kind::Button`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    pub data: String,
}

/// A file attached to a message (for now: voice notes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub id: String,
    pub mime: String,
    pub size: Option<u64>,
    pub duration_secs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    Text { text: String },
    Voice { file: FileRef },
    /// A press on one of our buttons.
    Button { callback_id: String, data: String, message_id: Option<i64> },
    /// Anything else (stickers, photos, …): ignored.
    Other,
}

/// One incoming update, already reduced to what the router needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Incoming {
    /// `telegram`, `matrix`, …
    pub channel: String,
    /// The sender's stable id. For Telegram: the numeric user id as text.
    pub sender: String,
    /// Display name, for the allowlist and the event log only.
    pub sender_name: String,
    /// Where to reply.
    pub chat: String,
    /// Telegram: only private chats are answered.
    pub private: bool,
    pub kind: Kind,
}

/// One message to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    pub chat: String,
    pub text: String,
    pub buttons: Vec<Button>,
}

impl Outgoing {
    pub fn text(chat: &str, text: impl Into<String>) -> Self {
        Outgoing { chat: chat.to_string(), text: text.into(), buttons: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelError {
    /// Network or HTTP failure; retry with backoff.
    Transport(String),
    /// The service rejected our credentials (bad or revoked token).
    Unauthorized,
    /// Another client is polling the same bot (Telegram 409).
    Conflict,
    /// The service answered, but with an error.
    Api(String),
    /// Too large, wrong type, …
    Refused(String),
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelError::Transport(e) => write!(f, "network error: {e}"),
            ChannelError::Unauthorized => write!(f, "the bot token was refused"),
            ChannelError::Conflict => write!(f, "another program is reading this bot's messages"),
            ChannelError::Api(e) => write!(f, "the service said: {e}"),
            ChannelError::Refused(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ChannelError {}

/// A messaging service. Designed so Matrix (sync API), Signal (signal-cli
/// JSON-RPC) and email (IMAP in, SMTP out) fit: each reduces its updates to
/// [`Incoming`] and sends plain text plus optional buttons (services without
/// buttons render them as "reply YES 1234" lines; see [`later`]).
pub trait Channel: Send {
    /// `telegram`, `matrix`, `signal`, `email`.
    fn id(&self) -> &str;
    /// Wait for new messages (long poll). May return an empty list.
    fn poll(&mut self) -> Result<Vec<Incoming>, ChannelError>;
    /// Send one message; returns the service's message id when it has one.
    fn send(&self, msg: &Outgoing) -> Result<Option<i64>, ChannelError>;
    /// Acknowledge a button press (stops the spinner on the phone).
    fn ack_button(&self, callback_id: &str, text: &str) -> Result<(), ChannelError>;
    /// Remove the buttons from a message we sent (after use or expiry).
    fn clear_buttons(&self, chat: &str, message_id: i64) -> Result<(), ChannelError>;
    /// Download an attachment, capped at `max_bytes`.
    fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, ChannelError>;
    /// Where polling resumes after a restart (Telegram `offset`), to persist.
    fn cursor(&self) -> Option<i64> {
        None
    }
}

/// Cut text to `n` characters with an ellipsis.
pub fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

/// Write a file atomically with mode 0600 (state files; never the token).
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)
}
