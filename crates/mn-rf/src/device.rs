//! NanoVNA / TinySA USB shell: commands end with `\r`, replies end with the
//! `ch> ` prompt. Sweeps use `scan <start> <stop> <points> <outmask>`
//! (outmask 1 = frequency, 2 = S11 / level, 4 = S21), split into segments of
//! at most `max_points` for older firmware.
//!
//! A sweep only reads; the instrument's output is a low-level test signal it
//! always produces while sweeping.

#[allow(unused_imports)]
use std::ops::{Add, Div, Mul, Sub};
use crate::{RfError, Result, Sweep, C};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

pub struct Shell {
    io: Box<dyn Io>,
    pub timeout: Duration,
    pub version: String,
    /// Points per `scan` command the firmware accepts (101 on NanoVNA-H, 401+ on H4/newer).
    pub max_points: usize,
}

impl Shell {
    pub fn open(port: &str) -> Result<Shell> {
        let p = serialport::new(port, 115_200).timeout(Duration::from_millis(20)).open()?;
        let _ = p.clear(serialport::ClearBuffer::All);
        Self::start(Box::new(p))
    }

    pub fn on<S: Read + Write + Send + 'static>(s: S) -> Result<Shell> {
        Self::start(Box::new(s))
    }

    fn start(io: Box<dyn Io>) -> Result<Shell> {
        let mut s = Shell { io, timeout: Duration::from_secs(3), version: String::new(), max_points: 101 };
        let _ = s.cmd("");
        s.version = s.cmd("version")?.into_iter().next().unwrap_or_default();
        if s.version.is_empty() {
            return Err(RfError::Format("no version reply: is this a NanoVNA or TinySA shell?".into()));
        }
        Ok(s)
    }

    /// Run a command, return its output lines (echo and prompt removed).
    pub fn cmd(&mut self, c: &str) -> Result<Vec<String>> {
        self.io.write_all(format!("{c}\r").as_bytes())?;
        self.io.flush()?;
        let start = Instant::now();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if got.ends_with(b"ch> ") || got.ends_with(b"ch>") {
                break;
            }
            if start.elapsed() > self.timeout {
                return Err(RfError::Timeout(self.timeout.as_millis() as u64));
            }
            match self.io.read(&mut buf) {
                Ok(0) => return Err(RfError::Format("the instrument closed the connection".into())),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let text = String::from_utf8_lossy(&got);
        Ok(text.split(['\r', '\n']).map(str::trim).filter(|l| !l.is_empty() && *l != c && !l.starts_with("ch>")).map(str::to_string).collect())
    }

    fn scan_raw(&mut self, start: f64, stop: f64, points: usize, mask: u32) -> Result<Vec<Vec<f64>>> {
        let saved = self.timeout;
        self.timeout = Duration::from_secs(5 + points as u64 / 20);
        let r = self.cmd(&format!("scan {} {} {} {mask}", start.round() as u64, stop.round() as u64, points));
        self.timeout = saved;
        r?.iter()
            .map(|l| l.split_whitespace().map(|x| x.parse::<f64>().map_err(|_| RfError::Format(format!("bad scan line: {l}")))).collect())
            .collect()
    }

    /// A VNA sweep of `points` points from `start` to `stop` Hz (S11, plus S21 if `two_port`).
    pub fn vna_sweep(&mut self, start: f64, stop: f64, points: usize, two_port: bool) -> Result<Sweep> {
        if !(start > 0.0 && stop > start && (2..=10_001).contains(&points)) {
            return Err(RfError::Format("need 0 < start < stop and 2–10001 points".into()));
        }
        let mask = if two_port { 7 } else { 3 };
        let mut s = Sweep { z0: 50.0, ..Default::default() };
        let step = (stop - start) / (points - 1) as f64;
        let mut done = 0;
        while done < points {
            let n = (points - done).min(self.max_points);
            let f0 = start + step * done as f64;
            let f1 = start + step * (done + n - 1) as f64;
            for row in self.scan_raw(f0, f1.max(f0 + 1.0), n.max(2), mask)? {
                if row.len() < 3 || (two_port && row.len() < 5) {
                    return Err(RfError::Format("short scan line".into()));
                }
                s.freq.push(row[0]);
                s.s11.push(C::new(row[1], row[2]));
                if two_port {
                    s.s21.push(C::new(row[3], row[4]));
                }
            }
            done += n;
        }
        s.freq.truncate(points);
        s.s11.truncate(points);
        s.s21.truncate(if two_port { points } else { 0 });
        Ok(s)
    }

    /// A TinySA spectrum sweep: (frequency Hz, level dBm).
    pub fn spectrum(&mut self, start: f64, stop: f64, points: usize) -> Result<(Vec<f64>, Vec<f64>)> {
        let rows = self.scan_raw(start, stop, points, 3)?;
        Ok(rows.into_iter().filter(|r| r.len() >= 2).map(|r| (r[0], r[1])).unzip())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serialport::{SerialPort, TTYPort};

    /// A fake NanoVNA shell on a pty that answers `scan` with the RLC load from the analysis tests (max 101 points per scan).
    fn fake() -> TTYPort {
        let (mut dev, host) = TTYPort::pair().unwrap();
        dev.set_timeout(Duration::from_millis(5000)).unwrap();
        std::thread::spawn(move || {
            let mut line = Vec::new();
            let mut b = [0u8; 1];
            loop {
                if dev.read(&mut b).unwrap_or(0) == 0 {
                    return;
                }
                if b[0] != b'\r' {
                    line.push(b[0]);
                    continue;
                }
                let c = String::from_utf8_lossy(&line).to_string();
                line.clear();
                let mut out = format!("{c}\r\n");
                let p: Vec<&str> = c.split_whitespace().collect();
                if p.first() == Some(&"version") {
                    out.push_str("1.2.27\r\n");
                } else if p.first() == Some(&"scan") {
                    let (a, z, n): (f64, f64, usize) = (p[1].parse().unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap());
                    assert!(n <= 101, "firmware limit");
                    for i in 0..n {
                        let f = a + (z - a) * i as f64 / (n - 1) as f64;
                        let w = 2.0 * std::f64::consts::PI * f;
                        let cap = 1.0 / ((2.0 * std::f64::consts::PI * 14e6f64).powi(2) * 1e-6);
                        let g = crate::analysis::gamma(C::new(50.0, w * 1e-6 - 1.0 / (w * cap)), 50.0);
                        out.push_str(&format!("{} {:.9} {:.9}\r\n", f as u64, g.re, g.im));
                    }
                }
                out.push_str("ch> ");
                if dev.write_all(out.as_bytes()).is_err() {
                    return;
                }
            }
        });
        host
    }

    #[test]
    fn segmented_vna_sweep_finds_resonance() {
        let mut sh = Shell::on(fake()).unwrap();
        assert_eq!(sh.version, "1.2.27");
        let s = sh.vna_sweep(10e6, 18e6, 301, false).unwrap();
        assert_eq!(s.freq.len(), 301);
        assert_eq!(s.freq[0], 10e6);
        let r = crate::analysis::resonance(&s).unwrap();
        assert!((r.freq - 14e6).abs() < 40e3, "{r:?}");
        assert!(sh.vna_sweep(10.0, 5.0, 10, false).is_err());
    }
}
