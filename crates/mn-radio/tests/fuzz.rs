//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


fn bf_image() -> Vec<u8> {
    let mut img = vec![0xffu8; 0x8380];
    // Two synthetic channels (not anyone's real list): 146.520 simplex and a
    // 147.000 +600 repeater with a 100.0 Hz tone.
    let ch = |img: &mut Vec<u8>, i: usize, rx: &[u8; 4], tx: &[u8; 4], tone: u16, name: &[u8]| {
        let o = i * 32;
        img[o..o + 4].copy_from_slice(rx);
        img[o + 4..o + 8].copy_from_slice(tx);
        img[o + 8..o + 10].copy_from_slice(&tone.to_le_bytes());
        img[o + 10..o + 12].copy_from_slice(&tone.to_le_bytes());
        img[o + 14] = 0;
        img[o + 15] = 0x04;
        img[o + 20..o + 32].fill(0xff);
        img[o + 20..o + 20 + name.len()].copy_from_slice(name);
    };
    ch(&mut img, 0, &[0x00, 0x20, 0x65, 0x14], &[0x00, 0x20, 0x65, 0x14], 0xffff, b"CALL");
    ch(&mut img, 1, &[0x00, 0x00, 0x70, 0x14], &[0x00, 0x00, 0x76, 0x14], 1000, b"RPT");
    img
}

#[test]
fn fuzz_bf17pro_decode() {
    Fuzz::new("bf17pro").seed(bf_image()).seed(vec![0u8; 64]).dict([&[0xffu8, 0xff][..], &[0x58, 0x02], &[0x69, 0x00], &[0x99, 0x99, 0x99, 0x99]]).iters_div(4).run(|b| {
        let _ = mn_radio::bf17pro::decode(b, "UV21PRO");
        let _ = mn_radio::bf17pro::scramble(&b[..b.len().min(256)]);
    });
}

#[test]
fn fuzz_uvk5() {
    Fuzz::new("uvk5_decode").seed(vec![0xffu8; mn_radio::uvk5::EEPROM_SIZE]).seed(vec![0u8; 16]).iters_div(4).run(|b| {
        let _ = mn_radio::uvk5::decode(b, "UV-K5");
    });
    let frame = [0xab, 0xcd, 0x04, 0x00, 0x14, 0x05, 0x04, 0x00, 0x00, 0x00, 0xdc, 0xba];
    Fuzz::new("uvk5_unframe").seed(frame).dict([&[0xabu8, 0xcd][..], &[0xdc, 0xba], &[0xff, 0xff]]).run(|b| {
        let _ = mn_radio::uvk5::unframe(b);
    });
}

#[test]
fn fuzz_chirp_csv() {
    let c = "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,Mode,TStep,Skip,Comment\n0,CALL,146.520000,,0.000000,,88.5,88.5,023,NN,FM,5.00,,\n1,RPT,147.000000,+,0.600000,Tone,100.0,100.0,023,NN,NFM,5.00,S,\n";
    Fuzz::new("chirp").seed(c).dict([",", "\"", "\n", "-", "+", "split", "Tone", "TSQL", "DTCS", "99999999.9", "-1", "NaN"]).run_str(|t| {
        let _ = mn_radio::chirp::import(t, "x");
    });
}
