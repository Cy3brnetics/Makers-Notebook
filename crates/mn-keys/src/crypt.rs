//! Encryption for people: the age v1 format to SSH public keys, so the `age`
//! and `rage` command-line tools can open the files too.

use std::io::{Read, Write};
use zeroize::Zeroizing;

pub fn is_age(data: &[u8]) -> bool {
    data.starts_with(b"age-encryption.org/v1") || data.starts_with(b"-----BEGIN AGE ENCRYPTED FILE-----")
}

/// Encrypt to every recipient (`ssh-ed25519 …` or `ssh-rsa …` lines).
pub fn encrypt(recipients: &[String], data: &[u8], armor: bool) -> Result<Vec<u8>, String> {
    if recipients.is_empty() {
        return Err("choose at least one person to encrypt for".into());
    }
    let mut rs = Vec::new();
    for r in recipients {
        let line = r.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        rs.push(line.parse::<age::ssh::Recipient>().map_err(|e| format!("can't encrypt to {}: {e:?}", line.chars().take(30).collect::<String>()))?);
    }
    let enc = age::Encryptor::with_recipients(rs.iter().map(|r| r as &dyn age::Recipient)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let format = if armor { age::armor::Format::AsciiArmor } else { age::armor::Format::Binary };
    let armored = age::armor::ArmoredWriter::wrap_output(&mut out, format).map_err(|e| e.to_string())?;
    let mut w = enc.wrap_output(armored).map_err(|e| e.to_string())?;
    w.write_all(data).map_err(|e| e.to_string())?;
    w.finish().and_then(|a| a.finish()).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Decrypt with any of these unencrypted OpenSSH private keys (from the unlocked vault).
pub fn decrypt(identities: &[Zeroizing<String>], data: &[u8]) -> Result<Vec<u8>, String> {
    if !is_age(data) {
        return Err("this is not an age-encrypted file".into());
    }
    let mut ids = Vec::new();
    for pem in identities {
        if let Ok(id) = age::ssh::Identity::from_buffer(std::io::Cursor::new(pem.as_bytes()), None) {
            if matches!(id, age::ssh::Identity::Unencrypted(_)) {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        return Err("unlock the key vault first: no key that can decrypt is available".into());
    }
    let dec = age::Decryptor::new_buffered(age::armor::ArmoredReader::new(data)).map_err(|e| format!("not a readable age file: {e}"))?;
    let mut r = dec.decrypt(ids.iter().map(|i| i as &dyn age::Identity)).map_err(|e| match e {
        age::DecryptError::NoMatchingKeys => "none of your keys can open this file: it was encrypted for someone else".to_string(),
        e => format!("could not decrypt: {e}"),
    })?;
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(|e| format!("the file is damaged or was changed: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_key::{Algorithm, LineEnding, PrivateKey};

    fn pair() -> (Zeroizing<String>, String) {
        let k = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pem = k.to_openssh(LineEnding::LF).unwrap();
        (Zeroizing::new(pem.to_string()), k.public_key().to_openssh().unwrap())
    }

    #[test]
    fn round_trips_to_several_people() {
        let (a_priv, a_pub) = pair();
        let (b_priv, b_pub) = pair();
        let (c_priv, _) = pair();
        for armor in [false, true] {
            let ct = encrypt(&[a_pub.clone(), b_pub.clone()], b"wifi: hunter2", armor).unwrap();
            assert!(is_age(&ct));
            assert_eq!(armor, ct.starts_with(b"-----BEGIN AGE ENCRYPTED FILE-----"));
            assert_eq!(decrypt(std::slice::from_ref(&a_priv), &ct).unwrap(), b"wifi: hunter2");
            assert_eq!(decrypt(std::slice::from_ref(&b_priv), &ct).unwrap(), b"wifi: hunter2");
            assert!(decrypt(std::slice::from_ref(&c_priv), &ct).unwrap_err().contains("someone else"));
        }
        assert!(encrypt(&[], b"x", false).is_err());
        assert!(encrypt(&["ssh-ed25519 nope".into()], b"x", false).is_err());
        assert!(decrypt(&[a_priv], b"plain").unwrap_err().contains("not an age"));
    }
}
