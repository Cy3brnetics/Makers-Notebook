//! Component values: "4k7", "220R", "100n", "10uF" → numbers and back.

/// What a part's value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    Resistance,
    Capacitance,
    /// Free text (colour, part number…).
    Text,
}

fn mult(c: char) -> Option<f64> {
    Some(match c {
        'p' => 1e-12,
        'n' => 1e-9,
        'u' | 'µ' | 'μ' => 1e-6,
        'm' => 1e-3,
        'k' | 'K' => 1e3,
        'M' => 1e6,
        'G' => 1e9,
        'R' | 'r' | 'F' | 'f' | 'Ω' => 1.0,
        _ => return None,
    })
}

/// Parse an engineering number: "4k7" = 4700, "220R" = 220, "0.1u" = 1e-7, "100nF" = 1e-7.
pub fn parse_number(s: &str) -> Option<f64> {
    let t: String = s
        .trim()
        .replace("ohms", "")
        .replace("ohm", "")
        .replace(' ', "");
    let t = t.trim_end_matches(['Ω', 'F']).to_string();
    let t = if t.ends_with('F') {
        t.trim_end_matches('F').to_string()
    } else {
        t
    };
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    // A multiplier letter inside or at the end: 4k7, 4.7k, 2R2.
    let chars: Vec<char> = t.chars().collect();
    let pos = chars
        .iter()
        .position(|c| !c.is_ascii_digit() && *c != '.')?;
    let m = mult(chars[pos])?;
    let head: String = chars[..pos].iter().collect();
    let tail: String = chars[pos + 1..].iter().collect();
    if !tail.chars().all(|c| c.is_ascii_digit()) || head.is_empty() {
        return None;
    }
    let v: f64 = if tail.is_empty() {
        head.parse().ok()?
    } else {
        format!("{head}.{tail}").parse().ok()?
    };
    if head.contains('.') && !tail.is_empty() {
        return None;
    }
    Some(v * m)
}

fn eng(v: f64, units: &[(f64, &str)]) -> String {
    for (scale, suffix) in units {
        if v >= *scale * 0.9999 {
            let x = v / scale;
            let s = if x >= 100.0 {
                format!("{x:.0}")
            } else if x >= 10.0 {
                format!("{x:.1}")
            } else {
                format!("{x:.2}")
            };
            let s = if s.contains('.') {
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            } else {
                s
            };
            return format!("{s}{suffix}");
        }
    }
    format!("{v}")
}

pub fn format_ohms(v: f64) -> String {
    eng(v, &[(1e6, "MΩ"), (1e3, "kΩ"), (1.0, "Ω"), (1e-3, "mΩ")])
}

pub fn format_farads(v: f64) -> String {
    eng(
        v,
        &[
            (1.0, "F"),
            (1e-3, "mF"),
            (1e-6, "µF"),
            (1e-9, "nF"),
            (1e-12, "pF"),
        ],
    )
}

/// Check and normalise a value for a part kind.
pub fn normalise(kind: ValueKind, s: &str) -> Result<String, String> {
    match kind {
        ValueKind::Text => Ok(s.trim().to_string()),
        ValueKind::Resistance => {
            let v = parse_number(s)
                .filter(|v| *v > 0.0)
                .ok_or_else(|| format!("\"{s}\" is not a resistance (try 220, 4k7, 10k, 1M)"))?;
            Ok(format_ohms(v))
        }
        ValueKind::Capacitance => {
            let mut v = parse_number(s)
                .filter(|v| *v > 0.0)
                .ok_or_else(|| format!("\"{s}\" is not a capacitance (try 100n, 10u, 22p)"))?;
            // Bare numbers ≥ 1 mean µF ("10" on an electrolytic), smaller ones are farads already.
            if v >= 1.0 && !s.trim().ends_with('F') {
                v *= 1e-6;
            }
            Ok(format_farads(v))
        }
    }
}

/// Four-band resistor colours (two digits, multiplier, gold tolerance).
pub fn resistor_bands(value: &str) -> Vec<&'static str> {
    const C: [&str; 10] = [
        "black", "brown", "red", "orange", "yellow", "green", "blue", "violet", "grey", "white",
    ];
    let Some(mut v) = parse_number(value) else {
        return vec!["tan", "tan", "tan", "gold"];
    };
    if v <= 0.0 {
        return vec!["black", "black", "black", "gold"];
    }
    let mut exp: i32 = 0;
    while v >= 99.5 {
        v /= 10.0;
        exp += 1;
    }
    while v < 9.95 && exp > -2 {
        v *= 10.0;
        exp -= 1;
    }
    let n = v.round() as usize;
    let mult = match exp {
        -2 => "silver",
        -1 => "gold",
        e if (0..=9).contains(&e) => C[e as usize],
        _ => "white",
    };
    vec![C[(n / 10) % 10], C[n % 10], mult, "gold"]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers() {
        assert_eq!(parse_number("4k7"), Some(4700.0));
        assert_eq!(parse_number("220"), Some(220.0));
        assert_eq!(parse_number("220R"), Some(220.0));
        assert_eq!(parse_number("10kΩ"), Some(10000.0));
        assert!((parse_number("100n").unwrap() - 1e-7).abs() < 1e-15);
        assert!((parse_number("0.1uF").unwrap() - 1e-7).abs() < 1e-15);
        assert_eq!(parse_number("lots"), None);
        assert_eq!(normalise(ValueKind::Resistance, "4k7").unwrap(), "4.7kΩ");
        assert_eq!(normalise(ValueKind::Resistance, "220").unwrap(), "220Ω");
        assert_eq!(normalise(ValueKind::Capacitance, "100n").unwrap(), "100nF");
        assert_eq!(normalise(ValueKind::Capacitance, "10u").unwrap(), "10µF");
        assert_eq!(normalise(ValueKind::Capacitance, "10").unwrap(), "10µF");
        assert_eq!(resistor_bands("220Ω"), ["red", "red", "brown", "gold"]);
        assert_eq!(resistor_bands("4.7kΩ"), ["yellow", "violet", "red", "gold"]);
        assert_eq!(resistor_bands("10kΩ"), ["brown", "black", "orange", "gold"]);
    }
}
