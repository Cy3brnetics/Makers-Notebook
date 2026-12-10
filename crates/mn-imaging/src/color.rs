//! Colour science kept small: sRGB <-> CIE Lab, colour names, a
//! deterministic k-means palette, and resistor colour codes.

use serde_json::{json, Value};

pub type Rgb = [u8; 3];

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.strip_prefix('#')?;
    let v = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
    match s.len() {
        6 => Some([v(0)?, v(2)?, v(4)?]),
        3 => {
            let d = |i: usize| u8::from_str_radix(s.get(i..i + 1)?, 16).ok().map(|x| x * 17);
            Some([d(0)?, d(1)?, d(2)?])
        }
        _ => None,
    }
}

fn lin(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn unlin(c: f64) -> u8 {
    let c = if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

/// sRGB (D65) to CIE L*a*b*.
pub fn to_lab(c: Rgb) -> [f64; 3] {
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

pub fn from_lab(l: [f64; 3]) -> Rgb {
    let fy = (l[0] + 16.0) / 116.0;
    let fx = fy + l[1] / 500.0;
    let fz = fy - l[2] / 200.0;
    let g = |t: f64| if t.powi(3) > 0.008856 { t.powi(3) } else { (t - 16.0 / 116.0) / 7.787 };
    let (x, y, z) = (g(fx) * 0.95047, g(fy), g(fz) * 1.08883);
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let gg = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let b = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    [unlin(r), unlin(gg), unlin(b)]
}

/// CIE76 colour difference.
pub fn delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// HSV saturation and value in 0..1, hue in degrees.
pub fn hsv(c: Rgb) -> (f64, f64, f64) {
    let r = c[0] as f64 / 255.0;
    let g = c[1] as f64 / 255.0;
    let b = c[2] as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

/// Plain colour names a person would use.
const NAMES: &[(&str, Rgb)] = &[
    ("black", [0, 0, 0]),
    ("very dark grey", [40, 40, 40]),
    ("dark grey", [85, 85, 85]),
    ("grey", [128, 128, 128]),
    ("light grey", [190, 190, 190]),
    ("off-white", [235, 235, 228]),
    ("white", [255, 255, 255]),
    ("red", [220, 30, 30]),
    ("dark red", [128, 0, 0]),
    ("pink", [255, 170, 190]),
    ("hot pink", [255, 60, 160]),
    ("orange", [255, 140, 0]),
    ("brown", [120, 70, 30]),
    ("tan", [210, 180, 140]),
    ("beige", [225, 205, 165]),
    ("gold", [212, 175, 55]),
    ("yellow", [250, 225, 30]),
    ("olive", [128, 128, 0]),
    ("lime green", [130, 230, 40]),
    ("green", [30, 160, 50]),
    ("dark green", [0, 90, 30]),
    ("pcb green", [20, 110, 60]),
    ("teal", [0, 128, 128]),
    ("cyan", [0, 220, 230]),
    ("sky blue", [120, 190, 240]),
    ("blue", [30, 80, 220]),
    ("navy", [0, 0, 110]),
    ("purple", [120, 40, 160]),
    ("violet", [170, 110, 220]),
    ("magenta", [230, 30, 220]),
    ("copper", [184, 115, 51]),
    ("silver", [192, 192, 200]),
];

/// Nearest plain name (Lab distance).
pub fn name(c: Rgb) -> &'static str {
    let l = to_lab(c);
    NAMES
        .iter()
        .min_by(|a, b| delta_e(l, to_lab(a.1)).total_cmp(&delta_e(l, to_lab(b.1))))
        .map(|n| n.0)
        .unwrap_or("unknown")
}

pub fn describe(c: Rgb) -> Value {
    json!({ "hex": hex(c), "name": name(c) })
}

/// Deterministic k-means in Lab. Returns (colour, share 0..1) sorted by share.
pub fn palette(pixels: &[Rgb], k: usize) -> Vec<(Rgb, f64)> {
    if pixels.is_empty() || k == 0 {
        return Vec::new();
    }
    // Subsample evenly to at most 20k points.
    let step = (pixels.len() / 20_000).max(1);
    let pts: Vec<[f64; 3]> = pixels.iter().step_by(step).map(|&c| to_lab(c)).collect();
    // k-means++-style init with a fixed rule: start at the mean-farthest
    // point, then repeatedly take the point farthest from all centres.
    let mean = mean3(&pts);
    let mut centres: Vec<[f64; 3]> = Vec::with_capacity(k);
    let first = pts.iter().copied().max_by(|a, b| delta_e(*a, mean).total_cmp(&delta_e(*b, mean))).unwrap_or(mean);
    centres.push(first);
    while centres.len() < k {
        let far = pts
            .iter()
            .copied()
            .map(|p| (p, centres.iter().map(|c| delta_e(p, *c)).fold(f64::MAX, f64::min)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match far {
            Some((p, d)) if d > 2.0 => centres.push(p),
            _ => break,
        }
    }
    let mut assign = vec![0usize; pts.len()];
    for _ in 0..25 {
        let mut changed = false;
        for (i, p) in pts.iter().enumerate() {
            let best = nearest(&centres, *p);
            if best != assign[i] {
                assign[i] = best;
                changed = true;
            }
        }
        let mut sums = vec![[0.0f64; 4]; centres.len()];
        for (i, p) in pts.iter().enumerate() {
            let s = &mut sums[assign[i]];
            s[0] += p[0];
            s[1] += p[1];
            s[2] += p[2];
            s[3] += 1.0;
        }
        for (c, s) in centres.iter_mut().zip(&sums) {
            if s[3] > 0.0 {
                *c = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
            }
        }
        if !changed {
            break;
        }
    }
    let mut counts = vec![0usize; centres.len()];
    for a in &assign {
        counts[*a] += 1;
    }
    let total = pts.len() as f64;
    // Merge near-identical centres.
    let mut out: Vec<([f64; 3], usize)> = Vec::new();
    for (c, n) in centres.into_iter().zip(counts) {
        if n == 0 {
            continue;
        }
        if let Some(e) = out.iter_mut().find(|(o, _)| delta_e(*o, c) < 3.0) {
            e.1 += n;
        } else {
            out.push((c, n));
        }
    }
    out.sort_by_key(|o| std::cmp::Reverse(o.1));
    out.into_iter().map(|(c, n)| (from_lab(c), n as f64 / total)).collect()
}

fn nearest(centres: &[[f64; 3]], p: [f64; 3]) -> usize {
    let mut best = 0;
    let mut bd = f64::MAX;
    for (i, c) in centres.iter().enumerate() {
        let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
        if d < bd {
            bd = d;
            best = i;
        }
    }
    best
}

fn mean3(p: &[[f64; 3]]) -> [f64; 3] {
    let n = p.len().max(1) as f64;
    let mut s = [0.0; 3];
    for q in p {
        s[0] += q[0];
        s[1] += q[1];
        s[2] += q[2];
    }
    [s[0] / n, s[1] / n, s[2] / n]
}

// ---- resistor colour code --------------------------------------------------

/// (name, digit, multiplier exponent, tolerance %, typical photo colour).
pub type Band = (&'static str, Option<u8>, i32, Option<f64>, Rgb);

pub const RESISTOR: &[Band] = &[
    ("black", Some(0), 0, None, [20, 20, 20]),
    ("brown", Some(1), 1, Some(1.0), [110, 60, 25]),
    ("red", Some(2), 2, Some(2.0), [200, 25, 25]),
    ("orange", Some(3), 3, Some(0.05), [240, 120, 20]),
    ("yellow", Some(4), 4, Some(0.02), [240, 210, 20]),
    ("green", Some(5), 5, Some(0.5), [20, 140, 50]),
    ("blue", Some(6), 6, Some(0.25), [30, 70, 200]),
    ("violet", Some(7), 7, Some(0.1), [130, 50, 170]),
    ("grey", Some(8), 8, Some(0.01), [128, 128, 128]),
    ("white", Some(9), 9, None, [245, 245, 245]),
    ("gold", None, -1, Some(5.0), [190, 150, 50]),
    ("silver", None, -2, Some(10.0), [180, 180, 185]),
];

pub fn resistor_band(name: &str) -> Option<&'static Band> {
    let n = name.trim().to_ascii_lowercase();
    let n = match n.as_str() {
        "gray" => "grey",
        "purple" => "violet",
        other => other,
    };
    RESISTOR.iter().find(|r| r.0 == n)
}

/// Nearest resistor band colour to a sampled colour.
pub fn nearest_band(c: Rgb) -> &'static str {
    let l = to_lab(c);
    RESISTOR
        .iter()
        .min_by(|a, b| delta_e(l, to_lab(a.4)).total_cmp(&delta_e(l, to_lab(b.4))))
        .map(|r| r.0)
        .unwrap_or("black")
}

/// Decode 3-, 4-, 5- or 6-band resistor colours (first band first).
pub fn decode_resistor(bands: &[&str]) -> Result<Value, String> {
    if !(3..=6).contains(&bands.len()) {
        return Err("give 3 to 6 bands".into());
    }
    let b: Vec<_> = bands
        .iter()
        .map(|n| resistor_band(n).ok_or_else(|| format!("unknown band colour {n:?}")))
        .collect::<Result<_, _>>()?;
    let ndig = if bands.len() >= 5 { 3 } else { 2 };
    let mut value: u64 = 0;
    for band in &b[..ndig] {
        let d = band.1.ok_or_else(|| format!("{} cannot be a digit band", band.0))?;
        value = value * 10 + d as u64;
    }
    let mult = b[ndig].2;
    let ohms = value as f64 * 10f64.powi(mult);
    let tolerance = if bands.len() > ndig + 1 {
        Some(b[ndig + 1].3.ok_or_else(|| format!("{} is not a tolerance colour", b[ndig + 1].0))?)
    } else {
        Some(20.0)
    };
    let tempco = if bands.len() == 6 {
        Some(match b[5].0 {
            "black" => 250,
            "brown" => 100,
            "red" => 50,
            "orange" => 15,
            "yellow" => 25,
            "green" => 20,
            "blue" => 10,
            "violet" => 5,
            "grey" => 1,
            other => return Err(format!("{other} is not a temperature-coefficient colour")),
        })
    } else {
        None
    };
    Ok(json!({
        "bands": b.iter().map(|x| x.0).collect::<Vec<_>>(),
        "ohms": ohms,
        "display": format_ohms(ohms),
        "tolerance_percent": tolerance,
        "tempco_ppm_per_k": tempco,
    }))
}

pub fn format_ohms(o: f64) -> String {
    let (v, unit) = if o >= 1e9 {
        (o / 1e9, "G")
    } else if o >= 1e6 {
        (o / 1e6, "M")
    } else if o >= 1e3 {
        (o / 1e3, "k")
    } else {
        (o, "")
    };
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s} {unit}Ω").replace("  ", " ")
}
