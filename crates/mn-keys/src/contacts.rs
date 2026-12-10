//! Contacts: other people's public keys, for checking their signatures and
//! encrypting files for them. One JSON file, mode 0600.

use crate::sign::{self, Signer};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub id: String,
    pub name: String,
    /// `ssh-ed25519 AAAA…` (no comment).
    pub key: String,
    pub fingerprint: String,
    /// Checked in person or over a trusted channel.
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub added: u64,
}

pub struct Contacts {
    path: PathBuf,
    pub list: Vec<Contact>,
}

impl Contacts {
    pub fn load(path: &Path) -> Contacts {
        let list = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Contacts { path: path.to_path_buf(), list }
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(p) = self.path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    /// Add someone, or rename them when the key is already known.
    pub fn add(&mut self, name: &str, key_text: &str, now: u64) -> Result<Contact, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("give the contact a name".into());
        }
        let pk = sign::parse_key(key_text)?;
        let key = sign::key_line(&pk);
        let fingerprint = sign::fingerprint(&pk);
        if let Some(c) = self.list.iter_mut().find(|c| c.key == key) {
            c.name = name.to_string();
            return Ok(c.clone());
        }
        let id = format!("c{:x}{:04x}", now, rand::random::<u16>());
        let c = Contact { id, name: name.to_string(), key, fingerprint, verified: false, note: String::new(), added: now };
        self.list.push(c.clone());
        Ok(c)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let n = self.list.len();
        self.list.retain(|c| c.id != id);
        n != self.list.len()
    }

    pub fn set_verified(&mut self, id: &str, verified: bool) -> Result<(), String> {
        let c = self.list.iter_mut().find(|c| c.id == id).ok_or("no such contact")?;
        c.verified = verified;
        Ok(())
    }

    /// Contacts as signers, for every namespace.
    pub fn signers(&self) -> Vec<Signer> {
        self.list.iter().filter_map(|c| sign::parse_key(&c.key).ok().map(|key| Signer { name: c.name.clone(), key, namespaces: None })).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_rename_verify_remove_persist() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("keys/contacts.json");
        let k = ssh_key::PrivateKey::random(&mut rand::rng(), ssh_key::Algorithm::Ed25519).unwrap();
        let line = format!("{} alex@bench", sign::key_line(k.public_key()));
        let mut c = Contacts::load(&p);
        let a = c.add("Alex", &line, 1).unwrap();
        assert!(a.fingerprint.starts_with("SHA256:"));
        assert!(!a.key.contains("alex@bench"), "comments are dropped");
        let again = c.add("Alex K", &line, 2).unwrap();
        assert_eq!((again.id.as_str(), again.name.as_str()), (a.id.as_str(), "Alex K"));
        c.set_verified(&a.id, true).unwrap();
        c.save().unwrap();
        let c2 = Contacts::load(&p);
        assert_eq!(c2.list.len(), 1);
        assert!(c2.list[0].verified);
        assert_eq!(c2.signers()[0].name, "Alex K");
        assert!(c.add("", &line, 3).is_err());
        assert!(c.add("x", "not a key", 3).is_err());
        assert!(c.remove(&a.id));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
