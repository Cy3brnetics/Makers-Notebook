//! DBC (Vector CAN database) reading and signal decoding: messages (`BO_`),
//! signals (`SG_`, Intel and Motorola byte order, signed, multiplexed) and
//! value tables (`VAL_`).

use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Signal {
    pub name: String,
    pub start: u32,
    pub len: u32,
    pub little_endian: bool,
    pub signed: bool,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    pub unit: String,
    /// `Some(None)` = this is the multiplexor; `Some(Some(n))` = only when the multiplexor is n.
    pub mux: Option<Option<u64>>,
    pub values: HashMap<i64, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Message {
    pub id: u32,
    pub extended: bool,
    pub name: String,
    pub dlc: u8,
    pub signals: Vec<Signal>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Dbc {
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decoded {
    pub name: String,
    pub value: f64,
    pub unit: String,
    /// Text from a value table, when the raw value has one.
    pub label: Option<String>,
}

fn quoted(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start().strip_prefix('"')?;
    let end = s.find('"')?;
    Some((s[..end].to_string(), &s[end + 1..]))
}

pub fn parse(text: &str) -> Result<Dbc, String> {
    let mut d = Dbc::default();
    for (ln, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let err = |m: &str| format!("line {}: {m}", ln + 1);
        if let Some(rest) = line.strip_prefix("BO_ ") {
            // BO_ 291 EngineData: 8 ECU
            let (head, tail) = rest.split_once(':').ok_or_else(|| err("BO_ without ':'"))?;
            let mut h = head.split_whitespace();
            let raw_id: u64 = h.next().and_then(|x| x.parse().ok()).ok_or_else(|| err("bad message id"))?;
            let name = h.next().ok_or_else(|| err("message without a name"))?.to_string();
            let dlc: u8 = tail.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(8);
            let extended = raw_id & 0x8000_0000 != 0;
            d.messages.push(Message { id: (raw_id & 0x1fff_ffff) as u32, extended, name, dlc, signals: Vec::new() });
        } else if let Some(rest) = line.strip_prefix("SG_ ") {
            // SG_ RPM : 24|16@1+ (0.25,0) [0|16383.75] "rpm" Vector__XXX
            let (head, tail) = rest.split_once(':').ok_or_else(|| err("SG_ without ':'"))?;
            let mut h = head.split_whitespace();
            let name = h.next().ok_or_else(|| err("signal without a name"))?.to_string();
            let mux = match h.next() {
                Some("M") => Some(None),
                Some(m) if m.starts_with('m') => Some(Some(m[1..].trim_end_matches('M').parse().map_err(|_| err("bad multiplex value"))?)),
                _ => None,
            };
            let tail = tail.trim();
            let (layout, rest) = tail.split_once(' ').ok_or_else(|| err("bad signal layout"))?;
            let (start, rest2) = layout.split_once('|').ok_or_else(|| err("bad start bit"))?;
            let (len, fmt) = rest2.split_once('@').ok_or_else(|| err("bad length"))?;
            let le = fmt.starts_with('1');
            let signed = fmt.ends_with('-');
            let rest = rest.trim();
            let fo = rest.strip_prefix('(').and_then(|r| r.split_once(')')).ok_or_else(|| err("bad (factor,offset)"))?;
            let (factor, offset) = fo.0.split_once(',').ok_or_else(|| err("bad (factor,offset)"))?;
            let mm = fo.1.trim().strip_prefix('[').and_then(|r| r.split_once(']')).ok_or_else(|| err("bad [min|max]"))?;
            let (min, max) = mm.0.split_once('|').ok_or_else(|| err("bad [min|max]"))?;
            let unit = quoted(mm.1).map(|q| q.0).unwrap_or_default();
            let sig = Signal {
                name,
                start: start.trim().parse().map_err(|_| err("bad start bit"))?,
                len: len.trim().parse().map_err(|_| err("bad length"))?,
                little_endian: le,
                signed,
                factor: factor.trim().parse().map_err(|_| err("bad factor"))?,
                offset: offset.trim().parse().map_err(|_| err("bad offset"))?,
                min: min.trim().parse().unwrap_or(0.0),
                max: max.trim().parse().unwrap_or(0.0),
                unit,
                mux,
                values: HashMap::new(),
            };
            if sig.len == 0 || sig.len > 64 || sig.start > 511 {
                return Err(err("signal length must be 1–64 and the start bit < 512"));
            }
            d.messages.last_mut().ok_or_else(|| err("SG_ before any BO_"))?.signals.push(sig);
        } else if let Some(rest) = line.strip_prefix("VAL_ ") {
            // VAL_ 291 Gear 0 "P" 1 "R" ;
            let mut it = rest.splitn(3, ' ');
            let id: u64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(u64::MAX);
            let sig = it.next().unwrap_or("").to_string();
            let mut body = it.next().unwrap_or("").trim().trim_end_matches(';');
            let mut table = HashMap::new();
            loop {
                let b = body.trim_start();
                let Some((num, after)) = b.split_once(' ') else { break };
                let Ok(n) = num.parse::<i64>() else { break };
                let Some((txt, after)) = quoted(after) else { break };
                table.insert(n, txt);
                body = after;
            }
            if let Some(s) = d.messages.iter_mut().find(|m| m.id as u64 == id & 0x1fff_ffff).and_then(|m| m.signals.iter_mut().find(|s| s.name == sig)) {
                s.values = table;
            }
        }
    }
    Ok(d)
}

/// Raw bits of a signal from up to 8 data bytes (classic CAN; longer frames use the first 64 bytes).
pub fn raw(s: &Signal, data: &[u8]) -> Option<u64> {
    let bits = data.len() as u32 * 8;
    let mut v: u64 = 0;
    if s.little_endian {
        if s.start + s.len > bits {
            return None;
        }
        for i in 0..s.len {
            let p = s.start + i;
            v |= ((data[(p / 8) as usize] >> (p % 8) & 1) as u64) << i;
        }
    } else {
        // Motorola: start is the MSB, numbered 7..0, 15..8 … ("sawtooth").
        let mut p = s.start as i64;
        for _ in 0..s.len {
            if p < 0 || p as u32 >= bits {
                return None;
            }
            v = v << 1 | (data[(p / 8) as usize] >> (p % 8) & 1) as u64;
            p = if p % 8 == 0 { p + 15 } else { p - 1 };
        }
    }
    Some(v)
}

pub fn value(s: &Signal, data: &[u8]) -> Option<(f64, i64)> {
    let r = raw(s, data)?;
    let n = if s.signed && s.len < 64 && r >> (s.len - 1) & 1 == 1 { (r | (!0u64 << s.len)) as i64 } else { r as i64 };
    Some((n as f64 * s.factor + s.offset, n))
}

impl Dbc {
    pub fn message(&self, id: u32, extended: bool) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id && m.extended == extended)
    }

    /// All signals of a frame, honouring multiplexing.
    pub fn decode(&self, id: u32, extended: bool, data: &[u8]) -> Option<(String, Vec<Decoded>)> {
        let m = self.message(id, extended)?;
        let mux = m.signals.iter().find(|s| s.mux == Some(None)).and_then(|s| value(s, data)).map(|v| v.1 as u64);
        let out = m
            .signals
            .iter()
            .filter(|s| match s.mux {
                Some(Some(n)) => mux == Some(n),
                _ => true,
            })
            .filter_map(|s| value(s, data).map(|(v, n)| Decoded { name: s.name.clone(), value: v, unit: s.unit.clone(), label: s.values.get(&n).cloned() }))
            .collect();
        Some((m.name.clone(), out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DBC: &str = r#"VERSION ""

BU_: ECU DASH

BO_ 291 EngineData: 8 ECU
 SG_ RPM : 0|16@1+ (0.25,0) [0|16383.75] "rpm" DASH
 SG_ Coolant : 16|8@1+ (1,-40) [-40|215] "degC" DASH
 SG_ Torque : 24|12@1- (0.5,0) [-1024|1023.5] "Nm" DASH
 SG_ Gear : 36|4@1+ (1,0) [0|15] "" DASH

BO_ 2566852608 MotorStatus: 8 ECU
 SG_ Speed : 7|16@0+ (0.01,0) [0|655.35] "m/s" DASH
 SG_ Temp : 23|8@0- (1,0) [-128|127] "degC" DASH

BO_ 512 Muxed: 8 ECU
 SG_ Page M : 0|8@1+ (1,0) [0|255] "" DASH
 SG_ VoltA m0 : 8|16@1+ (0.001,0) [0|65] "V" DASH
 SG_ TempB m1 : 8|8@1- (1,0) [-128|127] "degC" DASH

CM_ SG_ 291 RPM "Engine speed";
VAL_ 291 Gear 0 "P" 1 "R" 2 "N" 3 "D" ;
"#;

    #[test]
    fn decodes_intel_motorola_signed_mux_and_tables() {
        let d = parse(DBC).unwrap();
        assert_eq!(d.messages.len(), 3);
        // RPM 1726 → raw 6904 = 0x1AF8 LE; coolant 83 → 123; torque −10 Nm → −20 (12-bit) = 0xFEC; gear D.
        let data = [0xf8, 0x1a, 0x7b, 0xec, 0x3f, 0, 0, 0];
        let (name, sigs) = d.decode(291, false, &data).unwrap();
        assert_eq!(name, "EngineData");
        let v: HashMap<_, _> = sigs.iter().map(|s| (s.name.as_str(), (s.value, s.label.clone()))).collect();
        assert_eq!(v["RPM"].0, 1726.0);
        assert_eq!(v["Coolant"].0, 83.0);
        assert_eq!(v["Torque"].0, -10.0);
        assert_eq!(v["Gear"], (3.0, Some("D".to_string())));
        // Extended id 0x18FF1000 (bit 31 set in the file); Motorola 16-bit at byte 0–1, signed byte 2.
        let m = d.message(0x18ff1000, true).unwrap();
        assert_eq!(m.name, "MotorStatus");
        let (_, s) = d.decode(0x18ff1000, true, &[0x04, 0xd2, 0xfb, 0, 0, 0, 0, 0]).unwrap();
        assert!((s[0].value - 12.34).abs() < 1e-9 && s[1].value == -5.0, "{s:?}");
        // Multiplexed: page 0 has VoltA, page 1 has TempB.
        let (_, p0) = d.decode(512, false, &[0, 0x88, 0x13, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(p0.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Page", "VoltA"]);
        assert!((p0[1].value - 5.0).abs() < 1e-9);
        let (_, p1) = d.decode(512, false, &[1, 0xf6, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(p1[1].name, "TempB");
        assert_eq!(p1[1].value, -10.0);
        assert!(parse("SG_ X : 0|8@1+ (1,0) [0|1] \"\" Y").is_err());
    }
}
