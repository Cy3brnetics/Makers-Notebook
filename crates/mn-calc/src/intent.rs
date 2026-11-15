//! The T0 gate: answer a chat message with hard logic when, and only when,
//! the whole message is one of a few unambiguous calculator questions.
//!
//! Every pattern is anchored at both ends. Anything with extra words ("why is
//! 0x1F to decimal 31?") falls through to the model.

use crate::{electronics as el, eng, radix, units};
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// Which rule matched, e.g. `radix`.
    pub rule: &'static str,
    /// Markdown.
    pub text: String,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static pattern"))
}

const OHM_UNITS: [&str; 5] = ["ohms", "ohm", "Ω", "Ω", "r"];

/// `key=value` pairs, in any order, e.g. `v=5 i=20mA`.
fn pairs(s: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for tok in s.split([' ', ',']).filter(|t| !t.is_empty()) {
        let (k, v) = tok.split_once('=')?;
        if k.is_empty() || v.is_empty() || out.iter().any(|(e, _): &(String, String)| e == k) {
            return None;
        }
        out.push((k.to_string(), v.to_string()));
    }
    (!out.is_empty()).then_some(out)
}

fn get<'a>(p: &'a [(String, String)], keys: &[&str]) -> Option<&'a str> {
    p.iter().find(|(k, _)| keys.contains(&k.as_str())).map(|(_, v)| v.as_str())
}

/// Every key must be one of `allowed`, otherwise the message is not ours.
fn only(p: &[(String, String)], allowed: &[&str]) -> bool {
    p.iter().all(|(k, _)| allowed.contains(&k.as_str()))
}

/// Answer `message` deterministically, or `None` to let the model have it.
pub fn answer(message: &str) -> Option<Answer> {
    if message.len() > 160 || message.contains('\n') {
        return None;
    }
    let lower = message.trim().trim_end_matches(['?', '.', '!']).trim().to_lowercase();
    let q = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    radix_q(&q)
        .or_else(|| units_q(&q))
        .or_else(|| ohm_q(&q))
        .or_else(|| divider_q(&q))
        .or_else(|| led_q(&q))
        .or_else(|| eseries_q(&q))
        .or_else(|| bands_q(&q))
        .or_else(|| code_q(&q))
}

fn radix_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^(?:convert |what is )?(0x[0-9a-f_]+|0b[01_]+|0o[0-7_]+|[0-9][0-9_]*) (?:to|in|as) (hex|hexadecimal|dec|decimal|bin|binary|oct|octal)$").captures(q)?;
    let v = radix::parse_int(&c[1])?;
    let base = radix::Base::parse(&c[2])?;
    Some(Answer { rule: "radix", text: format!("**{}**\n\n{}", radix::format_int(v, base), radix::all_bases(v)) })
}

fn units_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let unit = r#"mm|cm|m|in|inch|inches|"|mils?|thou|ft|foot|feet|°c|°f|degc|degf|celsius|fahrenheit|kelvin|c|f|k"#;
    let c = re(&R, &format!(r"^(?:convert |what is )?(-?[0-9]+(?:\.[0-9]+)?) ?({unit}) (?:to|in|as) ({unit})$")).captures(q)?;
    let v: f64 = c[1].parse().ok()?;
    let (from, to) = (units::Unit::parse(&c[2])?, units::Unit::parse(&c[3])?);
    if from == to {
        return None;
    }
    let out = units::convert(v, from, to)?;
    Some(Answer { rule: "units", text: format!("**{} {}** ({} {})", eng::sig(out, 6), to.symbol(), &c[1], from.symbol()) })
}

fn ohm_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^ohm'?s law:? (.+)$").captures(q)?;
    let p = pairs(&c[1])?;
    if !only(&p, &["v", "u", "i", "r"]) {
        return None;
    }
    let v = match get(&p, &["v", "u"]) {
        Some(s) => Some(eng::parse(s, &["v"])?),
        None => None,
    };
    let i = match get(&p, &["i"]) {
        Some(s) => Some(eng::parse(s, &["a"])?),
        None => None,
    };
    let r = match get(&p, &["r"]) {
        Some(s) => Some(eng::parse(s, &OHM_UNITS)?),
        None => None,
    };
    let (v, i, r, w) = el::ohms_law(v, i, r)?;
    Some(Answer {
        rule: "ohms-law",
        text: format!("V = **{}**, I = **{}**, R = **{}**, P = **{}**", eng::format(v, "V"), eng::format(i, "A"), eng::format(r, "Ω"), eng::format(w, "W")),
    })
}

fn divider_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^voltage divider:? (.+)$").captures(q)?;
    let p = pairs(&c[1])?;
    if !only(&p, &["vin", "v", "r1", "r2"]) {
        return None;
    }
    let vin = eng::parse(get(&p, &["vin", "v"])?, &["v"])?;
    let r1 = eng::parse(get(&p, &["r1"])?, &OHM_UNITS)?;
    let r2 = eng::parse(get(&p, &["r2"])?, &OHM_UNITS)?;
    let (vout, i, w) = el::divider(vin, r1, r2)?;
    Some(Answer {
        rule: "voltage-divider",
        text: format!(
            "Vout = **{}** (unloaded)\n\nVin {} · R1 {} · R2 {} · divider current {} · {} dissipated",
            eng::format(vout, "V"),
            eng::format(vin, "V"),
            eng::format(r1, "Ω"),
            eng::format(r2, "Ω"),
            eng::format(i, "A"),
            eng::format(w, "W")
        ),
    })
}

fn led_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^led resistor:? (.+)$").captures(q)?;
    let p = pairs(&c[1])?;
    if !only(&p, &["vs", "v", "vf", "if", "i"]) {
        return None;
    }
    let vs = eng::parse(get(&p, &["vs", "v"])?, &["v"])?;
    let vf = eng::parse(get(&p, &["vf"])?, &["v"])?;
    let i = eng::parse(get(&p, &["if", "i"])?, &["a"])?;
    let (r, w) = el::led_resistor(vs, vf, i)?;
    let (_, up) = el::nearest_e(r, 12)?;
    Some(Answer {
        rule: "led-resistor",
        text: format!(
            "R = **{}** exact; use **{}** (next E12 value up, {} through the LED)\n\nResistor dissipates {} at the exact value.",
            eng::format(r, "Ω"),
            eng::format(up, "Ω"),
            eng::format((vs - vf) / up, "A"),
            eng::format(w, "W")
        ),
    })
}

fn eseries_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^nearest e(6|12|24|48|96)(?: value| resistor)? (?:to|for) (\S+(?: ?(?:ohms?|Ω))?)$").captures(q)?;
    let series: u32 = c[1].parse().ok()?;
    let v = eng::parse(&c[2], &OHM_UNITS)?;
    let (near, up) = el::nearest_e(v, series)?;
    Some(Answer {
        rule: "e-series",
        text: format!("Nearest E{series} value: **{}** (next at or above: {})", eng::format(near, "Ω"), eng::format(up, "Ω")),
    })
}

/// `resistor yellow violet red gold`
fn bands_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^resistor(?: colou?r code)?:? ((?:[a-z]+ ){2,4}[a-z]+)$").captures(q)?;
    let bands: Vec<&str> = c[1].split(' ').collect();
    let (ohms, tol) = el::decode_bands(&bands)?;
    Some(Answer { rule: "resistor-bands", text: format!("**{}** ±{}%", eng::format(ohms, "Ω"), eng::sig(tol, 3)) })
}

/// `resistor colour code 4k7`
fn code_q(q: &str) -> Option<Answer> {
    static R: OnceLock<Regex> = OnceLock::new();
    let c = re(&R, r"^resistor colou?r code:? (?:for |of )?(\S+(?: ?(?:ohms?|Ω))?)$").captures(q)?;
    let v = eng::parse(&c[1], &OHM_UNITS)?;
    let [a, b, m] = el::encode_bands(v)?;
    Some(Answer { rule: "resistor-code", text: format!("{}: **{a}, {b}, {m}** (then the tolerance band: gold = 5%, brown = 1%)", eng::format(v, "Ω")) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(q: &str) -> String {
        answer(q).unwrap_or_else(|| panic!("no answer for {q:?}")).text
    }

    #[test]
    fn matches_clear_questions() {
        assert!(a("0x1F to decimal").starts_with("**31**"));
        assert!(a("Convert 255 to binary?").starts_with("**0b11111111**"));
        assert!(a("255 in hex").starts_with("**0xFF**"));
        assert!(a("1 inch to mm").starts_with("**25.4 mm**"));
        assert!(a("100 mil in mm").starts_with("**2.54 mm**"));
        assert!(a("100 c to f").starts_with("**212 °F**"));
        assert!(a("ohms law v=5 i=20mA").contains("R = **250 Ω**"));
        assert!(a("Ohm's law: i=0.5a r=10").contains("V = **5 V**"));
        assert!(a("voltage divider vin=5 r1=10k r2=10k").starts_with("Vout = **2.5 V**"));
        assert!(a("led resistor vs=5 vf=2 if=20ma").contains("R = **150 Ω** exact; use **150 Ω**"));
        assert!(a("led resistor vs=5 vf=1.8 i=15mA").contains("use **220 Ω**"));
        assert!(a("nearest E24 to 5k").contains("**5.1 kΩ**"));
        assert!(a("resistor yellow violet red gold").starts_with("**4.7 kΩ** ±5%"));
        assert!(a("resistor colour code 4k7").contains("**yellow, violet, red**"));
        assert!(a("resistor color code for 220 ohm").contains("**red, red, brown**"));
        assert_eq!(answer("0x1F to decimal").unwrap().rule, "radix");
    }

    #[test]
    fn leaves_everything_else_to_the_model() {
        for q in [
            "",
            "hello",
            "why is 0x1F to decimal 31?",
            "convert this file to hex",
            "0x1G to decimal",
            "255 to base 7",
            "5 mm to celsius",
            "5 mm to mm",
            "what is the best resistor for an led",
            "led resistor",
            "led resistor vs=2 vf=3 if=20ma",
            "led resistor vs=5 vf=2 if=20ma colour=red",
            "ohms law v=5",
            "ohms law v=5 i=1 r=5",
            "ohms law v=5 x=3",
            "voltage divider r1=10k r2=10k",
            "resistor red pink red",
            "resistor colour code 4750",
            "resistor colour code banana",
            "nearest e7 to 100",
            "explain ohms law v=5 i=2",
            "1 inch to mm\nand also refactor main.cpp",
            "format this file",
        ] {
            assert_eq!(answer(q), None, "{q:?} must not be answered locally");
        }
        assert_eq!(answer(&"9".repeat(200)), None);
    }
}
