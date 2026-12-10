//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_touchstone() {
    let s1 = "! NanoVNA\n# MHz S RI R 50\n1.0 0.5 -0.1\n2.0 0.4 -0.2\n3.0 0.3 -0.3\n";
    let s2 = "# GHz S MA R 50\n1 0.9 -10 0.1 80 0.1 80 0.8 -20\n2 0.8 -20 0.2 70 0.2 70 0.7 -30\n";
    let db = "# Hz S DB R 75\n1000000 -20 45\n2000000 -18 40\n";
    Fuzz::new("touchstone").seeds([s1, s2, db]).dict(["# ", "Hz", "GHz", "S", "RI", "MA", "DB", "R ", "0", "1e309", "-1e309", "nan", "inf", "!", "\n"]).run_str(|t| {
        let _ = mn_rf::touchstone::parse(t, false);
        let _ = mn_rf::touchstone::parse(t, true);
    });
}
