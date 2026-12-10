//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_iq_and_sigmf() {
    let meta = r#"{"global":{"core:datatype":"ci16_le","core:sample_rate":2048000,"core:version":"1.0.0"},"captures":[{"core:sample_start":0,"core:frequency":433920000}],"annotations":[]}"#;
    Fuzz::new("sigmf").seed(meta).dict(["\"core:datatype\":", "\"cf32_le\"", "\"cu8\"", "\"ri64_be\"", "1e999", "-1", "0"]).run_str(|t| {
        let _ = mn_dsp::iq::sigmf_meta(t);
    });
    Fuzz::new("iq_raw").seeds([vec![0u8, 1, 2, 3, 4, 5, 6, 7], vec![0x80; 33]]).run(|b| {
        for dt in ["cu8", "ci8", "ci16_le", "cf32_le", "ci16_be", "cf64_le", "rf32_le", "bogus"] {
            let _ = mn_dsp::iq::from_raw(b, dt, 2.048e6, 433.92e6);
        }
    });
}
