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
        let code: Option<u16> = get(&r, col("DtcsCode")).parse().ok();
        let rx_code: Option<u16> = get(&r, col("RxDtcsCode")).parse().ok();
        // Polarity is two letters, transmit then receive: N normal, R reversed.
        let pol = get(&r, col("DtcsPolarity")).to_ascii_uppercase();
        let (tx_inv, rx_inv) = (pol.starts_with('R'), pol.chars().nth(1) == Some('R'));
        let (mut tx_tone, mut rx_tone, mut tx_dcs, mut rx_dcs) = (None, None, None, None);
        match tone.as_str() {
            "Tone" => tx_tone = rt,
            "TSQL" => (tx_tone, rx_tone) = (ct.or(rt), ct.or(rt)),
            "DTCS" => (tx_dcs, rx_dcs) = (code, code),
            "Cross" => {
                let cross = get(&r, col("CrossMode"));
                let (tx, rx) = cross.split_once("->").unwrap_or(("", ""));
                match tx {
                    "Tone" => tx_tone = rt,
                    "DTCS" => tx_dcs = code,
                    _ => {}
                }
                match rx {
                    "Tone" => rx_tone = ct,
                    "DTCS" => rx_dcs = rx_code,
                    _ => {}
                }
            }
            _ => {}
        }
        chans.push(Channel {
            number: get(&r, Some(loc)).parse().map_err(|_| format!("row {}: bad Location", k + 2))?,
            name: get(&r, nm),
            rx_hz: rx,
            duplex: if duplex == "split" || duplex == "+" || duplex == "-" || duplex == "off" { duplex } else { String::new() },
            offset_hz: off,
            mode: { let m = get(&r, col("Mode")); if m.is_empty() { "FM".into() } else { m } },
            tx_tone,
            rx_tone,
            tx_dcs_inverted: tx_inv && tx_dcs.is_some(),
            rx_dcs_inverted: rx_inv && rx_dcs.is_some(),
            tx_dcs,
            rx_dcs,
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
        let (rt, ct) = (c.tx_tone.unwrap_or(88.5), c.rx_tone.unwrap_or(c.tx_tone.unwrap_or(88.5)));
        let (mut code, mut rx_code) = (c.tx_dcs.unwrap_or(23), c.rx_dcs.unwrap_or(23));
        let tx = if c.tx_tone.is_some() { "Tone" } else if c.tx_dcs.is_some() { "DTCS" } else { "" };
        let rx = if c.rx_tone.is_some() { "Tone" } else if c.rx_dcs.is_some() { "DTCS" } else { "" };
        let (tone, cross) = match (tx, rx) {
            ("", "") => ("", "Tone->Tone".to_string()),
            ("Tone", "") => ("Tone", "Tone->Tone".into()),
            ("Tone", "Tone") if c.tx_tone == c.rx_tone => ("TSQL", "Tone->Tone".into()),
            ("DTCS", "DTCS") if c.tx_dcs == c.rx_dcs => ("DTCS", "Tone->Tone".into()),
            (t, r) => ("Cross", format!("{t}->{r}")),
        };
        // Older CHIRP read Tone->DTCS's code from DtcsCode: write it to both columns.
        if cross == "Tone->DTCS" {
            code = rx_code;
        }
        if cross == "DTCS->" || cross == "DTCS->Tone" {
            rx_code = code;
        }
        let pol = format!("{}{}", if c.tx_dcs_inverted { 'R' } else { 'N' }, if c.rx_dcs_inverted { 'R' } else { 'N' });
        out.push_str(&format!(
            "{},{},{:.6},{},{:.6},{},{:.1},{:.1},{:03},{},{:03},{},{},5.00,{},{},{},,,,\n",
            c.number,
            q(&c.name),
            c.rx_hz as f64 / 1e6,
            c.duplex,
            c.offset_hz as f64 / 1e6,
            tone,
            rt,
            ct,
            code,
            pol,
            rx_code,
            cross,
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
        assert_eq!((cp.channels[3].tx_dcs, cp.channels[3].rx_dcs), (Some(23), Some(23)));
        let back = import(&export(&cp), "x").unwrap();
        assert_eq!(back.channels, cp.channels);
        assert!(import("Name\nfoo", "x").is_err());
    }

    #[test]
    fn cross_modes_polarity_and_power_survive() {
        let csv = format!("{HEADER}\n1,A,446.000000,,0.000000,DTCS,88.5,88.5,023,NR,023,Tone->Tone,FM,5.00,,Medium,,,,,\n2,B,446.000000,,0.000000,Cross,88.5,88.5,023,RN,754,DTCS->DTCS,FM,5.00,,Low,,,,,\n3,C,446.000000,,0.000000,Cross,100.0,123.0,023,NN,023,Tone->Tone,FM,5.00,,,,,,,\n4,D,446.000000,,0.000000,Cross,88.5,88.5,023,NN,023,Tone->DTCS,FM,5.00,,,,,,,\n5,E,446.000000,,0.000000,Cross,88.5,88.5,023,NN,065,->DTCS,FM,5.00,,,,,,,\n6,F,446.000000,,0.000000,Cross,88.5,131.8,031,NN,023,DTCS->Tone,FM,5.00,,,,,,,\n");
        let cp = import(&csv, "x").unwrap();
        let c = &cp.channels;
        assert_eq!((c[0].tx_dcs, c[0].rx_dcs, c[0].tx_dcs_inverted, c[0].rx_dcs_inverted, c[0].power.as_str()), (Some(23), Some(23), false, true, "Medium"));
        assert_eq!((c[1].tx_dcs, c[1].rx_dcs, c[1].tx_dcs_inverted, c[1].rx_dcs_inverted), (Some(23), Some(754), true, false));
        assert_eq!((c[2].tx_tone, c[2].rx_tone), (Some(100.0), Some(123.0)));
        assert_eq!((c[3].tx_tone, c[3].rx_dcs, c[3].tx_dcs), (Some(88.5), Some(23), None));
        assert_eq!((c[4].tx_tone, c[4].tx_dcs, c[4].rx_dcs), (None, None, Some(65)));
        assert_eq!((c[5].tx_dcs, c[5].rx_tone), (Some(31), Some(131.8)));
        let back = import(&export(&cp), "x").unwrap();
        assert_eq!(back.channels, cp.channels);
        // Receive-only tone and receive-only DCS need CHIRP's Cross mode.
        let mut only_rx = cp.channels[2].clone();
        only_rx.tx_tone = None;
        let back = import(&export(&Codeplug { channels: vec![only_rx.clone()], ..cp.clone() }), "x").unwrap();
        assert_eq!(back.channels[0], only_rx);
    }
}
