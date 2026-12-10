//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_thermal_frames() {
    Fuzz::new("thermal").seeds(["21.5,22.0,22.5,23.0\n21.0,21.5,22.0,22.5\n", "FRAME 2x2 20.1 20.2 20.3 20.4", "nan,inf,-inf,1e308\n"]).dict([",", "\n", "nan", "inf", "-", "x", "FRAME "]).run_str(|t| {
        let _ = mn_thermal::parse_csv(t);
        let _ = mn_thermal::parse_line(t, None);
        let _ = mn_thermal::parse_line(t, Some((32, 24)));
        let _ = mn_thermal::parse_line(t, Some((0, usize::MAX)));
    });
}
