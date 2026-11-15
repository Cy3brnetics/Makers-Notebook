//! Features per channel: mean, standard deviation, min, max, RMS,
//! zero-crossing rate (around the mean), and the normalised energy at a few
//! frequencies (Goertzel). The C export implements exactly these.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureSpec {
    pub rate: f64,
    /// Frequencies (Hz) whose energy becomes a feature.
    pub bands: Vec<f64>,
}

pub const STATS: usize = 6;

impl FeatureSpec {
    pub fn per_channel(&self) -> usize {
        STATS + self.bands.len()
    }
    pub fn names(&self, channels: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for c in channels {
            for s in ["mean", "std", "min", "max", "rms", "zcr"] {
                out.push(format!("{c}.{s}"));
            }
            for b in &self.bands {
                out.push(format!("{c}.{b}Hz"));
            }
        }
        out
    }
}

/// Features of one window (rows × channels).
pub fn extract(rows: &[Vec<f32>], nch: usize, spec: &FeatureSpec) -> Vec<f32> {
    let n = rows.len().max(1) as f32;
    let mut out = Vec::with_capacity(nch * spec.per_channel());
    for c in 0..nch {
        let x: Vec<f32> = rows.iter().map(|r| r[c]).collect();
        let mean = x.iter().sum::<f32>() / n;
        let var = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for &v in &x {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let rms = (x.iter().map(|v| v * v).sum::<f32>() / n).sqrt();
        let mut zc = 0;
        for w in x.windows(2) {
            if (w[0] - mean) * (w[1] - mean) < 0.0 {
                zc += 1;
            }
        }
        out.extend([mean, var.sqrt(), lo, hi, rms, zc as f32 / n]);
        for &f in &spec.bands {
            let k = 2.0 * (2.0 * std::f32::consts::PI * f as f32 / spec.rate as f32).cos();
            let (mut s1, mut s2) = (0.0f32, 0.0f32);
            for &v in &x {
                let s0 = (v - mean) + k * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            out.push(((s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0)).sqrt() / n);
        }
    }
    out
}
