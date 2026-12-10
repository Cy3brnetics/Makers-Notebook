//! Just enough bencode for `.torrent` files: read the name, size, trackers and
//! info-hash, and rewrite the tracker list without touching the `info` bytes
//! (so the info-hash stays the same).

use sha1::{Digest, Sha1};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(Vec<(Vec<u8>, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(d) => d.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<String> {
        match self {
            Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 64;

/// Decode the value starting at `i`; returns it and the index just past it.
pub fn decode_at(b: &[u8], i: usize) -> Result<(Value, usize), String> {
    decode_depth(b, i, 0)
}

fn decode_depth(b: &[u8], i: usize, depth: usize) -> Result<(Value, usize), String> {
    if depth > MAX_DEPTH {
        return Err("bencode nested too deeply".into());
    }
    let bad = || format!("bad bencode at byte {i}");
    match b.get(i).copied().ok_or_else(bad)? {
        b'i' => {
            let end = b[i..].iter().position(|&c| c == b'e').ok_or_else(bad)? + i;
            let n = std::str::from_utf8(&b[i + 1..end]).ok().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
            Ok((Value::Int(n), end + 1))
        }
        b'l' => {
            let mut j = i + 1;
            let mut out = Vec::new();
            while *b.get(j).ok_or_else(bad)? != b'e' {
                let (v, k) = decode_depth(b, j, depth + 1)?;
                out.push(v);
                j = k;
            }
            Ok((Value::List(out), j + 1))
        }
        b'd' => {
            let mut j = i + 1;
            let mut out = Vec::new();
            while *b.get(j).ok_or_else(bad)? != b'e' {
                let (k, after_k) = decode_depth(b, j, depth + 1)?;
                let Value::Bytes(k) = k else { return Err(bad()) };
                let (v, after_v) = decode_depth(b, after_k, depth + 1)?;
                out.push((k, v));
                j = after_v;
            }
            Ok((Value::Dict(out), j + 1))
        }
        b'0'..=b'9' => {
            let colon = b[i..].iter().position(|&c| c == b':').ok_or_else(bad)? + i;
            let n: usize = std::str::from_utf8(&b[i..colon]).ok().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
            let end = colon.checked_add(1 + n).filter(|&e| e <= b.len()).ok_or_else(bad)?;
            Ok((Value::Bytes(b[colon + 1..end].to_vec()), end))
        }
        _ => Err(bad()),
    }
}

pub fn encode(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Int(n) => out.extend_from_slice(format!("i{n}e").as_bytes()),
        Value::Bytes(b) => {
            out.extend_from_slice(format!("{}:", b.len()).as_bytes());
            out.extend_from_slice(b);
        }
        Value::List(l) => {
            out.push(b'l');
            l.iter().for_each(|x| encode(x, out));
            out.push(b'e');
        }
        Value::Dict(d) => {
            out.push(b'd');
            for (k, x) in d {
                encode(&Value::Bytes(k.clone()), out);
                encode(x, out);
            }
            out.push(b'e');
        }
    }
}

type Entries = Vec<(Vec<u8>, Range<usize>)>;

/// The top-level dictionary's entries as (key, raw value byte range).
fn top_entries(b: &[u8]) -> Result<Entries, String> {
    if b.first() != Some(&b'd') {
        return Err("not a .torrent file".into());
    }
    let mut j = 1;
    let mut out = Vec::new();
    while *b.get(j).ok_or("truncated .torrent file")? != b'e' {
        let (k, after_k) = decode_at(b, j)?;
        let Value::Bytes(k) = k else { return Err("bad .torrent file".into()) };
        let (_, after_v) = decode_at(b, after_k)?;
        out.push((k, after_k..after_v));
        j = after_v;
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentInfo {
    pub info_hash: String,
    pub name: Option<String>,
    pub size: Option<u64>,
    pub trackers: Vec<String>,
    pub web_seeds: Vec<String>,
}

pub fn torrent_info(b: &[u8]) -> Result<TorrentInfo, String> {
    let entries = top_entries(b)?;
    let (_, info_range) = entries.iter().find(|(k, _)| k == b"info").ok_or("the .torrent file has no info section")?;
    let info_hash: String = Sha1::digest(&b[info_range.clone()]).iter().map(|x| format!("{x:02x}")).collect();
    let (top, _) = decode_at(b, 0)?;
    let info = top.get("info");
    let size = info.and_then(|i| i.get("length")).and_then(Value::int).map(|n| n as u64).or_else(|| match info.and_then(|i| i.get("files")) {
        Some(Value::List(files)) => Some(files.iter().filter_map(|f| f.get("length").and_then(Value::int)).sum::<i64>() as u64),
        _ => None,
    });
    let mut trackers: Vec<String> = top.get("announce").and_then(Value::str).into_iter().collect();
    if let Some(Value::List(tiers)) = top.get("announce-list") {
        for tier in tiers {
            if let Value::List(t) = tier {
                trackers.extend(t.iter().filter_map(Value::str));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    trackers.retain(|t| seen.insert(t.clone()));
    let web_seeds = match top.get("url-list") {
        Some(Value::List(l)) => l.iter().filter_map(Value::str).collect(),
        Some(v) => v.str().into_iter().collect(),
        None => vec![],
    };
    Ok(TorrentInfo { info_hash, name: info.and_then(|i| i.get("name")).and_then(Value::str), size, trackers, web_seeds })
}

fn is_udp(t: &str) -> bool {
    t.to_ascii_lowercase().starts_with("udp:")
}

/// The same file without `udp://` trackers (they cannot go through SOCKS5).
/// Returns the new bytes and how many trackers were removed. `info` is copied byte for byte.
pub fn strip_udp_trackers(b: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let entries = top_entries(b)?;
    let mut out = vec![b'd'];
    for (k, r) in &entries {
        let keep: Option<Value> = match k.as_slice() {
            b"announce" => {
                let (v, _) = decode_at(b, r.start)?;
                if v.str().is_some_and(|t| is_udp(&t)) {
                    None
                } else {
                    Some(v)
                }
            }
            b"announce-list" => {
                let (v, _) = decode_at(b, r.start)?;
                let Value::List(tiers) = v else { return Err("bad announce-list".into()) };
                let tiers: Vec<Value> = tiers
                    .into_iter()
                    .filter_map(|tier| {
                        let Value::List(t) = tier else { return None };
                        let t: Vec<Value> = t.into_iter().filter(|x| !x.str().is_some_and(|s| is_udp(&s))).collect();
                        (!t.is_empty()).then_some(Value::List(t))
                    })
                    .collect();
                (!tiers.is_empty()).then_some(Value::List(tiers))
            }
            _ => {
                encode(&Value::Bytes(k.clone()), &mut out);
                out.extend_from_slice(&b[r.clone()]);
                continue;
            }
        };
        if let Some(v) = keep {
            encode(&Value::Bytes(k.clone()), &mut out);
            encode(&v, &mut out);
        }
    }
    out.push(b'e');
    // Distinct URLs (`announce` is usually repeated in the list).
    let removed = torrent_info(b)?.trackers.iter().filter(|t| is_udp(t)).count();
    Ok((out, removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let info = Value::Dict(vec![
            (b"length".to_vec(), Value::Int(1234)),
            (b"name".to_vec(), Value::Bytes(b"file.iso".to_vec())),
            (b"piece length".to_vec(), Value::Int(16384)),
            (b"pieces".to_vec(), Value::Bytes(vec![7u8; 20])),
        ]);
        let top = Value::Dict(vec![
            (b"announce".to_vec(), Value::Bytes(b"udp://tracker.example:1337".to_vec())),
            (
                b"announce-list".to_vec(),
                Value::List(vec![
                    Value::List(vec![Value::Bytes(b"udp://tracker.example:1337".to_vec())]),
                    Value::List(vec![Value::Bytes(b"https://tracker.example/announce".to_vec()), Value::Bytes(b"udp://other:80".to_vec())]),
                ]),
            ),
            (b"info".to_vec(), info),
            (b"url-list".to_vec(), Value::Bytes(b"https://mirror.example/".to_vec())),
        ]);
        let mut b = Vec::new();
        encode(&top, &mut b);
        b
    }

    #[test]
    fn reads_and_strips_without_changing_the_hash() {
        let b = sample();
        let t = torrent_info(&b).unwrap();
        assert_eq!(t.name.as_deref(), Some("file.iso"));
        assert_eq!(t.size, Some(1234));
        assert_eq!(t.trackers, vec!["udp://tracker.example:1337", "https://tracker.example/announce", "udp://other:80"]);
        assert_eq!(t.web_seeds, vec!["https://mirror.example/"]);
        let (s, removed) = strip_udp_trackers(&b).unwrap();
        let t2 = torrent_info(&s).unwrap();
        assert_eq!(t2.info_hash, t.info_hash);
        assert_eq!(t2.trackers, vec!["https://tracker.example/announce"]);
        assert_eq!(removed, 2);
        assert!(decode_at(b"i12", 0).is_err() && decode_at(b"5:ab", 0).is_err() && torrent_info(b"le").is_err());
    }
}
