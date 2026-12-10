//! Regression (found by tests/prop_converge.rs): two conflicts on one file
//! within the same minute got the same conflict-copy name, and the second
//! copy silently overwrote the first edit.

use mn_sync::rules::{Rules, SyncConfig};
use mn_sync::store::{Local, Store};
use std::fs;
use std::path::Path;

fn sync(h: &mut Store, r: &Path, d: usize) {
    let rules = Rules::new(r, &SyncConfig::default()).unwrap();
    mn_sync::sync_once(r, &rules, &mut Local { store: h, device: format!("d{d}") }, &format!("dev-{d}")).unwrap();
}

fn contents(r: &Path) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = fs::read_dir(r).unwrap().flatten().filter(|e| e.file_name() != ".maker").map(|e| fs::read(e.path()).unwrap()).collect();
    v.sort();
    v
}

#[test]
fn two_conflicts_in_one_minute_keep_every_edit() {
    let t = tempfile::tempdir().unwrap();
    let mut h = Store::open(&t.path().join("hub")).unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let w = |r: &Path, c: &[u8]| {
        fs::write(r.join("a.bin"), c).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
    };
    w(&a, b"\0w1");
    w(&b, b"\0w2");
    sync(&mut h, &a, 1);
    sync(&mut h, &b, 2); // conflict 1: w2 becomes a copy
    w(&b, b"\0w3");
    w(&a, b"\0w4");
    for _ in 0..3 {
        sync(&mut h, &a, 1);
        sync(&mut h, &b, 2); // conflict 2, same minute
    }
    let want: Vec<Vec<u8>> = vec![b"\0w2".to_vec(), b"\0w3".to_vec(), b"\0w4".to_vec()];
    assert_eq!(contents(&a), want);
    assert_eq!(contents(&b), want);
}
