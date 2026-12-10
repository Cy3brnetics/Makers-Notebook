//! Property test: archive a random project tree, then both browse it
//! (`read_file`) and extract it; every file must come back byte-identical
//! under its original name, whatever the layout, compression and encryption.
//!
//! Names deliberately include what FAT cannot store directly: `:?*"<>|`,
//! trailing dots and spaces, Unicode, long names, and names that differ only
//! in case (FAT is case-insensitive). `PROPTEST_CASES` raises the count.

use mn_projvault::crypto::AeadKind;
use mn_projvault::{ArchiveOptions, Compression, Layout, NewKey, Vault, VaultOptions};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z]{1,8}\\.(md|ino|scad|bin)",
        "[A-Za-z0-9 _.-]{1,20}",
        "[a-zé漢ü🔧]{1,6}",
        "[a-z]{1,4}[:?*\"<>|][a-z]{1,4}",
        "[a-z]{1,6}[. ]",
        "[a-z]{70,90}",
        Just("Readme.md".to_string()),
        Just("README.md".to_string()),
        Just("readme.MD".to_string()),
    ]
    .prop_filter("not . or ..", |n| n != "." && n != ".." && !n.trim().is_empty())
}

fn content() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        2 => proptest::collection::vec(any::<u8>(), 0..2000),
        // Repetitive and larger: exercises chunking and dedup.
        1 => (any::<u8>(), 1usize..300_000).prop_map(|(b, n)| (0..n).map(|i| b.wrapping_add((i / 4096) as u8)).collect()),
        1 => Just(Vec::new()),
    ]
}

/// Up to two directory levels; later duplicates of a path are dropped.
fn tree() -> impl Strategy<Value = BTreeMap<String, Vec<u8>>> {
    proptest::collection::vec((proptest::collection::vec(name(), 1..=3), content()), 1..12).prop_map(|files| {
        let mut m = BTreeMap::new();
        for (parts, c) in files {
            let p = parts.join("/");
            // A file and a directory cannot share a path.
            if m.keys().any(|k: &String| k.starts_with(&format!("{p}/")) || p.starts_with(&format!("{k}/"))) {
                continue;
            }
            m.entry(p).or_insert(c);
        }
        m
    })
}

fn opts() -> impl Strategy<Value = VaultOptions> {
    (0..5u8, any::<bool>()).prop_map(|(k, dedup)| {
        let base = VaultOptions { virtual_size: 2 << 30, kdf_memory_kib: 1024, kdf_iterations: 1, dedup, ..Default::default() };
        match k {
            0 => VaultOptions { layout: Layout::Plain, compression: Compression::None, encryption: None, ..base },
            1 => VaultOptions { layout: Layout::Packed, compression: Compression::None, encryption: None, ..base },
            2 => VaultOptions { layout: Layout::Packed, compression: Compression::Lz4, encryption: None, ..base },
            3 => VaultOptions { layout: Layout::Packed, compression: Compression::Zstd { level: 3 }, encryption: Some(AeadKind::ChaCha20Poly1305), ..base },
            _ => VaultOptions { layout: Layout::Packed, compression: Compression::Zstd { level: 1 }, encryption: Some(AeadKind::Aes256Gcm), ..base },
        }
    })
}

fn read_tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let n = e.file_name().into_string().unwrap();
            let p = if rel.is_empty() { n } else { format!("{rel}/{n}") };
            if e.file_type().unwrap().is_dir() {
                stack.push((e.path(), p));
            } else {
                out.insert(p, fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig { cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(24), ..ProptestConfig::default() })]

    #[test]
    fn archive_browse_extract_round_trip(files in tree(), opt in opts()) {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        for (p, c) in &files {
            let f = src.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, c).unwrap();
        }
        // The host filesystem (ext4) is case-sensitive, so the source really
        // has every file; compare against what is actually on disk.
        let files = read_tree(&src);
        let key = if opt.encryption.is_some() { NewKey::Passphrase("correct horse battery".into()) } else { NewKey::None };
        let vp = t.path().join("v.vhdx");
        let mut v = Vault::create(&vp, &opt, key).unwrap();
        // The plain layout is FAT: names differing only in case can't both
        // live there, and archiving must refuse rather than lose one.
        let fold = |p: &String| p.to_lowercase();
        let collide = files.keys().map(fold).collect::<std::collections::BTreeSet<_>>().len() < files.len()
            || files.keys().any(|p| { let d = p.rsplit_once('/').map(|x| x.0); d.is_some_and(|d| files.keys().any(|q| q != p && q.to_lowercase() == d.to_lowercase())) })
            || { let dirs: std::collections::BTreeSet<String> = files.keys().flat_map(|p| { let v: Vec<&str> = p.split('/').collect(); (1..v.len()).map(move |i| v[..i].join("/")).collect::<Vec<_>>() }).collect();
                 let mut all: Vec<String> = dirs.iter().cloned().chain(files.keys().cloned()).collect(); all.sort(); all.dedup();
                 all.iter().map(|x| x.to_lowercase()).collect::<std::collections::BTreeSet<_>>().len() < all.len() };
        let res = v.archive(&src, "Prop", &ArchiveOptions::default(), &mut |_| {});
        if opt.layout == Layout::Plain && collide {
            let e = res.expect_err("plain layout must refuse case-only collisions");
            prop_assert!(e.to_string().contains("letter case"), "{}", e);
            return Ok(());
        }
        let rep = res.expect("archive");
        prop_assert_eq!(rep.files as usize, files.len(), "{:?}", rep);
        v.close().unwrap();

        let mut v = Vault::open(&vp, false).unwrap();
        if opt.encryption.is_some() {
            v.unlock_passphrase("correct horse battery").unwrap();
        }
        let id = rep.project.clone();
        for (p, c) in &files {
            let got = v.read_file(&id, p).map_err(|e| TestCaseError::fail(format!("read_file {p:?}: {e}")))?;
            prop_assert!(&got == c, "read_file {:?}: {} bytes, want {}", p, got.len(), c.len());
        }
        let out = t.path().join("out");
        v.extract(&id, &out, &mut |_| {}).expect("extract");
        let back = read_tree(&out);
        prop_assert_eq!(back.keys().collect::<Vec<_>>(), files.keys().collect::<Vec<_>>());
        for (p, c) in &files {
            prop_assert!(&back[p] == c, "extracted {:?} differs", p);
        }
    }
}
