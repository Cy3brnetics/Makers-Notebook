use super::*;

fn project(dir: &Path) {
    fs::create_dir_all(dir.join("notes")).unwrap();
    fs::create_dir_all(dir.join("firmware/src")).unwrap();
    fs::create_dir_all(dir.join("firmware/.pio/build")).unwrap();
    fs::write(dir.join("notes/build log.md"), "# Drone FC\n\nThe ESP32-S3-WROOM-1 brownout fix: add 470uF.\n").unwrap();
    fs::write(dir.join("firmware/src/main.cpp"), "#define MOTOR_PIN 21\nvoid setup_motors(int n) {}\n").unwrap();
    fs::write(dir.join("firmware/.pio/build/firmware.bin"), vec![7u8; 5000]).unwrap();
    fs::write(dir.join("bom.csv"), "ref,mpn\nU1,ESP32-S3-WROOM-1\n").unwrap();
    // A big file with repeated content: dedups within itself and across projects.
    let block = noise(1, 1_000_000);
    fs::write(dir.join("capture.bin"), [block.clone(), block].concat()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("notes/build log.md", dir.join("LATEST")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(dir.join("firmware/src/main.cpp"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// Deterministic incompressible bytes (xorshift64).
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn small() -> VaultOptions {
    VaultOptions { virtual_size: 2 << 30, kdf_memory_kib: 1024, kdf_iterations: 1, ..Default::default() }
}

fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let r = format!("{rel}/{}", e.file_name().to_string_lossy());
            let m = fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                stack.push((e.path(), r));
            } else if m.file_type().is_symlink() {
                out.push((r, fs::read_link(e.path()).unwrap().to_string_lossy().as_bytes().to_vec()));
            } else {
                out.push((r, fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn packed_archive_browse_search_revive() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("drone-fc");
    project(&src);
    let vp = t.path().join("vault.vhdx");
    let mut v = Vault::create(&vp, &small(), NewKey::None).unwrap();
    let rep = v.archive(&src, "Drone FC", &ArchiveOptions { drop_rebuildable: true, ..Default::default() }, &mut |_| {}).unwrap();
    assert_eq!(rep.files, 4, "{rep:?}"); // .pio build output dropped
    assert!(rep.reused_chunks > 0, "repeated content dedups: {rep:?}");
    assert!(rep.stored < rep.bytes, "dedup stored less than the input: {rep:?}");
    v.close().unwrap();

    let mut v = Vault::open(&vp, false).unwrap();
    assert!(!v.unclean());
    assert_eq!(v.projects().unwrap()[0].name, "Drone FC");
    let root: Vec<String> = v.list("Drone FC", "").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(root, ["firmware", "notes", "LATEST", "bom.csv", "capture.bin"]);
    assert_eq!(v.read_file("Drone FC", "notes/build log.md").unwrap(), fs::read(src.join("notes/build log.md")).unwrap());
    let hits = v.search("WROOM", 10).unwrap();
    assert!(hits.iter().any(|h| h.path == "notes/build log.md") && hits.iter().any(|h| h.path == "bom.csv"), "{hits:?}");
    assert!(v.search("setup_motors", 10).unwrap().iter().any(|h| h.path == "firmware/src/main.cpp"), "symbol search");
    let out = t.path().join("revived");
    v.extract("Drone FC", &out, &mut |_| {}).unwrap();
    let mut want = tree(&src);
    want.retain(|(p, _)| !p.contains(".pio"));
    assert_eq!(tree(&out), want, "revived tree equals the original (minus rebuildable output)");
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(out.join("firmware/src/main.cpp")).unwrap().permissions()) & 0o777, 0o755);
    let vr = v.verify().unwrap();
    assert!(vr.bad.is_empty() && vr.chunks > 0, "{vr:?}");
}

#[test]
fn encrypted_vault_needs_the_passphrase_and_hides_names() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("secret-proj");
    project(&src);
    let vp = t.path().join("enc.vhdx");
    let opt = VaultOptions { encryption: Some(AeadKind::ChaCha20Poly1305), ..small() };
    let mut v = Vault::create(&vp, &opt, NewKey::Passphrase("correct horse battery".into())).unwrap();
    v.archive(&src, "NDA Prototype", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    v.close().unwrap();
    // Names and contents are not visible in the raw file.
    let raw = fs::read(&vp).unwrap();
    for needle in [&b"NDA Prototype"[..], b"brownout", b"MOTOR_PIN"] {
        assert!(!raw.windows(needle.len()).any(|w| w == needle), "{} leaked", String::from_utf8_lossy(needle));
    }
    let mut v = Vault::open(&vp, true).unwrap();
    assert!(v.is_locked());
    assert!(matches!(v.projects(), Err(Error::Locked)));
    assert!(matches!(v.unlock_passphrase("wrong passphrase"), Err(Error::WrongPassphrase)));
    v.unlock_passphrase("correct horse battery").unwrap();
    assert_eq!(v.read_file("NDA Prototype", "firmware/src/main.cpp").unwrap(), fs::read(src.join("firmware/src/main.cpp")).unwrap());
    v.lock();
    assert!(v.is_locked());
}

#[test]
fn second_project_reuses_chunks_and_remove_gc() {
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    project(&a);
    project(&b);
    let vp = t.path().join("v.vhdx");
    let mut v = Vault::create(&vp, &VaultOptions { compression: Compression::Lz4, ..small() }, NewKey::None).unwrap();
    let r1 = v.archive(&a, "A", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    let r2 = v.archive(&b, "B", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    assert_eq!(r2.new_chunks, 0, "identical project stores nothing new: {r2:?}");
    assert!(r1.new_chunks > 0);
    assert!(v.archive(&b, "B", &ArchiveOptions::default(), &mut |_| {}).is_err(), "duplicate name");
    v.remove_project("A").unwrap();
    assert_eq!(v.gc().unwrap(), 0, "B still references every chunk");
    v.remove_project("B").unwrap();
    assert!(v.gc().unwrap() > 0);
    assert_eq!(v.stats().unwrap().projects, 0);
}

#[test]
fn plain_layout_is_ordinary_files_and_rejects_crypto() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    project(&src);
    fs::write(src.join("notes/what?.md"), "odd name").unwrap();
    let vp = t.path().join("plain.vhdx");
    let opt = VaultOptions { layout: Layout::Plain, compression: Compression::None, dedup: false, ..small() };
    assert!(Vault::create(&t.path().join("x.vhdx"), &VaultOptions { encryption: Some(AeadKind::Aes256Gcm), ..opt.clone() }, NewKey::Passphrase("long enough pass".into())).is_err());
    let mut v = Vault::create(&vp, &opt, NewKey::None).unwrap();
    v.archive(&src, "Plain One", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    assert_eq!(v.read_file("Plain One", "notes/what?.md").unwrap(), b"odd name");
    v.close().unwrap();
    // The file is visible as itself inside the FAT volume (escaped name).
    let disk = Vhdx::open(&vp, false).unwrap();
    let fsys = FileSystem::new(disk, FsOptions::new()).unwrap();
    let mut s = String::new();
    fsys.root_dir().open_file("projects/Plain One/notes/what%3F.md").unwrap().read_to_string(&mut s).unwrap();
    assert_eq!(s, "odd name");
}

#[test]
fn mirror_rewrites_only_changed_blocks() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    project(&src);
    let vp = t.path().join("v.vhdx");
    let mut v = Vault::create(&vp, &small(), NewKey::None).unwrap();
    v.archive(&src, "P", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    v.close().unwrap();
    let mp = t.path().join("mirror.vhdx");
    let r1 = mirror::mirror(&vp, &mp, &mut |_, _| {}).unwrap();
    assert_eq!(r1.changed, r1.blocks);
    let r2 = mirror::mirror(&vp, &mp, &mut |_, _| {}).unwrap();
    assert_eq!(r2.changed, 0);
    assert_eq!(fs::read(&vp).unwrap(), fs::read(&mp).unwrap());
    let mut v = Vault::open(&vp, true).unwrap();
    fs::write(src.join("notes/new.md"), "later").unwrap();
    v.archive(&src, "P2", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    v.close().unwrap();
    let r3 = mirror::mirror(&vp, &mp, &mut |_, _| {}).unwrap();
    assert!(r3.changed > 0 && r3.changed < r3.blocks, "{r3:?}");
    assert_eq!(fs::read(&vp).unwrap(), fs::read(&mp).unwrap());
    // The mirror is itself a working vault.
    let m = Vault::open(&mp, false).unwrap();
    assert_eq!(m.projects().unwrap().len(), 2);
}

#[test]
fn compact_drops_removed_projects() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    project(&src);
    let vp = t.path().join("v.vhdx");
    let mut v = Vault::create(&vp, &small(), NewKey::None).unwrap();
    v.archive(&src, "Keep", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    fs::write(src.join("huge.bin"), noise(9, 3_000_000)).unwrap();
    v.archive(&src, "Drop", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    v.remove_project("Drop").unwrap();
    v.gc().unwrap();
    let c = v.compact_into(&t.path().join("c.vhdx"), NewKey::None, 1024).unwrap();
    assert_eq!(c.projects().unwrap().iter().map(|p| p.name.clone()).collect::<Vec<_>>(), ["Keep"]);
    assert!(c.stats().unwrap().stored_bytes < v.stats().unwrap().stored_bytes + 1);
}

#[test]
fn unclean_close_is_detected() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    project(&src);
    let vp = t.path().join("v.vhdx");
    let mut v = Vault::create(&vp, &small(), NewKey::None).unwrap();
    v.archive(&src, "P", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    std::mem::forget(v); // simulate a crash: no unmount
    let mut v = Vault::open(&vp, true).unwrap();
    assert!(v.unclean());
    assert!(v.verify().unwrap().bad.is_empty());
    assert!(!v.unclean());
}

#[test]
fn helpers() {
    assert_eq!(fat_component("a:b?.txt"), "a%3Ab%3F.txt");
    assert_eq!(fat_component("trail."), "trail%2E");
    assert_eq!(fat_component("100%"), "100%25");
    assert_eq!(symbols("#define LED 13\nmodule box(w) {\nvoid loop() {\nint x = 3;\n"), "LED box loop");
}

/// Regression (found by tests/prop_roundtrip.rs): in the plain layout,
/// `Readme.md` and `README.md` are one FAT entry and the second write
/// overwrote the first. Now the archive is refused; packed keeps both.
#[test]
fn plain_layout_refuses_case_only_collisions_packed_keeps_both() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("p");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("Readme.md"), "one").unwrap();
    fs::write(src.join("README.md"), "two").unwrap();
    let plain = VaultOptions { layout: Layout::Plain, compression: Compression::None, ..small() };
    let mut v = Vault::create(&t.path().join("plain.vhdx"), &plain, NewKey::None).unwrap();
    let e = v.archive(&src, "P", &ArchiveOptions::default(), &mut |_| {}).unwrap_err();
    assert!(e.to_string().contains("letter case"), "{e}");
    let mut v = Vault::create(&t.path().join("packed.vhdx"), &small(), NewKey::None).unwrap();
    let rep = v.archive(&src, "P", &ArchiveOptions::default(), &mut |_| {}).unwrap();
    assert_eq!(v.read_file(&rep.project, "Readme.md").unwrap(), b"one");
    assert_eq!(v.read_file(&rep.project, "README.md").unwrap(), b"two");
}
