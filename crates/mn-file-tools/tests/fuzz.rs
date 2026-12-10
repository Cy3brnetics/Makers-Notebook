//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_hex_inspector() {
    Fuzz::new("inspect").seeds([&b"\x7fELF\x02\x01\x01"[..], b"\x00\x00\x80\x3f\xff\xff\xff\xff", b"x"]).run(|b| {
        let _ = mn_file_tools::inspect_types(b);
        let _ = mn_file_tools::hex_rows(b, u64::MAX - 8, 16);
        let _ = mn_file_tools::hex_rows(b, 0, 1);
        let half = b.len() / 2;
        let _ = mn_file_tools::aligned_edits(&b[..half], &b[half..], 64);
    });
}

#[test]
fn fuzz_json_grid() {
    Fuzz::new("json_grid").seeds([r#"[{"a":1,"b":"x"},{"a":2,"c":[1,2]}]"#, r#"{"rows":[[1,2],[3,4]]}"#, "[]", "1"]).dict(["[", "]", "{", "}", ",", ":", "\"", "1e999", "null"]).run_str(|t| {
        let _ = mn_file_tools::json_grid(t, 0, 50);
        let _ = mn_file_tools::json_grid(t, usize::MAX, usize::MAX);
    });
}

