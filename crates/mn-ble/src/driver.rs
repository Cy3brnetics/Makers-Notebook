//! Declarative BLE drivers (`.maker-ble-driver.json`, §3.14): how to find a
//! device, which characteristic streams its data, how packets are framed
//! and unscrambled, and how to turn them into readings. Two decoder types:
//!
//! - `lcd7`: the packet is a picture of a 7-segment LCD (cheap multimeters):
//!   digit segment bits, decimal points, and annunciator bits for units,
//!   AC/DC and HOLD/REL/MIN/MAX.
//! - `number`: plain binary fields (`u16le` at an offset, times a scale).
//!
//! Drivers are data, not code: a new device is a JSON file, and a broken one
//! cannot do anything but mis-decode.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("driver: {0}")]
    Invalid(String),
    #[error("driver JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub format: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default, rename = "match")]
    pub matcher: Match,
    /// Characteristic UUID to subscribe to.
    pub notify: String,
    #[serde(default)]
    pub frame: Option<Frame>,
    /// Hex key XOR-ed over each frame (repeats if shorter than the frame).
    #[serde(default)]
    pub xor: Option<String>,
    /// After XOR, `byte` must equal `equals` or the frame is ignored.
    #[serde(default)]
    pub check: Option<Check>,
    pub decoder: Decoder,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Match {
    /// Advertised names (exact, case-insensitive), or prefixes ending in `*`.
    #[serde(default)]
    pub names: Vec<String>,
    /// A primary service UUID the device must offer.
    #[serde(default)]
    pub service: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub length: usize,
    /// Hex bytes every raw frame starts with (used to resynchronise).
    #[serde(default)]
    pub header: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub byte: usize,
    pub equals: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Decoder {
    Lcd7(Lcd7),
    Number { fields: Vec<NumberField> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Digit {
    /// (first bit, count) runs concatenated into the 7-bit segment key. Bit 0 is the MSB of byte 0.
    pub bits: Vec<(usize, usize)>,
    #[serde(default)]
    pub prefix_bit: Option<usize>,
    /// Character drawn before the digit when `prefix_bit` is set (`-` or `.`).
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lcd7 {
    pub digits: Vec<Digit>,
    pub segments: BTreeMap<String, String>,
    /// (bit, text) in display order: prefixes (m, k, µ) before base units.
    pub units: Vec<(usize, String)>,
    #[serde(default)]
    pub ac_bit: Option<usize>,
    #[serde(default)]
    pub dc_bit: Option<usize>,
    #[serde(default)]
    pub overload_char: Option<String>,
    #[serde(default)]
    pub flags: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NumberField {
    pub name: String,
    pub offset: usize,
    /// u8 | i8 | u16le | i16le | u16be | i16be | u32le | i32le | f32le
    pub format: String,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub unit: String,
}

fn one() -> f64 {
    1.0
}

/// One decoded measurement.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reading {
    pub name: String,
    /// What the display shows, e.g. `122.6` or `0L`.
    pub text: String,
    /// The shown number (None for overload or non-numeric screens such as `Auto`).
    pub value: Option<f64>,
    /// Unit as shown (`mV`, `kΩ`, `°C`).
    pub unit: String,
    /// Unit without its prefix (`V`, `Ω`) and the value scaled into it.
    pub base_unit: String,
    pub base_value: Option<f64>,
    /// `AC`, `DC` or empty.
    pub acdc: String,
    /// VAC, VDC, ADC, OHM, CONT, DIODE, CAP, Hz, %, °C, … or `?`.
    pub function: String,
    pub overload: bool,
    /// Set annunciators: hold, rel, min, max, auto, low_battery, diode, continuity.
    pub flags: Vec<String>,
}

pub fn hex(s: &str) -> Result<Vec<u8>, DriverError> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !t.len().is_multiple_of(2) {
        return Err(DriverError::Invalid(format!("'{s}' is not hex")));
    }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).map_err(|_| DriverError::Invalid(format!("'{s}' is not hex")))).collect()
}

impl Driver {
    pub fn parse(json: &str) -> Result<Driver, DriverError> {
        let d: Driver = serde_json::from_str(json)?;
        d.validate()?;
        Ok(d)
    }

    pub fn validate(&self) -> Result<(), DriverError> {
        let bad = |m: String| Err(DriverError::Invalid(m));
        if self.format != 1 {
            return bad(format!("unsupported driver format {}", self.format));
        }
        if self.id.is_empty() || !self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return bad("id must be letters, digits, - and _".into());
        }
        if let Some(x) = &self.xor {
            if hex(x)?.is_empty() {
                return bad("xor key is empty".into());
            }
        }
        if let Some(f) = &self.frame {
            if f.length == 0 || f.length > 512 {
                return bad("frame length must be 1-512".into());
            }
            if let Some(h) = &f.header {
                hex(h)?;
            }
        }
        let max_bit = self.frame.as_ref().map(|f| f.length * 8).unwrap_or(4096);
        match &self.decoder {
            Decoder::Lcd7(l) => {
                if l.digits.is_empty() {
                    return bad("lcd7 needs digits".into());
                }
                for d in &l.digits {
                    if d.bits.iter().map(|(_, n)| n).sum::<usize>() != 7 {
                        return bad("each digit needs exactly 7 segment bits".into());
                    }
                    if d.bits.iter().any(|(s, n)| s + n > max_bit) {
                        return bad("a digit bit is past the end of the frame".into());
                    }
                }
                if l.segments.keys().any(|k| k.len() != 7 || !k.chars().all(|c| c == '0' || c == '1')) {
                    return bad("segment keys are 7 characters of 0 and 1".into());
                }
                let bits = l.units.iter().map(|(b, _)| *b).chain(l.flags.values().copied()).chain(l.ac_bit).chain(l.dc_bit);
                if bits.into_iter().any(|b| b >= max_bit) {
                    return bad("an annunciator bit is past the end of the frame".into());
                }
            }
            Decoder::Number { fields } => {
                for f in fields {
                    if width(&f.format).is_none() {
                        return bad(format!("unknown number format '{}'", f.format));
                    }
                }
            }
        }
        Ok(())
    }

    /// Does an advertised device look like this driver's device?
    pub fn matches(&self, name: Option<&str>, services: &[String]) -> bool {
        let n = name.unwrap_or("").to_lowercase();
        let name_ok = self.matcher.names.is_empty()
            || self.matcher.names.iter().any(|p| {
                let p = p.to_lowercase();
                match p.strip_suffix('*') {
                    Some(pre) => n.starts_with(pre),
                    None => n == p,
                }
            });
        let svc_ok = match &self.matcher.service {
            Some(s) => services.is_empty() || services.iter().any(|x| x.eq_ignore_ascii_case(s)),
            None => true,
        };
        name_ok && svc_ok && (!self.matcher.names.is_empty() || self.matcher.service.is_some())
    }

    /// XOR and check one complete frame. None when the frame is not for this driver.
    pub fn unscramble(&self, raw: &[u8]) -> Option<Vec<u8>> {
        if let Some(f) = &self.frame {
            if raw.len() != f.length {
                return None;
            }
            if let Some(h) = &f.header {
                if !raw.starts_with(&hex(h).ok()?) {
                    return None;
                }
            }
        }
        let mut b = raw.to_vec();
        if let Some(k) = &self.xor {
            let key = hex(k).ok()?;
            for (i, x) in b.iter_mut().enumerate() {
                *x ^= key[i % key.len()];
            }
        }
        if let Some(c) = &self.check {
            if b.get(c.byte) != Some(&c.equals) {
                return None;
            }
        }
        Some(b)
    }

    /// Decode one complete frame into readings (empty when it is not valid).
    pub fn decode(&self, raw: &[u8]) -> Vec<Reading> {
        let Some(b) = self.unscramble(raw) else { return vec![] };
        match &self.decoder {
            Decoder::Lcd7(l) => vec![lcd7(l, &b)],
            Decoder::Number { fields } => fields.iter().filter_map(|f| number(f, &b)).collect(),
        }
    }
}

fn bit(b: &[u8], i: usize) -> bool {
    b.get(i / 8).is_some_and(|x| x & (0x80 >> (i % 8)) != 0)
}

fn lcd7(l: &Lcd7, b: &[u8]) -> Reading {
    let mut text = String::new();
    for d in &l.digits {
        let key: String = d.bits.iter().flat_map(|(s, n)| (*s..s + n).map(|i| if bit(b, i) { '1' } else { '0' })).collect();
        if d.prefix_bit.is_some_and(|p| bit(b, p)) {
            text.push_str(d.prefix.as_deref().unwrap_or(""));
        }
        text.push_str(l.segments.get(&key).map(String::as_str).unwrap_or("?"));
    }
    let text = text.trim().to_string();
    let unit: String = l.units.iter().filter(|(i, _)| bit(b, *i)).map(|(_, u)| u.as_str()).collect();
    let acdc = if l.ac_bit.is_some_and(|i| bit(b, i)) {
        "AC"
    } else if l.dc_bit.is_some_and(|i| bit(b, i)) {
        "DC"
    } else {
        ""
    };
    let flags: Vec<String> = l.flags.iter().filter(|(_, i)| bit(b, **i)).map(|(k, _)| k.clone()).collect();
    let overload = l.overload_char.as_deref().is_some_and(|c| text.contains(c));
    let value = if overload { None } else { parse_number(&text) };
    let (base_unit, exp) = split_unit(&unit);
    let function = function(&base_unit, acdc, flags.iter().any(|f| f == "diode"), flags.iter().any(|f| f == "continuity"));
    Reading { name: "reading".into(), base_value: value.map(|v| v * 10f64.powi(exp)), text, value, unit, base_unit, acdc: acdc.into(), function, overload, flags }
}

/// `-12.34`, `0.000`, `014.1` → number; anything else → None.
pub fn parse_number(t: &str) -> Option<f64> {
    let s = t.trim();
    let digits = s.trim_start_matches('-');
    if digits.is_empty() || digits.chars().filter(|c| *c == '.').count() > 1 || !digits.chars().all(|c| c.is_ascii_digit() || c == '.') || digits == "." {
        return None;
    }
    s.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Split a shown unit into base unit and power-of-ten exponent.
pub fn split_unit(u: &str) -> (String, i32) {
    if matches!(u, "%" | "°C" | "°F" | "") {
        return (u.into(), 0);
    }
    for (p, e) in [("n", -9), ("µ", -6), ("m", -3), ("k", 3), ("M", 6)] {
        if let Some(rest) = u.strip_prefix(p) {
            if matches!(rest, "V" | "A" | "Ω" | "F" | "Hz") {
                return (rest.into(), e);
            }
        }
    }
    (u.into(), 0)
}

fn function(base: &str, acdc: &str, diode: bool, continuity: bool) -> String {
    if diode {
        return "DIODE".into();
    }
    if continuity {
        return "CONT".into();
    }
    match base {
        "V" | "A" => format!("{base}{acdc}"),
        "Ω" => "OHM".into(),
        "F" => "CAP".into(),
        "" => "?".into(),
        other => other.into(),
    }
}

fn width(f: &str) -> Option<usize> {
    Some(match f {
        "u8" | "i8" => 1,
        "u16le" | "i16le" | "u16be" | "i16be" => 2,
        "u32le" | "i32le" | "f32le" => 4,
        _ => return None,
    })
}

fn number(f: &NumberField, b: &[u8]) -> Option<Reading> {
    let w = width(&f.format)?;
    let s = b.get(f.offset..f.offset + w)?;
    let v = match f.format.as_str() {
        "u8" => s[0] as f64,
        "i8" => s[0] as i8 as f64,
        "u16le" => u16::from_le_bytes([s[0], s[1]]) as f64,
        "i16le" => i16::from_le_bytes([s[0], s[1]]) as f64,
        "u16be" => u16::from_be_bytes([s[0], s[1]]) as f64,
        "i16be" => i16::from_be_bytes([s[0], s[1]]) as f64,
        "u32le" => u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
        "i32le" => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
        _ => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
    } * f.scale;
    let (base_unit, exp) = split_unit(&f.unit);
    Some(Reading {
        name: f.name.clone(),
        text: format!("{v}"),
        value: Some(v),
        base_value: Some(v * 10f64.powi(exp)),
        unit: f.unit.clone(),
        function: function(&base_unit, "", false, false),
        base_unit,
        acdc: String::new(),
        overload: false,
        flags: vec![],
    })
}

/// Splits a notification stream into frames (resynchronising on the header).
#[derive(Debug, Default)]
pub struct Assembler {
    buf: Vec<u8>,
}

impl Assembler {
    pub fn push(&mut self, frame: Option<&Frame>, chunk: &[u8]) -> Vec<Vec<u8>> {
        let Some(f) = frame else { return vec![chunk.to_vec()] };
        let header = f.header.as_deref().and_then(|h| hex(h).ok()).unwrap_or_default();
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            if !header.is_empty() {
                match self.buf.windows(header.len()).position(|w| w == header.as_slice()) {
                    Some(p) => {
                        self.buf.drain(..p);
                    }
                    None => {
                        let keep = header.len().saturating_sub(1).min(self.buf.len());
                        self.buf.drain(..self.buf.len() - keep);
                        break;
                    }
                }
            }
            if self.buf.len() < f.length {
                break;
            }
            out.push(self.buf.drain(..f.length).collect());
        }
        if self.buf.len() > 4096 {
            self.buf.clear();
        }
        out
    }
}

/// Drivers shipped with the app.
pub fn builtin() -> Vec<Driver> {
    [include_str!("../drivers/aneng-an9002.maker-ble-driver.json")].iter().filter_map(|j| Driver::parse(j).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn an() -> Driver {
        builtin().into_iter().find(|d| d.id == "aneng-an9002").expect("built-in driver parses")
    }

    fn r(h: &str) -> Reading {
        an().decode(&hex(h).unwrap()).into_iter().next().expect("a reading")
    }

    /// Packets captured from a real AN9002 (2026-11-13) and what its screen showed.
    #[test]
    fn decodes_real_an9002_packets() {
        type Case<'a> = (&'a str, &'a str, Option<f64>, &'a str, &'a str, &'a str, &'a [&'a str]);
        let cases: &[Case] = &[
            // raw packet, text, value, unit, AC/DC, function, flags
            ("1b847051086ccf766eba3a", "122.6", Some(122.6), "V", "AC", "VAC", &["auto"]),
            ("1b847041e80fc57666fa3a", "-145.6", Some(-145.6), "V", "DC", "VDC", &["auto"]),
            ("1b8470b9592ad97a66ac3a", "0.000", Some(0.0), "kΩ", "", "CONT", &["continuity", "auto"]),
            ("1b8470b1a98b2c7b66a83a", "014.1", Some(14.1), "Ω", "", "OHM", &["auto"]),
            ("1b8470b1494ad85a66aa3b", "0070", Some(70.0), "°F", "", "°F", &[]),
            ("1b8470b1496a3f3b66aa3b", "0021", Some(21.0), "°C", "", "°C", &[]),
            ("1b8470b1493ad97a666a32", "00.00", Some(0.0), "mA", "DC", "ADC", &["auto"]),
            ("1b8470b1492ac97a6e2a3e", "000.0", Some(0.0), "µA", "AC", "AAC", &["auto"]),
            ("1b8470b1592ad97af6aa3a", "0.000", Some(0.0), "nF", "", "CAP", &["auto"]),
            ("1b8470b3592ad97a666a3b", "0.000", Some(0.0), "A", "DC", "ADC", &["rel"]),
            ("1b8470b1592ad97a676a3b", "0.000", Some(0.0), "A", "DC", "ADC", &["max"]),
        ];
        for (raw, text, value, unit, acdc, func, flags) in cases {
            let x = r(raw);
            assert_eq!((x.text.as_str(), x.value, x.unit.as_str(), x.acdc.as_str(), x.function.as_str()), (*text, *value, *unit, *acdc, *func), "{raw}");
            for f in *flags {
                assert!(x.flags.iter().any(|g| g == f), "{raw}: missing flag {f} in {:?}", x.flags);
            }
        }
        // 0.000 kΩ is 0 Ω; 122.6 V stays 122.6 V.
        assert_eq!(r("1b8470b9592ad97a66ac3a").base_unit, "Ω");
        assert_eq!(r("1b847051086ccf766eba3a").base_value, Some(122.6));
    }

    #[test]
    fn every_capture_decodes_to_something_sensible() {
        let d = an();
        let mut seen = std::collections::BTreeSet::new();
        for line in include_str!("../tests/an9002-captures.txt").lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let raw = hex(line).unwrap();
            let out = d.decode(&raw);
            assert_eq!(out.len(), 1, "{line}");
            let x = &out[0];
            assert!(!x.text.contains('?'), "unknown segment pattern in {line}: {x:?}");
            seen.insert(format!("{} {}", x.unit, x.acdc));
        }
        // Every mode exercised during the two capture sessions.
        for want in ["V AC", "V DC", "mV DC", "mV AC", "kΩ ", "MΩ ", "Ω ", "°C ", "°F ", "nF ", "Hz ", "% ", "A DC", "A AC", "mA DC", "mA AC", "µA DC", "µA AC"] {
            assert!(seen.contains(want), "no frame with {want}; saw {seen:?}");
        }
    }

    #[test]
    fn special_screens() {
        let auto = r("1b8470b18ca2177666aa3b");
        assert_eq!((auto.text.as_str(), auto.value, auto.function.as_str()), ("AUTO", None, "?"));
        let ol = r("1b84705142aa237166a83a");
        assert!(ol.overload && ol.value.is_none(), "{ol:?}");
        assert_eq!(ol.unit, "Ω");
        let diode = r("1b84705952aa33f166ba3b");
        assert!(diode.overload);
        assert_eq!(diode.function, "DIODE");
    }

    #[test]
    fn frames_and_validation() {
        let d = an();
        let mut a = Assembler::default();
        let f = d.frame.as_ref();
        let pkt = hex("1b847051086ccf766eba3a").unwrap();
        // Split across notifications, with junk in front.
        assert!(a.push(f, &[0xff, 0x00, pkt[0], pkt[1], pkt[2]]).is_empty());
        let got = a.push(f, &pkt[3..]);
        assert_eq!(got, vec![pkt.clone()]);
        assert!(d.decode(&pkt[..10]).is_empty(), "short frame");
        let mut wrong = pkt.clone();
        wrong[2] ^= 0xff;
        assert!(d.decode(&wrong).is_empty(), "check byte");
        assert!(d.matches(Some("Bluetooth DMM"), &[]));
        assert!(!d.matches(Some("Bose NC 700 HP"), &[]));
        assert_eq!(split_unit("mV"), ("V".into(), -3));
        assert_eq!(split_unit("°C"), ("°C".into(), 0));
        assert_eq!(parse_number("-00.01"), Some(-0.01));
        assert_eq!(parse_number("0L."), None);
        let bad = include_str!("../drivers/aneng-an9002.maker-ble-driver.json").replace("[[24, 3], [36, 4]]", "[[24, 3]]");
        assert!(Driver::parse(&bad).is_err(), "digit with 3 bits");
        let num = Driver::parse(r#"{"format":1,"id":"thermo","name":"T","notify":"x","decoder":{"type":"number","fields":[{"name":"temp","offset":1,"format":"i16le","scale":0.01,"unit":"°C"}]}}"#).unwrap();
        let t = num.decode(&[0, 0x0a, 0x09]);
        assert_eq!((t[0].value, t[0].unit.as_str()), (Some(23.14), "°C"));
    }
}
