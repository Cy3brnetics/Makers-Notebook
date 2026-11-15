//! Ohm's law, dividers, LED resistors, E-series and the resistor colour code.

/// Solve Ohm's law from any two of voltage, current and resistance.
/// Returns `(volts, amps, ohms, watts)`.
pub fn ohms_law(v: Option<f64>, i: Option<f64>, r: Option<f64>) -> Option<(f64, f64, f64, f64)> {
    let (v, i, r) = match (v, i, r) {
        (Some(v), Some(i), None) if i != 0.0 => (v, i, v / i),
        (Some(v), None, Some(r)) if r != 0.0 => (v, v / r, r),
        (None, Some(i), Some(r)) => (i * r, i, r),
        _ => return None,
    };
    (v.is_finite() && i.is_finite() && r.is_finite()).then_some((v, i, r, v * i))
}

/// Unloaded divider: `vout = vin * r2 / (r1 + r2)`. Returns `(vout, amps, watts)`.
pub fn divider(vin: f64, r1: f64, r2: f64) -> Option<(f64, f64, f64)> {
    if r1 < 0.0 || r2 < 0.0 || r1 + r2 <= 0.0 {
        return None;
    }
    let i = vin / (r1 + r2);
    Some((vin * r2 / (r1 + r2), i, vin * i))
}

/// Series resistor for an LED. Returns `(exact ohms, watts in the resistor)`.
pub fn led_resistor(vs: f64, vf: f64, i: f64) -> Option<(f64, f64)> {
    if i <= 0.0 || vs <= vf {
        return None;
    }
    Some(((vs - vf) / i, (vs - vf) * i))
}

const E6: [f64; 6] = [1.0, 1.5, 2.2, 3.3, 4.7, 6.8];
const E12: [f64; 12] = [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
const E24: [f64; 24] = [
    1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6, 6.2, 6.8, 7.5, 8.2, 9.1,
];

/// Mantissas of an E-series (6, 12, 24, 48 or 96).
pub fn e_series(n: u32) -> Option<Vec<f64>> {
    Some(match n {
        6 => E6.to_vec(),
        12 => E12.to_vec(),
        24 => E24.to_vec(),
        // E48 and E96 follow the formula, rounded to three significant digits.
        48 | 96 => (0..n).map(|k| (10f64.powf(k as f64 / n as f64) * 100.0).round() / 100.0).collect(),
        _ => return None,
    })
}

/// `(nearest, next value at or above)` in the series.
pub fn nearest_e(value: f64, series: u32) -> Option<(f64, f64)> {
    if value <= 0.0 || !value.is_finite() {
        return None;
    }
    let m = e_series(series)?;
    let decade = 10f64.powf(value.log10().floor());
    let mut cands: Vec<f64> = Vec::new();
    for d in [decade / 10.0, decade, decade * 10.0] {
        cands.extend(m.iter().map(|x| x * d));
    }
    let nearest = cands.iter().copied().min_by(|a, b| ((a - value).abs() / value).total_cmp(&((b - value).abs() / value)))?;
    let above = cands.iter().copied().filter(|c| *c >= value * (1.0 - 1e-9)).min_by(f64::total_cmp)?;
    Some((clean(nearest), clean(above)))
}

fn clean(v: f64) -> f64 {
    let mag = 10f64.powf(v.abs().log10().floor() - 3.0);
    (v / mag).round() * mag
}

const COLOURS: [&str; 10] = ["black", "brown", "red", "orange", "yellow", "green", "blue", "violet", "grey", "white"];

fn digit(c: &str) -> Option<u32> {
    let c = match c {
        "gray" => "grey",
        "purple" => "violet",
        other => other,
    };
    COLOURS.iter().position(|x| *x == c).map(|p| p as u32)
}

fn multiplier(c: &str) -> Option<f64> {
    match c {
        "gold" => Some(0.1),
        "silver" => Some(0.01),
        other => digit(other).map(|d| 10f64.powi(d as i32)),
    }
}

fn tolerance(c: &str) -> Option<f64> {
    Some(match c {
        "brown" => 1.0,
        "red" => 2.0,
        "green" => 0.5,
        "blue" => 0.25,
        "violet" | "purple" => 0.1,
        "grey" | "gray" => 0.05,
        "gold" => 5.0,
        "silver" => 10.0,
        _ => return None,
    })
}

/// Decode 3, 4 or 5 bands. Returns `(ohms, tolerance percent)`; three bands
/// mean 20%.
pub fn decode_bands(bands: &[&str]) -> Option<(f64, f64)> {
    let b: Vec<String> = bands.iter().map(|s| s.to_lowercase()).collect();
    let b: Vec<&str> = b.iter().map(String::as_str).collect();
    let (digits, mult, tol) = match b.len() {
        3 => (&b[..2], b[2], 20.0),
        4 => (&b[..2], b[2], tolerance(b[3])?),
        5 => (&b[..3], b[3], tolerance(b[4])?),
        _ => return None,
    };
    let mut v = 0u32;
    for d in digits {
        v = v * 10 + digit(d)?;
    }
    if digit(digits[0])? == 0 {
        return None; // a leading black band is not a valid first digit
    }
    Some((v as f64 * multiplier(mult)?, tol))
}

/// Four-band code (two digits, multiplier) for a value from 0.1 Ω to 99 GΩ.
/// `None` when the value needs more than two significant digits.
pub fn encode_bands(ohms: f64) -> Option<[&'static str; 3]> {
    if !(0.1..=99e9).contains(&ohms) {
        return None;
    }
    for (exp, name) in [(-2, "silver"), (-1, "gold")].into_iter().chain((0..=9).map(|e| (e, COLOURS[e as usize]))) {
        let d = ohms / 10f64.powi(exp);
        let r = d.round();
        if (10.0..=99.0).contains(&r) && (d - r).abs() < 1e-6 * r {
            let n = r as usize;
            return Some([COLOURS[n / 10], COLOURS[n % 10], name]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() <= b.abs() * 1e-9
    }

    #[test]
    fn ohm_divider_led() {
        let (v, i, r, p) = ohms_law(Some(5.0), Some(0.02), None).unwrap();
        assert!(near(v, 5.0) && near(i, 0.02) && near(r, 250.0) && near(p, 0.1));
        assert!(near(ohms_law(None, Some(0.5), Some(10.0)).unwrap().0, 5.0));
        assert!(near(ohms_law(Some(12.0), None, Some(1000.0)).unwrap().1, 0.012));
        assert!(ohms_law(Some(1.0), None, None).is_none());
        assert!(ohms_law(Some(1.0), Some(1.0), Some(1.0)).is_none());
        assert!(ohms_law(Some(1.0), Some(0.0), None).is_none());

        let (vo, i, _) = divider(5.0, 10_000.0, 10_000.0).unwrap();
        assert!(near(vo, 2.5) && near(i, 0.00025));
        assert!(divider(5.0, 0.0, 0.0).is_none());

        let (r, p) = led_resistor(5.0, 2.0, 0.02).unwrap();
        assert!(near(r, 150.0) && near(p, 0.06));
        assert!(led_resistor(2.0, 3.0, 0.02).is_none());
    }

    #[test]
    fn e_series_lookup() {
        assert_eq!(nearest_e(150.0, 12), Some((150.0, 150.0)));
        assert_eq!(nearest_e(160.0, 12), Some((150.0, 180.0)));
        assert_eq!(nearest_e(5000.0, 24), Some((5100.0, 5100.0)));
        assert_eq!(nearest_e(9.5, 6), Some((10.0, 10.0)));
        assert_eq!(nearest_e(0.9, 6), Some((1.0, 1.0)));
        assert_eq!(e_series(96).unwrap().len(), 96);
        assert!(nearest_e(-1.0, 12).is_none() && nearest_e(1.0, 7).is_none());
    }

    #[test]
    fn colour_code_roundtrip() {
        assert_eq!(decode_bands(&["yellow", "violet", "red", "gold"]), Some((4700.0, 5.0)));
        assert_eq!(decode_bands(&["Brown", "black", "black", "red", "brown"]), Some((10_000.0, 1.0)));
        assert_eq!(decode_bands(&["red", "red", "gold"]), Some((2.2, 20.0)));
        assert_eq!(decode_bands(&["black", "red", "red"]), None);
        assert_eq!(decode_bands(&["red", "pink", "red"]), None);
        assert_eq!(encode_bands(4700.0), Some(["yellow", "violet", "red"]));
        assert_eq!(encode_bands(2.2), Some(["red", "red", "gold"]));
        assert_eq!(encode_bands(1e6), Some(["brown", "black", "green"]));
        assert_eq!(encode_bands(4750.0), None, "three significant digits need five bands");
    }
}
