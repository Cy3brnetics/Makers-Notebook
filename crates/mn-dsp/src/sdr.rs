//! Software-defined radio: the `rtl_tcp` client protocol, spectrum frames,
//! and demodulation (NFM, WFM, AM, USB, LSB) from 8-bit I/Q to 48 kHz audio.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// An `rtl_tcp` server connection (default port 1234).
pub struct RtlTcp {
    s: TcpStream,
    pub tuner: u32,
    pub gains: u32,
}

impl RtlTcp {
    pub fn connect(addr: &str) -> std::io::Result<RtlTcp> {
        let a = if addr.contains(':') { addr.to_string() } else { format!("{addr}:1234") };
        let mut s = match a.parse() {
            Ok(sa) => TcpStream::connect_timeout(&sa, Duration::from_secs(3))?,
            Err(_) => TcpStream::connect(&a)?,
        };
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_nodelay(true)?;
        // 12-byte header: "RTL0", tuner type, gain count (big-endian).
        let mut h = [0u8; 12];
        s.read_exact(&mut h)?;
        if &h[..4] != b"RTL0" {
            return Err(std::io::Error::other("not an rtl_tcp server (no RTL0 header)"));
        }
        Ok(RtlTcp { tuner: u32::from_be_bytes([h[4], h[5], h[6], h[7]]), gains: u32::from_be_bytes([h[8], h[9], h[10], h[11]]), s })
    }

    fn cmd(&mut self, c: u8, v: u32) -> std::io::Result<()> {
        let mut b = [0u8; 5];
        b[0] = c;
        b[1..].copy_from_slice(&v.to_be_bytes());
        self.s.write_all(&b)
    }
    pub fn set_freq(&mut self, hz: u32) -> std::io::Result<()> {
        self.cmd(0x01, hz)
    }
    pub fn set_rate(&mut self, hz: u32) -> std::io::Result<()> {
        self.cmd(0x02, hz)
    }
    /// `None` = automatic gain; `Some(tenths of dB)` = manual.
    pub fn set_gain(&mut self, tenth_db: Option<u32>) -> std::io::Result<()> {
        match tenth_db {
            None => self.cmd(0x03, 0),
            Some(g) => {
                self.cmd(0x03, 1)?;
                self.cmd(0x04, g)
            }
        }
    }
    pub fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.s.read(buf)
    }
}

pub fn iq_u8(b: &[u8]) -> Vec<Complex32> {
    b.as_chunks::<2>().0.iter().map(|c| Complex32::new((c[0] as f32 - 127.4) / 128.0, (c[1] as f32 - 127.4) / 128.0)).collect()
}

/// Averaged, centred power spectrum in dB (`bins` points).
pub fn spectrum(x: &[Complex32], bins: usize) -> Vec<f32> {
    let n = bins.next_power_of_two().clamp(64, 16384);
    let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos()).collect();
    let mut acc = vec![0f32; n];
    let mut buf = vec![Complex32::new(0.0, 0.0); n];
    let mut k = 0;
    let mut start = 0;
    while start + n <= x.len() && k < 16 {
        for i in 0..n {
            buf[i] = x[start + i] * win[i];
        }
        fft.process(&mut buf);
        for (a, c) in acc.iter_mut().zip(&buf) {
            *a += c.norm_sqr();
        }
        k += 1;
        start += n;
    }
    let k = k.max(1) as f32;
    (0..n).map(|i| 10.0 * (acc[(i + n / 2) % n] / k / n as f32 + 1e-12).log10()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Nfm,
    Wfm,
    Am,
    Usb,
    Lsb,
}

impl Mode {
    /// Channel bandwidth (Hz) kept before demodulation.
    pub fn bandwidth(self) -> f32 {
        match self {
            Mode::Nfm => 12_500.0,
            Mode::Wfm => 180_000.0,
            Mode::Am => 10_000.0,
            Mode::Usb | Mode::Lsb => 3_000.0,
        }
    }
}

/// Windowed-sinc low-pass taps.
fn lowpass(cutoff: f32, rate: f32, taps: usize) -> Vec<f32> {
    let fc = cutoff / rate;
    let m = taps - 1;
    let mut h: Vec<f32> = (0..taps)
        .map(|i| {
            let x = i as f32 - m as f32 / 2.0;
            let sinc = if x == 0.0 { 2.0 * fc } else { (2.0 * std::f32::consts::PI * fc * x).sin() / (std::f32::consts::PI * x) };
            sinc * (0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / m as f32).cos())
        })
        .collect();
    let s: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// Streaming demodulator: input rate → mixer (offset) → low-pass/decimate → demod → 48 kHz audio.
pub struct Demod {
    pub mode: Mode,
    rate: f32,
    pub offset: f32,
    phase: f64,
    taps: Vec<f32>,
    hist: Vec<Complex32>,
    dec: usize,
    dec_pos: usize,
    prev: Complex32,
    deemph: f32,
    dc: f32,
    resamp_pos: f64,
    last_audio: f32,
    pub squelch_db: Option<f32>,
    /// SSB: +1 USB, −1 LSB, 0 otherwise; the sideband is shifted to the centre for filtering.
    side: f32,
    ssb_phase: f64,
    /// Second, narrow channel filter at the decimated rate.
    taps2: Vec<f32>,
    hist2: Vec<Complex32>,
}

const SSB_SHIFT: f32 = 1_500.0;

pub const AUDIO_RATE: f32 = 48_000.0;

impl Demod {
    pub fn new(mode: Mode, rate: f32, offset: f32) -> Demod {
        // Decimate to a channel rate a bit above twice the bandwidth.
        let want = (mode.bandwidth() * 2.0).max(AUDIO_RATE);
        let dec = ((rate / want).floor() as usize).max(1);
        let side = match mode {
            Mode::Usb => 1.0,
            Mode::Lsb => -1.0,
            _ => 0.0,
        };
        let ch_rate = rate / dec as f32;
        // Stage 1 only has to stop aliasing at the channel rate; stage 2 sets the channel width.
        let cut1 = (mode.bandwidth() / 2.0).max(ch_rate * 0.2).min(ch_rate * 0.45);
        let taps2 = if mode.bandwidth() / 2.0 < cut1 * 0.9 { lowpass(mode.bandwidth() / 2.0, ch_rate, 127) } else { vec![1.0] };
        let n2 = taps2.len();
        Demod { mode, rate, offset, phase: 0.0, taps: lowpass(cut1, rate, 95), hist: vec![Complex32::new(0.0, 0.0); 95], dec, dec_pos: 0, prev: Complex32::new(1.0, 0.0), deemph: 0.0, dc: 0.0, resamp_pos: 0.0, last_audio: 0.0, squelch_db: None, side, ssb_phase: 0.0, taps2, hist2: vec![Complex32::new(0.0, 0.0); n2] }
    }

    pub fn channel_rate(&self) -> f32 {
        self.rate / self.dec as f32
    }

    /// Process a block of I/Q, returning audio at 48 kHz.
    pub fn process(&mut self, x: &[Complex32]) -> Vec<f32> {
        // For SSB, centre the chosen sideband (carrier ± 1.5 kHz) on the filter.
        let w = -2.0 * std::f64::consts::PI * (self.offset + self.side * SSB_SHIFT) as f64 / self.rate as f64;
        let ch_rate = self.channel_rate();
        let mut chan = Vec::with_capacity(x.len() / self.dec + 1);
        let nt = self.taps.len();
        for &s in x {
            let (sn, cs) = self.phase.sin_cos();
            self.phase = (self.phase + w) % (2.0 * std::f64::consts::PI);
            let m = s * Complex32::new(cs as f32, sn as f32);
            self.hist.rotate_left(1);
            self.hist[nt - 1] = m;
            self.dec_pos += 1;
            if self.dec_pos >= self.dec {
                self.dec_pos = 0;
                let mut acc = Complex32::new(0.0, 0.0);
                for (h, t) in self.hist.iter().zip(&self.taps) {
                    acc += *h * *t;
                }
                let n2 = self.taps2.len();
                if n2 > 1 {
                    self.hist2.rotate_left(1);
                    self.hist2[n2 - 1] = acc;
                    acc = Complex32::new(0.0, 0.0);
                    for (h, t) in self.hist2.iter().zip(&self.taps2) {
                        acc += *h * *t;
                    }
                }
                chan.push(acc);
            }
        }
        if let Some(sq) = self.squelch_db {
            let p: f32 = chan.iter().map(|c| c.norm_sqr()).sum::<f32>() / chan.len().max(1) as f32;
            if 10.0 * (p + 1e-12).log10() < sq {
                chan.iter_mut().for_each(|c| *c = Complex32::new(0.0, 0.0));
            }
        }
        // Demodulate at the channel rate.
        let mut audio: Vec<f32> = Vec::with_capacity(chan.len());
        let alpha = 1.0 - (-1.0 / (ch_rate * 75e-6)).exp();
        for c in chan {
            let v = match self.mode {
                Mode::Nfm | Mode::Wfm => {
                    let d = c * self.prev.conj();
                    self.prev = c;
                    let f = d.im.atan2(d.re) / std::f32::consts::PI;
                    if self.mode == Mode::Wfm {
                        self.deemph += alpha * (f - self.deemph);
                        self.deemph * 2.0
                    } else {
                        f * 3.0
                    }
                }
                Mode::Am => {
                    let m = c.norm();
                    self.dc += 0.001 * (m - self.dc);
                    (m - self.dc) * 4.0
                }
                // SSB: shift the filtered sideband back by ±1.5 kHz; the real part is the audio.
                Mode::Usb | Mode::Lsb => {
                    let (sn, cs) = self.ssb_phase.sin_cos();
                    self.ssb_phase = (self.ssb_phase + 2.0 * std::f64::consts::PI * (self.side * SSB_SHIFT) as f64 / ch_rate as f64) % (2.0 * std::f64::consts::PI);
                    (c * Complex32::new(cs as f32, sn as f32)).re * 4.0
                }
            };
            audio.push(v.clamp(-1.0, 1.0));
        }
        // Resample to 48 kHz (linear).
        let step = ch_rate as f64 / AUDIO_RATE as f64;
        let mut out = Vec::with_capacity((audio.len() as f64 / step) as usize + 1);
        while self.resamp_pos < audio.len() as f64 {
            let i = self.resamp_pos.floor() as usize;
            let f = (self.resamp_pos - i as f64) as f32;
            let a = if i == 0 { self.last_audio } else { audio[i - 1] };
            out.push(a + (audio[i] - a) * f);
            self.resamp_pos += step;
        }
        self.resamp_pos -= audio.len() as f64;
        if let Some(&l) = audio.last() {
            self.last_audio = l;
        }
        out
    }
}

/// Power of `f` Hz in an audio buffer (for tests).
pub fn tone_power(a: &[f32], rate: f32, f: f32) -> f64 {
    crate::tones::goertzel(a, rate as f64, f as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fm_iq(rate: f32, n: usize, tone: f32, dev: f32, offset: f32) -> Vec<Complex32> {
        let mut ph = 0.0f64;
        (0..n)
            .map(|i| {
                let t = i as f32 / rate;
                let f = offset + dev * (2.0 * std::f32::consts::PI * tone * t).sin();
                ph += 2.0 * std::f64::consts::PI * f as f64 / rate as f64;
                Complex32::new(ph.cos() as f32 * 0.5, ph.sin() as f32 * 0.5)
            })
            .collect()
    }

    #[test]
    fn nfm_and_wfm_recover_the_tone() {
        let rate = 1_024_000.0;
        let iq = fm_iq(rate, 512_000, 1000.0, 3000.0, 100_000.0);
        let mut d = Demod::new(Mode::Nfm, rate, 100_000.0);
        let a: Vec<f32> = iq.chunks(16384).flat_map(|c| d.process(c)).collect();
        assert!((a.len() as f32 - 24_000.0).abs() < 200.0, "{}", a.len());
        let tail = &a[4800..];
        assert!(tone_power(tail, AUDIO_RATE, 1000.0) > 50.0 * tone_power(tail, AUDIO_RATE, 2700.0));
        let iq = fm_iq(rate, 512_000, 1000.0, 50_000.0, -200_000.0);
        let mut d = Demod::new(Mode::Wfm, rate, -200_000.0);
        let a: Vec<f32> = iq.chunks(16384).flat_map(|c| d.process(c)).collect();
        assert!(tone_power(&a[4800..], AUDIO_RATE, 1000.0) > 50.0 * tone_power(&a[4800..], AUDIO_RATE, 3300.0));
    }

    #[test]
    fn am_recovers_the_tone_and_squelch_mutes() {
        let rate = 256_000.0;
        let iq: Vec<Complex32> = (0..128_000)
            .map(|i| {
                let t = i as f32 / rate;
                let env = 0.3 * (1.0 + 0.6 * (2.0 * std::f32::consts::PI * 700.0 * t).sin());
                let p = 2.0 * std::f32::consts::PI * 20_000.0 * t;
                Complex32::new(env * p.cos(), env * p.sin())
            })
            .collect();
        let mut d = Demod::new(Mode::Am, rate, 20_000.0);
        let a: Vec<f32> = iq.chunks(8192).flat_map(|c| d.process(c)).collect();
        let tail = &a[a.len() / 2..];
        assert!(tone_power(tail, AUDIO_RATE, 700.0) > 50.0 * tone_power(tail, AUDIO_RATE, 2100.0));
        let mut d = Demod::new(Mode::Am, rate, 20_000.0);
        d.squelch_db = Some(10.0);
        assert!(iq.chunks(8192).flat_map(|c| d.process(c)).all(|v| v.abs() < 1e-6));
    }

    #[test]
    fn usb_passes_the_upper_sideband_and_lsb_rejects_it() {
        let rate = 256_000.0;
        // Carrier at +50 kHz (suppressed); a 1 kHz tone in the upper sideband = +51 kHz.
        let iq = fm_iq(rate, 128_000, 1.0, 0.0, 51_000.0);
        let run = |m: Mode| {
            let mut d = Demod::new(m, rate, 50_000.0);
            let a: Vec<f32> = iq.chunks(8192).flat_map(|c| d.process(c)).collect();
            tone_power(&a[a.len() / 2..], AUDIO_RATE, 1000.0)
        };
        let (u, l) = (run(Mode::Usb), run(Mode::Lsb));
        assert!(u > 100.0 * l, "usb {u} lsb {l}");
    }

    #[test]
    fn spectrum_peak_at_the_offset() {
        let rate = 1_024_000.0;
        let iq = fm_iq(rate, 32_768, 1000.0, 0.0, 256_000.0);
        let s = spectrum(&iq, 1024);
        let peak = s.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert_eq!(peak, 512 + 256);
        assert_eq!(iq_u8(&[255, 0, 127, 128]).len(), 2);
    }
}
