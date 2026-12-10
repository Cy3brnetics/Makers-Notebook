//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


fn elf_seeds() -> Vec<Vec<u8>> {
    // Real ELF files from this machine (small ones) plus a minimal header.
    let mut v: Vec<Vec<u8>> = ["/usr/bin/true", "/usr/bin/false", "/usr/bin/echo"].iter().filter_map(|p| std::fs::read(p).ok()).filter(|b| b.len() < 200_000).collect();
    let mut h = vec![0u8; 64];
    h[..4].copy_from_slice(b"\x7fELF");
    h[4] = 2; h[5] = 1; h[6] = 1; h[16] = 2; h[18] = 0x28;
    v.push(h);
    v
}

#[test]
fn fuzz_elf() {
    Fuzz::new("elf").seeds(elf_seeds()).dict([&b"\x7fELF"[..], b"\x01", b"\x02", b".text\0", b".symtab\0", b"\xff\xff\xff\xff", b"\x00\x00\x00\x80"]).iters_div(2).run(|b| {
        let _ = mn_binary::parse_elf(b);
    });
}

#[test]
fn fuzz_ihex() {
    let h = ":10010000214601360121470136007EFE09D2190140\n:100110002146017E17C20001FF5F16002148011928\n:02000004FFFFFC\n:04000005000000CD2A\n:00000001FF\n";
    Fuzz::new("ihex").seed(h).dict([":", "FF", "00", "02000004", "02000002", "04000005", "00000001FF", "\n"]).run_str(|t| {
        let _ = mn_binary::parse_ihex(t);
    });
}

/// Regression (found by fuzzing): a section-header offset near the top of
/// the address space overflowed `shoff + i * shentsize`. Built by hand rather
/// than kept as the fuzzer's file, which was a mutated system binary.
#[test]
fn section_offset_overflow_is_an_error() {
    let mut h = vec![0u8; 64];
    h[..4].copy_from_slice(b"\x7fELF");
    h[4] = 2; // 64-bit
    h[5] = 1; // little endian
    h[6] = 1;
    h[0x28..0x30].copy_from_slice(&(u64::MAX - 10).to_le_bytes()); // e_shoff
    h[0x3A..0x3C].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    h[0x3C..0x3E].copy_from_slice(&3u16.to_le_bytes()); // e_shnum
    assert!(mn_binary::parse_elf(&h).is_err());
}
