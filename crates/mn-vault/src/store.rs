//! Record store for the Hardened Response Vault.
//!
//! # Layout (one file per record)
//!
//! ```text
//! <dir>/vault.json            Keyring (wrapped data key, KDF params)
//! <dir>/records/<id>.mnr      one record
//! ```
//!
//! Record file: `"MNVR" | ver(1) | key_id(8) | id(16) | created_ms(u64 LE)`
//! (37 header bytes, authenticated as AAD) `| nonce(12) | ciphertext+tag`,
//! where the plaintext is `zstd(data)`.
//!
//! **Why a file per record rather than an append log:** retention and
//! shredding need to destroy individual records. In an append log that means
//! rewriting the whole log (and the old copy lingers on the medium), whereas
//! a file can be overwritten and unlinked on its own; a torn write corrupts one
//! record, not the store; and records can be listed and aged without the key.
//! The cost is more small files, which is fine for prompt/response volumes.
//! Because the timestamp is in the (authenticated) header, retention works
//! while the vault is locked. The id and timestamp are therefore visible
//! metadata; contents are not.
//!
//! Default location: the app data directory, not the project folder, so the
//! vault is not committed or synced with the project.

use crate::crypto::{open, random, seal, shred_file, DataKey, KdfParams, Secret, NONCE_LEN};
use crate::keyring::{hex, write_atomic, Keyring, RecoveryKey};
use crate::{Result, VaultError};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"MNVR";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 1 + 8 + 16 + 8;
/// Upper bound for a decompressed record (guards against decompression bombs).
const MAX_PLAINTEXT: usize = 64 * 1024 * 1024;
const DAY_MS: u64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordMeta {
    pub id: String,
    pub created_ms: u64,
}

pub struct Vault {
    dir: PathBuf,
    keyring: Keyring,
    key: Option<DataKey>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Vault {
    fn keyring_path(dir: &Path) -> PathBuf {
        dir.join("vault.json")
    }
    fn records_dir(&self) -> PathBuf {
        self.dir.join("records")
    }

    pub fn exists(dir: &Path) -> bool {
        Self::keyring_path(dir).is_file()
    }

    /// Create a new vault, unlocked. The recovery key is returned once.
    pub fn create(dir: &Path, passphrase: &str, kdf: KdfParams) -> Result<(Vault, RecoveryKey)> {
        if Self::exists(dir) {
            return Err(VaultError::Format("a vault already exists here".into()));
        }
        let (keyring, key, rk) = Keyring::create(passphrase, kdf)?;
        std::fs::create_dir_all(dir.join("records"))?;
        keyring.save(&Self::keyring_path(dir))?;
        Ok((Vault { dir: dir.to_path_buf(), keyring, key: Some(key) }, rk))
    }

    /// Open an existing vault, locked.
    pub fn open(dir: &Path) -> Result<Vault> {
        let keyring = Keyring::load(&Self::keyring_path(dir))?;
        Ok(Vault { dir: dir.to_path_buf(), keyring, key: None })
    }

    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    pub fn keyring(&self) -> &Keyring {
        &self.keyring
    }

    pub fn unlock(&mut self, passphrase: &str) -> Result<()> {
        self.key = Some(self.keyring.unlock(passphrase)?);
        Ok(())
    }

    pub fn unlock_with_recovery(&mut self, recovery_key: &str) -> Result<()> {
        self.key = Some(self.keyring.unlock_with_recovery(recovery_key)?);
        Ok(())
    }

    /// Zero and drop the data key.
    pub fn lock(&mut self) {
        if let Some(mut k) = self.key.take() {
            k.zeroize_now();
        }
    }

    /// Emergency switch: same as [`lock`](Self::lock). Keys are zeroed in place first.
    /// (Plaintext handed out as [`Secret`] is owned, and zeroed, by its holders.)
    pub fn panic(&mut self) {
        self.lock();
    }

    pub fn change_passphrase(&mut self, old: &str, new: &str) -> Result<()> {
        self.keyring.change_passphrase(old, new)?;
        self.keyring.save(&Self::keyring_path(&self.dir))
    }

    /// Forgotten passphrase: set a new one with the recovery key; leaves the vault unlocked.
    pub fn reset_passphrase_with_recovery(&mut self, recovery_key: &str, new: &str) -> Result<()> {
        self.keyring.reset_passphrase_with_recovery(recovery_key, new)?;
        self.keyring.save(&Self::keyring_path(&self.dir))?;
        self.unlock_with_recovery(recovery_key)
    }

    fn key(&self) -> Result<&DataKey> {
        self.key.as_ref().ok_or(VaultError::Locked)
    }

    /// Store `data` as a new record. Returns its id.
    pub fn put(&self, data: &[u8]) -> Result<String> {
        self.put_at(data, now_ms())
    }

    pub fn put_at(&self, data: &[u8], created_ms: u64) -> Result<String> {
        let key = self.key()?;
        let id_raw = random::<16>();
        let id = hex(&id_raw);
        let mut header = Vec::with_capacity(HEADER_LEN);
        header.extend_from_slice(MAGIC);
        header.push(VERSION);
        header.extend_from_slice(&decode_hex8(self.keyring.key_id())?);
        header.extend_from_slice(&id_raw);
        header.extend_from_slice(&created_ms.to_le_bytes());
        let compressed = zeroize::Zeroizing::new(zstd::bulk::compress(data, 3)?);
        let (nonce, ct) = seal(key.expose(), &header, &compressed)?;
        let mut file = header;
        file.extend_from_slice(&nonce);
        file.extend_from_slice(&ct);
        std::fs::create_dir_all(self.records_dir())?;
        write_atomic(&self.records_dir().join(format!("{id}.mnr")), &file)?;
        Ok(id)
    }

    pub fn get(&self, id: &str) -> Result<Secret> {
        let key = self.key()?;
        if !valid_id(id) {
            return Err(VaultError::NotFound);
        }
        let bytes = std::fs::read(self.records_dir().join(format!("{id}.mnr"))).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VaultError::NotFound
            } else {
                e.into()
            }
        })?;
        if bytes.len() < HEADER_LEN + NONCE_LEN + 16 || &bytes[..4] != MAGIC {
            return Err(VaultError::Format("not a vault record".into()));
        }
        if bytes[4] != VERSION {
            return Err(VaultError::Format(format!("unsupported record version {}", bytes[4])));
        }
        if bytes[5..13] != decode_hex8(self.keyring.key_id())? {
            return Err(VaultError::KeyMismatch(hex(&bytes[5..13])));
        }
        // The file name must match the authenticated id, or records could be swapped.
        if hex(&bytes[13..29]) != id {
            return Err(VaultError::Auth);
        }
        let (header, rest) = bytes.split_at(HEADER_LEN);
        let (nonce, ct) = rest.split_at(NONCE_LEN);
        let compressed = open(key.expose(), nonce, header, ct)?;
        let plain = zeroize::Zeroizing::new(zstd::bulk::decompress(&compressed, MAX_PLAINTEXT)?);
        Ok(Secret::new(plain.to_vec()))
    }

    /// Records, oldest first. Readable while locked; unreadable files are skipped.
    pub fn list(&self) -> Result<Vec<RecordMeta>> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.records_dir()) else { return Ok(out) };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".mnr") else { continue };
            if !valid_id(id) {
                continue;
            }
            let Ok(h) = read_header(&e.path()) else { continue };
            out.push(RecordMeta { id: id.to_string(), created_ms: h });
        }
        out.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Delete one record (shredded, best effort: see [`shred_file`]).
    pub fn delete(&self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(VaultError::NotFound);
        }
        shred_file(&self.records_dir().join(format!("{id}.mnr"))).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VaultError::NotFound
            } else {
                e.into()
            }
        })
    }

    /// Retention: delete records older than `days` days at time `now_ms`,
    /// never touching the ids in `protected` (credentials such as API keys
    /// live in the same store and must survive retention).
    /// Works while locked. Returns the number deleted.
    pub fn purge_older_than(&self, days: u32, now_ms: u64, protected: &[String]) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(days as u64 * DAY_MS);
        let mut n = 0;
        for m in self.list()? {
            if m.created_ms < cutoff && !protected.contains(&m.id) {
                self.delete(&m.id)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

fn decode_hex8(s: &str) -> Result<[u8; 8]> {
    let mut out = [0u8; 8];
    if s.len() != 16 {
        return Err(VaultError::Format("bad key id".into()));
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| VaultError::Format("bad key id".into()))?;
    }
    Ok(out)
}

fn read_header(path: &Path) -> Result<u64> {
    use std::io::Read;
    let mut h = [0u8; HEADER_LEN];
    std::fs::File::open(path)?.read_exact(&mut h)?;
    if &h[..4] != MAGIC {
        return Err(VaultError::Format("not a vault record".into()));
    }
    Ok(u64::from_le_bytes(h[29..37].try_into().expect("8 bytes")))
}
