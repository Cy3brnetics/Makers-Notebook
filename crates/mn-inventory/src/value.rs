//! Parametric values: `4k7`, `4.7kΩ`, `100n`, `0.1uF`, `2R2`, `10 µH`, `16V`,
//! and fastener designations such as `M3x8`.

use mn_calc::eng;
use serde::{Deserialize, Serialize};

/// Units the stockroom understands, by their canonical symbol.
pub const UNITS: &[(&str, &[&str])] = &[
    ("Ω", &["ohms", "ohm", "Ω", "Ω"]),
    ("F", &["f"]),
    ("H", &["h"]),
    ("V", &["v"]),
    ("A", &["a"]),
    ("W", &["w"]),
    ("Hz", &["hz"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub value: f64,
    /// Canonical unit, `None` when the text carried no unit (`100n`).
    #[serde(default)]
    pub unit: Option<&'static str>,
}

/// Parse a value with an optional unit. The `R` infix (`2R2`, `470R`) means ohms.
pub fn parse(s: &str) -> Option<Quantity> {
    let t = s.trim().replace(['_', ' '], "");
    if t.is_empty() {
        return None;
    }
    let lower = t.to_lowercase();
    // Longest alias first across all units ("ohms" before "h").
    let mut aliases: Vec<(&'static str, &str)> = UNITS.iter().flat_map(|(u, a)| a.iter().map(move |x| (*u, *x))).collect();
    aliases.sort_by_key(|(_, a)| std::cmp::Reverse(a.chars().count()));
    for (unit, alias) in aliases {
        let n = t.chars().count();
        let k = alias.chars().count();
        if lower.ends_with(&alias.to_lowercase()) && n > k {
            // Strip by characters: Ω (U+2126) and Ω (U+03A9) differ in byte length.
            let head: String = t.chars().take(n - k).collect();
            if let Some(v) = eng::parse(&head, &[]) {
                return Some(Quantity { value: v, unit: Some(unit) });
            }
        }
    }
    let has_r = t.chars().any(|c| c == 'R' || c == 'r');
    let v = eng::parse(&t, &[])?;
    Some(Quantity { value: v, unit: if has_r { Some("Ω") } else { None } })
}

/// The unit a bare value means for a part category.
pub fn default_unit(category: &str) -> Option<&'static str> {
    let c = category.to_lowercase();
    if c.contains("resistor") || c.contains("potentiometer") {
        Some("Ω")
    } else if c.contains("capacitor") {
        Some("F")
    } else if c.contains("inductor") || c.contains("ferrite") {
        Some("H")
    } else if c.contains("crystal") || c.contains("oscillator") {
        Some("Hz")
    } else {
        None
    }
}

/// Parse a value and fill in the category's unit when the text had none.
pub fn parse_for(category: &str, s: &str) -> Option<Quantity> {
    let q = parse(s)?;
    Some(Quantity { unit: q.unit.or_else(|| default_unit(category)), ..q })
}

/// Values match when they agree to 0.5% (E96 steps are about 2.4% apart).
pub fn same_value(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let m = a.abs().max(b.abs());
    m > 0.0 && (a - b).abs() / m <= 0.005
}

pub fn format(q: &Quantity) -> String {
    eng::format(q.value, q.unit.unwrap_or(""))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fastener {
    /// `M3`, `#4-40`, `1/4-20`.
    pub thread: String,
    pub length_mm: Option<f64>,
}

/// `M3x8`, `M2.5 x 6`, `M3`, `#4-40 x 1/4"`.
pub fn parse_fastener(s: &str) -> Option<Fastener> {
    let t = s.trim().replace(['×', '*'], "x");
    let re = regex::Regex::new(r#"(?i)^(m\d+(?:\.\d+)?|#\d+-\d+|\d+/\d+-\d+)\s*(?:x\s*(\d+(?:\.\d+)?)\s*(mm)?|x\s*(\d+)/(\d+)\s*"?|x\s*(\d+(?:\.\d+)?)\s*(?:in|")\s*)?$"#).ok()?;
    let c = re.captures(&t)?;
    let thread = {
        let th = c[1].to_string();
        if th.to_lowercase().starts_with('m') { format!("M{}", &th[1..]) } else { th }
    };
    let length_mm = if let Some(mm) = c.get(2) {
        mm.as_str().parse().ok()
    } else if let (Some(n), Some(d)) = (c.get(4), c.get(5)) {
        let (n, d): (f64, f64) = (n.as_str().parse().ok()?, d.as_str().parse().ok()?);
        (d > 0.0).then(|| n / d * 25.4)
    } else {
        c.get(6).and_then(|i| i.as_str().parse::<f64>().ok()).map(|i| i * 25.4)
    };
    Some(Fastener { thread, length_mm })
}

/// Dielectric quality order for ceramic capacitors (higher is better).
pub fn dielectric_rank(d: &str) -> Option<u8> {
    Some(match d.to_uppercase().as_str() {
        "C0G" | "NP0" | "NPO" => 5,
        "X8R" => 4,
        "X7R" | "X7S" => 3,
        "X6S" | "X5R" => 2,
        "Y5V" | "Z5U" => 1,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> (f64, Option<&'static str>) {
        let q = parse(s).unwrap_or_else(|| panic!("{s}"));
        (q.value, q.unit)
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() <= b.abs() * 1e-9
    }

    #[test]
    fn parses_values_and_units() {
        let (v, u) = q("4k7");
        assert!(near(v, 4700.0) && u.is_none());
        let (v, u) = q("4.7kΩ");
        assert!(near(v, 4700.0) && u == Some("Ω"));
        let (v, u) = q("2R2");
        assert!(near(v, 2.2) && u == Some("Ω"));
        let (v, u) = q("470R");
        assert!(near(v, 470.0) && u == Some("Ω"));
        let (v, u) = q("100n");
        assert!(near(v, 1e-7) && u.is_none());
        let (v, u) = q("0.1uF");
        assert!(near(v, 1e-7) && u == Some("F"));
        let (v, u) = q("10\u{2126}");
        assert!(near(v, 10.0) && u == Some("Ω"));
        let (v, u) = q("10 µH");
        assert!(near(v, 1e-5) && u == Some("H"));
        let (v, u) = q("16V");
        assert!(near(v, 16.0) && u == Some("V"));
        let (v, u) = q("1M");
        assert!(near(v, 1e6) && u.is_none());
        let (v, u) = q("8MHz");
        assert!(near(v, 8e6) && u == Some("Hz"));
        let (v, u) = q("0.25W");
        assert!(near(v, 0.25) && u == Some("W"));
        assert!(parse("abc").is_none() && parse("").is_none() && parse("M3x8").is_none());
        assert_eq!(parse_for("Capacitor", "100n").unwrap().unit, Some("F"));
        assert_eq!(parse_for("Resistor", "4k7").unwrap().unit, Some("Ω"));
        assert!(same_value(4700.0, 4699.0) && !same_value(4700.0, 4750.0));
        assert_eq!(format(&parse_for("Resistor", "4k7").unwrap()), "4.7 kΩ");
    }

    #[test]
    fn parses_fasteners() {
        assert_eq!(parse_fastener("M3x8"), Some(Fastener { thread: "M3".into(), length_mm: Some(8.0) }));
        assert_eq!(parse_fastener("m2.5 x 6 mm"), Some(Fastener { thread: "M2.5".into(), length_mm: Some(6.0) }));
        assert_eq!(parse_fastener("M3"), Some(Fastener { thread: "M3".into(), length_mm: None }));
        let f = parse_fastener("#4-40 x 1/4\"").unwrap();
        assert_eq!(f.thread, "#4-40");
        assert!((f.length_mm.unwrap() - 6.35).abs() < 1e-9);
        assert!(parse_fastener("hello").is_none() && parse_fastener("4k7").is_none());
        assert!(dielectric_rank("np0") > dielectric_rank("X7R") && dielectric_rank("X7R") > dielectric_rank("Y5V"));
    }
}
