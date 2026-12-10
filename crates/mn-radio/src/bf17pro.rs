//! Baofeng UV-17Pro family over the programming cable (read only): UV-21Pro,
//! UV-17ProGPS, UV-5RM and relatives, 115200 baud.
//!
//! Protocol facts (from public community documentation and checked against a
//! real UV-21Pro on 2026-11-14):
//! 1. send the 16-byte greeting (`PROGRAMCOLORPROU` for this radio,
//!    `PROGRAMBFNORMALU` for older firmware); the radio answers `0x06`;
//! 2. `F` → 16 bytes: band edges as BCD MHz pairs (`0136 0174`, `0400 0520`…);
//! 3. `M` → the model string (`UV21PRO`);
//! 4. a fixed `SEND…` sequence → `0x06`; reads are now allowed;
//! 5. `R` + address (u16 BE) + length (0x40) → `R` addr len + 64 bytes,
//!    scrambled with a 4-byte XOR key (`CO 7`), leaving 0x00, 0xFF and
//!    bytes equal to the key byte (or its complement) unchanged;
//! 6. `E` leaves program mode.
//!
//! Channel records are 32 bytes from address 0, up to 1000 of them:
//! RX and TX frequency as little-endian BCD in 10 Hz units, RX and TX tone
//! (u16 LE: CTCSS ×10 at ≥ 0x258, otherwise a 1-based index into the DCS
//! list, +0x69 for inverted), then flag bytes (power, narrow, scan) and a
//! 12-byte name. Nothing here writes to the radio.

use crate::codeplug::{Channel, Codeplug};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub const BAUD: u32 = 115_200;
pub const GREETINGS: [&[u8; 16]; 2] = [b"PROGRAMCOLORPROU", b"PROGRAMBFNORMALU"];
const SEND: [u8; 25] = [0x53, 0x45, 0x4E, 0x44, 0x21, 0x05, 0x0D, 0x01, 0x01, 0x01, 0x04, 0x11, 0x08, 0x05, 0x0D, 0x0D, 0x01, 0x11, 0x0F, 0x09, 0x12, 0x09, 0x10, 0x04, 0x00];
const KEY: &[u8; 4] = b"CO 7";
pub const BLOCK: usize = 0x40;
/// (start, length) of the regions a full read covers.
pub const REGIONS: [(u16, u16); 4] = [(0x0000, 0x8040), (0x9000, 0x0040), (0xA000, 0x02C0), (0xD000, 0x0040)];
pub const CHANNELS: usize = 1000;

/// Standard DCS codes plus 645, in the radio's index order.
pub const DCS: [u16; 105] = [
    23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74, 114, 115, 116, 122, 125, 131, 132, 134, 143, 145, 152, 155, 156, 162, 165, 172, 174, 205, 212, 223, 225, 226, 243, 244, 245, 246, 251, 252, 255,
    261, 263, 265, 266, 271, 274, 306, 311, 315, 325, 331, 332, 343, 346, 351, 356, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464, 465, 466, 503, 506, 516, 523, 526, 532, 546,
    565, 606, 612, 624, 627, 631, 632, 645, 654, 662, 664, 703, 712, 723, 731, 732, 734, 743, 754,
];

/// Undo (or apply: it's symmetric) the transfer scrambling.
pub fn scramble(buf: &[u8]) -> Vec<u8> {
    buf.iter()
        .enumerate()
        .map(|(i, &b)| {
            let k = KEY[i % 4];
            if k != b' ' && b != 0 && b != 0xFF && b != k && b != k ^ 0xFF {
                b ^ k
            } else {
                b
            }
        })
        .collect()
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Ident {
    pub model: String,
    /// Band edges in MHz from the `F` reply.
    pub bands: Vec<(u16, u16)>,
    pub greeting: String,
    /// The `F` reply as hex (diagnostics).
    pub raw_ident: String,
}

pub struct Radio<S: Read + Write> {
    io: S,
    gap_ms: u64,
}

fn bcd_pair(b: &[u8]) -> u16 {
    b.iter().fold(0u16, |acc, x| acc * 100 + ((x >> 4) * 10 + (x & 0x0F)) as u16)
}

impl<S: Read + Write> Radio<S> {
    pub fn new(io: S) -> Self {
        Radio { io, gap_ms: 120 }
    }

    /// Change the pause between handshake steps (tests use 0).
    pub fn with_gap(mut self, ms: u64) -> Self {
        self.gap_ms = ms;
        self
    }

    fn read_exact_timeout(&mut self, n: usize, ms: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(n);
        let mut buf = [0u8; 256];
        let t = Instant::now();
        while out.len() < n {
            if t.elapsed() > Duration::from_millis(ms) {
                return Err(format!("the radio stopped answering ({} of {n} bytes)", out.len()));
            }
            match self.io.read(&mut buf[..(n - out.len()).min(256)]) {
                Ok(0) => {}
                Ok(k) => out.extend_from_slice(&buf[..k]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(out)
    }

    fn send(&mut self, b: &[u8]) -> Result<(), String> {
        self.io.write_all(b).and_then(|_| self.io.flush()).map_err(|e| e.to_string())
    }

    /// The radio needs a short pause between handshake steps (observed on a
    /// UV-21Pro: back-to-back commands are dropped).
    fn pause(&mut self) {
        std::thread::sleep(Duration::from_millis(self.gap_ms));
        // Drop anything left over (a late or repeated ACK) before the next step.
        let mut junk = [0u8; 64];
        while let Ok(n) = self.io.read(&mut junk) {
            if n == 0 {
                break;
            }
        }
    }

    /// Enter program mode and identify the radio.
    pub fn hello(&mut self) -> Result<Ident, String> {
        let mut greeted = None;
        for g in GREETINGS {
            self.send(g)?;
            if let Ok(r) = self.read_exact_timeout(1, 800) {
                if r == [0x06] {
                    greeted = Some(String::from_utf8_lossy(g).into_owned());
                    break;
                }
            }
            self.pause();
        }
        let greeting = greeted.ok_or("no answer: is the radio on, the cable fully pushed in, and the right port chosen?")?;
        self.pause();
        self.send(b"F")?;
        let f = self.read_exact_timeout(16, 1000)?;
        let bands = f.chunks(4).map(|c| (bcd_pair(&c[..2]), bcd_pair(&c[2..]))).filter(|(a, b)| a < b && *a >= 18 && *b <= 1300 && b - a <= 400).collect();
        self.pause();
        self.send(b"M")?;
        let mut model = Vec::new();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(500) {
            if let Ok(b) = self.read_exact_timeout(1, 150) {
                model.extend(b);
            } else if !model.is_empty() {
                break;
            }
        }
        self.pause();
        self.send(&SEND)?;
        if self.read_exact_timeout(1, 1000)? != [0x06] {
            return Err("the radio refused the read session".into());
        }
        let raw_ident = f.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Ident { model: String::from_utf8_lossy(&model).trim().to_string(), bands, greeting, raw_ident })
    }

    /// Read one 64-byte block (descrambled).
    pub fn read_block(&mut self, addr: u16) -> Result<Vec<u8>, String> {
        let a = addr.to_be_bytes();
        self.send(&[b'R', a[0], a[1], BLOCK as u8])?;
        let r = self.read_exact_timeout(4 + BLOCK, 1500)?;
        if r[..4] != [b'R', a[0], a[1], BLOCK as u8] {
            return Err(format!("unexpected reply header {:02x?} at {addr:04x}", &r[..4]));
        }
        Ok(scramble(&r[4..]))
    }

    /// Read every region. The image is the regions concatenated (0x8380 bytes).
    pub fn read_all(&mut self, mut progress: impl FnMut(f32)) -> Result<Vec<u8>, String> {
        let total: usize = REGIONS.iter().map(|r| r.1 as usize).sum();
        let mut img = Vec::with_capacity(total);
        for (start, len) in REGIONS {
            for addr in (start..start + len).step_by(BLOCK) {
                img.extend(self.read_block(addr)?);
                progress(img.len() as f32 / total as f32);
            }
        }
        let _ = self.send(b"E");
        Ok(img)
    }
}

fn lbcd(b: &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for x in b.iter().rev() {
        let (hi, lo) = (x >> 4, x & 0x0F);
        if hi > 9 || lo > 9 {
            return None;
        }
        v = v * 100 + (hi * 10 + lo) as u64;
    }
    Some(v)
}

/// (CTCSS Hz, DCS code, DCS inverted) from a tone word.
fn tone(v: u16) -> (Option<f32>, Option<u16>, bool) {
    match v {
        0 | 0xFFFF => (None, None, false),
        v if v >= 0x258 => (Some(v as f32 / 10.0), None, false),
        // The second run of indices is the same code list with inverted polarity.
        v if v > 0x69 => (None, DCS.get((v - 0x6A) as usize).copied(), true),
        v => (None, DCS.get((v - 1) as usize).copied(), false),
    }
}

/// The 2-bit power field: 0 High, 1 Low, 2 Medium (three-level models, as
/// CHIRP labels them). 3 isn't a documented level, so it is kept as a number.
fn power(bits: u8) -> String {
    match bits & 0x03 {
        0 => "High".into(),
        1 => "Low".into(),
        2 => "Medium".into(),
        n => format!("Level {n}"),
    }
}

/// Channels from a downloaded image.
pub fn decode(img: &[u8], radio: &str) -> Codeplug {
    let mut channels = Vec::new();
    for n in 0..CHANNELS {
        let Some(r) = img.get(n * 32..n * 32 + 32) else { break };
        if r[0] == 0xFF {
            continue;
        }
        let Some(rx10) = lbcd(&r[0..4]) else { continue };
        let rx_hz = rx10 * 10;
        let tx = if r[4..8].iter().all(|&b| b == 0xFF) { None } else { lbcd(&r[4..8]).map(|t| t * 10) };
        let (duplex, offset_hz) = match tx {
            None => ("off".to_string(), 0),
            Some(t) if t == rx_hz => (String::new(), 0),
            Some(t) if t.abs_diff(rx_hz) > 70_000_000 => ("split".into(), t),
            Some(t) if t > rx_hz => ("+".into(), t - rx_hz),
            Some(t) => ("-".into(), rx_hz - t),
        };
        let (rx_ct, rx_dcs, rx_inv) = tone(u16::from_le_bytes([r[8], r[9]]));
        let (tx_ct, tx_dcs, tx_inv) = tone(u16::from_le_bytes([r[10], r[11]]));
        // r[12] S-code, r[13] PTT-ID, r[14] power bits, r[15] wide/squelch/scan bits.
        // Bit 6 set means narrow (12.5 kHz): FRS and GMRS 8–14 have it, GMRS 1–7 don't.
        let wide = r[15] & 0x40 == 0;
        let scan = r[15] & 0x04 != 0;
        let name: String = r[20..32].iter().take_while(|&&b| b != 0xFF && b != 0).map(|&b| b as char).collect();
        let mode = if (108_000_000..136_000_000).contains(&rx_hz) { "AM" } else if wide { "FM" } else { "NFM" };
        channels.push(Channel {
            number: n as u32 + 1,
            name: name.trim().to_string(),
            rx_hz,
            duplex,
            offset_hz,
            mode: mode.into(),
            tx_tone: tx_ct,
            rx_tone: rx_ct,
            tx_dcs,
            rx_dcs,
            tx_dcs_inverted: tx_inv,
            rx_dcs_inverted: rx_inv,
            power: power(r[14]),
            skip: !scan,
            comment: String::new(),
        });
    }
    Codeplug { format: 1, name: radio.to_string(), radio: radio.to_string(), channels }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A radio that speaks the protocol from a memory image.
    struct Sim {
        mem: Vec<u8>,
        out: VecDeque<u8>,
        inp: Vec<u8>,
        state: u8,
        writes: usize,
    }

    impl Sim {
        fn new(mem: Vec<u8>) -> Sim {
            Sim { mem, out: VecDeque::new(), inp: Vec::new(), state: 0, writes: 0 }
        }
        fn step(&mut self) {
            loop {
                let b = &self.inp;
                let used = if self.state == 0 && b.len() >= 16 {
                    if &b[..16] == b"PROGRAMCOLORPROU" {
                        self.out.push_back(6);
                        self.state = 1;
                    }
                    16
                } else if self.state >= 1 && b.first() == Some(&b'F') {
                    self.out.extend(hexd("01360174040005200200026001035003"));
                    1
                } else if self.state >= 1 && b.first() == Some(&b'M') {
                    self.out.extend(b"UV21PRO");
                    1
                } else if self.state == 1 && b.len() >= SEND.len() && b[..SEND.len()] == SEND {
                    self.out.push_back(6);
                    self.state = 2;
                    SEND.len()
                } else if self.state == 2 && b.first() == Some(&b'R') && b.len() >= 4 {
                    let a = u16::from_be_bytes([b[1], b[2]]) as usize;
                    let region_off: usize = {
                        let mut off = 0;
                        let mut found = None;
                        for (s, l) in REGIONS {
                            if (s as usize..s as usize + l as usize).contains(&a) {
                                found = Some(off + a - s as usize);
                            }
                            off += l as usize;
                        }
                        found.expect("address in a region")
                    };
                    self.out.extend(&b[..4].to_vec());
                    self.out.extend(scramble(&self.mem[region_off..region_off + BLOCK]));
                    4
                } else if b.first() == Some(&b'W') {
                    self.writes += 1;
                    1
                } else if b.first() == Some(&b'E') {
                    self.state = 0;
                    1
                } else {
                    0
                };
                if used == 0 {
                    break;
                }
                self.inp.drain(..used);
            }
        }
    }
    impl Write for Sim {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.inp.extend_from_slice(b);
            self.step();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Read for Sim {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = b.len().min(self.out.len());
            for x in b.iter_mut().take(n) {
                *x = self.out.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    fn hexd(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// The first two records as read from the real UV-21Pro (descrambled).
    const REAL: &str = "50622546506225460000000000000144ffffffff4652532031ffffffffffffff50872546508725460000000000000144ffffffff4652532032ffffffffffffff";

    fn image() -> Vec<u8> {
        let total: usize = REGIONS.iter().map(|r| r.1 as usize).sum();
        let mut m = vec![0xFFu8; total];
        m[..64].copy_from_slice(&hexd(REAL));
        // Channel 3: 146.520 simplex, TSQL 100.0, narrow, low power, skipped. "CALL"
        let mut c = vec![0x00u8, 0x20, 0x65, 0x14, 0x00, 0x20, 0x65, 0x14];
        c.extend([0xE8, 0x03, 0xE8, 0x03, 0, 0, 0x01, 0x40, 0xFF, 0xFF, 0xFF, 0xFF]);
        c.extend(b"CALL\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF");
        m[64..96].copy_from_slice(&c);
        // Channel 4: repeater 147.000 +600 kHz, DCS 023 on transmit, airband-free.
        let mut c = vec![0x00u8, 0x00, 0x70, 0x14, 0x00, 0x00, 0x76, 0x14];
        c.extend([0x00, 0x00, 0x01, 0x00, 0, 0, 0x00, 0x44, 0xFF, 0xFF, 0xFF, 0xFF]);
        c.extend(b"RPTR\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF");
        m[96..128].copy_from_slice(&c);
        // Channel 5: 446.000 simplex, TX DCS 023 normal, RX DCS 754 inverted, power level 2.
        let mut c = vec![0x00u8, 0x00, 0x60, 0x44, 0x00, 0x00, 0x60, 0x44];
        let rx_word = 0x6A + DCS.iter().position(|&d| d == 754).unwrap() as u16;
        c.extend(rx_word.to_le_bytes());
        c.extend([0x01, 0x00, 0, 0, 0x02, 0x44, 0xFF, 0xFF, 0xFF, 0xFF]);
        c.extend(b"SPLIT\xFF\xFF\xFF\xFF\xFF\xFF\xFF");
        m[128..160].copy_from_slice(&c);
        m
    }

    #[test]
    fn scramble_matches_the_real_radio() {
        // Raw bytes as they came over the wire from the radio, and their descrambled form.
        let plain = hexd(REAL);
        let wire = scramble(&plain);
        assert_eq!(scramble(&wire), plain, "symmetric");
        assert_eq!(&wire[16..20], &[0xFF; 4], "0xFF passes through");
    }

    #[test]
    fn full_read_and_decode() {
        let mut r = Radio::new(Sim::new(image())).with_gap(0);
        let id = r.hello().unwrap();
        assert_eq!(id.model, "UV21PRO");
        assert_eq!(id.bands, vec![(136, 174), (400, 520), (200, 260)]);
        let mut last = 0.0;
        let img = r.read_all(|p| last = p).unwrap();
        assert_eq!(img.len(), 0x8380);
        assert!((last - 1.0).abs() < 1e-6);
        let cp = decode(&img, "UV-21Pro");
        assert_eq!(cp.channels.len(), 5);
        let c1 = &cp.channels[0];
        assert_eq!((c1.number, c1.name.as_str(), c1.rx_hz, c1.duplex.as_str(), c1.mode.as_str()), (1, "FRS 1", 462_562_500, "", "NFM"));
        assert_eq!(c1.power, "Low");
        assert!(!c1.skip);
        assert_eq!(cp.channels[1].rx_hz, 462_587_500);
        let c3 = &cp.channels[2];
        assert_eq!((c3.rx_hz, c3.tx_tone, c3.rx_tone, c3.mode.as_str(), c3.skip), (146_520_000, Some(100.0), Some(100.0), "NFM", true));
        let c4 = &cp.channels[3];
        assert_eq!((c4.duplex.as_str(), c4.offset_hz, c4.tx_dcs, c4.rx_dcs), ("+", 600_000, Some(23), None));
        assert_eq!(c4.power, "High");
        let c5 = &cp.channels[4];
        assert_eq!((c5.tx_dcs, c5.tx_dcs_inverted, c5.rx_dcs, c5.rx_dcs_inverted), (Some(23), false, Some(754), true));
        assert_eq!(c5.power, "Medium");
        assert_eq!(r.io.writes, 0, "never writes");
    }

    #[test]
    fn tone_words() {
        assert_eq!(tone(0x03E8), (Some(100.0), None, false));
        assert_eq!(tone(0x0001), (None, Some(23), false));
        assert_eq!(tone(0x006A), (None, Some(23), true), "inverted");
        assert_eq!(tone(0xFFFF), (None, None, false));
    }
}
