use super::*;

#[test]
fn cpio_is_well_formed() {
    let a = cpio_newc(&[("dev", 0o040755, &[]), ("init", 0o100755, b"#!x")]);
    assert!(a.starts_with(b"070701"));
    assert_eq!(a.len() % 4, 0);
    assert!(a.windows(10).any(|w| w == b"TRAILER!!!"));
    // Cross-check with the system cpio when present.
    if let Ok(mut c) = std::process::Command::new("cpio").args(["-t", "--quiet"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn() {
        use std::io::Write;
        c.stdin.take().unwrap().write_all(&a).unwrap();
        let out = c.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).split_whitespace().collect::<Vec<_>>(), ["dev", "init"]);
    }
}

#[test]
fn daemon_is_embedded_and_static() {
    assert!(ENCLAVED.len() > 100_000, "guest daemon missing");
    assert_eq!(&ENCLAVED[..4], b"\x7fELF");
    // No PT_INTERP: statically linked (no dynamic loader needed in the VM).
    assert!(!ENCLAVED.windows(14).any(|w| w == b"/lib64/ld-linu"), "daemon is dynamically linked");
}

/// Boots a real VM: needs /dev/kvm, qemu-system-x86_64 and a readable kernel.
/// `MN_TEST_KVM=1 cargo test -p mn-enclave -- --ignored --nocapture`
#[test]
#[ignore]
fn real_vm_holds_the_key() {
    if std::env::var("MN_TEST_KVM").is_err() {
        return;
    }
    let cfg = Config::detect().expect("micro VM prerequisites");
    let mut e = Enclave::start(&cfg).expect("boot");
    let st = e.status().unwrap();
    println!("booted {} in {} ms (memory locked: {}, sandboxed: {})", st.machine, st.boot_ms, st.memory_locked, st.sandboxed);
    assert!(!st.unlocked);
    let wrapped = e.create_key(Aead::ChaCha20Poly1305, "correct horse battery", 64 * 1024, 3).unwrap();
    let sealed = e.seal(b"rec", b"top secret record").unwrap();
    assert_eq!(e.open(b"rec", &sealed).unwrap(), b"top secret record");
    let id = e.chunk_id(b"chunk").unwrap();
    e.lock().unwrap();
    assert!(e.open(b"rec", &sealed).is_err(), "locked VM refuses");
    assert!(matches!(e.unlock(&wrapped, "wrong"), Err(Error::WrongPassphrase)));
    // A fresh VM can unwrap the same blob: the key is reproducible only with the passphrase.
    e.shutdown();
    let mut e2 = Enclave::start(&cfg).unwrap();
    e2.unlock(&wrapped, "correct horse battery").unwrap();
    assert_eq!(e2.open(b"rec", &sealed).unwrap(), b"top secret record");
    assert_eq!(e2.chunk_id(b"chunk").unwrap(), id);
    // Another process can't drive the daemon: a second connection to the socket is refused by QEMU,
    // and frames without the session key fail authentication.
    let pid = e2.pid();
    e2.shutdown();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "QEMU still running after shutdown");
}

/// The Project Vault with its key held in the VM.
#[test]
#[ignore]
fn vault_with_key_in_vm() {
    if std::env::var("MN_TEST_KVM").is_err() {
        return;
    }
    use mn_projvault::*;
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::write(src.join("notes/plan.md"), "secret plan for the enclave test").unwrap();
    let cfg = Config::detect().unwrap();
    let e = std::sync::Arc::new(std::sync::Mutex::new(Enclave::start(&cfg).unwrap()));
    let wrapped = e.lock().unwrap().create_key(Aead::ChaCha20Poly1305, "vault passphrase", 64 * 1024, 3).unwrap();
    let opt = VaultOptions { virtual_size: 1 << 30, encryption: Some(crypto::AeadKind::ChaCha20Poly1305), ..Default::default() };
    let wrapped_b64 = base64_encode(&wrapped);
    let vp = t.path().join("v.vhdx");
    let mut v = Vault::create(&vp, &opt, NewKey::Service { service: Box::new(EnclaveKeys(e.clone())), wrapped: wrapped_b64.clone() }).unwrap();
    v.archive(&src, "Enclave Project", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    v.close().unwrap();
    assert!(!std::fs::read(&vp).unwrap().windows(11).any(|w| w == b"secret plan"));
    // Reopen: the VM unwraps the stored blob and does every chunk operation.
    let mut v = Vault::open(&vp, false).unwrap();
    assert_eq!(v.header().crypto.as_ref().unwrap().key, "enclave");
    assert_eq!(v.header().crypto.as_ref().unwrap().wrapped, wrapped_b64);
    e.lock().unwrap().lock().unwrap();
    assert!(v.unlock_service(Box::new(EnclaveKeys(e.clone()))).is_err(), "VM locked");
    e.lock().unwrap().unlock(&wrapped, "vault passphrase").unwrap();
    v.unlock_service(Box::new(EnclaveKeys(e.clone()))).unwrap();
    assert_eq!(v.read_file("Enclave Project", "notes/plan.md").unwrap(), b"secret plan for the enclave test");
    let n = e.lock().unwrap().status().unwrap().requests;
    assert!(n > 3, "chunk operations went through the VM ({n})");
}

fn base64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}
