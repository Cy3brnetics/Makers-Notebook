//! Hardened Response Vault and selective note encryption (Phase 8,
//! `roadmap-detailed.md` §3.13.3 and §3.4.3 layer 2).
//!
//! # Threat model (scoped)
//!
//! The vault protects stored data **at rest and after lock**: offline disk
//! access, stolen backups, a synced or committed project folder, casual
//! scraping of files. It does **not** protect against malware running as the
//! same user while the vault is unlocked: such malware can read process
//! memory, the webview and the UI. `mlock` and `zeroize` shrink the window in
//! which key and plaintext sit in memory or swap; they do not remove it.
//! Nothing here is "unbreakable"; a weak passphrase is weak (Argon2id slows
//! guessing, it does not stop it).
//!
//! # Design
//!
//! * One random 256-bit **data key** (DK) encrypts everything. It never
//!   touches disk in the clear.
//! * The DK is wrapped by a **key-encryption key** derived from the
//!   passphrase with Argon2id (default 64 MiB, 3 passes, 1 lane), and
//!   separately by a **recovery key** (160 random bits, shown once). Either
//!   unlocks. Changing the passphrase re-wraps only the DK, so no record or
//!   note is re-encrypted.
//! * Cipher: ChaCha20-Poly1305 (AEAD) with a random 96-bit nonce per record,
//!   the authenticated header as AAD. A wrong key and a modified byte are
//!   indistinguishable on purpose ([`VaultError::Auth`]).
//! * Records are zstd-compressed, then encrypted ([`store`]). Compressing
//!   secrets before encryption leaks approximate plaintext length, as always.
//! * Notes ([`note`]) are text-armored so the file stays a plain, diffable
//!   file; they are not compressed.
//! * Keys live in [`DataKey`]: page-locked on a best-effort basis (`mlock`
//!   on Unix; silently skipped when unavailable or over `RLIMIT_MEMLOCK`),
//!   zeroed on drop. Decrypted data is returned as [`Secret`], zeroed on drop.
//!   Copies made by callers, the OS, the allocator inside zstd/Argon2, or the
//!   webview are outside our control.
//!
//! # Not built
//!
//! FIDO2 / YubiKey key tokens and the microVM / enclave key daemon
//! (§3.13.3 modes 1 and 3) are not implemented; the latter is deferred to
//! Phase 13. Only the passphrase mode exists.

pub mod keyring;
pub mod note;
mod crypto;
pub mod store;

pub use crypto::{shred_file, shred_in_place, DataKey, KdfParams, Secret};
pub use keyring::{Keyring, RecoveryKey};
pub use store::{RecordMeta, Vault};

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// Wrong passphrase or recovery key, or the data was modified.
    #[error("wrong passphrase or recovery key, or the data was tampered with")]
    Auth,
    #[error("the vault is locked")]
    Locked,
    #[error("passphrase must be at least {0} characters")]
    WeakPassphrase(usize),
    #[error("invalid format: {0}")]
    Format(String),
    #[error("this was encrypted under a different key set (key id {0})")]
    KeyMismatch(String),
    #[error("no such record")]
    NotFound,
    #[error("no recovery key is set")]
    NoRecovery,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, VaultError>;

/// Minimum passphrase length (characters).
pub const MIN_PASSPHRASE_CHARS: usize = 8;
