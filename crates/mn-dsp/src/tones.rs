//! Goertzel tone detection: DTMF digits and CTCSS sub-audible tones.

use serde::Serialize;

/// Power of `freq` in a block (Goertzel).
pub fn goertzel(x: &[f32], rate: f64, freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / rate;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &v in x {
        let s0 = v as f64 + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len() as f64).powi(2)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Digit {
    pub digit: char,
    pub start_s: f64,
    pub end_s: f64,
}

const ROWS: [f64; 4] = [697.0, 770.0, 852.0, 941.0];
const COLS: [f64; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
const KEYS: [[char; 4]; 4] = [['1', '2', '3', 'A'], ['4', '5', '6', 'B'], ['7', '8', '9', 'C'], ['*', '0', '#', 'D']];

/// DTMF digits, in 20 ms blocks; a digit must last at least 40 ms.
pub fn dtmf(x: &[f32], rate: f64) -> Vec<Digit> {
    let n = (rate * 0.02) as usize;
    let mut out: Vec<Digit> = Vec::new();
    let mut cur: Option<(char, usize, usize)> = None; // digit, first block, blocks
    let energy_floor = 1e-5;
    for (b, blk) in x.chunks(n).enumerate() {
        if blk.len() < n {
            break;
        }
        let total: f64 = blk.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / n as f64;
        let r: Vec<f64> = ROWS.iter().map(|f| goertzel(blk, rate, *f)).collect();
        let c: Vec<f64> = COLS.iter().map(|f| goertzel(blk, rate, *f)).collect();
        let (ri, rp) = r.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        let (ci, cp) = c.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        // Both tones present, dominant in their groups, and most of the energy.
        let second_r = r.iter().enumerate().filter(|(i, _)| *i != ri).map(|(_, v)| *v).fold(0.0, f64::max);
        let second_c = c.iter().enumerate().filter(|(i, _)| *i != ci).map(|(_, v)| *v).fold(0.0, f64::max);
        let ok = total > energy_floor && *rp > 6.0 * second_r && *cp > 6.0 * second_c && (rp + cp) * 2.0 > total * 0.6;
        let d = ok.then(|| KEYS[ri][ci]);
        match (d, cur) {
            (Some(k), Some((ck, s, len))) if k == ck => cur = Some((ck, s, len + 1)),
            (d, prev) => {
                if let Some((ck, s, len)) = prev {
                    if len >= 2 {
                        out.push(Digit { digit: ck, start_s: s as f64 * 0.02, end_s: (s + len) as f64 * 0.02 });
                    }
                }
                cur = d.map(|k| (k, b, 1));
            }
        }
    }
    if let Some((ck, s, len)) = cur {
        if len >= 2 {
            out.push(Digit { digit: ck, start_s: s as f64 * 0.02, end_s: (s + len) as f64 * 0.02 });
        }
    }
    out
}

/// The 50 standard EIA CTCSS tones (Hz).
pub const CTCSS: [f64; 50] = [
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 150.0, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3,
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ctcss {
    pub tone: f64,
    /// Share of the 60–260 Hz band energy at this tone (0–1).
    pub confidence: f64,
}

/// The CTCSS tone present (over at least one second of audio), if any.
pub fn ctcss(x: &[f32], rate: f64) -> Option<Ctcss> {
    // A 1 s window resolves the closest tones (1.4 Hz apart near 150 Hz).
    let n = (rate as usize).min(x.len());
    if n < rate as usize / 2 {
        return None;
    }
    let blk = &x[..n];
    let p: Vec<f64> = CTCSS.iter().map(|f| goertzel(blk, rate, *f)).collect();
    let (i, best) = p.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let sum: f64 = p.iter().sum();
    let conf = best / sum.max(1e-30);
    (conf > 0.5 && *best > 1e-6).then(|| Ctcss { tone: CTCSS[i], confidence: conf })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tone(f: &[f64], rate: f64, secs: f64, amp: f32) -> Vec<f32> {
        (0..(rate * secs) as usize).map(|i| f.iter().map(|ff| (2.0 * std::f64::consts::PI * ff * i as f64 / rate).sin() as f32 * amp).sum()).collect()
    }

    #[test]
    fn dtmf_digits() {
        let rate = 8000.0;
        let mut x = Vec::new();
        for d in ['1', '5', '9', '#', '0'] {
            let (r, c) = (0..4).flat_map(|r| (0..4).map(move |c| (r, c))).find(|(r, c)| KEYS[*r][*c] == d).unwrap();
            x.extend(tone(&[ROWS[r], COLS[c]], rate, 0.1, 0.3));
            x.extend(vec![0.0; 800]);
        }
        let got: String = dtmf(&x, rate).iter().map(|d| d.digit).collect();
        assert_eq!(got, "159#0");
    }

    #[test]
    fn ctcss_tone_under_voice_band_audio() {
        let rate = 8000.0;
        // 100 Hz tone plus louder "voice" at 800 and 1700 Hz.
        let x: Vec<f32> = tone(&[100.0], rate, 1.5, 0.1).iter().zip(tone(&[800.0, 1700.0], rate, 1.5, 0.3)).map(|(a, b)| a + b).collect();
        let c = ctcss(&x, rate).unwrap();
        assert_eq!(c.tone, 100.0);
        // 151.4 vs 150.0 must not be confused.
        assert_eq!(ctcss(&tone(&[151.4], rate, 1.2, 0.2), rate).unwrap().tone, 151.4);
        assert!(ctcss(&tone(&[1000.0], rate, 1.2, 0.2), rate).is_none());
    }
}
