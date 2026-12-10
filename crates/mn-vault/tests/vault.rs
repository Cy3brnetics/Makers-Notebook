use mn_vault::{keyring::Keyring, note, KdfParams, Vault, VaultError};
use std::fs;

const PASS: &str = "correct horse battery";
fn kdf() -> KdfParams {
    KdfParams::insecure_for_tests()
}

fn new_vault(dir: &std::path::Path) -> (Vault, String) {
    let (v, rk) = Vault::create(dir, PASS, kdf()).unwrap();
    (v, rk.expose().to_string())
}

#[test]
fn roundtrip_and_compression() {
    let d = tempfile::tempdir().unwrap();
    let (v, _) = new_vault(d.path());
    let data = "response ".repeat(5000);
    let id = v.put(data.as_bytes()).unwrap();
    assert_eq!(v.get(&id).unwrap().as_bytes(), data.as_bytes());
    let on_disk = fs::read(d.path().join("records").join(format!("{id}.mnr"))).unwrap();
    assert!(on_disk.len() < data.len() / 10, "zstd ran before encryption");
    assert!(!on_disk.windows(8).any(|w| w == b"response"));
}

#[test]
fn nonces_are_random_per_record() {
    let d = tempfile::tempdir().unwrap();
    let (v, _) = new_vault(d.path());
    let a = v.put(b"same").unwrap();
    let b = v.put(b"same").unwrap();
    let fa = fs::read(d.path().join("records").join(format!("{a}.mnr"))).unwrap();
    let fb = fs::read(d.path().join("records").join(format!("{b}.mnr"))).unwrap();
    assert_ne!(fa[37..49], fb[37..49]);
}

#[test]
fn wrong_passphrase_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, _) = new_vault(d.path());
    v.lock();
    assert!(matches!(v.unlock("not the passphrase"), Err(VaultError::Auth)));
    assert!(!v.is_unlocked());
    v.unlock(PASS).unwrap();
}

#[test]
fn weak_passphrase_is_refused() {
    let d = tempfile::tempdir().unwrap();
    assert!(matches!(Vault::create(d.path(), "short", kdf()), Err(VaultError::WeakPassphrase(_))));
}

#[test]
fn tamper_ciphertext_header_and_nonce_are_detected() {
    let d = tempfile::tempdir().unwrap();
    let (v, _) = new_vault(d.path());
    let id = v.put(b"top secret").unwrap();
    let path = d.path().join("records").join(format!("{id}.mnr"));
    let orig = fs::read(&path).unwrap();
    // header: created_ms, key id bytes, version; nonce; ciphertext; tag (last byte)
    for (name, at) in [("timestamp", 30usize), ("nonce", 40), ("ciphertext", 52), ("tag", orig.len() - 1)] {
        let mut b = orig.clone();
        b[at] ^= 1;
        fs::write(&path, &b).unwrap();
        assert!(v.get(&id).is_err(), "{name} tamper must fail");
    }
    // Truncation.
    fs::write(&path, &orig[..orig.len() - 3]).unwrap();
    assert!(v.get(&id).is_err());
    fs::write(&path, &orig).unwrap();
    assert_eq!(v.get(&id).unwrap().as_bytes(), b"top secret");
}

#[test]
fn records_cannot_be_swapped_between_ids() {
    let d = tempfile::tempdir().unwrap();
    let (v, _) = new_vault(d.path());
    let a = v.put(b"aaa").unwrap();
    let b = v.put(b"bbb").unwrap();
    let rd = d.path().join("records");
    fs::copy(rd.join(format!("{a}.mnr")), rd.join(format!("{b}.mnr"))).unwrap();
    assert!(matches!(v.get(&b), Err(VaultError::Auth)));
}

#[test]
fn keyring_header_tamper_is_detected() {
    let (ring, _dk, _rk) = Keyring::create(PASS, kdf()).unwrap();
    let json = ring.to_json();
    // Changing the KDF cost, key id or salt must break the unwrap.
    for (from, to) in [("\"t\": 1", "\"t\": 2"), ("\"m_kib\": 8", "\"m_kib\": 16")] {
        let tampered = Keyring::from_json(&json.replace(from, to)).unwrap();
        assert!(matches!(tampered.unlock(PASS), Err(VaultError::Auth)), "{from}");
    }
    let id = ring.key_id().to_string();
    let other = if id.starts_with('a') { "b" } else { "a" };
    let swapped = json.replacen(&id, &format!("{other}{}", &id[1..]), 1);
    assert!(Keyring::from_json(&swapped).unwrap().unlock(PASS).is_err());
    // Absurd KDF cost is refused at load.
    assert!(Keyring::from_json(&json.replace("\"t\": 1", "\"t\": 99999")).is_err());
}

#[test]
fn recovery_key_unlocks_and_passphrase_can_be_reset() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, rk) = new_vault(d.path());
    let id = v.put(b"data").unwrap();
    v.lock();
    // Lowercase and without dashes also parses.
    let loose = rk.replace('-', "").to_lowercase();
    v.unlock_with_recovery(&loose).unwrap();
    assert_eq!(v.get(&id).unwrap().as_bytes(), b"data");
    v.lock();
    assert!(v.unlock_with_recovery("AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA").is_err());
    v.reset_passphrase_with_recovery(&rk, "a brand new phrase").unwrap();
    v.lock();
    assert!(v.unlock(PASS).is_err());
    v.unlock("a brand new phrase").unwrap();
    assert_eq!(v.get(&id).unwrap().as_bytes(), b"data");
}

#[test]
fn passphrase_change_does_not_reencrypt_records() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, rk) = new_vault(d.path());
    let id = v.put(b"data").unwrap();
    let path = d.path().join("records").join(format!("{id}.mnr"));
    let before = fs::read(&path).unwrap();
    v.change_passphrase(PASS, "another long passphrase").unwrap();
    assert_eq!(fs::read(&path).unwrap(), before, "record bytes unchanged");
    assert!(v.change_passphrase("wrong wrong wrong", "xxxxxxxxxxxx").is_err());
    // Reopen from disk.
    let mut v2 = Vault::open(d.path()).unwrap();
    assert!(v2.unlock(PASS).is_err());
    v2.unlock("another long passphrase").unwrap();
    assert_eq!(v2.get(&id).unwrap().as_bytes(), b"data");
    // The recovery key still works after a passphrase change.
    v2.lock();
    v2.unlock_with_recovery(&rk).unwrap();
}

#[test]
fn locked_vault_refuses_access() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, _) = new_vault(d.path());
    let id = v.put(b"x").unwrap();
    v.lock();
    assert!(matches!(v.get(&id), Err(VaultError::Locked)));
    assert!(matches!(v.put(b"y"), Err(VaultError::Locked)));
    v.unlock(PASS).unwrap();
    v.panic();
    assert!(!v.is_unlocked());
    assert!(matches!(v.get(&id), Err(VaultError::Locked)));
}

#[test]
fn retention_deletes_old_records_even_when_locked() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, _) = new_vault(d.path());
    let day = 86_400_000u64;
    let now = 100 * day;
    let old = v.put_at(b"old", now - 40 * day).unwrap();
    let edge = v.put_at(b"edge", now - 29 * day).unwrap();
    let new = v.put_at(b"new", now).unwrap();
    v.lock();
    assert_eq!(v.purge_older_than(30, now, &[]).unwrap(), 1);
    let ids: Vec<_> = v.list().unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec![edge.clone(), new.clone()]);
    assert!(!d.path().join("records").join(format!("{old}.mnr")).exists());
    v.unlock(PASS).unwrap();
    assert!(matches!(v.get(&old), Err(VaultError::NotFound)));
}

#[test]
fn retention_never_deletes_protected_records() {
    let d = tempfile::tempdir().unwrap();
    let (mut v, _) = new_vault(d.path());
    let day = 86_400_000u64;
    let now = 100 * day;
    // An old credential record (e.g. the AI API key) and an old response.
    let cred = v.put_at(b"api-key", now - 90 * day).unwrap();
    let old = v.put_at(b"old", now - 90 * day).unwrap();
    v.lock();
    assert_eq!(v.purge_older_than(30, now, std::slice::from_ref(&cred)).unwrap(), 1);
    let ids: Vec<_> = v.list().unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec![cred.clone()]);
    assert!(!ids.contains(&old));
    v.unlock(PASS).unwrap();
    assert_eq!(v.get(&cred).unwrap().as_bytes(), b"api-key");
}

#[test]
fn shred_overwrites_then_removes() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f.bin");
    fs::write(&p, vec![0x41u8; 200_000]).unwrap();
    mn_vault::shred_in_place(&p).unwrap();
    let b = fs::read(&p).unwrap();
    assert_eq!(b.len(), 200_000);
    assert!(b.iter().filter(|x| **x == 0x41).count() < 2000);
    mn_vault::shred_file(&p).unwrap();
    assert!(!p.exists());
}

#[test]
fn bad_record_ids_cannot_escape_the_directory() {
    let d = tempfile::tempdir().unwrap();
    let (v, _) = new_vault(d.path());
    assert!(matches!(v.get("../vault"), Err(VaultError::NotFound)));
    assert!(matches!(v.delete("../vault"), Err(VaultError::NotFound)));
}

// ---- notes

#[test]
fn note_roundtrip_and_armor_shape() {
    let (ring, dk, _) = Keyring::create(PASS, kdf()).unwrap();
    let text = "# Wi-Fi\npassword: hunter2 #encrypted\n";
    let armored = note::encrypt(&dk, ring.key_id(), text.as_bytes()).unwrap();
    assert!(armored.starts_with(note::BEGIN) && armored.trim_end().ends_with(note::END));
    assert!(armored.is_ascii() && !armored.contains("hunter2"));
    assert!(note::is_armored(&armored) && note::is_armored_bytes(armored.as_bytes()));
    assert!(armored.lines().all(|l| l.len() <= 64 || l.starts_with("-----") || l.contains(':')));
    assert_eq!(note::decrypt(&dk, ring.key_id(), &armored).unwrap().as_str().unwrap(), text);
    // Another encryption of the same text differs (random nonce).
    assert_ne!(armored, note::encrypt(&dk, ring.key_id(), text.as_bytes()).unwrap());
}

#[test]
fn note_unlocks_with_passphrase_or_recovery_key() {
    let (ring, dk, rk) = Keyring::create(PASS, kdf()).unwrap();
    let armored = note::encrypt(&dk, ring.key_id(), b"secret").unwrap();
    for k in [ring.unlock(PASS).unwrap(), ring.unlock_with_recovery(rk.expose()).unwrap()] {
        assert_eq!(note::decrypt(&k, ring.key_id(), &armored).unwrap().as_bytes(), b"secret");
    }
}

#[test]
fn note_tamper_is_detected() {
    let (ring, dk, _) = Keyring::create(PASS, kdf()).unwrap();
    let armored = note::encrypt(&dk, ring.key_id(), b"secret note body").unwrap();
    let id = ring.key_id();
    // Body byte flip (first base64 char of the body, which is nonce material).
    let body_start = armored.find("\n\n").unwrap() + 2;
    let mut b = armored.clone().into_bytes();
    b[body_start] = if b[body_start] == b'A' { b'B' } else { b'A' };
    assert!(note::decrypt(&dk, id, &String::from_utf8(b).unwrap()).is_err());
    // Header edits.
    let other = armored.replace(&format!("Key-Id: {id}"), "Key-Id: 0000000000000000");
    assert!(matches!(note::decrypt(&dk, id, &other), Err(VaultError::KeyMismatch(_))));
    let v2 = armored.replace("Version: 1", "Version: 2");
    assert!(note::decrypt(&dk, id, &v2).is_err());
    // Truncation.
    let cut = armored.replace(note::END, "");
    assert!(note::decrypt(&dk, id, &cut).is_err());
    // Wrong key.
    let (_, other_dk, _) = Keyring::create(PASS, kdf()).unwrap();
    assert!(matches!(note::decrypt(&other_dk, id, &armored), Err(VaultError::Auth)));
}

#[test]
fn detection_helpers() {
    assert!(note::is_armored("\n  -----BEGIN MAKER ENCRYPTED NOTE-----\nx"));
    assert!(note::is_armored("\u{feff}-----BEGIN MAKER ENCRYPTED NOTE-----"));
    assert!(!note::is_armored("# normal note\n-----BEGIN MAKER ENCRYPTED NOTE-----"));
    assert!(note::has_encrypted_tag("x #encrypted y"));
    assert!(!note::has_encrypted_tag("#encryptedness #encrypted-ish"));
    assert!(note::is_protected("-----BEGIN MAKER ENCRYPTED NOTE-----\n"));
    assert!(note::is_protected("tags: #encrypted"));
    assert!(!note::is_protected("plain"));
}
