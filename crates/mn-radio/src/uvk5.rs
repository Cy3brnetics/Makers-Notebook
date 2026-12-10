//! Quansheng UV-K5/K6 programming-cable protocol, read side only, written
//! from the publicly described format: frames `AB CD len(LE) <obfuscated
//! message + CRC-16/XMODEM> DC BA` at 38400 baud; the message is
//! `cmd(LE16) len(LE16) payload`; obfuscation XORs with a 16-byte key.
//! `0x0514` hello → `0x0515` version; `0x051B` read EEPROM → `0x051C` data.
//!
//! The channel decode covers frequency, offset/direction and name (the
//! fields this layout is best known for); tones are left out. Not verified
//! against a radio.

use crate::codeplug::{Channel, Codeplug};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const KEY: [u8; 16] = [0x16, 0x6c, 0x14, 0xe6, 0x2e, 0x91, 0x0d, 0x40, 0x21, 0x35, 0xd5, 0x40, 0x13, 0x03, 0xe9, 0x80];
pub const EEPROM_SIZE: usize = 0x2000;
const CHANNELS: usize = 200;
const NAMES_AT: usize = 0x0F50;

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

fn xor(b: &mut [u8]) {
    for (i, v) in b.iter_mut().enumerate() {
        *v ^= KEY[i % 16];
    }
}

pub fn frame(cmd: u16, payload: &[u8]) -> Vec<u8> {
    let mut msg = cmd.to_le_bytes().to_vec();
    msg.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    msg.extend_from_slice(payload);
    let crc = crc16(&msg);
    let mut body = msg.clone();
    body.extend_from_slice(&crc.to_le_bytes());
    xor(&mut body);
    let mut out = vec![0xAB, 0xCD];
    out.extend_from_slice(&(msg.len() as u16).to_le_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&[0xDC, 0xBA]);
    out
}

/// Parse one frame from the start of `buf`: (cmd, payload, bytes used). The radio's replies carry no valid CRC on some firmware, so it is not checked on receive.
pub fn unframe(buf: &[u8]) -> Option<(u16, Vec<u8>, usize)> {
    let start = buf.windows(2).position(|w| w == [0xAB, 0xCD])?;
    let b = &buf[start..];
    if b.len() < 4 {
        return None;
    }
    let len = u16::from_le_bytes([b[2], b[3]]) as usize;
    let total = 4 + len + 2 + 2;
    if b.len() < total {
        return None;
    }
    let mut body = b[4..4 + len + 2].to_vec();
    xor(&mut body);
    if b[total - 2..total] != [0xDC, 0xBA] || len < 4 {
        return Some((0, Vec::new(), start + total));
    }
    let cmd = u16::from_le_bytes([body[0], body[1]]);
    let plen = (u16::from_le_bytes([body[2], body[3]]) as usize).min(len - 4);
    Some((cmd, body[4..4 + plen].to_vec(), start + total))
}

pub struct Radio<S: Read + Write> {
    io: S,
    buf: Vec<u8>,
    stamp: [u8; 4],
}

impl<S: Read + Write> Radio<S> {
    pub fn new(io: S) -> Self {
        Radio { io, buf: Vec::new(), stamp: [0x6a, 0x39, 0x57, 0x64] }
    }

    fn reply(&mut self, want: u16, wait: Duration) -> Result<Vec<u8>, String> {
        let end = Instant::now() + wait;
        let mut b = [0u8; 512];
        loop {
            if let Some((cmd, p, used)) = unframe(&self.buf) {
                self.buf.drain(..used);
                if cmd == want {
                    return Ok(p);
                }
                continue;
            }
            if Instant::now() > end {
                return Err("no answer from the radio (is it on, cable seated, and the radio in normal mode?)".into());
            }
            match self.io.read(&mut b) {
                Ok(0) => {}
                Ok(n) => self.buf.extend_from_slice(&b[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// Hello: returns the firmware version string.
    pub fn hello(&mut self) -> Result<String, String> {
        self.io.write_all(&frame(0x0514, &self.stamp)).map_err(|e| e.to_string())?;
        let p = self.reply(0x0515, Duration::from_secs(2))?;
        Ok(String::from_utf8_lossy(&p[..p.len().min(16)]).trim_matches(char::from(0)).trim().to_string())
    }

    pub fn read(&mut self, offset: u16, size: u8) -> Result<Vec<u8>, String> {
        let mut p = offset.to_le_bytes().to_vec();
        p.push(size);
        p.push(0);
        p.extend_from_slice(&self.stamp);
        self.io.write_all(&frame(0x051B, &p)).map_err(|e| e.to_string())?;
        let r = self.reply(0x051C, Duration::from_secs(2))?;
        if r.len() < 4 + size as usize || u16::from_le_bytes([r[0], r[1]]) != offset {
            return Err(format!("bad read reply at 0x{offset:04x}"));
        }
        Ok(r[4..4 + size as usize].to_vec())
    }

    /// Read the whole EEPROM in 128-byte blocks, reporting progress (0–1).
    pub fn read_all(&mut self, mut progress: impl FnMut(f32)) -> Result<Vec<u8>, String> {
        let mut img = Vec::with_capacity(EEPROM_SIZE);
        for off in (0..EEPROM_SIZE).step_by(0x80) {
            img.extend(self.read(off as u16, 0x80)?);
            progress((off + 0x80) as f32 / EEPROM_SIZE as f32);
        }
        Ok(img)
    }
}

/// Channels from an EEPROM image (16 bytes each from 0x0000; names 16 bytes each from 0x0F50).
pub fn decode(img: &[u8], name: &str) -> Codeplug {
    let mut chans = Vec::new();
    for i in 0..CHANNELS {
        // A short (truncated) image decodes what it has (found by fuzzing).
        let Some(r) = img.get(i * 16..i * 16 + 16) else { break };
        let f = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
        if f == 0xFFFF_FFFF || f == 0 || f > 130_000_000 {
            continue;
        }
        let off = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
        let dir = r[11] & 0x0f;
        let n = img.get(NAMES_AT + i * 16..NAMES_AT + i * 16 + 10).unwrap_or(&[]);
        let label: String = n.iter().take_while(|&&b| b != 0 && b != 0xff).map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '?' }).collect();
        chans.push(Channel {
            number: i as u32 + 1,
            name: label.trim().to_string(),
            rx_hz: f as u64 * 10,
            duplex: match dir { 1 => "+".into(), 2 => "-".into(), _ => String::new() },
            offset_hz: if dir == 1 || dir == 2 { off as u64 * 10 } else { 0 },
            mode: if r[12] & 0x02 != 0 { "NFM".into() } else { "FM".into() },
            comment: "read from UV-K5".into(),
            ..Default::default()
        });
    }
    Codeplug { format: 1, name: name.into(), radio: "quansheng-uvk5".into(), channels: chans }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A radio simulator answering hello and EEPROM reads from an image.
    struct Sim {
        img: Vec<u8>,
        rx: Vec<u8>,
        tx: VecDeque<u8>,
    }
    impl Write for Sim {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.rx.extend_from_slice(b);
            while let Some((cmd, p, used)) = unframe(&self.rx) {
                self.rx.drain(..used);
                let reply = match cmd {
                    0x0514 => frame(0x0515, b"k5_2.01.26\0\0\0\0\0\0"),
                    0x051B => {
                        let off = u16::from_le_bytes([p[0], p[1]]) as usize;
                        let n = p[2] as usize;
                        let mut r = p[..4].to_vec();
                        r.extend_from_slice(&self.img[off..off + n]);
                        frame(0x051C, &r)
                    }
                    _ => continue,
                };
                self.tx.extend(reply);
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Read for Sim {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = b.len().min(self.tx.len()).min(64);
            for x in b.iter_mut().take(n) {
                *x = self.tx.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    #[test]
    fn frames_round_trip_and_crc() {
        assert_eq!(crc16(b"123456789"), 0x31C3); // CRC-16/XMODEM check value
        let f = frame(0x051B, &[1, 2, 3, 4]);
        assert_eq!(&f[..2], &[0xAB, 0xCD]);
        let (cmd, p, used) = unframe(&f).unwrap();
        assert_eq!((cmd, p, used), (0x051B, vec![1, 2, 3, 4], f.len()));
    }

    #[test]
    fn reads_and_decodes_an_image() {
        let mut img = vec![0xffu8; EEPROM_SIZE];
        // Channel 1: 145.500 MHz simplex "CALL"; channel 3: 439.0 MHz −7.6 MHz "RPT", narrow.
        img[0..4].copy_from_slice(&(14_550_000u32).to_le_bytes());
        img[4..8].copy_from_slice(&0u32.to_le_bytes());
        img[11] = 0;
        img[12] = 0;
        img[32..36].copy_from_slice(&(43_900_000u32).to_le_bytes());
        img[36..40].copy_from_slice(&(760_000u32).to_le_bytes());
        img[43] = 2;
        img[44] = 0x02;
        img[NAMES_AT..NAMES_AT + 4].copy_from_slice(b"CALL");
        img[NAMES_AT + 32..NAMES_AT + 35].copy_from_slice(b"RPT");
        img[NAMES_AT + 35] = 0;
        let mut r = Radio::new(Sim { img: img.clone(), rx: vec![], tx: VecDeque::new() });
        assert_eq!(r.hello().unwrap(), "k5_2.01.26");
        let mut last = 0.0;
        let got = r.read_all(|p| last = p).unwrap();
        assert_eq!((got.len(), last), (EEPROM_SIZE, 1.0));
        assert_eq!(got, img);
        let cp = decode(&got, "k5");
        assert_eq!(cp.channels.len(), 2);
        assert_eq!((cp.channels[0].number, cp.channels[0].name.as_str(), cp.channels[0].rx_hz), (1, "CALL", 145_500_000));
        let c = &cp.channels[1];
        assert_eq!((c.number, c.duplex.as_str(), c.tx_hz(), c.mode.as_str()), (3, "-", Some(431_400_000), "NFM"));
    }
}
