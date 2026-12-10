//! Integration tier: the rig client against a real Hamlib `rigctld` running
//! the dummy rig (model 1) from tests/integration/compose.yaml.
//!   MN_IT=1 cargo test -p mn-ham --test it_rigctld -- --ignored
use mn_ham::rig::{self, Ctl};

#[test]
#[ignore = "needs tests/integration services (MN_IT=1)"]
fn dummy_rig_round_trip() {
    if std::env::var("MN_IT").is_err() {
        return;
    }
    let mut c = Ctl::connect("127.0.0.1:14532", 4532).expect("connect to rigctld");
    c.set("F 145500000").expect("set frequency");
    c.set("M FM 15000").expect("set mode");
    let st = rig::status(&mut c).expect("status");
    assert_eq!(st.freq, 145_500_000.0, "{st:?}");
    assert_eq!(st.mode, "FM");
    assert_eq!(st.passband, 15000);
    assert!(!st.ptt);
    // Errors from the daemon surface as errors, not hangs.
    // (Hamlib 4.5 silently accepts an unknown *mode* name, so use a
    // malformed frequency and an unknown level, which it does reject.)
    assert!(c.set("F notanumber").is_err());
    assert!(c.ask("l NOTALEVEL", 1).is_err());
    // Real rigctld reports its own frequency back after another change.
    c.set("F 446006250").unwrap();
    assert_eq!(c.ask("f", 1).unwrap()[0], "446006250");
}
