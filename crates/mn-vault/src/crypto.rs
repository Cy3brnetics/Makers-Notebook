//! Primitives: Argon2id KDF, ChaCha20-Poly1305 seal/open, locked key memory,
//! best-effort file shredding.

use crate::{Result, VaultError};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::io::{Seek, Write};
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

pub(crate) const NONCE_LEN: usize = 12;

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::rng().fill_bytes(&mut b);
    b
}

/// Argon2id cost, stored in the (authenticated) header so it can be raised later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for KdfParams {
    /// 64 MiB, 3 passes, 1 lane (§3.4.3).
    fn default() -> Self {
        KdfParams { m_kib: 64 * 1024, t: 3, p: 1 }
    }
}

impl KdfParams {
    /// Cheap parameters for tests only.
    pub fn insecure_for_tests() -> Self {
        KdfParams { m_kib: 8, t: 1, p: 1 }
    }

    /// Reject values a hostile file could use to exhaust memory or time.
    pub(crate) fn validate(&self) -> Result<()> {
        if self.m_kib < 8 || self.m_kib > 1024 * 1024 || self.t == 0 || self.t > 16 || self.p == 0 || self.p > 16 {
            return Err(VaultError::Format("KDF parameters out of range".into()));
        }
        Ok(())
    }

    pub(crate) fn derive(&self, secret: &[u8], salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        self.validate()?;
        let params = argon2::Params::new(self.m_kib, self.t, self.p, Some(32)).map_err(|e| VaultError::Format(e.to_string()))?;
        let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut out = Zeroizing::new([0u8; 32]);
        a.hash_password_into(secret, salt, &mut *out).map_err(|e| VaultError::Format(e.to_string()))?;
        Ok(out)
    }
}

/// AEAD-seal `plaintext`. Returns `(nonce, ciphertext || tag)`.
pub(crate) fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<([u8; NONCE_LEN], Vec<u8>)> {
    let nonce = random::<NONCE_LEN>();
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad })
        .map_err(|_| VaultError::Format("encryption failed".into()))?;
    Ok((nonce, ct))
}

pub(crate) fn open(key: &[u8; 32], nonce: &[u8], aad: &[u8], ct: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if nonce.len() != NONCE_LEN {
        return Err(VaultError::Format("bad nonce length".into()));
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Auth)
}

/// Decrypted bytes. Zeroed on drop; deliberately not `Clone` or `Debug`.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Secret(Zeroizing::new(bytes))
    }
    pub(crate) fn from_zeroizing(z: Zeroizing<Vec<u8>>) -> Self {
        Secret(z)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn as_str(&self) -> std::result::Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.0)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The 256-bit data key: heap-pinned, page-locked when the OS allows, zeroed on drop.
pub struct DataKey {
    bytes: Box<[u8; 32]>,
    locked: bool,
}

impl DataKey {
    pub(crate) fn from_bytes(src: &[u8; 32]) -> Self {
        let mut bytes = Box::new([0u8; 32]);
        let locked = mlock(bytes.as_mut_ptr(), 32);
        bytes.copy_from_slice(src);
        DataKey { bytes, locked }
    }

    pub(crate) fn generate() -> Self {
        let mut tmp = Zeroizing::new(random::<32>());
        let k = Self::from_bytes(&tmp);
        tmp.zeroize();
        k
    }

    pub(crate) fn expose(&self) -> &[u8; 32] {
        &self.bytes
    }

    /// Whether `mlock` succeeded (best effort; false is not an error).
    pub fn is_locked_in_memory(&self) -> bool {
        self.locked
    }

    /// Overwrite the key now (also happens on drop).
    pub fn zeroize_now(&mut self) {
        self.bytes.zeroize();
    }

    #[cfg(test)]
    pub(crate) fn is_zero(&self) -> bool {
        self.bytes.iter().all(|b| *b == 0)
    }
}

impl Drop for DataKey {
    fn drop(&mut self) {
        self.bytes.zeroize();
        if self.locked {
            munlock(self.bytes.as_mut_ptr(), 32);
        }
    }
}

#[cfg(unix)]
fn mlock(ptr: *mut u8, len: usize) -> bool {
    // SAFETY: ptr/len describe a live heap allocation owned by the caller.
    unsafe { libc::mlock(ptr as *const libc::c_void, len) == 0 }
}
#[cfg(unix)]
fn munlock(ptr: *mut u8, len: usize) {
    // SAFETY: as above.
    unsafe {
        libc::munlock(ptr as *const libc::c_void, len);
    }
}
// Windows: VirtualLock keeps the page in the working set so it is not paged out.
#[cfg(windows)]
fn mlock(ptr: *mut u8, len: usize) -> bool {
    // SAFETY: ptr/len describe a live heap allocation owned by the caller.
    unsafe { windows_sys::Win32::System::Memory::VirtualLock(ptr as *const core::ffi::c_void, len) != 0 }
}
#[cfg(windows)]
fn munlock(ptr: *mut u8, len: usize) {
    // SAFETY: as above.
    unsafe {
        windows_sys::Win32::System::Memory::VirtualUnlock(ptr as *const core::ffi::c_void, len);
    }
}
// Other targets: keys are zeroed on drop but may be paged.
#[cfg(not(any(unix, windows)))]
fn mlock(_ptr: *mut u8, _len: usize) -> bool {
    false
}
#[cfg(not(any(unix, windows)))]
fn munlock(_ptr: *mut u8, _len: usize) {}

/// Overwrite a file's contents with random bytes in place and sync, without removing it.
pub fn shred_in_place(path: &Path) -> std::io::Result<()> {
    let len = std::fs::metadata(path)?.len();
    let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.rewind()?;
    let mut left = len;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        rand::rng().fill_bytes(&mut buf[..n]);
        f.write_all(&buf[..n])?;
        left -= n as u64;
    }
    f.sync_all()
}

/// Best-effort shred: overwrite once with random data, sync, then unlink.
///
/// **This is not a guarantee.** On SSDs and flash (wear levelling, TRIM),
/// copy-on-write filesystems (btrfs, ZFS, APFS, ReFS), journaling filesystems,
/// snapshots, backups, and cloud-synced folders, the old blocks can survive
/// elsewhere. The protection that holds is encryption: a record whose key is
/// gone or whose ciphertext was never readable is safe regardless. For
/// hardware-level erasure use full-disk encryption and discard the device key.
pub fn shred_file(path: &Path) -> std::io::Result<()> {
    shred_in_place(path)?;
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroize_now_clears_the_key_bytes() {
        let mut k = DataKey::generate();
        assert!(!k.is_zero());
        // mlock may legitimately be unavailable (containers, RLIMIT_MEMLOCK): never an error.
        let _ = k.is_locked_in_memory();
        k.zeroize_now();
        assert!(k.is_zero());
    }

    #[test]
    fn kdf_rejects_hostile_params() {
        assert!(KdfParams { m_kib: u32::MAX, t: 1, p: 1 }.validate().is_err());
        assert!(KdfParams { m_kib: 8, t: 0, p: 1 }.validate().is_err());
        assert!(KdfParams::default().validate().is_ok());
    }
}
