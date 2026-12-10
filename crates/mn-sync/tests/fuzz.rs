//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_three_way_merge() {
    // Bytes split into base / ours / theirs at two marker bytes.
    Fuzz::new("merge3").seeds(["a\nb\nc\n\x00a\nB\nc\n\x00a\nb\nC\n", "x\n\x00x\ny\n\x00z\n", "\x00\x00"]).dict(["\n", "\x00", "<<<<<<<", "=======", ">>>>>>>"]).run(|b| {
        let mut parts = b.splitn(3, |&c| c == 0);
        let (base, ours, theirs) = (parts.next().unwrap_or(&[]), parts.next().unwrap_or(&[]), parts.next().unwrap_or(&[]));
        let (Some(base), Some(ours), Some(theirs)) = (mn_sync::merge::mergeable(base), mn_sync::merge::mergeable(ours), mn_sync::merge::mergeable(theirs)) else { return };
        if let Some(m) = mn_sync::merge::merge3(base, ours, theirs) {
            // Identities that must hold for a clean merge.
            if ours == theirs {
                assert_eq!(m, ours);
            }
        }
        if ours == base {
            assert_eq!(mn_sync::merge::merge3(base, ours, theirs).as_deref(), Some(theirs));
        }
    });
}

#[test]
fn fuzz_rules_and_ids() {
    let d = std::env::temp_dir();
    let r = mn_sync::rules::Rules::new(&d, &mn_sync::rules::SyncConfig { include: vec!["*.md".into(), "**/*.bin".into()], ..Default::default() }).unwrap();
    Fuzz::new("sync_rules").seeds(["notes/a.md", "../etc/passwd", "build/out.bin", "a/b/c/.git/config", "proj-1"]).dict(["/", "..", ".", "\\", "\0", "*", "**"]).run_str(|p| {
        let _ = r.verdict(p);
        let _ = r.dir_out(p);
        let _ = mn_sync::store::check_project_id(p);
        let _ = mn_sync::merge::conflict_name(p, "dev", "20261115");
    });
}
