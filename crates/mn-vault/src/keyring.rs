//! Key wrapping: one random data key, wrapped by a passphrase-derived KEK and
//! by a recovery key. Serialized as JSON (`vault.json`, `.maker/notes.keyring.json`).

use crate::crypto::{open, random, seal, DataKey, KdfParams};
use crate::{Result, VaultError, MIN_PASSPHRASE_CHARS};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

const VERSION: u32 = 1;
const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Wrapped {
    nonce: String,
    ct: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct RecoveryWrap {
    salt: String,
    #[serde(flatten)]
    wrapped: Wrapped,
}

/// On-disk key envelope. Holds no secret in the clear.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Keyring {
    version: u32,
    /// 16 hex chars, random, identifies this key set in records and notes.
    key_id: String,
    kdf: KdfParams,
    salt: String,
    pass_wrap: Wrapped,
    recovery: Option<RecoveryWrap>,
}

/// A printable recovery key: 160 random bits as `XXXX-XXXX-...` (base32).
/// Shown once; zeroed on drop.
pub struct RecoveryKey(Zeroizing<String>);

impl RecoveryKey {
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn generate() -> (Self, Zeroizing<[u8; 20]>) {
        let raw = Zeroizing::new(random::<20>());
        let mut s = Zeroizing::new(String::new());
        for (i, c) in b32_encode(&*raw).chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                s.push('-');
            }
            s.push(c);
        }
        (RecoveryKey(s), raw)
    }
}

fn b32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    buf.zeroize();
    out
}

fn parse_recovery(s: &str) -> Result<Zeroizing<[u8; 20]>> {
    let mut out = Zeroizing::new([0u8; 20]);
    let (mut buf, mut bits, mut n) = (0u32, 0u32, 0usize);
    for c in s.chars().filter(|c| !matches!(c, '-' | ' ')) {
        let v = B32.iter().position(|&x| x as char == c.to_ascii_uppercase()).ok_or(VaultError::Auth)? as u32;
        buf = ((buf << 5) | v) & 0xFFFF;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            if n >= 20 {
                return Err(VaultError::Auth);
            }
            out[n] = ((buf >> bits) & 0xFF) as u8;
            n += 1;
        }
    }
    if n != 20 {
        return Err(VaultError::Auth);
    }
    Ok(out)
}

fn b64d(s: &str) -> Result<Vec<u8>> {
    B64.decode(s).map_err(|e| VaultError::Format(e.to_string()))
}

fn recovery_kek(raw: &[u8], salt: &[u8]) -> Zeroizing<[u8; 32]> {
    // The recovery key is already 160 random bits: HKDF is enough, no stretching needed.
    let hk = Hkdf::<Sha256>::new(Some(salt), raw);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(b"mn-vault recovery kek v1", &mut *out).expect("32 bytes is a valid HKDF length");
    out
}

fn check_passphrase(p: &str) -> Result<()> {
    if p.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(VaultError::WeakPassphrase(MIN_PASSPHRASE_CHARS));
    }
    Ok(())
}

impl Keyring {
    fn pass_aad(&self) -> Vec<u8> {
        format!(
            "mn-vault/v1/pass|{}|{}|argon2id|{}|{}|{}|{}",
            self.version, self.key_id, self.kdf.m_kib, self.kdf.t, self.kdf.p, self.salt
        )
        .into_bytes()
    }

    fn recovery_aad(&self, salt: &str) -> Vec<u8> {
        format!("mn-vault/v1/recovery|{}|{}|{}", self.version, self.key_id, salt).into_bytes()
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn kdf(&self) -> KdfParams {
        self.kdf
    }

    pub fn has_recovery(&self) -> bool {
        self.recovery.is_some()
    }

    /// New key set with a fresh data key and recovery key.
    pub fn create(passphrase: &str, kdf: KdfParams) -> Result<(Keyring, DataKey, RecoveryKey)> {
        check_passphrase(passphrase)?;
        kdf.validate()?;
        let dk = DataKey::generate();
        let mut ring = Keyring {
            version: VERSION,
            key_id: hex(&random::<8>()),
            kdf,
            salt: String::new(),
            pass_wrap: Wrapped { nonce: String::new(), ct: String::new() },
            recovery: None,
        };
        ring.rewrap_passphrase(&dk, passphrase)?;
        let rk = ring.regenerate_recovery(&dk)?;
        Ok((ring, dk, rk))
    }

    fn rewrap_passphrase(&mut self, dk: &DataKey, passphrase: &str) -> Result<()> {
        check_passphrase(passphrase)?;
        self.salt = B64.encode(random::<16>());
        let kek = self.kdf.derive(passphrase.as_bytes(), &b64d(&self.salt)?)?;
        let (nonce, ct) = seal(&kek, &self.pass_aad(), dk.expose())?;
        self.pass_wrap = Wrapped { nonce: B64.encode(nonce), ct: B64.encode(ct) };
        Ok(())
    }

    /// Replace the recovery key (the old one stops working). Needs the unlocked key.
    pub fn regenerate_recovery(&mut self, dk: &DataKey) -> Result<RecoveryKey> {
        let (rk, raw) = RecoveryKey::generate();
        let salt = B64.encode(random::<16>());
        let kek = recovery_kek(&*raw, &b64d(&salt)?);
        let (nonce, ct) = seal(&kek, &self.recovery_aad(&salt), dk.expose())?;
        self.recovery = Some(RecoveryWrap { salt, wrapped: Wrapped { nonce: B64.encode(nonce), ct: B64.encode(ct) } });
        Ok(rk)
    }

    fn unwrap_dk(&self, kek: &[u8; 32], aad: &[u8], w: &Wrapped) -> Result<DataKey> {
        if self.version != VERSION {
            return Err(VaultError::Format(format!("unsupported keyring version {}", self.version)));
        }
        let pt = open(kek, &b64d(&w.nonce)?, aad, &b64d(&w.ct)?)?;
        let arr: &[u8; 32] = pt.as_slice().try_into().map_err(|_| VaultError::Format("bad key length".into()))?;
        Ok(DataKey::from_bytes(arr))
    }

    pub fn unlock(&self, passphrase: &str) -> Result<DataKey> {
        let kek = self.kdf.derive(passphrase.as_bytes(), &b64d(&self.salt)?)?;
        self.unwrap_dk(&kek, &self.pass_aad(), &self.pass_wrap)
    }

    pub fn unlock_with_recovery(&self, recovery_key: &str) -> Result<DataKey> {
        let rw = self.recovery.as_ref().ok_or(VaultError::NoRecovery)?;
        let raw = parse_recovery(recovery_key)?;
        let kek = recovery_kek(&*raw, &b64d(&rw.salt)?);
        self.unwrap_dk(&kek, &self.recovery_aad(&rw.salt), &rw.wrapped)
    }

    /// Change the passphrase. Only the key wrap changes; nothing is re-encrypted.
    pub fn change_passphrase(&mut self, old: &str, new: &str) -> Result<()> {
        let dk = self.unlock(old)?;
        self.rewrap_passphrase(&dk, new)
    }

    /// Forgotten passphrase: set a new one using the recovery key.
    pub fn reset_passphrase_with_recovery(&mut self, recovery_key: &str, new: &str) -> Result<()> {
        let dk = self.unlock_with_recovery(recovery_key)?;
        self.rewrap_passphrase(&dk, new)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("keyring serializes")
    }

    pub fn from_json(s: &str) -> Result<Keyring> {
        let k: Keyring = serde_json::from_str(s).map_err(|e| VaultError::Format(e.to_string()))?;
        k.kdf.validate()?;
        Ok(k)
    }

    pub fn load(path: &Path) -> Result<Keyring> {
        Self::from_json(&std::fs::read_to_string(path)?)
    }

    /// Atomic write (temp file + rename). Contains only wrapped keys.
    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, self.to_json().as_bytes())?;
        Ok(())
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
