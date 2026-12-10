//! Integration tier: the real `sigrok-cli` (0.7.2, libsigrok 0.5.2,
//! libsigrokdecode 0.5.3) checked against our importers and decoders.
//!
//! Run with `MN_IT=1 cargo test -p mn-logic --test it_sigrok -- --ignored`.
//! Uses `MN_SIGROK_CLI` if set, else `tests/integration/bin/sigrok-cli`
//! (the docker wrapper around the `mn-it-tools` image). sigrok stays a
//! separate program, as in the app: nothing GPL is linked.

use mn_logic::{decode, import, synth, Capture};
use std::path::{Path, PathBuf};
use std::process::Command;

fn sigrok() -> Command {
    let tool = std::env::var_os("MN_SIGROK_CLI").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/integration/bin/sigrok-cli"));
    Command::new(tool)
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("run sigrok-cli");
    assert!(out.status.success(), "sigrok-cli failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn enabled() -> bool {
    std::env::var("MN_IT").is_ok_and(|v| v == "1")
}

/// The wrapper bind-mounts /tmp, so scratch files live there.
fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("mn-it-sigrok").tempdir_in("/tmp").unwrap()
}

/// A minimal VCD for a capture (one wire per channel, 1 sample = 1 tick).
fn to_vcd(c: &Capture) -> String {
    let period_ns = (1e9 / c.samplerate).round() as u64;
    let mut s = format!("$timescale {period_ns} ns $end\n$scope module t $end\n");
    for (i, n) in c.channels.iter().enumerate() {
        s += &format!("$var wire 1 {} {n} $end\n", (b'!' + i as u8) as char);
    }
    s += "$upscope $end\n$enddefinitions $end\n";
    let mut last = None;
    for (t, &v) in c.samples.iter().enumerate() {
        if Some(v) != last {
            s += &format!("#{t}");
            for i in 0..c.channels.len() {
                if last.is_none_or(|l: u32| (l ^ v) >> i & 1 == 1) {
                    s += &format!(" {}{}", v >> i & 1, (b'!' + i as u8) as char);
                }
            }
            s.push('\n');
            last = Some(v);
        }
    }
    s += &format!("#{}\n", c.samples.len());
    s
}

/// Bytes from `sigrok-cli -A` lines like `uart-1: 48` or `i2c-1: Data write: 10`.
fn hex_bytes(out: &str) -> Vec<u8> {
    out.lines().filter_map(|l| l.rsplit(": ").next()).filter_map(|h| u8::from_str_radix(h.trim(), 16).ok()).collect()
}

#[test]
#[ignore = "needs sigrok-cli (tests/integration)"]
fn demo_capture_vcd_and_session_agree() {
    if !enabled() {
        return;
    }
    let d = scratch();
    let sr = d.path().join("demo.sr");
    let vcd = d.path().join("demo.vcd");
    // One acquisition saved as a session, then converted by libsigrok
    // itself, so both of our readers see exactly the same samples.
    run(sigrok().args(["-d", "demo", "--config", "samplerate=1MHz", "--samples", "4096", "--channels", "D0,D1,D2,D3", "-o"]).arg(&sr));
    run(sigrok().arg("-i").arg(&sr).args(["-O", "vcd", "-o"]).arg(&vcd));
    let a = import::read("demo.sr", &std::fs::read(&sr).unwrap()).expect("our .sr reader");
    let b = import::read("demo.vcd", &std::fs::read(&vcd).unwrap()).expect("our VCD reader");
    assert_eq!(a.samplerate, 1e6);
    assert_eq!(b.samplerate, 1e6);
    assert_eq!(a.channels, ["D0", "D1", "D2", "D3"]);
    assert_eq!(b.channels, a.channels);
    assert_eq!(a.len(), 4096);
    // A VCD ends at its last value change, so it can be shorter.
    let n = b.len().min(a.len());
    assert!(n > 4000, "VCD gave {} samples", b.len());
    assert_eq!(a.samples[..n], b.samples[..n]);
    // The demo pattern is not constant.
    assert!(a.samples.iter().any(|&s| s != a.samples[0]));
}

#[test]
#[ignore = "needs sigrok-cli (tests/integration)"]
fn uart_decoder_matches_libsigrokdecode() {
    if !enabled() {
        return;
    }
    let msg = b"Maker's Notebook \x00\xff\x55\xaa";
    let c = Capture { samplerate: 96_000.0, channels: vec!["D0".into()], samples: synth::uart(msg, 10, None) };
    let d = scratch();
    let f = d.path().join("uart.vcd");
    std::fs::write(&f, to_vcd(&c)).unwrap();
    // libsigrok's own reading of our VCD writer agrees with ours.
    let back = import::vcd(&std::fs::read_to_string(&f).unwrap()).unwrap();
    assert_eq!(back.samples[..c.len()], c.samples[..]);
    let theirs = hex_bytes(&run(sigrok().arg("-i").arg(&f).args(["-P", "uart:rx=D0:baudrate=9600", "-A", "uart=rx-data"])));
    let rows = decode::run(&c, &decode::Decoder::Uart { ch: 0, baud: 9600.0, bits: 8, parity: decode::Parity::None, invert: false }).unwrap();
    let ours: Vec<u8> = rows[0].1.iter().filter(|a| !a.error).filter_map(|a| a.value).map(|v| v as u8).collect();
    assert_eq!(theirs, msg, "libsigrokdecode");
    assert_eq!(ours, theirs);
}

#[test]
#[ignore = "needs sigrok-cli (tests/integration)"]
fn i2c_decoder_matches_libsigrokdecode() {
    if !enabled() {
        return;
    }
    let tx = vec![(0x50u8, false, vec![0x00, 0x10]), (0x50, true, vec![0xde, 0xad, 0xbe, 0xef])];
    let c = Capture { samplerate: 1e6, channels: vec!["SDA".into(), "SCL".into()], samples: synth::i2c(&tx, 4) };
    let d = scratch();
    let f = d.path().join("i2c.vcd");
    std::fs::write(&f, to_vcd(&c)).unwrap();
    let out = run(sigrok().arg("-i").arg(&f).args(["-P", "i2c:sda=SDA:scl=SCL", "-A", "i2c=address-read:address-write:data-read:data-write"]));
    let theirs = hex_bytes(&out);
    // Their addresses are 7-bit; data bytes follow in bus order.
    assert_eq!(theirs, [0x50, 0x00, 0x10, 0x50, 0xde, 0xad, 0xbe, 0xef], "{out}");
    let rows = decode::run(&c, &decode::Decoder::I2c { sda: 0, scl: 1 }).unwrap();
    let ours: Vec<String> = rows[0].1.iter().map(|a| a.text.clone()).collect();
    for want in ["50", "DE", "AD", "BE", "EF"] {
        assert!(ours.iter().any(|t| t.to_ascii_uppercase().contains(want)), "our I2C rows {ours:?} lack {want}");
    }
    assert!(rows[0].1.iter().all(|a| !a.error), "{ours:?}");
}
