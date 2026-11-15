//! Selective note encryption (`#encrypted`): the on-disk armor and the shared
//! "must this text stay out of indexes and AI context" checks.
//!
//! ```text
//! -----BEGIN MAKER ENCRYPTED NOTE-----
//! Version: 1
//! Key-Id: 0123456789abcdef
//! Cipher: ChaCha20-Poly1305
//!
//! <base64 of nonce(12) || ciphertext || tag(16), 64 columns>
//! -----END MAKER ENCRYPTED NOTE-----
//! ```
//!
//! The plaintext (the whole Markdown note, tags included) is encrypted under
//! the keyring's data key; the AAD binds the format version and key id, so a
//! header edit fails authentication. The file is ASCII text: it diffs, merges
//! and syncs like any other note. The path is deliberately not bound, so
//! renaming a note keeps it readable.

use crate::crypto::{open, seal, DataKey, Secret, NONCE_LEN};
use crate::{Result, VaultError};
use base64::{engine::general_purpose::STANDARD as B64, Engine};

pub const BEGIN: &str = "-----BEGIN MAKER ENCRYPTED NOTE-----";
pub const END: &str = "-----END MAKER ENCRYPTED NOTE-----";
const VERSION: u32 = 1;
const TAG: &str = "#encrypted";

/// True if `text` is an armored encrypted note. Leading whitespace and a BOM are ignored.
pub fn is_armored(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').trim_start().starts_with(BEGIN)
}

/// Byte version of [`is_armored`], for callers that have not decoded the file.
pub fn is_armored_bytes(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(256)];
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(head);
    let start = head.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(head.len());
    head[start..].starts_with(BEGIN.as_bytes())
}

/// True if the text carries the standalone `#encrypted` tag (not `#encryptedness`, `#encrypted-ish`).
pub fn has_encrypted_tag(text: &str) -> bool {
    text.match_indices(TAG).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + TAG.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
    })
}

/// The one check every reader must use before indexing a note or putting it
/// into a model context: armored files and `#encrypted`-tagged text are off limits.
pub fn is_protected(text: &str) -> bool {
    is_armored(text) || has_encrypted_tag(text)
}

fn aad(key_id: &str) -> Vec<u8> {
    format!("mn-note/v{VERSION}|{key_id}").into_bytes()
}

/// Encrypt a note into its armored form.
pub fn encrypt(key: &DataKey, key_id: &str, plaintext: &[u8]) -> Result<String> {
    let (nonce, ct) = seal(key.expose(), &aad(key_id), plaintext)?;
    let mut body = Vec::with_capacity(NONCE_LEN + ct.len());
    body.extend_from_slice(&nonce);
    body.extend_from_slice(&ct);
    let b64 = B64.encode(body);
    let mut out = format!("{BEGIN}\nVersion: {VERSION}\nKey-Id: {key_id}\nCipher: ChaCha20-Poly1305\n\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    Ok(out)
}

struct Parsed {
    version: u32,
    key_id: String,
    body: Vec<u8>,
}

fn parse(armored: &str) -> Result<Parsed> {
    let bad = |m: &str| VaultError::Format(m.to_string());
    let text = armored.trim_start_matches('\u{feff}').trim();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(BEGIN) {
        return Err(bad("not an encrypted note"));
    }
    let (mut version, mut key_id) = (None, None);
    for l in lines.by_ref() {
        let l = l.trim();
        if l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("Version:") {
            version = v.trim().parse::<u32>().ok();
        } else if let Some(v) = l.strip_prefix("Key-Id:") {
            key_id = Some(v.trim().to_string());
        }
    }
    let mut b64 = String::new();
    let mut ended = false;
    for l in lines {
        let l = l.trim();
        if l == END {
            ended = true;
            break;
        }
        b64.push_str(l);
    }
    if !ended {
        return Err(bad("missing end line (truncated file?)"));
    }
    let body = B64.decode(b64).map_err(|_| bad("corrupt base64 body"))?;
    Ok(Parsed { version: version.ok_or_else(|| bad("missing Version"))?, key_id: key_id.ok_or_else(|| bad("missing Key-Id"))?, body })
}

/// The key id named in the header (unauthenticated until [`decrypt`] succeeds).
pub fn key_id(armored: &str) -> Result<String> {
    Ok(parse(armored)?.key_id)
}

/// Decrypt an armored note. `expected_key_id` is the keyring's id.
pub fn decrypt(key: &DataKey, expected_key_id: &str, armored: &str) -> Result<Secret> {
    let p = parse(armored)?;
    if p.version != VERSION {
        return Err(VaultError::Format(format!("unsupported note version {}", p.version)));
    }
    if p.key_id != expected_key_id {
        return Err(VaultError::KeyMismatch(p.key_id));
    }
    if p.body.len() < NONCE_LEN + 16 {
        return Err(VaultError::Format("body too short".into()));
    }
    let (nonce, ct) = p.body.split_at(NONCE_LEN);
    Ok(Secret::from_zeroizing(open(key.expose(), nonce, &aad(&p.key_id), ct)?))
}
