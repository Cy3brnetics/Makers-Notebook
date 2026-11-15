//! Keys and record encryption for the vault.
//!
//! Passphrase mode: a random 32-byte master key, wrapped by a key derived
//! from the passphrase with Argon2id. Subkeys come from the master key with
//! HKDF-SHA256: one for AEAD, one for keyed chunk IDs (so equal chunks dedup
//! without revealing plaintext hashes).
//!
//! The [`KeyService`] trait lets the master key live elsewhere: the micro-VM
//! key daemon (`mn-enclave`) implements it, so the host never holds the key.

use crate::{Error, Result};
use aes_gcm::Aes256Gcm;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AeadKind {
    #[serde(rename = "chacha20poly1305")]
    ChaCha20Poly1305,
    #[serde(rename = "aes256gcm")]
    Aes256Gcm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KdfParams {
    pub alg: String,
    /// Memory in KiB.
    pub m: u32,
    pub t: u32,
    pub p: u32,
    pub salt: String,
}

impl KdfParams {
    pub fn new(m_kib: u32, t: u32) -> KdfParams {
        let mut salt = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        KdfParams { alg: "argon2id".into(), m: m_kib, t, p: 1, salt: base64::engine::general_purpose::STANDARD.encode(salt) }
    }

    pub fn derive(&self, passphrase: &str) -> Result<Zeroizing<[u8; 32]>> {
        if self.alg != "argon2id" {
            return Err(Error::Unsupported(format!("key derivation {}", self.alg)));
        }
        let salt = base64::engine::general_purpose::STANDARD.decode(&self.salt).map_err(|e| Error::Corrupt(e.to_string()))?;
        let params = argon2::Params::new(self.m, self.t, self.p, Some(32)).map_err(|e| Error::Unsupported(e.to_string()))?;
        let mut out = Zeroizing::new([0u8; 32]);
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(passphrase.as_bytes(), &salt, out.as_mut())
            .map_err(|e| Error::Unsupported(e.to_string()))?;
        Ok(out)
    }
}

pub fn seal_with(kind: AeadKind, key: &[u8; 32], aad: &[u8], pt: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let payload = Payload { msg: pt, aad };
    let ct = match kind {
        AeadKind::ChaCha20Poly1305 => ChaCha20Poly1305::new(key.into()).encrypt((&nonce).into(), payload),
        AeadKind::Aes256Gcm => Aes256Gcm::new(key.into()).encrypt((&nonce).into(), payload),
    }
    .expect("AEAD encryption cannot fail for in-memory buffers");
    [nonce.to_vec(), ct].concat()
}

pub fn open_with(kind: AeadKind, key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 12 + 16 {
        return Err(Error::Corrupt("sealed record too short".into()));
    }
    let (nonce, ct) = sealed.split_at(12);
    let payload = Payload { msg: ct, aad };
    match kind {
        AeadKind::ChaCha20Poly1305 => ChaCha20Poly1305::new(key.into()).decrypt(nonce.into(), payload),
        AeadKind::Aes256Gcm => Aes256Gcm::new(key.into()).decrypt(nonce.into(), payload),
    }
    .map_err(|_| Error::Corrupt("authentication failed (wrong key or damaged data)".into()))
}

fn hkdf(master: &[u8; 32], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(None, master).expand(info, out.as_mut()).expect("32 bytes is a valid HKDF length");
    out
}

/// Where the vault's keys live and how records are sealed.
pub trait KeyService: Send {
    /// Encrypt and authenticate `pt`, binding `aad`.
    fn seal(&mut self, aad: &[u8], pt: &[u8]) -> Result<Vec<u8>>;
    fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>>;
    /// Keyed ID of a chunk's plaintext (for deduplication).
    fn chunk_id(&mut self, data: &[u8]) -> Result<[u8; 32]>;
}

/// Keys held in this process (passphrase mode).
pub struct LocalKeys {
    kind: AeadKind,
    enc: Zeroizing<[u8; 32]>,
    id: Zeroizing<[u8; 32]>,
}

impl LocalKeys {
    pub fn from_master(kind: AeadKind, master: &[u8; 32]) -> LocalKeys {
        LocalKeys { kind, enc: hkdf(master, b"mn-projvault enc v1"), id: hkdf(master, b"mn-projvault chunk-id v1") }
    }
}

impl KeyService for LocalKeys {
    fn seal(&mut self, aad: &[u8], pt: &[u8]) -> Result<Vec<u8>> {
        Ok(seal_with(self.kind, &self.enc, aad, pt))
    }
    fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
        open_with(self.kind, &self.enc, aad, sealed)
    }
    fn chunk_id(&mut self, data: &[u8]) -> Result<[u8; 32]> {
        Ok(*blake3::keyed_hash(&self.id, data).as_bytes())
    }
}

/// No encryption: chunk IDs are plain BLAKE3.
pub struct NoKeys;

impl KeyService for NoKeys {
    fn seal(&mut self, _aad: &[u8], pt: &[u8]) -> Result<Vec<u8>> {
        Ok(pt.to_vec())
    }
    fn open(&mut self, _aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
    fn chunk_id(&mut self, data: &[u8]) -> Result<[u8; 32]> {
        Ok(*blake3::hash(data).as_bytes())
    }
}

const WRAP_AAD: &[u8] = b"mn-projvault master key v1";

/// New master key wrapped by `passphrase`. Returns (kdf, wrapped, keys).
pub fn new_master(kind: AeadKind, passphrase: &str, kdf: KdfParams) -> Result<(KdfParams, String, LocalKeys)> {
    let mut master = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng.fill_bytes(master.as_mut());
    let kek = kdf.derive(passphrase)?;
    let wrapped = seal_with(kind, &kek, WRAP_AAD, master.as_ref());
    Ok((kdf, base64::engine::general_purpose::STANDARD.encode(wrapped), LocalKeys::from_master(kind, &master)))
}

/// Unwrap the master key with `passphrase`.
pub fn unwrap_master(kind: AeadKind, passphrase: &str, kdf: &KdfParams, wrapped: &str) -> Result<LocalKeys> {
    let kek = kdf.derive(passphrase)?;
    let blob = base64::engine::general_purpose::STANDARD.decode(wrapped).map_err(|e| Error::Corrupt(e.to_string()))?;
    let master = Zeroizing::new(open_with(kind, &kek, WRAP_AAD, &blob).map_err(|_| Error::WrongPassphrase)?);
    let m: [u8; 32] = master.as_slice().try_into().map_err(|_| Error::Corrupt("master key length".into()))?;
    let m = Zeroizing::new(m);
    Ok(LocalKeys::from_master(kind, &m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_unwrap_and_wrong_passphrase() {
        let kdf = KdfParams::new(1024, 1);
        let (kdf, wrapped, mut keys) = new_master(AeadKind::ChaCha20Poly1305, "correct horse", kdf).unwrap();
        let sealed = keys.seal(b"aad", b"hello").unwrap();
        let mut again = unwrap_master(AeadKind::ChaCha20Poly1305, "correct horse", &kdf, &wrapped).unwrap();
        assert_eq!(again.open(b"aad", &sealed).unwrap(), b"hello");
        assert!(again.open(b"other aad", &sealed).is_err());
        assert_eq!(keys.chunk_id(b"x").unwrap(), again.chunk_id(b"x").unwrap());
        assert_ne!(keys.chunk_id(b"x").unwrap(), *blake3::hash(b"x").as_bytes(), "IDs are keyed");
        assert!(matches!(unwrap_master(AeadKind::ChaCha20Poly1305, "wrong", &kdf, &wrapped), Err(Error::WrongPassphrase)));
    }

    #[test]
    fn aes_gcm_round_trip() {
        let k = [7u8; 32];
        let s = seal_with(AeadKind::Aes256Gcm, &k, b"a", b"data");
        assert_eq!(open_with(AeadKind::Aes256Gcm, &k, b"a", &s).unwrap(), b"data");
        let mut bad = s.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(open_with(AeadKind::Aes256Gcm, &k, b"a", &bad).is_err());
    }
}
