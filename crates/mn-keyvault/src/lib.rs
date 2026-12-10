//! Encrypted SSH Key Vault (roadmap §3.11.3, Phase 6).
//!
//! One file, `vault.json`, holds every private key and the host/Git-remote
//! associations, sealed with AES-256-GCM under a key derived from the user's
//! passphrase with Argon2id. The file reveals nothing but the KDF parameters.
//! Decrypted material lives in `Zeroizing` buffers and is wiped on lock.
//!
//! Threat model: protects keys at rest and while the vault is locked. It
//! does not protect against malware running as the same user while the
//! vault is unlocked (it can read process memory).
//!
//! Not built yet: storing the derived key in the OS keychain for
//! passwordless unlock, and FIDO2-backed keys.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::Rng;
use serde::{Deserialize, Serialize};
pub use ssh_key::PrivateKey;
use ssh_key::{Algorithm, HashAlg, LineEnding};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

/// Load an SSH private key file from disk (OpenSSH or PEM format), decrypting
/// it with `passphrase` in memory when encrypted without storing the passphrase.
/// Returns `(decrypted_private_key, public_openssh_line)`.
pub fn load_private_key_file(
    path: &Path,
    passphrase: Option<&str>,
) -> std::result::Result<(PrivateKey, String), VaultError> {
    let raw = Zeroizing::new(std::fs::read_to_string(path)?);
    let pass = passphrase.filter(|p| !p.is_empty());
    let key = match PrivateKey::from_openssh(raw.trim()) {
        Ok(mut k) => {
            if k.is_encrypted() {
                let p = pass.ok_or_else(|| {
                    VaultError::Key("this SSH key is encrypted; enter its passphrase".into())
                })?;
                k = k
                    .decrypt(p)
                    .map_err(|_| VaultError::Key("wrong SSH key passphrase".into()))?;
            }
            k
        }
        Err(_) => russh::keys::decode_secret_key(raw.trim(), pass)
            .map_err(|e| VaultError::Key(format!("{}: {e}", path.display())))?,
    };
    let public = key
        .public_key()
        .to_openssh()
        .map_err(|e| VaultError::Key(e.to_string()))?;
    Ok((key, public))
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("wrong passphrase or corrupted vault")]
    BadPassphrase,
    #[error("vault already exists at {0}")]
    Exists(PathBuf),
    #[error("vault is locked")]
    Locked,
    #[error("no key {0}")]
    NoKey(String),
    #[error("passphrase must be at least 8 characters")]
    WeakPassphrase,
    #[error("key error: {0}")]
    Key(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault file: {0}")]
    Format(String),
}

type Result<T> = std::result::Result<T, VaultError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KeyKind {
    Ed25519,
    Rsa { bits: usize },
}

/// Public metadata about a stored key. The private half never leaves the
/// vault except through [`Vault::private_key`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub id: String,
    pub name: String,
    pub algorithm: String,
    /// One OpenSSH `authorized_keys` line.
    pub public: String,
    /// `SHA256:...`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    pub created: u64,
}

#[derive(Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
struct StoredKey {
    #[zeroize(skip)]
    info: KeyInfo,
    /// Unencrypted OpenSSH PEM (the vault encrypts the whole payload).
    private: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Payload {
    keys: Vec<StoredKey>,
    /// Target (host profile id or Git remote URL) to key id.
    associations: BTreeMap<String, String>,
    /// Named secrets that are not SSH keys (for example `channel:telegram`,
    /// a bot token). Encrypted with the rest of the payload; wiped on lock.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Kdf {
    alg: String,
    salt: String,
    m_kib: u32,
    t: u32,
    p: u32,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    kdf: Kdf,
    nonce: String,
    ciphertext: String,
}

/// KDF cost. OWASP's minimum recommendation for Argon2id.
const M_KIB: u32 = 19_456;
const T: u32 = 2;
const P: u32 = 1;

fn derive(pass: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Result<Zeroizing<[u8; 32]>> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| VaultError::Format(e.to_string()))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    a.hash_password_into(pass.as_bytes(), salt, key.as_mut()).map_err(|e| VaultError::Format(e.to_string()))?;
    Ok(key)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_id() -> String {
    let mut b = [0u8; 8];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn info_for(key: &PrivateKey, name: &str, id: String, created: u64) -> Result<KeyInfo> {
    let public = key.public_key().to_openssh().map_err(|e| VaultError::Key(e.to_string()))?;
    Ok(KeyInfo {
        id,
        name: name.to_string(),
        algorithm: key.algorithm().as_str().to_string(),
        public: format!("{public} {name}"),
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        created,
    })
}

pub struct Vault {
    path: PathBuf,
    salt: [u8; 16],
    key: Option<Zeroizing<[u8; 32]>>,
    payload: Option<Payload>,
}

impl Vault {
    pub fn exists(path: &Path) -> bool {
        path.is_file()
    }

    /// Create a new, empty, unlocked vault.
    pub fn create(path: &Path, passphrase: &str) -> Result<Self> {
        if path.exists() {
            return Err(VaultError::Exists(path.to_path_buf()));
        }
        if passphrase.chars().count() < 8 {
            return Err(VaultError::WeakPassphrase);
        }
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        let v = Vault {
            path: path.to_path_buf(),
            key: Some(derive(passphrase, &salt, M_KIB, T, P)?),
            salt,
            payload: Some(Payload::default()),
        };
        v.save()?;
        Ok(v)
    }

    /// Open and decrypt an existing vault.
    pub fn unlock(path: &Path, passphrase: &str) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let f: FileFormat = serde_json::from_str(&text).map_err(|e| VaultError::Format(e.to_string()))?;
        if f.version != 1 || f.kdf.alg != "argon2id" {
            return Err(VaultError::Format(format!("unsupported vault version {} / {}", f.version, f.kdf.alg)));
        }
        let salt_v = B64.decode(&f.kdf.salt).map_err(|e| VaultError::Format(e.to_string()))?;
        let salt: [u8; 16] = salt_v.try_into().map_err(|_| VaultError::Format("bad salt".into()))?;
        let key = derive(passphrase, &salt, f.kdf.m_kib, f.kdf.t, f.kdf.p)?;
        let nonce = B64.decode(&f.nonce).map_err(|e| VaultError::Format(e.to_string()))?;
        if nonce.len() != 12 {
            return Err(VaultError::Format("bad nonce".into()));
        }
        let ct = B64.decode(&f.ciphertext).map_err(|e| VaultError::Format(e.to_string()))?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).expect("32-byte key");
        let plain = Zeroizing::new(
            cipher.decrypt(Nonce::from_slice(&nonce), ct.as_ref()).map_err(|_| VaultError::BadPassphrase)?,
        );
        let payload: Payload = serde_json::from_slice(&plain).map_err(|e| VaultError::Format(e.to_string()))?;
        Ok(Vault { path: path.to_path_buf(), salt, key: Some(key), payload: Some(payload) })
    }

    pub fn is_unlocked(&self) -> bool {
        self.payload.is_some()
    }

    /// Wipe decrypted keys and the derived key from memory.
    pub fn lock(&mut self) {
        if let Some(p) = self.payload.as_mut() {
            for v in p.secrets.values_mut() {
                v.zeroize();
            }
        }
        self.payload = None; // StoredKey zeroizes on drop
        self.key = None; // Zeroizing wipes on drop
    }

    fn payload(&self) -> Result<&Payload> {
        self.payload.as_ref().ok_or(VaultError::Locked)
    }

    fn payload_mut(&mut self) -> Result<&mut Payload> {
        self.payload.as_mut().ok_or(VaultError::Locked)
    }

    /// Encrypt and write atomically (temp file, then rename), mode 0600.
    pub fn save(&self) -> Result<()> {
        let key = self.key.as_ref().ok_or(VaultError::Locked)?;
        let plain = Zeroizing::new(serde_json::to_vec(self.payload()?).expect("payload serializes"));
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).expect("32-byte key");
        let ct = cipher.encrypt(Nonce::from_slice(&nonce), plain.as_ref()).map_err(|e| VaultError::Format(e.to_string()))?;
        let f = FileFormat {
            version: 1,
            kdf: Kdf { alg: "argon2id".into(), salt: B64.encode(self.salt), m_kib: M_KIB, t: T, p: P },
            nonce: B64.encode(nonce),
            ciphertext: B64.encode(ct),
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&f).expect("serializes"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn change_passphrase(&mut self, new: &str) -> Result<()> {
        if new.chars().count() < 8 {
            return Err(VaultError::WeakPassphrase);
        }
        self.payload()?;
        rand::rng().fill_bytes(&mut self.salt);
        self.key = Some(derive(new, &self.salt, M_KIB, T, P)?);
        self.save()
    }

    pub fn keys(&self) -> Result<Vec<KeyInfo>> {
        Ok(self.payload()?.keys.iter().map(|k| k.info.clone()).collect())
    }

    fn add(&mut self, key: PrivateKey, name: &str) -> Result<KeyInfo> {
        let info = info_for(&key, name, new_id(), now())?;
        if self.payload()?.keys.iter().any(|k| k.info.fingerprint == info.fingerprint) {
            return Err(VaultError::Key(format!("key {} is already in the vault", info.fingerprint)));
        }
        let private = key.to_openssh(LineEnding::LF).map_err(|e| VaultError::Key(e.to_string()))?;
        self.payload_mut()?.keys.push(StoredKey { info: info.clone(), private: private.to_string() });
        self.save()?;
        Ok(info)
    }

    pub fn generate(&mut self, kind: KeyKind, name: &str) -> Result<KeyInfo> {
        self.payload()?;
        let mut rng = rand::rng();
        let key = match kind {
            KeyKind::Ed25519 => PrivateKey::random(&mut rng, Algorithm::Ed25519),
            KeyKind::Rsa { bits } => {
                if bits < 3072 {
                    return Err(VaultError::Key("RSA keys must be at least 3072 bits".into()));
                }
                ssh_key::private::RsaKeypair::random(&mut rng, bits).map(|k| PrivateKey::new(k.into(), name).expect("valid"))
            }
        }
        .map_err(|e| VaultError::Key(e.to_string()))?;
        self.add(key, name)
    }

    /// Import an OpenSSH private key, decrypting it if it has a passphrase.
    pub fn import(&mut self, name: &str, openssh: &str, key_passphrase: Option<&str>) -> Result<KeyInfo> {
        self.payload()?;
        let mut key = PrivateKey::from_openssh(openssh.trim()).map_err(|e| VaultError::Key(e.to_string()))?;
        if key.is_encrypted() {
            let p = key_passphrase.ok_or_else(|| VaultError::Key("this key has a passphrase".into()))?;
            key = key.decrypt(p).map_err(|_| VaultError::Key("wrong key passphrase".into()))?;
        }
        self.add(key, name)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        let p = self.payload_mut()?;
        let before = p.keys.len();
        p.keys.retain(|k| k.info.id != id);
        if p.keys.len() == before {
            return Err(VaultError::NoKey(id.into()));
        }
        p.associations.retain(|_, k| k != id);
        self.save()
    }

    /// The decrypted private key, for an SSH connection.
    pub fn private_key(&self, id: &str) -> Result<PrivateKey> {
        let k = self.payload()?.keys.iter().find(|k| k.info.id == id).ok_or_else(|| VaultError::NoKey(id.into()))?;
        PrivateKey::from_openssh(&k.private).map_err(|e| VaultError::Key(e.to_string()))
    }

    /// The unencrypted OpenSSH text of the key associated with `target`, if
    /// any. For handing a key to `ssh -i` for one command; callers must wipe it.
    pub fn openssh_for(&self, target: &str) -> Result<Option<Zeroizing<String>>> {
        let Some(info) = self.key_for(target)? else { return Ok(None) };
        let k = self.private_key(&info.id)?;
        Ok(Some(Zeroizing::new(k.to_openssh(LineEnding::LF).map_err(|e| VaultError::Key(e.to_string()))?.to_string())))
    }

    /// Export the private key encrypted with a passphrase (OpenSSH format).
    /// Refuses an empty or short passphrase (same 8-character rule as the
    /// vault itself): an exported key must never leave unprotected.
    pub fn export_private(&self, id: &str, passphrase: &str) -> Result<Zeroizing<String>> {
        let k = self.private_key(id)?;
        if passphrase.trim().chars().count() < 8 {
            return Err(VaultError::WeakPassphrase);
        }
        let enc = k.encrypt(&mut rand::rng(), passphrase).map_err(|e| VaultError::Key(e.to_string()))?;
        Ok(Zeroizing::new(enc.to_openssh(LineEnding::LF).map_err(|e| VaultError::Key(e.to_string()))?.to_string()))
    }

    /// Associate a host profile id or Git remote URL with a key.
    pub fn associate(&mut self, target: &str, key_id: &str) -> Result<()> {
        if !self.payload()?.keys.iter().any(|k| k.info.id == key_id) {
            return Err(VaultError::NoKey(key_id.into()));
        }
        self.payload_mut()?.associations.insert(target.to_string(), key_id.to_string());
        self.save()
    }

    pub fn dissociate(&mut self, target: &str) -> Result<()> {
        self.payload_mut()?.associations.remove(target);
        self.save()
    }

    pub fn key_for(&self, target: &str) -> Result<Option<KeyInfo>> {
        let p = self.payload()?;
        Ok(p.associations.get(target).and_then(|id| p.keys.iter().find(|k| &k.info.id == id)).map(|k| k.info.clone()))
    }

    pub fn associations(&self) -> Result<BTreeMap<String, String>> {
        Ok(self.payload()?.associations.clone())
    }
}

impl Vault {
    /// Store a named secret (not an SSH key). Names are short ASCII ids.
    pub fn set_secret(&mut self, name: &str, value: &str) -> Result<()> {
        if name.is_empty() || name.len() > 64 || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')) {
            return Err(VaultError::Key(format!("bad secret name '{name}'")));
        }
        self.payload_mut()?.secrets.insert(name.to_string(), value.to_string());
        self.save()
    }

    /// A named secret, if stored.
    pub fn secret(&self, name: &str) -> Result<Option<Zeroizing<String>>> {
        Ok(self.payload()?.secrets.get(name).map(|s| Zeroizing::new(s.clone())))
    }

    pub fn has_secret(&self, name: &str) -> Result<bool> {
        Ok(self.payload()?.secrets.contains_key(name))
    }

    /// Remove a named secret; returns whether one existed.
    pub fn remove_secret(&mut self, name: &str) -> Result<bool> {
        let had = match self.payload_mut()?.secrets.remove(name) {
            Some(mut v) => {
                v.zeroize();
                true
            }
            None => false,
        };
        if had {
            self.save()?;
        }
        Ok(had)
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.lock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "correct horse battery";

    #[test]
    fn named_secrets_are_encrypted_and_survive_reopen() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("vault.json");
        let mut v = Vault::create(&p, PASS).unwrap();
        v.set_secret("channel:telegram", "123456:ABC-secret-token").unwrap();
        assert!(v.set_secret("bad name!", "x").is_err());
        drop(v);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("ABC-secret-token"));
        let mut v = Vault::unlock(&p, PASS).unwrap();
        assert_eq!(v.secret("channel:telegram").unwrap().unwrap().as_str(), "123456:ABC-secret-token");
        assert!(v.remove_secret("channel:telegram").unwrap());
        assert!(v.secret("channel:telegram").unwrap().is_none());
        v.lock();
        assert!(v.secret("x").is_err());
    }

    #[test]
    fn create_unlock_and_reject_wrong_passphrase() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("vault.json");
        assert!(matches!(Vault::create(&p, "short"), Err(VaultError::WeakPassphrase)));
        let mut v = Vault::create(&p, PASS).unwrap();
        let k = v.generate(KeyKind::Ed25519, "bench-pi").unwrap();
        assert!(k.public.starts_with("ssh-ed25519 ") && k.public.ends_with(" bench-pi"));
        assert!(k.fingerprint.starts_with("SHA256:"));
        assert!(matches!(Vault::create(&p, PASS), Err(VaultError::Exists(_))));
        drop(v);

        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("OPENSSH") && !raw.contains("bench-pi"), "vault file leaks plaintext");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(matches!(Vault::unlock(&p, "wrong passphrase"), Err(VaultError::BadPassphrase)));
        let mut v = Vault::unlock(&p, PASS).unwrap();
        assert_eq!(v.keys().unwrap(), vec![k.clone()]);
        assert_eq!(v.private_key(&k.id).unwrap().fingerprint(HashAlg::Sha256).to_string(), k.fingerprint);

        v.lock();
        assert!(matches!(v.keys(), Err(VaultError::Locked)));
        assert!(matches!(v.private_key(&k.id), Err(VaultError::Locked)));
    }

    #[test]
    fn tamper_is_detected() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("vault.json");
        Vault::create(&p, PASS).unwrap();
        let mut f: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let mut ct = B64.decode(f["ciphertext"].as_str().unwrap()).unwrap();
        ct[0] ^= 1;
        f["ciphertext"] = B64.encode(ct).into();
        std::fs::write(&p, f.to_string()).unwrap();
        assert!(matches!(Vault::unlock(&p, PASS), Err(VaultError::BadPassphrase)));
    }

    #[test]
    fn import_export_associate_remove() {
        let d = tempfile::tempdir().unwrap();
        let mut v = Vault::create(&d.path().join("v.json"), PASS).unwrap();
        let k = v.generate(KeyKind::Ed25519, "a").unwrap();
        // Round-trip through a passphrase-protected export.
        let exported = v.export_private(&k.id, "export-pass").unwrap();
        assert!(exported.contains("BEGIN OPENSSH PRIVATE KEY"));
        let mut v2 = Vault::create(&d.path().join("v2.json"), PASS).unwrap();
        assert!(v2.import("x", &exported, None).is_err(), "needs the key passphrase");
        assert!(v2.import("x", &exported, Some("nope")).is_err());
        let imported = v2.import("x", &exported, Some("export-pass")).unwrap();
        assert_eq!(imported.fingerprint, k.fingerprint);
        assert!(v2.import("x", &exported, Some("export-pass")).is_err(), "duplicate");

        v.associate("host:bench-pi", &k.id).unwrap();
        v.associate("git@github.com:me/rover.git", &k.id).unwrap();
        assert!(v.associate("host:x", "missing").is_err());
        assert_eq!(v.key_for("host:bench-pi").unwrap().unwrap().id, k.id);
        v.remove(&k.id).unwrap();
        assert!(v.key_for("host:bench-pi").unwrap().is_none(), "removing a key drops its associations");
        assert!(v.associations().unwrap().is_empty());
    }

    #[test]
    fn export_refuses_empty_or_weak_passphrase() {
        let d = tempfile::tempdir().unwrap();
        let mut v = Vault::create(&d.path().join("v.json"), PASS).unwrap();
        let k = v.generate(KeyKind::Ed25519, "a").unwrap();
        // An exported private key must never leave unprotected or weakly protected.
        assert!(matches!(v.export_private(&k.id, ""), Err(VaultError::WeakPassphrase)));
        assert!(matches!(v.export_private(&k.id, "        "), Err(VaultError::WeakPassphrase)));
        assert!(matches!(v.export_private(&k.id, "short"), Err(VaultError::WeakPassphrase)));
        assert!(matches!(v.export_private("missing", "long enough pass"), Err(VaultError::NoKey(_))));
        let out = v.export_private(&k.id, "long enough pass").unwrap();
        assert!(PrivateKey::from_openssh(out.as_str()).unwrap().is_encrypted());
        v.lock();
        assert!(matches!(v.export_private(&k.id, "long enough pass"), Err(VaultError::Locked)));
    }

    #[test]
    fn rsa_generation_and_passphrase_change() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("v.json");
        let mut v = Vault::create(&p, PASS).unwrap();
        assert!(v.generate(KeyKind::Rsa { bits: 2048 }, "weak").is_err());
        let k = v.generate(KeyKind::Rsa { bits: 3072 }, "rsa").unwrap();
        assert!(k.public.starts_with("ssh-rsa "));
        v.change_passphrase("a new long passphrase").unwrap();
        drop(v);
        assert!(Vault::unlock(&p, PASS).is_err());
        assert_eq!(Vault::unlock(&p, "a new long passphrase").unwrap().keys().unwrap().len(), 1);
    }
}
