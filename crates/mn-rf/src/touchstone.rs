//! Touchstone v1 (`.s1p`, `.s2p`): `# <unit> S <RI|MA|DB> R <z0>`.

use crate::{RfError, Result, Sweep, C};

pub fn parse(text: &str, two_port: bool) -> Result<Sweep> {
    let mut mult = 1e9; // default GHz
    let mut fmt = "MA".to_string();
    let mut z0 = 50.0;
    let mut s = Sweep { z0, ..Default::default() };
    let mut seen_opt = false;
    for line in text.lines() {
        let line = line.split('!').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(opt) = line.strip_prefix('#') {
            if seen_opt {
                continue;
            }
            seen_opt = true;
            let t: Vec<String> = opt.split_whitespace().map(|x| x.to_ascii_uppercase()).collect();
            let mut i = 0;
            while i < t.len() {
                match t[i].as_str() {
                    "HZ" => mult = 1.0,
                    "KHZ" => mult = 1e3,
                    "MHZ" => mult = 1e6,
                    "GHZ" => mult = 1e9,
                    "RI" | "MA" | "DB" => fmt = t[i].clone(),
                    "S" => {}
                    "Y" | "Z" | "H" | "G" => return Err(RfError::Format(format!("{} parameters are not supported (S only)", t[i]))),
                    "R" => {
                        z0 = t.get(i + 1).and_then(|x| x.parse().ok()).ok_or_else(|| RfError::Format("bad reference impedance".into()))?;
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            s.z0 = z0;
            continue;
        }
        let v: Vec<f64> = line.split_whitespace().map(|x| x.parse::<f64>()).collect::<std::result::Result<_, _>>().map_err(|_| RfError::Format(format!("bad data line: {line}")))?;
        let need = if two_port { 9 } else { 3 };
        if v.len() < need {
            return Err(RfError::Format(format!("expected {need} numbers per line, got {}", v.len())));
        }
        let pair = |a: f64, b: f64| -> C {
            match fmt.as_str() {
                "RI" => C::new(a, b),
                "DB" => C::polar(10f64.powf(a / 20.0), b.to_radians()),
                _ => C::polar(a, b.to_radians()),
            }
        };
        s.freq.push(v[0] * mult);
        s.s11.push(pair(v[1], v[2]));
        if two_port {
            // Order in v1 .s2p: S11 S21 S12 S22.
            s.s21.push(pair(v[3], v[4]));
        }
    }
    if s.freq.is_empty() {
        return Err(RfError::Format("no data points".into()));
    }
    Ok(s)
}

/// Write as Touchstone RI in Hz (`.s2p` when the sweep has S21; S12/S22 are written as 0).
pub fn write(s: &Sweep) -> String {
    let two = !s.s21.is_empty();
    let mut out = format!("! Maker's Notebook VNA sweep\n# HZ S RI R {}\n", s.z0);
    for (i, f) in s.freq.iter().enumerate() {
        let a = s.s11[i];
        if two {
            let b = s.s21[i];
            out.push_str(&format!("{f} {:.9} {:.9} {:.9} {:.9} 0 0 0 0\n", a.re, a.im, b.re, b.im));
        } else {
            out.push_str(&format!("{f} {:.9} {:.9}\n", a.re, a.im));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip() {
        let ma = parse("! comment\n# MHz S MA R 50\n100 0.5 -90\n200 0.25 0\n", false).unwrap();
        assert_eq!(ma.freq, [100e6, 200e6]);
        assert!((ma.s11[0].re).abs() < 1e-12 && (ma.s11[0].im + 0.5).abs() < 1e-12);
        let db = parse("# GHz S DB R 75\n1 -6.0206 180\n", false).unwrap();
        assert_eq!(db.z0, 75.0);
        assert!((db.s11[0].re + 0.5).abs() < 1e-4);
        let two = parse("# Hz S RI R 50\n1e6 0.1 0.2 0.9 0 0 0 0 0\n", true).unwrap();
        assert_eq!(two.s21[0], C::new(0.9, 0.0));
        let back = parse(&write(&two), true).unwrap();
        assert_eq!(back.freq, two.freq);
        assert!((back.s11[0].im - 0.2).abs() < 1e-9);
        assert!(parse("# Hz Z RI R 50\n1 1 1\n", false).is_err());
        assert!(parse("# Hz S RI R 50\n", false).is_err());
    }
}
