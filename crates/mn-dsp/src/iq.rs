//! Baseband I/Q: stereo WAV (I left, Q right), SigMF (`.sigmf-meta` +
//! `.sigmf-data`) and raw cu8 / cs16 / cf32 files. Spectrum (centred),
//! 99 % occupied bandwidth and a decimated constellation.

use crate::{DspError, Result};
use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct Iq {
    pub rate: f64,
    pub center_hz: f64,
    pub samples: Vec<Complex32>,
}

pub const MAX_IQ: usize = 64 * 1024 * 1024;

/// Raw interleaved I/Q in one of the SigMF datatypes.
pub fn from_raw(bytes: &[u8], datatype: &str, rate: f64, center_hz: f64) -> Result<Iq> {
    let samples: Vec<Complex32> = match datatype {
        "cu8" => bytes.as_chunks::<2>().0.iter().map(|c| Complex32::new((c[0] as f32 - 127.5) / 127.5, (c[1] as f32 - 127.5) / 127.5)).collect(),
        "ci8" => bytes.as_chunks::<2>().0.iter().map(|c| Complex32::new(c[0] as i8 as f32 / 128.0, c[1] as i8 as f32 / 128.0)).collect(),
        "ci16_le" | "cs16" => bytes.as_chunks::<4>().0.iter().map(|c| Complex32::new(i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0, i16::from_le_bytes([c[2], c[3]]) as f32 / 32768.0)).collect(),
        "cf32_le" | "cf32" => bytes.as_chunks::<8>().0.iter().map(|c| Complex32::new(f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]]))).collect(),
        other => return Err(DspError::Format(format!("unsupported I/Q datatype {other} (cu8, ci8, ci16_le, cf32_le)"))),
    };
    if samples.len() > MAX_IQ {
        return Err(DspError::Format("recording too long".into()));
    }
    Ok(Iq { rate, center_hz, samples })
}

/// SigMF metadata: (datatype, sample rate, centre frequency).
pub fn sigmf_meta(text: &str) -> Result<(String, f64, f64)> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| DspError::Format(e.to_string()))?;
    let g = &v["global"];
    let dt = g["core:datatype"].as_str().ok_or_else(|| DspError::Format("no core:datatype".into()))?.to_string();
    let rate = g["core:sample_rate"].as_f64().ok_or_else(|| DspError::Format("no core:sample_rate".into()))?;
    let fc = v["captures"].get(0).and_then(|c| c["core:frequency"].as_f64()).unwrap_or(0.0);
    Ok((dt, rate, fc))
}

pub fn from_stereo(a: &crate::Audio, center_hz: f64) -> Result<Iq> {
    if a.channels.len() != 2 {
        return Err(DspError::Format("an I/Q WAV needs two channels (I left, Q right)".into()));
    }
    Ok(Iq { rate: a.rate, center_hz, samples: a.channels[0].iter().zip(&a.channels[1]).map(|(i, q)| Complex32::new(*i, *q)).collect() })
}

#[derive(Debug, Clone, Serialize)]
pub struct IqView {
    /// (absolute Hz, dB), centred on `center_hz`.
    pub spectrum: Vec<(f64, f32)>,
    pub obw_hz: f64,
    pub obw_low: f64,
    pub obw_high: f64,
    pub constellation: Vec<(f32, f32)>,
    pub seconds: f64,
}

pub fn analyse(iq: &Iq, nfft: usize) -> IqView {
    let nfft = nfft.clamp(64, 65536).next_power_of_two();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(nfft);
    let mut acc = vec![0f32; nfft];
    let mut buf = vec![Complex32::new(0.0, 0.0); nfft];
    let mut n = 0;
    let mut start = 0;
    while start + nfft <= iq.samples.len() && n < 256 {
        for i in 0..nfft {
            let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (nfft - 1) as f32).cos();
            buf[i] = iq.samples[start + i] * w;
        }
        fft.process(&mut buf);
        for (a, c) in acc.iter_mut().zip(&buf) {
            *a += c.norm_sqr();
        }
        n += 1;
        start += nfft / 2;
    }
    // fftshift: bin k → frequency (k − nfft/2)·rate/nfft.
    let p: Vec<f32> = (0..nfft).map(|k| acc[(k + nfft / 2) % nfft] / n.max(1) as f32).collect();
    let hz = |k: usize| iq.center_hz + (k as f64 - (nfft / 2) as f64) * iq.rate / nfft as f64;
    let total: f32 = p.iter().sum();
    let (mut lo, mut cum) = (0usize, 0f32);
    while lo < nfft && cum + p[lo] < total * 0.005 {
        cum += p[lo];
        lo += 1;
    }
    let (mut hi, mut cum2) = (nfft - 1, 0f32);
    while hi > 0 && cum2 + p[hi] < total * 0.005 {
        cum2 += p[hi];
        hi -= 1;
    }
    let step = (iq.samples.len() / 4000).max(1);
    IqView {
        spectrum: p.iter().enumerate().map(|(k, v)| (hz(k), 10.0 * (v / nfft as f32 + 1e-20).log10())).collect(),
        obw_hz: (hi.saturating_sub(lo) + 1) as f64 * iq.rate / nfft as f64,
        obw_low: hz(lo),
        obw_high: hz(hi),
        constellation: iq.samples.iter().step_by(step).take(4000).map(|c| (c.re, c.im)).collect(),
        seconds: iq.samples.len() as f64 / iq.rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_offset_and_obw() {
        // A complex tone 25 kHz above centre at 1 MS/s, as cs16.
        let rate = 1e6;
        let mut bytes = Vec::new();
        for i in 0..65536 {
            let p = 2.0 * std::f64::consts::PI * 25e3 * i as f64 / rate;
            bytes.extend(((p.cos() * 16000.0) as i16).to_le_bytes());
            bytes.extend(((p.sin() * 16000.0) as i16).to_le_bytes());
        }
        let iq = from_raw(&bytes, "ci16_le", rate, 433.92e6).unwrap();
        let v = analyse(&iq, 4096);
        let (f, _) = v.spectrum.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        assert!((f - 433.945e6).abs() < 500.0, "{f}");
        assert!(v.obw_hz < 5e3, "{}", v.obw_hz);
        assert_eq!(v.constellation.len(), 4000);
        let (dt, r, fc) = sigmf_meta(r#"{"global":{"core:datatype":"cf32_le","core:sample_rate":2048000},"captures":[{"core:sample_start":0,"core:frequency":144800000}]}"#).unwrap();
        assert_eq!((dt.as_str(), r, fc), ("cf32_le", 2048000.0, 144.8e6));
        assert!(from_raw(&[0; 4], "ci32", 1.0, 0.0).is_err());
    }
}
