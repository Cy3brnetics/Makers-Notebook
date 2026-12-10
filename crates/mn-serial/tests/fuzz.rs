//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_line_framer_and_plotter() {
    Fuzz::new("serial_lines").seeds([&b"temp:21.5,hum:40\r\nraw 1 2 3\n"[..], b"\r\r\n\n", b"\x00\xff\x1b[31mred\x1b[0m\n"]).dict([&b"\r\n"[..], b"\n", b"\r", b",", b":", b"\t", b"1e309", b"nan"]).run(|b| {
        let mut f = mn_serial::LineFramer::new(64);
        for chunk in b.chunks(7) {
            for line in f.push(chunk) {
                assert!(line.len() <= 64 * 4, "line over max_len: {}", line.len());
                let _ = mn_serial::parse_plot_line(&line);
            }
        }
        let s = mn_serial::text_score(b);
        assert!(s.is_finite(), "text score {s}");
    });
}
