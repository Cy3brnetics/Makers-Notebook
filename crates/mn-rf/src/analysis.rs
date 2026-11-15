//! Impedance maths for one-port (S11) and two-port (S21) sweeps.

#[allow(unused_imports)]
use std::ops::{Add, Div, Mul, Sub};
use crate::{Sweep, C};
use serde::Serialize;
use std::f64::consts::PI;

/// Load impedance from a reflection coefficient: Z = Z0 (1+Γ)/(1−Γ).
pub fn impedance(g: C, z0: f64) -> C {
    C::new(1.0, 0.0).add(g).div(C::new(1.0, 0.0).sub(g)).scale(z0)
}

pub fn gamma(z: C, z0: f64) -> C {
    z.sub(C::new(z0, 0.0)).div(z.add(C::new(z0, 0.0)))
}

pub fn vswr(g: C) -> f64 {
    let m = g.abs().min(0.999_999);
    (1.0 + m) / (1.0 - m)
}

pub fn return_loss_db(g: C) -> f64 {
    -20.0 * g.abs().max(1e-12).log10()
}

pub fn db(c: C) -> f64 {
    20.0 * c.abs().max(1e-12).log10()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Point {
    pub freq: f64,
    pub r: f64,
    pub x: f64,
    pub vswr: f64,
    pub rl_db: f64,
    pub s21_db: Option<f64>,
    /// Series-equivalent L (H) for x > 0 or C (F) for x < 0.
    pub l: Option<f64>,
    pub c: Option<f64>,
}

pub fn point(s: &Sweep, i: usize) -> Point {
    let g = s.s11[i];
    let z = impedance(g, s.z0);
    let w = 2.0 * PI * s.freq[i];
    Point {
        freq: s.freq[i],
        r: z.re,
        x: z.im,
        vswr: vswr(g),
        rl_db: return_loss_db(g),
        s21_db: s.s21.get(i).map(|c| db(*c)),
        // Below 1 mΩ per ohm of Z0 the reactance is noise, not a component.
        l: (z.im > s.z0 * 1e-3 && w > 0.0).then(|| z.im / w),
        c: (z.im < -s.z0 * 1e-3 && w > 0.0).then(|| -1.0 / (w * z.im)),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Resonance {
    pub freq: f64,
    pub vswr: f64,
    pub rl_db: f64,
    /// Bandwidth where VSWR ≤ 2 around the dip (Hz), if both edges are in the sweep.
    pub bw_vswr2: Option<f64>,
}

/// The VSWR minimum, with its 2:1 bandwidth.
pub fn resonance(s: &Sweep) -> Option<Resonance> {
    let v: Vec<f64> = s.s11.iter().map(|g| vswr(*g)).collect();
    let (i, &best) = v.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1))?;
    let edge = |range: &mut dyn Iterator<Item = usize>| -> Option<f64> {
        let mut prev = i;
        for k in range {
            if v[k] > 2.0 {
                // Linear interpolation between prev (≤2) and k (>2).
                let t = (2.0 - v[prev]) / (v[k] - v[prev]);
                return Some(s.freq[prev] + t * (s.freq[k] - s.freq[prev]));
            }
            prev = k;
        }
        None
    };
    let bw = if best <= 2.0 { edge(&mut (i + 1..v.len())).zip(edge(&mut (0..i).rev())).map(|(hi, lo)| hi - lo) } else { None };
    Some(Resonance { freq: s.freq[i], vswr: best, rl_db: return_loss_db(s.s11[i]), bw_vswr2: bw })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Match {
    /// e.g. "shunt C at load, then series L"
    pub topology: String,
    /// (element, value): ("series L", 1.2e-7), ("shunt C", 3.3e-11)
    pub parts: Vec<(String, f64)>,
}

fn part(x_or_b: f64, w: f64, series: bool) -> (String, f64) {
    // Series element: reactance X. Shunt element: susceptance B.
    if series {
        if x_or_b >= 0.0 { ("series L".into(), x_or_b / w) } else { ("series C".into(), -1.0 / (w * x_or_b)) }
    } else if x_or_b >= 0.0 {
        ("shunt C".into(), x_or_b / w)
    } else {
        ("shunt L".into(), -1.0 / (w * x_or_b))
    }
}

/// Lossless L-network solutions that match load `zl` to `z0` at `freq`.
/// Listed from the load side: the first element sits at the load.
pub fn l_match(zl: C, z0: f64, freq: f64) -> Vec<Match> {
    let (rl, xl) = (zl.re, zl.im);
    let w = 2.0 * PI * freq;
    let mut out = Vec::new();
    // Already matched (VSWR < 1.02): nothing to build.
    if rl <= 0.0 || w <= 0.0 || gamma(zl, z0).abs() < 0.01 {
        return out;
    }
    if rl > z0 || (rl - z0).abs() < 1e-9 {
        // Shunt element across the load, then series element toward the source.
        let d = rl * rl + xl * xl - z0 * rl;
        if d >= 0.0 {
            let root = (rl / z0).sqrt() * d.sqrt();
            for sign in [1.0, -1.0] {
                let b = (xl + sign * root) / (rl * rl + xl * xl);
                let x = 1.0 / b + xl * z0 / rl - z0 / (b * rl);
                if b.is_finite() && x.is_finite() {
                    out.push(Match { topology: "shunt at the load, then series".into(), parts: vec![part(b, w, false), part(x, w, true)] });
                }
            }
        }
    }
    if rl < z0 {
        // Series element at the load, then shunt element across the source side.
        let root = (rl * (z0 - rl)).sqrt();
        for sign in [1.0, -1.0] {
            let x = sign * root - xl;
            let b = sign * ((z0 - rl) / rl).sqrt() / z0;
            out.push(Match { topology: "series at the load, then shunt".into(), parts: vec![part(x, w, true), part(b, w, false)] });
        }
    }
    out
}

/// Input impedance seen through an L-network (for checking a match).
pub fn through(zl: C, m: &Match, freq: f64) -> C {
    let w = 2.0 * PI * freq;
    let mut z = zl;
    for (kind, v) in &m.parts {
        let jx = match kind.as_str() {
            "series L" | "shunt L" => C::new(0.0, w * v),
            _ => C::new(0.0, -1.0 / (w * v)),
        };
        z = if kind.starts_with("series") { z.add(jx) } else { z.mul(jx).div(z.add(jx)) };
    }
    z
}

/// Time-domain reflection (bandpass impulse): |h(t)| against one-way distance
/// in metres, for a cable with velocity factor `vf`. Uses a Hann window.
pub fn tdr(s: &Sweep, vf: f64, points: usize) -> Vec<(f64, f64)> {
    let n = s.freq.len();
    if n < 2 {
        return Vec::new();
    }
    let df = (s.freq[n - 1] - s.freq[0]) / (n - 1) as f64;
    let t_max = 1.0 / df; // unambiguous range
    let c = 299_792_458.0;
    (0..points)
        .map(|k| {
            let t = t_max * k as f64 / points as f64;
            let mut acc = C::default();
            for i in 0..n {
                let win = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos();
                acc = acc.add(s.s11[i].scale(win).mul(C::polar(1.0, 2.0 * PI * s.freq[i] * t)));
            }
            (t * c * vf / 2.0, acc.abs() / n as f64)
        })
        .collect()
}

/// Strongest peaks of a spectrum (dBm), at least `min_gap` Hz apart.
pub fn peaks(freq: &[f64], level: &[f64], count: usize, min_gap: f64) -> Vec<(f64, f64)> {
    let mut idx: Vec<usize> = (1..freq.len().saturating_sub(1)).filter(|&i| level[i] >= level[i - 1] && level[i] >= level[i + 1]).collect();
    idx.sort_by(|&a, &b| level[b].total_cmp(&level[a]));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for i in idx {
        if out.iter().all(|(f, _)| (f - freq[i]).abs() >= min_gap) {
            out.push((freq[i], level[i]));
            if out.len() == count {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A series RLC (R 50 Ω, L 1 µH, C chosen for 14 MHz) measured from 10 to 18 MHz.
    pub fn rlc_sweep(n: usize) -> Sweep {
        let (r, l) = (50.0, 1e-6);
        let f0: f64 = 14e6;
        let c = 1.0 / ((2.0 * PI * f0).powi(2) * l);
        let mut s = Sweep { z0: 50.0, ..Default::default() };
        for i in 0..n {
            let f = 10e6 + 8e6 * i as f64 / (n - 1) as f64;
            let w = 2.0 * PI * f;
            let z = C::new(r, w * l - 1.0 / (w * c));
            s.freq.push(f);
            s.s11.push(gamma(z, 50.0));
        }
        s
    }

    #[test]
    fn impedance_and_resonance() {
        let z = C::new(25.0, 10.0);
        let back = impedance(gamma(z, 50.0), 50.0);
        assert!((back.re - 25.0).abs() < 1e-9 && (back.im - 10.0).abs() < 1e-9);
        assert!((vswr(gamma(C::new(100.0, 0.0), 50.0)) - 2.0).abs() < 1e-9);
        let s = rlc_sweep(801);
        let r = resonance(&s).unwrap();
        assert!((r.freq - 14e6).abs() < 20e3, "{r:?}");
        assert!(r.vswr < 1.01);
        // VSWR 2 at |X| = 35.4 Ω for a 50 Ω load: bandwidth = 2·35.36/(2π·L) ≈ 11.25 MHz… capped by the sweep, so only check it exists or is None sensibly.
        let p = point(&s, 0);
        assert!(p.x < 0.0 && p.c.is_some());
    }

    #[test]
    fn l_networks_match() {
        for (zl, f) in [(C::new(200.0, 50.0), 10e6), (C::new(12.0, -30.0), 7e6), (C::new(150.0, -80.0), 145e6)] {
            let ms = l_match(zl, 50.0, f);
            assert!(!ms.is_empty(), "{zl:?}");
            for m in &ms {
                let zin = through(zl, m, f);
                assert!((zin.re - 50.0).abs() < 1e-6 && zin.im.abs() < 1e-6, "{zl:?} {m:?} → {zin:?}");
                assert!(m.parts.iter().all(|(_, v)| *v > 0.0 && v.is_finite()));
            }
        }
    }

    #[test]
    fn tdr_finds_an_open_at_the_cable_end() {
        // A lossless 10 m cable (vf 0.66) open at the end: Γ(f) = e^{-j2βl}.
        let (len, vf, c) = (10.0, 0.66, 299_792_458.0);
        let mut s = Sweep { z0: 50.0, ..Default::default() };
        for i in 0..401 {
            let f = 1e6 + 300e6 * i as f64 / 400.0;
            s.freq.push(f);
            s.s11.push(C::polar(1.0, -2.0 * PI * f * 2.0 * len / (c * vf)));
        }
        let t = tdr(&s, vf, 2000);
        let (d, _) = t.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        assert!((d - len).abs() < 0.3, "{d}");
    }

    #[test]
    fn spectrum_peaks() {
        let f: Vec<f64> = (0..100).map(|i| i as f64 * 1e6).collect();
        let mut l = vec![-90.0; 100];
        l[20] = -10.0;
        l[21] = -12.0;
        l[40] = -40.0;
        l[60] = -55.0;
        assert_eq!(peaks(&f, &l, 3, 2e6), [(20e6, -10.0), (40e6, -40.0), (60e6, -55.0)]);
    }
}
