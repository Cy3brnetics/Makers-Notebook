//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_formula_and_hex() {
    Fuzz::new("obd_formula").seeds(["(A*256+B)/4", "A-40", "((A<<8)|B)*0.1", "-(-(A))", "A/0"]).dict(["(", ")", "A", "B", "C", "D", "*", "/", "+", "-", "<<", ">>", "|", "&", "1e308", "99999999999999999999"]).run_str(|t| {
        if let Ok(e) = mn_obd::formula::parse(t) {
            let _ = format!("{e:?}");
        }
    });
    Fuzz::new("obd_hex").seeds(["41 0C 1A F8", "7E8 06 41 00 BE 3F A8 13", "NO DATA", ">"]).run_str(|t| {
        let _ = mn_obd::hex_bytes(t);
    });
}

#[test]
fn fuzz_formula_nesting() {
    let deep = format!("{}A{}", "(".repeat(100_000), ")".repeat(100_000));
    let _ = mn_obd::formula::parse(&deep);
    let _ = mn_obd::formula::parse(&"-".repeat(100_000));
}
