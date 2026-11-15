//! Modbus master: RTU over serial (CRC-16) and TCP (MBAP header). Reads coils,
//! discrete inputs, holding and input registers; writes single coils and
//! registers (the app only does so on a person's explicit action).

use crate::{BusError, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Link {
    Tcp { addr: String },
    Rtu { port: String, baud: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Table {
    Coils,
    DiscreteInputs,
    HoldingRegisters,
    InputRegisters,
}

impl Table {
    fn read_fn(self) -> u8 {
        match self {
            Table::Coils => 1,
            Table::DiscreteInputs => 2,
            Table::HoldingRegisters => 3,
            Table::InputRegisters => 4,
        }
    }
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
        }
    }
    crc
}

fn exception(code: u8) -> String {
    match code {
        1 => "illegal function".into(),
        2 => "illegal data address".into(),
        3 => "illegal data value".into(),
        4 => "server device failure".into(),
        6 => "server busy".into(),
        11 => "gateway target did not respond".into(),
        c => format!("exception {c}"),
    }
}

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

pub struct Master {
    io: Box<dyn Io>,
    rtu: bool,
    tid: u16,
    pub timeout: Duration,
}

impl Master {
    pub fn open(link: &Link, timeout: Duration) -> Result<Master> {
        let (io, rtu): (Box<dyn Io>, bool) = match link {
            Link::Tcp { addr } => {
                let a = if addr.contains(':') { addr.clone() } else { format!("{addr}:502") };
                let s = match a.parse() {
                    Ok(sa) => TcpStream::connect_timeout(&sa, timeout)?,
                    Err(_) => TcpStream::connect(&a)?,
                };
                s.set_read_timeout(Some(Duration::from_millis(20)))?;
                s.set_nodelay(true)?;
                (Box::new(s), false)
            }
            Link::Rtu { port, baud } => (Box::new(serialport::new(port, *baud).timeout(Duration::from_millis(20)).open()?), true),
        };
        Ok(Master { io, rtu, tid: 0, timeout })
    }

    pub fn from_stream<S: Read + Write + Send + 'static>(s: S, rtu: bool, timeout: Duration) -> Master {
        Master { io: Box::new(s), rtu, tid: 0, timeout }
    }

    /// Send a PDU to `unit`, return the response PDU (function code first).
    fn call(&mut self, unit: u8, pdu: &[u8], expect_len: usize) -> Result<Vec<u8>> {
        let frame = if self.rtu {
            let mut f = vec![unit];
            f.extend_from_slice(pdu);
            let c = crc16(&f);
            f.extend_from_slice(&c.to_le_bytes());
            f
        } else {
            self.tid = self.tid.wrapping_add(1);
            let mut f = Vec::with_capacity(7 + pdu.len());
            f.extend_from_slice(&self.tid.to_be_bytes());
            f.extend_from_slice(&[0, 0]);
            f.extend_from_slice(&((pdu.len() + 1) as u16).to_be_bytes());
            f.push(unit);
            f.extend_from_slice(pdu);
            f
        };
        self.io.write_all(&frame)?;
        self.io.flush()?;
        let start = Instant::now();
        let mut got = Vec::new();
        let mut buf = [0u8; 300];
        loop {
            // Work out how long the reply is once enough has arrived.
            let hdr = if self.rtu { 1 } else { 7 };
            if got.len() > hdr {
                let f = got[hdr];
                let pdu_len = if f & 0x80 != 0 { 2 } else { expect_len };
                let total = hdr + pdu_len + if self.rtu { 2 } else { 0 };
                if got.len() >= total {
                    let resp = got[hdr..hdr + pdu_len].to_vec();
                    if self.rtu {
                        let c = crc16(&got[..hdr + pdu_len]);
                        if got[hdr + pdu_len..total] != c.to_le_bytes() {
                            return Err(BusError::Protocol("CRC error in the reply".into()));
                        }
                        if got[0] != unit {
                            return Err(BusError::Protocol(format!("reply from unit {} (asked {unit})", got[0])));
                        }
                    } else if got[..2] != self.tid.to_be_bytes() {
                        return Err(BusError::Protocol("reply to another transaction".into()));
                    }
                    if f & 0x80 != 0 {
                        return Err(BusError::Protocol(format!("device refused: {}", exception(resp[1]))));
                    }
                    if f != pdu[0] {
                        return Err(BusError::Protocol("reply to another function".into()));
                    }
                    return Ok(resp);
                }
            }
            if start.elapsed() > self.timeout {
                return Err(BusError::Timeout);
            }
            match self.io.read(&mut buf) {
                Ok(0) => return Err(BusError::Protocol("connection closed".into())),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Read `count` items starting at `addr` (0-based protocol address).
    /// Registers come back as u16; coils/inputs as 0/1.
    pub fn read(&mut self, unit: u8, table: Table, addr: u16, count: u16) -> Result<Vec<u16>> {
        let bits = matches!(table, Table::Coils | Table::DiscreteInputs);
        let max = if bits { 2000 } else { 125 };
        if count == 0 || count > max {
            return Err(BusError::Protocol(format!("count must be 1–{max}")));
        }
        let mut pdu = vec![table.read_fn()];
        pdu.extend_from_slice(&addr.to_be_bytes());
        pdu.extend_from_slice(&count.to_be_bytes());
        let bytes = if bits { (count as usize).div_ceil(8) } else { count as usize * 2 };
        let r = self.call(unit, &pdu, 2 + bytes)?;
        let data = &r[2..];
        Ok(if bits {
            (0..count as usize).map(|i| (data[i / 8] >> (i % 8) & 1) as u16).collect()
        } else {
            data.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect()
        })
    }

    pub fn write_coil(&mut self, unit: u8, addr: u16, on: bool) -> Result<()> {
        let mut pdu = vec![5];
        pdu.extend_from_slice(&addr.to_be_bytes());
        pdu.extend_from_slice(if on { &[0xff, 0] } else { &[0, 0] });
        self.call(unit, &pdu, 5).map(|_| ())
    }

    pub fn write_register(&mut self, unit: u8, addr: u16, value: u16) -> Result<()> {
        let mut pdu = vec![6];
        pdu.extend_from_slice(&addr.to_be_bytes());
        pdu.extend_from_slice(&value.to_be_bytes());
        self.call(unit, &pdu, 5).map(|_| ())
    }
}

/// Interpret register words: u16, i16, u32/i32/f32 (big-endian word order, or swapped).
pub fn interpret(words: &[u16], kind: &str, swap: bool) -> Vec<f64> {
    match kind {
        "i16" => words.iter().map(|&w| w as i16 as f64).collect(),
        "u32" | "i32" | "f32" => words
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| {
                let (hi, lo) = if swap { (p[1], p[0]) } else { (p[0], p[1]) };
                let v = (hi as u32) << 16 | lo as u32;
                match kind {
                    "u32" => v as f64,
                    "i32" => v as i32 as f64,
                    _ => f32::from_bits(v) as f64,
                }
            })
            .collect(),
        _ => words.iter().map(|&w| w as f64).collect(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A Modbus TCP server with 10 holding registers (0..9 = 100..109) and 8 coils.
    pub fn fake_tcp() -> (String, Arc<Mutex<Vec<u16>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let regs = Arc::new(Mutex::new((100..110).collect::<Vec<u16>>()));
        let r2 = regs.clone();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut coils = [false; 8];
            loop {
                let mut h = [0u8; 7];
                if s.read_exact(&mut h).is_err() {
                    break;
                }
                let len = u16::from_be_bytes([h[4], h[5]]) as usize - 1;
                let mut pdu = vec![0u8; len];
                s.read_exact(&mut pdu).unwrap();
                let a = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
                let n = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
                let resp: Vec<u8> = match pdu[0] {
                    3 if a + n <= 10 => {
                        let mut v = vec![3, (n * 2) as u8];
                        for w in &r2.lock().unwrap()[a..a + n] {
                            v.extend_from_slice(&w.to_be_bytes());
                        }
                        v
                    }
                    1 if a + n <= 8 => vec![1, 1, (0..n).fold(0u8, |b, i| b | (coils[a + i] as u8) << i)],
                    6 if a < 10 => {
                        r2.lock().unwrap()[a] = n as u16;
                        pdu.clone()
                    }
                    5 if a < 8 => {
                        coils[a] = pdu[3] == 0xff;
                        pdu.clone()
                    }
                    f => vec![f | 0x80, 2],
                };
                let mut out = h[..4].to_vec();
                out.extend_from_slice(&((resp.len() + 1) as u16).to_be_bytes());
                out.push(h[6]);
                out.extend_from_slice(&resp);
                s.write_all(&out).unwrap();
            }
        });
        (addr, regs)
    }

    #[test]
    fn crc() {
        // Read holding registers, unit 1, addr 0, count 10 → CRC C5 CD.
        assert_eq!(crc16(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x0a]).to_le_bytes(), [0xc5, 0xcd]);
    }

    #[test]
    fn tcp_read_write_and_exceptions() {
        let (addr, regs) = fake_tcp();
        let mut m = Master::open(&Link::Tcp { addr }, Duration::from_secs(2)).unwrap();
        assert_eq!(m.read(1, Table::HoldingRegisters, 2, 3).unwrap(), [102, 103, 104]);
        m.write_register(1, 4, 0xbeef).unwrap();
        assert_eq!(regs.lock().unwrap()[4], 0xbeef);
        m.write_coil(1, 3, true).unwrap();
        assert_eq!(m.read(1, Table::Coils, 0, 8).unwrap(), [0, 0, 0, 1, 0, 0, 0, 0]);
        let e = m.read(1, Table::HoldingRegisters, 8, 5).unwrap_err().to_string();
        assert!(e.contains("illegal data address"), "{e}");
        assert!(m.read(1, Table::HoldingRegisters, 0, 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rtu_over_a_pty() {
        use serialport::{SerialPort, TTYPort};
        let (host, mut dev) = TTYPort::pair().unwrap();
        dev.set_timeout(Duration::from_millis(500)).unwrap();
        std::thread::spawn(move || {
            let mut req = [0u8; 8];
            dev.read_exact(&mut req).unwrap();
            assert_eq!(&req[..6], &[0x11, 0x04, 0x00, 0x08, 0x00, 0x02]);
            let mut resp = vec![0x11, 0x04, 0x04, 0x41, 0x48, 0x00, 0x00];
            let c = crc16(&resp);
            resp.extend_from_slice(&c.to_le_bytes());
            dev.write_all(&resp).unwrap();
            // Keep our end open until the test has read the reply (closing it hangs up the pty).
            std::thread::sleep(Duration::from_millis(500));
        });
        let mut m = Master::from_stream(host, true, Duration::from_secs(2));
        let w = m.read(0x11, Table::InputRegisters, 8, 2).unwrap();
        assert_eq!(interpret(&w, "f32", false), [12.5]);
        assert_eq!(interpret(&[0xffff], "i16", false), [-1.0]);
        assert_eq!(interpret(&[0x0001, 0x0000], "u32", true), [1.0]);
    }
}
