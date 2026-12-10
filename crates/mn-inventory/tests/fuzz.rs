//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_bom_and_values() {
    let csv = "Reference,Value,Footprint,Qty,MPN\nR1 R2,10k,R_0603,2,RC0603FR-0710KL\nC1,100n,C_0603,1,\n\"U1, U2\",STM32,LQFP-48,2,STM32F103C8T6\n";
    let md = "| Ref | Value | Qty |\n|---|---|---|\n| R1 | 10k | 2 |\n| C1 | 100nF | 1 |\n";
    Fuzz::new("bom").seeds([csv, md]).dict([",", "\"", "|", "\n", "-1", "99999999999999999999", "1e308"]).run_str(|t| {
        let _ = mn_inventory::bom::parse_csv(t);
        let _ = mn_inventory::bom::parse_markdown(t);
        let _ = mn_inventory::ingest::parse_packing_slip(t);
    });
    Fuzz::new("values").seeds(["4k7", "100nF", "2.2uH", "M3x8", "1R5", "10%", "0.1µF", "[)>\u{1e}06\u{1d}PSTM32\u{1d}Q10\u{1e}\u{04}"]).run_str(|t| {
        let _ = mn_inventory::value::parse(t);
        let _ = mn_inventory::value::parse_fastener(t);
        let _ = mn_inventory::ingest::parse_barcode(t);
    });
}
