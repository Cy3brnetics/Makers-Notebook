//! Spectrogram and power spectrum (Hann-windowed FFT).

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Spectrogram {
    /// columns × bins, row-major by column; each value 0–255 mapped from `db_min`…`db_max`.
    pub pixels: Vec<u8>,
    pub columns: usize,
    pub bins: usize,
    pub seconds_per_column: f64,
    pub hz_per_bin: f64,
    pub db_min: f32,
    pub db_max: f32,
}

fn hann(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos()).collect()
}

/// At most `max_cols` columns across the whole recording.
pub fn spectrogram(x: &[f32], rate: f64, nfft: usize, max_cols: usize) -> Spectrogram {
    let nfft = nfft.clamp(64, 16384).next_power_of_two();
    let bins = nfft / 2;
    let hop = (x.len().saturating_sub(nfft) / max_cols.max(1)).max(nfft / 4).max(1);
    let fft = FftPlanner::<f32>::new().plan_fft_forward(nfft);
    let w = hann(nfft);
    let mut cols: Vec<Vec<f32>> = Vec::new();
    let mut start = 0;
    let mut buf = vec![Complex32::new(0.0, 0.0); nfft];
    while start + nfft <= x.len() && cols.len() < max_cols {
        for i in 0..nfft {
            buf[i] = Complex32::new(x[start + i] * w[i], 0.0);
        }
        fft.process(&mut buf);
        cols.push(buf[..bins].iter().map(|c| 10.0 * (c.norm_sqr() / nfft as f32 + 1e-20).log10()).collect());
        start += hop;
    }
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for c in &cols {
        for &v in c {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    // Show the top 80 dB.
    lo = lo.max(hi - 80.0);
    let span = (hi - lo).max(1e-3);
    let pixels = cols.iter().flat_map(|c| c.iter().map(|&v| (((v - lo) / span).clamp(0.0, 1.0) * 255.0) as u8)).collect();
    Spectrogram { pixels, columns: cols.len(), bins, seconds_per_column: hop as f64 / rate, hz_per_bin: rate / nfft as f64, db_min: lo, db_max: hi }
}

/// Averaged power spectrum (dB) of real samples: (Hz, dB) for bins 0…nfft/2.
pub fn spectrum(x: &[f32], rate: f64, nfft: usize) -> Vec<(f64, f32)> {
    let nfft = nfft.clamp(64, 65536).next_power_of_two();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(nfft);
    let w = hann(nfft);
    let mut acc = vec![0f32; nfft / 2];
    let mut n = 0;
    let mut buf = vec![Complex32::new(0.0, 0.0); nfft];
    let mut start = 0;
    while start + nfft <= x.len() && n < 256 {
        for i in 0..nfft {
            buf[i] = Complex32::new(x[start + i] * w[i], 0.0);
        }
        fft.process(&mut buf);
        for (a, c) in acc.iter_mut().zip(&buf[..nfft / 2]) {
            *a += c.norm_sqr();
        }
        n += 1;
        start += nfft / 2;
    }
    let n = n.max(1) as f32;
    acc.iter().enumerate().map(|(i, &p)| (i as f64 * rate / nfft as f64, 10.0 * (p / n / nfft as f32 + 1e-20).log10())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_shows_up_in_the_right_bin() {
        let rate = 8000.0;
        let x: Vec<f32> = (0..16000).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin()).collect();
        let s = spectrogram(&x, rate, 512, 100);
        assert!(s.columns > 10 && s.bins == 256);
        let col = &s.pixels[..s.bins];
        let peak = col.iter().enumerate().max_by_key(|(_, v)| **v).unwrap().0;
        assert!(((peak as f64 * s.hz_per_bin) - 1000.0).abs() < 20.0);
        let sp = spectrum(&x, rate, 1024);
        let (f, _) = sp.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        assert!((f - 1000.0).abs() < 10.0);
    }
}
