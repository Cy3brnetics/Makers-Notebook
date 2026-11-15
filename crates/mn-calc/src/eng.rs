//! Engineering notation: `4k7`, `4.7k`, `100n`, `2R2`, `20mA`, `1M`.

/// SI prefix multiplier. `m` is milli and `M` is mega; everything else is
/// case-insensitive (`K` is accepted for kilo).
fn prefix(c: char) -> Option<f64> {
    Some(match c {
        'p' | 'P' => 1e-12,
        'n' | 'N' => 1e-9,
        'u' | 'U' | 'µ' | 'μ' => 1e-6,
        'm' => 1e-3,
        'r' | 'R' => 1.0,
        'k' | 'K' => 1e3,
        'M' => 1e6,
        'g' | 'G' => 1e9,
        _ => return None,
    })
}

/// Parse a value with an optional SI prefix and an optional unit from
/// `units` (matched case-insensitively), e.g. `parse("20mA", &["a"])`.
/// The infix forms `4k7` and `2R2` are accepted.
pub fn parse(s: &str, units: &[&str]) -> Option<f64> {
    let mut t = s.trim().replace(['_', ' '], "");
    if t.is_empty() {
        return None;
    }
    // Longest unit first so "ohms" wins over "ohm".
    let mut us: Vec<&str> = units.to_vec();
    us.sort_by_key(|u| std::cmp::Reverse(u.len()));
    let lower = t.to_lowercase();
    for u in us {
        if !u.is_empty() && lower.ends_with(&u.to_lowercase()) && t.len() > u.len() {
            let cut = t.len() - u.len();
            if t.is_char_boundary(cut) {
                t.truncate(cut);
                break;
            }
        }
    }
    let chars: Vec<char> = t.chars().collect();
    let pos = chars.iter().position(|c| !(c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+'));
    let (num, mult): (String, f64) = match pos {
        None => (t.clone(), 1.0),
        Some(i) => {
            let m = prefix(chars[i])?;
            let head: String = chars[..i].iter().collect();
            let tail: String = chars[i + 1..].iter().collect();
            if tail.is_empty() {
                (head, m)
            } else {
                // Infix form: 4k7 = 4.7k. Only digits may follow, and no second dot.
                if head.contains('.') || !tail.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                (format!("{head}.{tail}"), m)
            }
        }
    };
    if num.is_empty() || num == "-" || num == "+" {
        return None;
    }
    let v: f64 = num.parse().ok()?;
    let out = v * mult;
    out.is_finite().then_some(out)
}

/// Format with an SI prefix and up to four significant digits: `4.7 kΩ`.
pub fn format(v: f64, unit: &str) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v} {unit}").trim_end().to_string();
    }
    const STEPS: [(f64, &str); 8] =
        [(1e9, "G"), (1e6, "M"), (1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "µ"), (1e-9, "n"), (1e-12, "p")];
    let a = v.abs();
    let (scale, p) = STEPS.iter().find(|(s, _)| a >= *s * 0.999_999).copied().unwrap_or((1e-12, "p"));
    format!("{} {p}{unit}", sig(v / scale, 4)).trim_end().to_string()
}

/// Round to `n` significant digits and drop trailing zeros.
pub fn sig(v: f64, n: i32) -> String {
    if v == 0.0 || !v.is_finite() {
        return v.to_string();
    }
    let mag = v.abs().log10().floor() as i32;
    let decimals = (n - 1 - mag).max(0) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= b.abs() * 1e-9 + 1e-18
    }

    #[test]
    fn parses_engineering_forms() {
        let r = ["ohms", "ohm", "Ω", "r"];
        assert!(close(parse("4k7", &r).unwrap(), 4700.0));
        assert!(close(parse("4.7k", &r).unwrap(), 4700.0));
        assert!(close(parse("4.7kΩ", &r).unwrap(), 4700.0));
        assert!(close(parse("2R2", &r).unwrap(), 2.2));
        assert!(close(parse("470", &r).unwrap(), 470.0));
        assert!(close(parse("470R", &r).unwrap(), 470.0));
        assert!(close(parse("1M", &r).unwrap(), 1e6));
        assert!(close(parse("10 kohm", &r).unwrap(), 1e4));
        assert!(close(parse("20mA", &["a"]).unwrap(), 0.02));
        assert!(close(parse("100n", &["f"]).unwrap(), 1e-7));
        assert!(close(parse("0.1uF", &["f"]).unwrap(), 1e-7));
        assert!(close(parse("3.3V", &["v"]).unwrap(), 3.3));
        assert!(parse("3v3", &["v"]).is_none(), "3v3 is not a prefix form");
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["", "k", "4k7k", "4.7k7", "abc", "1x", "--", "4kk"] {
            assert!(parse(bad, &["ohm"]).is_none(), "{bad}");
        }
    }

    #[test]
    fn formats_with_prefixes() {
        assert_eq!(format(4700.0, "Ω"), "4.7 kΩ");
        assert_eq!(format(0.02, "A"), "20 mA");
        assert_eq!(format(150.0, "Ω"), "150 Ω");
        assert_eq!(format(1e-7, "F"), "100 nF");
        assert_eq!(format(3.3, "V"), "3.3 V");
        assert_eq!(format(1_234_567.0, "Hz"), "1.235 MHz");
        assert_eq!(sig(0.045, 3), "0.045");
    }
}
