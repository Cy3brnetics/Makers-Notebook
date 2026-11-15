//! CHIRP's CSV export format (the de-facto exchange format for channel lists;
//! RepeaterBook exports it too).

use crate::codeplug::{Channel, Codeplug};

pub const HEADER: &str = "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE";

fn split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if q && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => q = !q,
            ',' if !q => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn mhz(s: &str) -> Option<u64> {
    let v: f64 = s.trim().parse().ok()?;
    Some((v * 1e6).round() as u64)
}

pub fn import(text: &str, name: &str) -> Result<Codeplug, String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let head = split(lines.next().ok_or("empty file")?);
    let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n));
    let (loc, nm, fr) = (col("Location").ok_or("no Location column")?, col("Name"), col("Frequency").ok_or("no Frequency column")?);
    let get = |r: &[String], c: Option<usize>| c.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut chans = Vec::new();
    for (k, l) in lines.enumerate() {
        let r = split(l);
        let rx = mhz(&get(&r, Some(fr))).ok_or(format!("row {}: bad frequency", k + 2))?;
        let duplex = get(&r, col("Duplex"));
        let off = mhz(&get(&r, col("Offset"))).unwrap_or(0);
        let tone = get(&r, col("Tone"));
        let rt: Option<f32> = get(&r, col("rToneFreq")).parse().ok();
        let ct: Option<f32> = get(&r, col("cToneFreq")).parse().ok();
        let (tx_tone, rx_tone, dcs) = match tone.as_str() {
            "Tone" => (rt, None, None),
            "TSQL" => (ct.or(rt), ct.or(rt), None),
            "DTCS" => (None, None, get(&r, col("DtcsCode")).parse().ok()),
            _ => (None, None, None),
        };
        chans.push(Channel {
            number: get(&r, Some(loc)).parse().map_err(|_| format!("row {}: bad Location", k + 2))?,
            name: get(&r, nm),
            rx_hz: rx,
            duplex: if duplex == "split" || duplex == "+" || duplex == "-" || duplex == "off" { duplex } else { String::new() },
            offset_hz: off,
            mode: { let m = get(&r, col("Mode")); if m.is_empty() { "FM".into() } else { m } },
            tx_tone,
            rx_tone,
            dcs,
            power: get(&r, col("Power")),
            skip: get(&r, col("Skip")) == "S",
            comment: get(&r, col("Comment")),
        });
    }
    Ok(Codeplug { format: 1, name: name.into(), radio: String::new(), channels: chans })
}

pub fn export(cp: &Codeplug) -> String {
    let q = |s: &str| if s.contains([',', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut out = String::from(HEADER);
    out.push('\n');
    for c in &cp.channels {
        let (tone, rt, ct, dcs) = match (c.tx_tone, c.rx_tone, c.dcs) {
            (_, _, Some(d)) => ("DTCS", 88.5, 88.5, d),
            (Some(t), Some(_), None) => ("TSQL", t, t, 23),
            (Some(t), None, None) => ("Tone", t, 88.5, 23),
            _ => ("", 88.5, 88.5, 23),
        };
        out.push_str(&format!(
            "{},{},{:.6},{},{:.6},{},{:.1},{:.1},{:03},NN,{:03},Tone->Tone,{},5.00,{},{},{},,,,\n",
            c.number,
            q(&c.name),
            c.rx_hz as f64 / 1e6,
            c.duplex,
            c.offset_hz as f64 / 1e6,
            tone,
            rt,
            ct,
            dcs,
            dcs,
            c.mode,
            if c.skip { "S" } else { "" },
            q(&c.power),
            q(&c.comment)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let csv = format!("{HEADER}\n0,Calling,146.520000,,0.600000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,High,\"simplex, national\",,,,\n1,W1AW,146.940000,-,0.600000,Tone,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,High,,,,,\n2,Rpt,442.100000,+,5.000000,TSQL,100.0,100.0,023,NN,023,Tone->Tone,NFM,5.00,S,Low,,,,,\n3,D,446.000000,,0.000000,DTCS,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,,,,,\n");
        let cp = import(&csv, "x").unwrap();
        assert_eq!(cp.channels.len(), 4);
        assert_eq!(cp.channels[0].comment, "simplex, national");
        assert_eq!(cp.channels[1].tx_hz(), Some(146_340_000));
        assert_eq!(cp.channels[1].tx_tone, Some(88.5));
        assert_eq!((cp.channels[2].rx_tone, cp.channels[2].skip), (Some(100.0), true));
        assert_eq!(cp.channels[3].dcs, Some(23));
        let back = import(&export(&cp), "x").unwrap();
        assert_eq!(back.channels, cp.channels);
        assert!(import("Name\nfoo", "x").is_err());
    }
}
