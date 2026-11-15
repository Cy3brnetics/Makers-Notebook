//! APRS: Bell 202 AFSK at 1200 baud (mark 1200 Hz, space 2200 Hz), NRZI,
//! HDLC framing with bit stuffing, CRC-16/X.25, and AX.25 UI frames.

use serde::Serialize;

pub fn fcs(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &b in data {
        let mut x = b;
        for _ in 0..8 {
            let bit = (crc ^ x as u16) & 1;
            crc >>= 1;
            if bit != 0 {
                crc ^= 0x8408;
            }
            x >>= 1;
        }
    }
    !crc
}

fn addr(call: &str, last: bool, h: bool) -> Vec<u8> {
    let (c, ssid) = call.split_once('-').map(|(c, s)| (c, s.parse::<u8>().unwrap_or(0))).unwrap_or((call, 0));
    let mut out: Vec<u8> = format!("{:<6}", c.to_ascii_uppercase()).bytes().take(6).map(|b| b << 1).collect();
    out.push(0x60 | (ssid & 0x0f) << 1 | last as u8 | (h as u8) << 7);
    out
}

/// AX.25 UI frame bytes (no FCS): `src>dest,path…:info`.
pub fn ax25(src: &str, dest: &str, path: &[&str], info: &str) -> Vec<u8> {
    let mut f = addr(dest, false, false);
    f.extend(addr(src, path.is_empty(), false));
    for (i, p) in path.iter().enumerate() {
        f.extend(addr(p.trim_end_matches('*'), i + 1 == path.len(), p.ends_with('*')));
    }
    f.extend([0x03, 0xf0]);
    f.extend(info.bytes());
    f
}

/// Modulate frames as AFSK audio (for tests and the demo).
pub fn modulate(frames: &[Vec<u8>], rate: f64) -> Vec<f32> {
    let mut bits: Vec<bool> = Vec::new();
    let flag = |bits: &mut Vec<bool>| (0..8).for_each(|i| bits.push(0x7e >> i & 1 == 1));
    for _ in 0..30 {
        flag(&mut bits);
    }
    for f in frames {
        let mut data = f.clone();
        let c = fcs(f);
        data.extend([c as u8, (c >> 8) as u8]);
        let mut ones = 0;
        for b in data {
            for i in 0..8 {
                let bit = b >> i & 1 == 1;
                bits.push(bit);
                ones = if bit { ones + 1 } else { 0 };
                if ones == 5 {
                    bits.push(false);
                    ones = 0;
                }
            }
        }
        for _ in 0..3 {
            flag(&mut bits);
        }
    }
    // NRZI: 0 toggles the tone, 1 keeps it. Continuous phase.
    let spb = rate / 1200.0;
    let mut out = Vec::new();
    let (mut mark, mut phase, mut t) = (true, 0.0f64, 0.0f64);
    for b in bits {
        if !b {
            mark = !mark;
        }
        let f = if mark { 1200.0 } else { 2200.0 };
        t += spb;
        while (out.len() as f64) < t {
            phase += 2.0 * std::f64::consts::PI * f / rate;
            out.push(phase.sin() as f32 * 0.5);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Packet {
    pub start_s: f64,
    /// TNC2 text: `SRC>DEST,PATH:info`
    pub text: String,
    pub src: String,
    pub dest: String,
    pub path: Vec<String>,
    pub info: String,
}

fn parse_ax25(f: &[u8], start_s: f64) -> Option<Packet> {
    let mut calls = Vec::new();
    let mut i = 0;
    loop {
        let a = f.get(i..i + 7)?;
        let call: String = a[..6].iter().map(|b| (b >> 1) as char).collect::<String>().trim().to_string();
        let ssid = (a[6] >> 1) & 0x0f;
        let h = a[6] & 0x80 != 0;
        calls.push(format!("{call}{}{}", if ssid > 0 { format!("-{ssid}") } else { String::new() }, if h && calls.len() >= 2 { "*" } else { "" }));
        i += 7;
        if a[6] & 1 == 1 {
            break;
        }
        if calls.len() > 10 {
            return None;
        }
    }
    if calls.len() < 2 || f.get(i)? != &0x03 {
        return None;
    }
    let info = String::from_utf8_lossy(f.get(i + 2..)?).to_string();
    let (dest, src) = (calls[0].clone(), calls[1].clone());
    let path: Vec<String> = calls[2..].to_vec();
    let text = format!("{src}>{dest}{}:{info}", path.iter().map(|p| format!(",{p}")).collect::<String>());
    Some(Packet { start_s, text, src, dest, path, info })
}

/// Demodulate and decode every valid frame.
pub fn decode(x: &[f32], rate: f64) -> Vec<Packet> {
    let spb = rate / 1200.0;
    let win = spb.round() as usize;
    // Sliding correlation with mark and space (complex mixing + moving sum).
    let osc = |f: f64| -> Vec<(f32, f32)> { (0..x.len()).map(|i| { let p = 2.0 * std::f64::consts::PI * f * i as f64 / rate; (p.cos() as f32, p.sin() as f32) }).collect() };
    let (m, s) = (osc(1200.0), osc(2200.0));
    let mut d = vec![0f32; x.len()];
    let (mut mi, mut mq, mut si, mut sq) = (0f32, 0f32, 0f32, 0f32);
    for i in 0..x.len() {
        mi += x[i] * m[i].0;
        mq += x[i] * m[i].1;
        si += x[i] * s[i].0;
        sq += x[i] * s[i].1;
        if i >= win {
            let j = i - win;
            mi -= x[j] * m[j].0;
            mq -= x[j] * m[j].1;
            si -= x[j] * s[j].0;
            sq -= x[j] * s[j].1;
        }
        d[i] = (mi * mi + mq * mq) - (si * si + sq * sq);
    }
    // Clock recovery: sample mid-bit, nudge the phase on each tone change.
    let mut out = Vec::new();
    let mut phase = 0.0f64;
    let mut prev_tone = d[0] > 0.0;
    let mut last_sym = prev_tone;
    let (mut reg, mut ones, mut cur, mut nbits): (u8, u32, Vec<u8>, u32) = (0, 0, Vec::new(), 0);
    let mut byte = 0u8;
    let mut in_frame = false;
    let mut frame_start = 0usize;
    for i in 1..x.len() {
        let tone = d[i] > 0.0;
        if tone != prev_tone {
            // A transition should sit on a bit boundary (phase 0): pull towards it.
            let err = if phase < spb / 2.0 { -phase } else { spb - phase };
            phase += err * 0.3;
        }
        prev_tone = tone;
        phase += 1.0;
        if phase < spb {
            continue;
        }
        phase -= spb;
        // Sample: NRZI decode.
        let sym = d[i.saturating_sub(win / 2)] > 0.0;
        let bit = sym == last_sym;
        last_sym = sym;
        reg = reg >> 1 | (bit as u8) << 7;
        if reg == 0x7e {
            // Flag: the bits since the last flag (minus the flag's own 7) form a frame.
            if in_frame && cur.len() >= 18 {
                let (body, f) = cur.split_at(cur.len() - 2);
                if fcs(body) == u16::from_le_bytes([f[0], f[1]]) {
                    if let Some(p) = parse_ax25(body, frame_start as f64 / rate) {
                        out.push(p);
                    }
                }
            }
            in_frame = true;
            frame_start = i;
            cur.clear();
            nbits = 0;
            byte = 0;
            ones = 0;
            continue;
        }
        if !in_frame {
            continue;
        }
        if bit {
            ones += 1;
            if ones > 6 {
                in_frame = false; // abort
                continue;
            }
        } else {
            if ones == 5 {
                ones = 0;
                continue; // stuffed zero
            }
            ones = 0;
        }
        byte = byte >> 1 | (bit as u8) << 7;
        nbits += 1;
        if nbits == 8 {
            cur.push(byte);
            nbits = 0;
            if cur.len() > 400 {
                in_frame = false;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        // CRC-16/X.25 check value for "123456789" is 0x906E.
        assert_eq!(fcs(b"123456789"), 0x906e);
    }

    #[test]
    fn round_trip_aprs_packets() {
        for rate in [22050.0, 44100.0, 48000.0] {
            let frames = vec![
                ax25("N0CALL-9", "APRS", &["WIDE1-1", "WIDE2-2"], "!4903.50N/07201.75W-Test 001234"),
                ax25("W1AW", "APMN01", &[], ">Maker's Notebook"),
            ];
            let mut audio = modulate(&frames, rate);
            // Some noise.
            let mut seed = 1u32;
            for v in audio.iter_mut() {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                *v += ((seed >> 16) as f32 / 65536.0 - 0.5) * 0.1;
            }
            let p = decode(&audio, rate);
            let texts: Vec<&str> = p.iter().map(|x| x.text.as_str()).collect();
            assert_eq!(texts, ["N0CALL-9>APRS,WIDE1-1,WIDE2-2:!4903.50N/07201.75W-Test 001234", "W1AW>APMN01:>Maker's Notebook"], "at {rate}");
        }
    }
}
