//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_armored_notes() {
    let kdf = mn_vault::KdfParams { m_kib: 8, t: 1, p: 1 };
    let (_ring, dk, _rk) = mn_vault::Keyring::create("correct horse battery staple", kdf).unwrap();
    let a = mn_vault::note::encrypt(&dk, "k1", b"secret bench notes").unwrap();
    let b = mn_vault::note::encrypt(&dk, "k1", b"").unwrap();
    Fuzz::new("vault_note").seeds([a.clone(), b]).dict(["-----BEGIN", "-----END", "=", "\n", "k1", "A", "/"]).run_str(|t| {
        let _ = mn_vault::note::is_armored(t);
        let _ = mn_vault::note::key_id(t);
        // Tampering must be detected, never decrypt to something else.
        if let Ok(s) = mn_vault::note::decrypt(&dk, "k1", t) {
            assert!(t == a || s.as_bytes().is_empty() || s.as_bytes() == b"secret bench notes", "tampered note decrypted");
        }
    });
}
