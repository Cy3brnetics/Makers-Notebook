//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_scope_preamble_and_profile() {
    Fuzz::new("scpi_preamble").seeds(["0,0,1200,1,8.0e-9,-4.8e-6,0,4.0e-3,0,128", "+1.0,-2.0"]).dict([",", "e308", "-e", "nan", "inf"]).run_str(|p| {
        if let Ok(pre) = mn_scpi::scope::parse_preamble(p) {
            let _ = mn_scpi::scope::scale(1, &pre, &[0, 128, 255, 7]);
        }
        let _ = mn_scpi::parse_number(p);
    });
    let prof = "name = \"Bench PSU\"\nmatch = \"RIGOL TECHNOLOGIES,DP8\"\n[actions]\nset_voltage = \"SOUR{ch}:VOLT {v}\"\nmeasure_voltage = \"MEAS:VOLT? CH{ch}\"\n";
    Fuzz::new("scpi_profile").seed(prof).dict(["{ch}", "{v}", "{", "}", "\"", "=", "[actions]\n"]).run_str(|t| {
        if let Ok(p) = mn_scpi::profile::Profile::parse(t) {
            let _ = p.render("set_voltage", u32::MAX, Some(f64::NAN));
            let _ = p.matches(t);
        }
    });
}
