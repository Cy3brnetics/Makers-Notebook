//! Oscilloscope waveform capture (Phase 10 "oscilloscope capture bridge"):
//! the on-screen trace as bytes plus the preamble that scales them.

use crate::profile::{Kind, Profile};
use crate::transport::Conn;
use crate::{Result, ScpiError};
use serde::Serialize;

/// Points per channel accepted from the instrument (screen mode is ~1200).
pub const MAX_POINTS: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Waveform {
    pub channel: u32,
    /// Seconds between points and the time of the first point.
    pub dt: f64,
    pub t0: f64,
    pub volts: Vec<f32>,
}

impl Waveform {
    pub fn stats(&self) -> (f32, f32, f32) {
        let (mut lo, mut hi, mut sum) = (f32::MAX, f32::MIN, 0.0f64);
        for &v in &self.volts {
            lo = lo.min(v);
            hi = hi.max(v);
            sum += v as f64;
        }
        (lo, hi, (sum / self.volts.len().max(1) as f64) as f32)
    }

    pub fn to_csv(&self) -> String {
        let mut s = String::from("time_s,volts\n");
        for (i, v) in self.volts.iter().enumerate() {
            s.push_str(&format!("{:.9e},{v}\n", self.t0 + self.dt * i as f64));
        }
        s
    }
}

/// Parse a Rigol-style preamble: format,type,points,count,xinc,xorigin,xref,yinc,yorigin,yref.
pub fn parse_preamble(p: &str) -> Result<[f64; 10]> {
    let v: Vec<f64> = p.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    v.try_into().map_err(|_| ScpiError::Profile(format!("unexpected waveform preamble \"{p}\"")))
}

/// Scale raw bytes with a preamble.
pub fn scale(channel: u32, pre: &[f64; 10], raw: &[u8]) -> Waveform {
    let (xinc, xorig, xref, yinc, yorig, yref) = (pre[4], pre[5], pre[6], pre[7], pre[8], pre[9]);
    Waveform { channel, dt: xinc, t0: xorig - xref * xinc, volts: raw.iter().map(|&b| ((b as f64 - yorig - yref) * yinc) as f32).collect() }
}

pub fn capture(c: &mut Conn, p: &Profile, ch: u32) -> Result<Waveform> {
    if p.kind != Kind::Scope {
        return Err(ScpiError::Refused(format!("{} is not an oscilloscope", p.name)));
    }
    p.send(c, "wave_source", ch, None)?;
    for a in ["wave_mode", "wave_format"] {
        if p.supports(a) {
            p.send(c, a, ch, None)?;
        }
    }
    let pre = parse_preamble(&c.query(&p.render("wave_preamble", ch, None)?)?)?;
    let raw = c.query_block(&p.render("wave_data", ch, None)?, MAX_POINTS)?;
    Ok(scale(ch, &pre, &raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn captures_a_block_waveform() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            for line in BufReader::new(s).lines() {
                let line = line.unwrap();
                match line.as_str() {
                    // 4 points, 1 µs apart, centred on the trigger; 0.1 V per count around 128.
                    ":WAV:PRE?" => writeln!(w, "0,0,4,1,1.000000e-06,-2.000000e-06,0,1.000000e-01,0,128").unwrap(),
                    ":WAV:DATA?" => {
                        w.write_all(b"#9000000004").unwrap();
                        w.write_all(&[128, 138, 148, 118]).unwrap();
                        w.write_all(b"\n").unwrap();
                    }
                    _ => {}
                }
            }
        });
        let mut c = Conn::open(&crate::Transport::Tcp { addr }, std::time::Duration::from_secs(2)).unwrap();
        let p = crate::profile::builtin().into_iter().find(|p| p.id == "rigol-ds1000z").unwrap();
        let w = capture(&mut c, &p, 1).unwrap();
        assert_eq!(w.volts.len(), 4);
        assert!((w.volts[1] - 1.0).abs() < 1e-6 && (w.volts[3] + 1.0).abs() < 1e-6, "{:?}", w.volts);
        assert!((w.t0 + 2e-6).abs() < 1e-12 && (w.dt - 1e-6).abs() < 1e-12);
        assert_eq!(w.stats(), (-1.0, 2.0, 0.5));
        assert!(w.to_csv().starts_with("time_s,volts\n-2.000000000e-6,0\n"));
        assert!(parse_preamble("1,2,3").is_err());
    }
}
