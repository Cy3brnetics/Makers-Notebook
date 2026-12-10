//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_encodings_and_profile() {
    let seeds: Vec<Vec<u8>> = vec![b"plain ascii\n".to_vec(), "héllo wörld — ✓\r\n".as_bytes().to_vec(), b"\xef\xbb\xbfBOM utf8".to_vec(), b"\xff\xfeU\x00T\x00F\x00".to_vec(), b"\xfe\xff\x00U\x00T".to_vec(), b"caf\xe9 latin1".to_vec(), vec![0u8, 1, 2, 0xff, 0x80]];
    Fuzz::new("file_engine").seeds(seeds).dict([&b"\xef\xbb\xbf"[..], b"\xff\xfe", b"\xfe\xff", b"\xd8\x00", b"\xdc\x00", b"\xe2\x80\xae", b"\r", b"\n", b"\xc0\x80"]).run(|b| {
        let enc = mn_file_engine::detect_encoding(b);
        if let Ok(text) = mn_file_engine::decode(b, enc) {
            let _ = mn_file_engine::encode(&text, enc);
            let _ = mn_file_engine::scan_unicode(&text);
            let _ = mn_file_engine::line_endings(&text);
        }
        let _ = mn_file_engine::profile(b);
        let e = mn_file_engine::shannon_entropy(b);
        assert!((0.0..=8.0).contains(&e), "entropy {e}");
    });
}
