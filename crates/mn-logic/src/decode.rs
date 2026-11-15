//! Protocol decoders. Each takes a capture plus settings and returns
//! annotations (sample ranges with text) for the viewer and CSV export.

use crate::Capture;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ann {
    pub start: u32,
    pub end: u32,
    pub text: String,
    /// Numeric value where there is one (byte, address, CAN id).
    pub value: Option<u32>,
    pub error: bool,
}

fn ann(start: usize, end: usize, text: impl Into<String>, value: Option<u32>, error: bool) -> Ann {
    Ann { start: start as u32, end: end as u32, text: text.into(), value, error }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Decoder {
    Uart { ch: usize, baud: f64, #[serde(default = "eight")] bits: u8, #[serde(default)] parity: Parity, #[serde(default)] invert: bool },
    I2c { sda: usize, scl: usize },
    Spi { sck: usize, mosi: Option<usize>, miso: Option<usize>, cs: Option<usize>, #[serde(default)] cpol: bool, #[serde(default)] cpha: bool, #[serde(default = "eight")] bits: u8, #[serde(default)] lsb_first: bool },
    Can { ch: usize, bitrate: f64 },
}

fn eight() -> u8 {
    8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

/// Run a decoder. Rows are named for display ("RX", "MOSI"…).
pub fn run(c: &Capture, d: &Decoder) -> Result<Vec<(String, Vec<Ann>)>, String> {
    let chk = |ch: usize| if ch < c.channels.len() { Ok(()) } else { Err(format!("channel {ch} does not exist")) };
    match d {
        Decoder::Uart { ch, baud, bits, parity, invert } => {
            chk(*ch)?;
            if baud.is_nan() || *baud <= 0.0 || c.samplerate / baud < 3.0 {
                return Err(format!("{baud} baud needs a sample rate of at least {}", baud * 3.0));
            }
            if !(5..=9).contains(bits) {
                return Err("UART data bits must be 5–9".into());
            }
            Ok(vec![(c.channels[*ch].clone(), uart(c, *ch, *baud, *bits, *parity, *invert))])
        }
        Decoder::I2c { sda, scl } => {
            chk(*sda)?;
            chk(*scl)?;
            Ok(vec![("I2C".into(), i2c(c, *sda, *scl))])
        }
        Decoder::Spi { sck, mosi, miso, cs, cpol, cpha, bits, lsb_first } => {
            chk(*sck)?;
            for x in [mosi, miso, cs].into_iter().flatten() {
                chk(*x)?;
            }
            if !(1..=32).contains(bits) {
                return Err("SPI word size must be 1–32 bits".into());
            }
            let (o, i) = spi(c, *sck, *mosi, *miso, *cs, *cpol, *cpha, *bits, *lsb_first);
            let mut rows = Vec::new();
            if mosi.is_some() {
                rows.push(("MOSI".into(), o));
            }
            if miso.is_some() {
                rows.push(("MISO".into(), i));
            }
            Ok(rows)
        }
        Decoder::Can { ch, bitrate } => {
            chk(*ch)?;
            if bitrate.is_nan() || *bitrate <= 0.0 || c.samplerate / bitrate < 4.0 {
                return Err(format!("{bitrate} bit/s needs a sample rate of at least {}", bitrate * 4.0));
            }
            Ok(vec![("CAN".into(), can(c, *ch, *bitrate))])
        }
    }
}

fn printable(b: u32) -> String {
    match char::from_u32(b) {
        Some(ch) if (0x20..0x7f).contains(&b) => format!("{ch:?}"),
        _ => String::new(),
    }
}

// ------------------------------------------------------------------ UART

fn uart(c: &Capture, ch: usize, baud: f64, bits: u8, parity: Parity, invert: bool) -> Vec<Ann> {
    let spb = c.samplerate / baud;
    let lvl = |i: usize| c.bit(i, ch) != invert;
    let n = c.len();
    let mut out = Vec::new();
    let mut i = 1;
    while i < n {
        // Start bit: falling edge from idle-high.
        if !(lvl(i - 1) && !lvl(i)) {
            i += 1;
            continue;
        }
        let start = i;
        let at = |k: f64| (start as f64 + spb * k).round() as usize;
        let total_bits = 1 + bits as usize + (parity != Parity::None) as usize + 1;
        if at(total_bits as f64 - 0.5) >= n {
            break;
        }
        if lvl(at(0.5)) {
            // Glitch, not a start bit.
            i += 1;
            continue;
        }
        let mut v = 0u32;
        for b in 0..bits as usize {
            if lvl(at(1.5 + b as f64)) {
                v |= 1 << b;
            }
        }
        let mut k = 1.5 + bits as f64;
        let mut err = None;
        if parity != Parity::None {
            let p = lvl(at(k));
            let ones = (v.count_ones() + p as u32) % 2;
            if (parity == Parity::Even && ones != 0) || (parity == Parity::Odd && ones != 1) {
                err = Some("parity error");
            }
            k += 1.0;
        }
        if !lvl(at(k)) {
            err = Some("framing error");
        }
        let end = at(k + 0.5);
        let text = format!("0x{v:02X} {}", printable(v)).trim().to_string();
        out.push(ann(start, end, err.map(|e| format!("{text} ({e})")).unwrap_or(text), Some(v), err.is_some()));
        // Continue from the middle of the stop bit.
        i = at(k).max(i + 1);
    }
    out
}

// ------------------------------------------------------------------- I2C

fn i2c(c: &Capture, sda: usize, scl: usize) -> Vec<Ann> {
    let mut out = Vec::new();
    let mut in_frame = false;
    let mut bits: Vec<(usize, bool)> = Vec::new();
    let mut first_byte = true;
    let mut read = false;
    let n = c.len();
    for i in 1..n {
        let (d0, d1, k0, k1) = (c.bit(i - 1, sda), c.bit(i, sda), c.bit(i - 1, scl), c.bit(i, scl));
        if k0 && k1 && d0 && !d1 {
            out.push(ann(i, i, if in_frame { "Sr" } else { "S" }, None, false));
            in_frame = true;
            bits.clear();
            first_byte = true;
            continue;
        }
        if k0 && k1 && !d0 && d1 {
            out.push(ann(i, i, "P", None, false));
            in_frame = false;
            bits.clear();
            continue;
        }
        if in_frame && !k0 && k1 {
            bits.push((i, d1));
            if bits.len() == 9 {
                let v = bits[..8].iter().fold(0u32, |a, (_, b)| a << 1 | *b as u32);
                let ack = !bits[8].1;
                let (s, e) = (bits[0].0, bits[8].0);
                let tag = if ack { "ACK" } else { "NACK" };
                if first_byte {
                    read = v & 1 == 1;
                    out.push(ann(s, e, format!("{} 0x{:02X} {tag}", if read { "Read" } else { "Write" }, v >> 1), Some(v >> 1), false));
                    first_byte = false;
                } else {
                    // A NACK after a written byte is an error; after the last read byte it is normal.
                    out.push(ann(s, e, format!("{} 0x{v:02X} {tag}", if read { "R" } else { "W" }), Some(v), !ack && !read));
                }
                bits.clear();
            }
        }
    }
    out
}

// ------------------------------------------------------------------- SPI

#[allow(clippy::too_many_arguments)]
fn spi(c: &Capture, sck: usize, mosi: Option<usize>, miso: Option<usize>, cs: Option<usize>, cpol: bool, cpha: bool, bits: u8, lsb: bool) -> (Vec<Ann>, Vec<Ann>) {
    let (mut o, mut i_out) = (Vec::new(), Vec::new());
    let mut n_bits = 0u8;
    let (mut vo, mut vi) = (0u32, 0u32);
    let mut word_start = 0usize;
    // Sample on the leading edge (CPHA=0) or the trailing edge (CPHA=1).
    // Leading edge is rising when CPOL=0.
    let sample_rising = cpol == cpha;
    for i in 1..c.len() {
        if let Some(cs) = cs {
            if c.bit(i, cs) {
                // Deselected: drop a partial word.
                n_bits = 0;
                continue;
            }
            if c.bit(i - 1, cs) {
                n_bits = 0;
            }
        }
        let (a, b) = (c.bit(i - 1, sck), c.bit(i, sck));
        let edge = if sample_rising { !a && b } else { a && !b };
        if !edge {
            continue;
        }
        if n_bits == 0 {
            word_start = i;
            vo = 0;
            vi = 0;
        }
        let bo = mosi.is_some_and(|m| c.bit(i, m)) as u32;
        let bi = miso.is_some_and(|m| c.bit(i, m)) as u32;
        if lsb {
            vo |= bo << n_bits;
            vi |= bi << n_bits;
        } else {
            vo = vo << 1 | bo;
            vi = vi << 1 | bi;
        }
        n_bits += 1;
        if n_bits == bits {
            let w = (bits as usize).div_ceil(4);
            o.push(ann(word_start, i, format!("0x{vo:0w$X}"), Some(vo), false));
            i_out.push(ann(word_start, i, format!("0x{vi:0w$X}"), Some(vi), false));
            n_bits = 0;
        }
    }
    (o, i_out)
}

// ------------------------------------------------------------------- CAN

fn can(c: &Capture, ch: usize, bitrate: f64) -> Vec<Ann> {
    let bt = c.samplerate / bitrate;
    let n = c.len();
    let mut out = Vec::new();
    let mut i = 1usize;
    let mut idle_since = 0usize;
    while i < n {
        // SOF: dominant (0) after at least 11 recessive bits (or the capture start).
        if !(c.bit(i - 1, ch) && !c.bit(i, ch)) || (i - idle_since) < (bt * 10.5) as usize && idle_since != 0 {
            if !c.bit(i, ch) {
                idle_since = i;
            }
            i += 1;
            continue;
        }
        let sof = i;
        match can_frame(c, ch, bt, sof) {
            Some((end, mut anns)) => {
                out.append(&mut anns);
                i = end.max(i + 1);
                idle_since = i;
            }
            None => {
                i += 1;
                idle_since = i;
            }
        }
    }
    out
}

/// Decode one frame starting at `sof`. Returns the sample after it and its annotations.
fn can_frame(c: &Capture, ch: usize, bt: f64, sof: usize) -> Option<(usize, Vec<Ann>)> {
    let n = c.len();
    let mut boundary = sof as f64;
    let mut raw_pos = Vec::new(); // sample index of each destuffed bit's start
    let mut bits: Vec<bool> = Vec::new();
    let (mut run, mut last): (u8, Option<bool>) = (0, None);
    let mut anns = Vec::new();
    let mut prev_level = false;
    // Read bits with resynchronisation on recessive→dominant edges.
    let read_bit = |boundary: &mut f64, prev_level: &mut bool| -> Option<(usize, bool)> {
        let start = *boundary;
        // Look for an edge near the expected boundary to resync.
        let lo = (start - bt * 0.3).max(1.0) as usize;
        let hi = ((start + bt * 0.3) as usize).min(n - 1);
        let mut s = start;
        for k in lo..=hi {
            if c.bit(k - 1, ch) != c.bit(k, ch) {
                s = k as f64;
                break;
            }
        }
        let sample = (s + bt * 0.7) as usize;
        if sample >= n {
            return None;
        }
        let v = c.bit(sample, ch);
        *boundary = s + bt;
        *prev_level = v;
        Some((s as usize, v))
    };
    // Stuffed region: SOF .. CRC end.
    let mut expect_len: Option<usize> = None;
    loop {
        let (pos, v) = read_bit(&mut boundary, &mut prev_level)?;
        if run == 5 {
            // Stuff bit must differ.
            if Some(v) == last {
                anns.push(ann(pos, pos + bt as usize, "stuff error", None, true));
                return Some((pos + bt as usize, anns));
            }
            run = 1;
            last = Some(v);
            continue;
        }
        if Some(v) == last {
            run += 1;
        } else {
            run = 1;
            last = Some(v);
        }
        raw_pos.push(pos);
        bits.push(v);
        let len = bits.len();
        // Work out the frame length once the control field is known.
        if expect_len.is_none() {
            if len >= 14 && !bits[13] && len == 19 {
                // Standard: SOF(1) ID(11) RTR(1) IDE(1)=0 r0(1) DLC(4) = 19
                let rtr = bits[12];
                let dlc = bits[15..19].iter().fold(0usize, |a, b| a << 1 | *b as usize).min(8);
                expect_len = Some(19 + if rtr { 0 } else { dlc * 8 } + 15);
            } else if len >= 14 && bits[13] && len == 39 {
                // Extended: SOF ID(11) SRR IDE ID(18) RTR r1 r0 DLC(4) = 39
                let rtr = bits[32];
                let dlc = bits[35..39].iter().fold(0usize, |a, b| a << 1 | *b as usize).min(8);
                expect_len = Some(39 + if rtr { 0 } else { dlc * 8 } + 15);
            }
        }
        if expect_len == Some(len) {
            break;
        }
        if len > 160 {
            return None;
        }
    }
    let field = |a: usize, b: usize| bits[a..b].iter().fold(0u32, |acc, x| acc << 1 | *x as u32);
    let ext = bits[13];
    let (id, ctrl_end) = if ext { (field(1, 12) << 18 | field(14, 32), 39) } else { (field(1, 12), 19) };
    let rtr = if ext { bits[32] } else { bits[12] };
    let dlc = field(ctrl_end - 4, ctrl_end) as usize;
    let nbytes = if rtr { 0 } else { dlc.min(8) };
    let data: Vec<u8> = (0..nbytes).map(|k| field(ctrl_end + k * 8, ctrl_end + k * 8 + 8) as u8).collect();
    let crc_at = ctrl_end + nbytes * 8;
    let crc = field(crc_at, crc_at + 15) as u16;
    let ok = crate::synth::crc15(&bits[..crc_at]) == crc;
    let end_of_crc = raw_pos[crc_at + 14] + bt as usize;
    // CRC delimiter, ACK slot, ACK delimiter (no stuffing).
    let (_, _crc_delim) = read_bit(&mut boundary, &mut prev_level)?;
    let (ack_pos, ack) = read_bit(&mut boundary, &mut prev_level)?;
    let _ = read_bit(&mut boundary, &mut prev_level);
    let end = (boundary + bt * 7.0) as usize;
    anns.push(ann(raw_pos[0], raw_pos[ctrl_end - 5], format!("{} 0x{id:0w$X}{}", if ext { "EID" } else { "ID" }, if rtr { " RTR" } else { "" }, w = if ext { 8 } else { 3 }), Some(id), false));
    anns.push(ann(raw_pos[ctrl_end - 4], raw_pos[ctrl_end - 1] + bt as usize, format!("DLC {dlc}"), Some(dlc as u32), false));
    for (k, d) in data.iter().enumerate() {
        anns.push(ann(raw_pos[ctrl_end + k * 8], raw_pos[ctrl_end + k * 8 + 7] + bt as usize, format!("0x{d:02X}"), Some(*d as u32), false));
    }
    anns.push(ann(raw_pos[crc_at], end_of_crc, if ok { format!("CRC 0x{crc:04X}") } else { format!("CRC 0x{crc:04X} (bad)") }, Some(crc as u32), !ok));
    anns.push(ann(ack_pos, ack_pos + bt as usize, if ack { "no ACK" } else { "ACK" }, None, ack));
    Some((end, anns))
}

/// Annotations as CSV rows: row,start_s,end_s,text,value,error.
pub fn to_csv(rate: f64, rows: &[(String, Vec<Ann>)]) -> String {
    let mut s = String::from("row,start_s,end_s,text,value,error\n");
    let q = |t: &str| if t.contains([',', '"']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t.to_string() };
    for (row, anns) in rows {
        for a in anns {
            s.push_str(&format!("{},{:.9},{:.9},{},{},{}\n", q(row), a.start as f64 / rate, a.end as f64 / rate, q(&a.text), a.value.map(|v| v.to_string()).unwrap_or_default(), if a.error { "yes" } else { "" }));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    fn cap(samples: Vec<u32>, rate: f64, n: usize) -> Capture {
        Capture { samplerate: rate, channels: (0..n).map(|i| format!("D{i}")).collect(), samples }
    }

    #[test]
    fn uart_bytes_and_errors() {
        let c = cap(synth::uart(b"Hi\x00\xff", 10, None), 96_000.0, 1);
        let r = run(&c, &Decoder::Uart { ch: 0, baud: 9600.0, bits: 8, parity: Parity::None, invert: false }).unwrap();
        let v: Vec<u32> = r[0].1.iter().map(|a| a.value.unwrap()).collect();
        assert_eq!(v, [b'H' as u32, b'i' as u32, 0, 0xff]);
        assert_eq!(r[0].1[0].text, "0x48 'H'");
        // Even parity round trip, then decode as odd: every byte is flagged.
        let c = cap(synth::uart(b"AB", 8, Some(true)), 8.0, 1);
        let ok = run(&c, &Decoder::Uart { ch: 0, baud: 1.0, bits: 8, parity: Parity::Even, invert: false }).unwrap();
        assert!(ok[0].1.iter().all(|a| !a.error));
        let bad = run(&c, &Decoder::Uart { ch: 0, baud: 1.0, bits: 8, parity: Parity::Odd, invert: false }).unwrap();
        assert!(bad[0].1.iter().all(|a| a.error && a.text.contains("parity")));
        // Wrong baud: garbage (or framing errors), not "Hello" and not a crash.
        let wrong = run(&cap(synth::uart(b"Hello", 10, None), 96_000.0, 1), &Decoder::Uart { ch: 0, baud: 4800.0, bits: 8, parity: Parity::None, invert: false }).unwrap();
        let text: Vec<u8> = wrong[0].1.iter().filter_map(|a| a.value.map(|v| v as u8)).collect();
        assert_ne!(text, b"Hello");
    }

    #[test]
    fn i2c_transactions() {
        let c = cap(synth::i2c(&[(0x48, false, vec![0x01, 0x60]), (0x48, true, vec![0x1a, 0x80])], 2), 400_000.0, 2);
        let r = run(&c, &Decoder::I2c { sda: 0, scl: 1 }).unwrap();
        let t: Vec<&str> = r[0].1.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(t, ["S", "Write 0x48 ACK", "W 0x01 ACK", "W 0x60 ACK", "P", "S", "Read 0x48 ACK", "R 0x1A ACK", "R 0x80 NACK", "P"]);
        assert!(r[0].1.iter().all(|a| !a.error));
    }

    #[test]
    fn spi_words() {
        let c = cap(synth::spi(&[0x9f, 0x00, 0x00], &[0xff, 0xef, 0x40], 2), 1e6, 4);
        let r = run(&c, &Decoder::Spi { sck: 1, mosi: Some(2), miso: Some(3), cs: Some(0), cpol: false, cpha: false, bits: 8, lsb_first: false }).unwrap();
        let o: Vec<u32> = r[0].1.iter().map(|a| a.value.unwrap()).collect();
        let i: Vec<u32> = r[1].1.iter().map(|a| a.value.unwrap()).collect();
        assert_eq!((o, i), (vec![0x9f, 0, 0], vec![0xff, 0xef, 0x40]));
        assert_eq!(r[1].1[1].text, "0xEF");
    }

    #[test]
    fn can_standard_and_extended() {
        let c = cap(synth::can(0x123, false, &[0xde, 0xad, 0xbe, 0xef], 8), 2e6, 1);
        let r = run(&c, &Decoder::Can { ch: 0, bitrate: 250_000.0 }).unwrap();
        let t: Vec<&str> = r[0].1.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(t[..6], ["ID 0x123", "DLC 4", "0xDE", "0xAD", "0xBE", "0xEF"]);
        assert!(t[6].starts_with("CRC ") && !t[6].contains("bad"), "{t:?}");
        assert_eq!(t[7], "ACK");
        let c = cap(synth::can(0x18DAF110, true, &[0x02, 0x01, 0x0c], 10), 5e6, 1);
        let r = run(&c, &Decoder::Can { ch: 0, bitrate: 500_000.0 }).unwrap();
        assert_eq!(r[0].1[0].text, "EID 0x18DAF110");
        assert!(r[0].1.iter().all(|a| !a.error), "{:?}", r[0].1);
        // Lots of identical bits force stuffing: still decodes.
        let c = cap(synth::can(0x000, false, &[0x00, 0x00, 0xff, 0xff], 6), 1.5e6, 1);
        let r = run(&c, &Decoder::Can { ch: 0, bitrate: 250_000.0 }).unwrap();
        assert!(r[0].1.iter().all(|a| !a.error), "{:?}", r[0].1);
        assert_eq!(r[0].1[4].value, Some(0xff));
    }

    #[test]
    fn demo_capture_decodes_everywhere() {
        let c = synth::demo();
        let u = run(&c, &Decoder::Uart { ch: 0, baud: 9600.0, bits: 8, parity: Parity::None, invert: false }).unwrap();
        assert_eq!(u[0].1.iter().map(|a| a.value.unwrap() as u8 as char).collect::<String>(), "Hello");
        let i = run(&c, &Decoder::I2c { sda: 1, scl: 2 }).unwrap();
        assert!(i[0].1.iter().any(|a| a.text == "Write 0x48 ACK"));
        let s = run(&c, &Decoder::Spi { sck: 4, mosi: Some(5), miso: Some(6), cs: Some(3), cpol: false, cpha: false, bits: 8, lsb_first: false }).unwrap();
        assert_eq!(s[1].1.len(), 3);
        let k = run(&c, &Decoder::Can { ch: 7, bitrate: 250_000.0 }).unwrap();
        assert_eq!(k[0].1[0].text, "ID 0x123");
        let csv = to_csv(c.samplerate, &u);
        assert!(csv.starts_with("row,start_s,end_s,text,value,error\nUART TX,"));
        assert!(run(&c, &Decoder::I2c { sda: 1, scl: 99 }).is_err());
    }
}
