//! Small shared helpers.

/// FNV-1a 64: stable across Rust releases (unlike `DefaultHasher`), so
/// journal keys in a saved checkpoint stay valid.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn fnv_str(s: &str) -> u64 {
    fnv(s.as_bytes())
}

/// At most `n` characters, with an ellipsis when cut.
pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n).collect();
        out.push('…');
        out
    }
}

/// Lower-case, collapse whitespace, drop trailing punctuation.
pub fn norm_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().trim_end_matches(['.', '!', ';']).to_string()
}

fn prep_expr(e: &str) -> String {
    e.replace('×', "*").replace('÷', "/").replace('Ω', "ohm").replace("**", "^").trim().trim_end_matches('=').trim().to_string()
}

/// Evaluate with `mn_tune`'s calculator (SI prefixes, V/A/ohm/W/F/H/Hz).
pub fn calc(expr: &str) -> Option<String> {
    let e = prep_expr(expr);
    if e.is_empty() {
        return None;
    }
    mn_tune::router::calc::eval(&e)
}

/// Leading number of a calculator result ("0.015 A (15 mA)" → 0.015).
pub fn leading_number(s: &str) -> Option<f64> {
    let tok: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')).collect();
    tok.parse().ok()
}

pub fn calc_value(expr: &str) -> Option<f64> {
    calc(expr).and_then(|r| leading_number(&r))
}

/// SI prefix multiplier for a unit string such as "mA", "kohm", "uF".
pub fn prefix_scale(unit: &str) -> f64 {
    let u = unit.trim();
    if u.chars().count() < 2 || u.eq_ignore_ascii_case("ohm") {
        return 1.0;
    }
    match u.chars().next() {
        Some('m') => 1e-3,
        Some('u') | Some('µ') => 1e-6,
        Some('n') => 1e-9,
        Some('p') => 1e-12,
        Some('k') | Some('K') => 1e3,
        Some('M') => 1e6,
        _ => 1.0,
    }
}

pub fn close(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs()).max(1e-12);
    (a - b).abs() / scale <= 0.01
}

/// `file:line: ` prefix of a diagnostic.
pub fn loc(d: &mn_tune::retry::Diag) -> String {
    match (&d.file, d.line) {
        (Some(f), Some(l)) => format!("{f}:{l}: "),
        (Some(f), None) => format!("{f}: "),
        _ => String::new(),
    }
}
