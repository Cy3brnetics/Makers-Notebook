//! Property test: any interleaving of edits, deletes and syncs on several
//! devices against one hub ends with every device holding the same files,
//! and no edit is lost unless someone replaced or deleted it *after seeing
//! it*. Contents are binary (never auto-merged), so a concurrent edit must
//! survive as a conflict copy.
//!
//! `PROPTEST_CASES` raises the case count (default 48 here).

use mn_sync::rules::{Rules, SyncConfig};
use mn_sync::store::{Local, Store};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const DEVICES: usize = 3;
const PATHS: [&str; 3] = ["a.bin", "d/b.bin", "d/e/c.bin"];

#[derive(Debug, Clone)]
enum Op {
    Write(usize, usize),
    Delete(usize, usize),
    Sync(usize),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..DEVICES, 0..PATHS.len()).prop_map(|(d, p)| Op::Write(d, p)),
        1 => (0..DEVICES, 0..PATHS.len()).prop_map(|(d, p)| Op::Delete(d, p)),
        3 => (0..DEVICES).prop_map(Op::Sync),
    ]
}

/// Working files of a device (not `.maker/`: state, trash, local config).
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if p == ".maker" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &p, out);
            } else {
                out.insert(p, fs::read(e.path()).unwrap());
            }
        }
    }
    let mut m = BTreeMap::new();
    walk(root, "", &mut m);
    m
}

fn sync(hub: &mut Store, root: &Path, d: usize) {
    let rules = Rules::new(root, &SyncConfig::default()).unwrap();
    let mut r = Local { store: hub, device: format!("d{d}") };
    mn_sync::sync_once(root, &rules, &mut r, &format!("dev-{d}")).expect("sync");
}

/// Change detection uses size + mtime first; keep edits distinguishable.
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(3));
}

fn run(ops: &[Op]) -> Result<(), TestCaseError> {
    let t = tempfile::tempdir().unwrap();
    let mut hub = Store::open(&t.path().join("hub")).unwrap();
    let roots: Vec<PathBuf> = (0..DEVICES).map(|d| t.path().join(format!("dev{d}"))).collect();
    for r in &roots {
        fs::create_dir_all(r).unwrap();
    }
    let mut written: BTreeSet<Vec<u8>> = BTreeSet::new();
    // Contents someone replaced or deleted while looking at them.
    let mut superseded: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut n = 0u32;
    for op in ops {
        match *op {
            Op::Write(d, p) => {
                let f = roots[d].join(PATHS[p]);
                if let Ok(old) = fs::read(&f) {
                    superseded.insert(old);
                }
                n += 1;
                // A NUL byte makes it binary: never three-way merged.
                let c = format!("\0dev{d}-write{n}").into_bytes();
                fs::create_dir_all(f.parent().unwrap()).unwrap();
                fs::write(&f, &c).unwrap();
                written.insert(c);
                tick();
            }
            Op::Delete(d, p) => {
                let f = roots[d].join(PATHS[p]);
                if let Ok(old) = fs::read(&f) {
                    superseded.insert(old);
                    fs::remove_file(&f).unwrap();
                    tick();
                }
            }
            Op::Sync(d) => sync(&mut hub, &roots[d], d),
        }
    }
    // Quiesce: everyone syncs until nothing changes (bounded).
    let mut last = None;
    for _ in 0..4 {
        for (d, r) in roots.iter().enumerate() {
            sync(&mut hub, r, d);
        }
        let now: Vec<_> = roots.iter().map(|r| files(r)).collect();
        if last.as_ref() == Some(&now) {
            break;
        }
        last = Some(now);
    }
    let fin: Vec<_> = roots.iter().map(|r| files(r)).collect();
    for d in 1..DEVICES {
        prop_assert_eq!(&fin[0], &fin[d], "device {} differs from device 0", d);
    }
    let present: BTreeSet<Vec<u8>> = fin[0].values().cloned().collect();
    for c in &present {
        prop_assert!(written.contains(c), "content nobody wrote: {:?}", String::from_utf8_lossy(c));
    }
    for c in written.difference(&superseded) {
        prop_assert!(present.contains(c), "lost edit {:?}; final files {:?}", String::from_utf8_lossy(c), fin[0].keys().collect::<Vec<_>>());
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(48), ..ProptestConfig::default() })]

    #[test]
    fn devices_converge_without_losing_edits(ops in proptest::collection::vec(op(), 1..40)) {
        run(&ops)?;
    }
}
