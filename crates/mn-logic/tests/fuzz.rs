//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


use std::io::Write;

fn sr_seed() -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("version", o).unwrap();
    z.write_all(b"2").unwrap();
    z.start_file("metadata", o).unwrap();
    z.write_all(b"[global]\nsigrok version=0.5.2\n\n[device 1]\ncapturefile=logic-1\ntotal probes=3\nsamplerate=1 MHz\ntotal analog=0\nprobe1=D0\nprobe2=D1\nprobe3=D2\nunitsize=1\n").unwrap();
    z.start_file("logic-1-1", o).unwrap();
    z.write_all(&(0..256u32).map(|i| (i % 8) as u8).collect::<Vec<_>>()).unwrap();
    z.finish().unwrap().into_inner()
}

#[test]
fn fuzz_vcd() {
    let v = "$date x $end\n$timescale 1 us $end\n$scope module t $end\n$var wire 1 ! D0 $end\n$var wire 1 \" D1 $end\n$var wire 8 # bus $end\n$upscope $end\n$enddefinitions $end\n#0 1! 0\"\n#5 0!\nb1010 #\n#10 1\" 1!\n#4294967296 0!\n";
    Fuzz::new("vcd").seed(v).dict(["$var wire 1 ", "$end", "$timescale ", "#", "#18446744073709551615", "1 s", "100 fs", "$comment samplerate 1 GHz $end", "b", "x", "z"]).run_str(|t| {
        if let Ok(c) = mn_logic::import::vcd(t) {
            let _ = mn_logic::overview(&c, 1000);
        }
    });
}

#[test]
fn fuzz_sigrok_session() {
    Fuzz::new("sigrok_sr").seed(sr_seed()).dict([&b"unitsize=8"[..], b"total probes=64", b"samplerate=0", b"PK\x03\x04", b"logic-1-2"]).run(|b| {
        if let Ok(c) = mn_logic::import::sigrok(b) {
            let _ = mn_logic::overview(&c, 1000);
        }
    });
}

#[test]
fn fuzz_csv_and_decoders() {
    let csv = "time,D0,D1\n0,1,0\n1e-6,0,1\n2e-6,1,1\n3e-6,0,0\n";
    Fuzz::new("logic_csv").seed(csv).run_str(|t| {
        if let Ok(c) = mn_logic::import::csv(t, Some(1e6)) {
            use mn_logic::decode::*;
            for d in [Decoder::Uart { ch: 0, baud: 9600.0, bits: 8, parity: Parity::Even, invert: false }, Decoder::I2c { sda: 0, scl: 1 }, Decoder::Spi { sck: 0, mosi: Some(1), miso: None, cs: Some(5), cpol: false, cpha: true, bits: 8, lsb_first: false }, Decoder::Can { ch: 1, bitrate: 500_000.0 }] {
                let _ = run(&c, &d);
            }
        }
    });
}
