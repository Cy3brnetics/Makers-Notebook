//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_frames() {
    let key = [7u8; 32];
    let mut a = Vec::new();
    mn_enclave_proto::write_frame(&mut a, Some(&key), 1, &serde_json::json!({"Status": null})).unwrap();
    let mut b = Vec::new();
    mn_enclave_proto::write_frame(&mut b, None, 0, &serde_json::json!({"Hello": {"version": 1}})).unwrap();
    Fuzz::new("enclave_frame").seeds([a, b]).dict([&[0xffu8, 0xff, 0xff, 0xff][..], &[0x20, 0, 0, 0], b"{", b"}", b"\"seq\":"]).run(|buf| {
        let _ = mn_enclave_proto::read_frame::<_, mn_enclave_proto::Request>(&mut &buf[..], Some(&key), 1);
        let _ = mn_enclave_proto::read_frame::<_, mn_enclave_proto::Request>(&mut &buf[..], None, 0);
        let _ = mn_enclave_proto::read_frame::<_, mn_enclave_proto::Reply>(&mut &buf[..], None, 0);
    });
}
