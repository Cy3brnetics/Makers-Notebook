//! ADIF 3 logbook records (`<CALL:4>W1AW … <EOR>`).

use std::collections::BTreeMap;

pub type Record = BTreeMap<String, String>;

/// Parse an ADIF file; the header (anything before `<EOH>`) is skipped.
pub fn parse(text: &str) -> Vec<Record> {
    let body = match text.to_ascii_uppercase().find("<EOH>") {
        Some(i) => &text[i + 5..],
        None if text.trim_start().starts_with('<') => text,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut rec = Record::new();
    let b = body.as_bytes();
    let mut i = 0;
    while let Some(o) = body[i..].find('<').map(|x| x + i) {
        let Some(c) = body[o..].find('>').map(|x| x + o) else { break };
        let tag = &body[o + 1..c];
        let mut parts = tag.split(':');
        let name = parts.next().unwrap_or("").trim().to_ascii_uppercase();
        if name == "EOR" {
            if !rec.is_empty() {
                out.push(std::mem::take(&mut rec));
            }
            i = c + 1;
            continue;
        }
        let len: usize = parts.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
        // Lengths count bytes in ADIF; clamp to the text we have.
        let end = (c + 1 + len).min(b.len());
        let mut end = end;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        if !name.is_empty() {
            rec.insert(name, body[c + 1..end].to_string());
        }
        i = end;
    }
    out
}

fn field(k: &str, v: &str) -> String {
    format!("<{}:{}>{} ", k.to_ascii_uppercase(), v.len(), v)
}

pub fn header() -> String {
    format!("Maker's Notebook logbook\n{}{}<EOH>\n", field("ADIF_VER", "3.1.4"), field("PROGRAMID", "MakersNotebook"))
}

pub fn record(r: &Record) -> String {
    let mut s: String = r.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| field(k, v)).collect();
    s.push_str("<EOR>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut r = Record::new();
        r.insert("CALL".into(), "W1AW".into());
        r.insert("BAND".into(), "20m".into());
        r.insert("FREQ".into(), "14.074".into());
        r.insert("MODE".into(), "FT8".into());
        r.insert("QSO_DATE".into(), "20261113".into());
        r.insert("COMMENT".into(), "tnx <QSO> héllo".into());
        let text = header() + &record(&r) + &record(&r);
        let back = parse(&text);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], r);
        assert_eq!(parse("<call:4>K1JT<eor>")[0]["CALL"], "K1JT");
    }
}
