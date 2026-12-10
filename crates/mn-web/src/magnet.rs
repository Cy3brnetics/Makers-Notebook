//! Magnet links: parse, show, and make proxy-safe (no UDP trackers).

use serde::Serialize;
use url::Url;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Magnet {
    /// Lower-case hex v1 info-hash (base32 hashes are converted), or the v2 multihash.
    pub info_hash: String,
    pub name: Option<String>,
    pub trackers: Vec<String>,
    pub web_seeds: Vec<String>,
    pub size: Option<u64>,
    /// `xs=`: where the `.torrent` file itself can be fetched (http/https only).
    pub exact_source: Option<String>,
    /// The original link (or the `.torrent` URL).
    pub uri: String,
}

impl Magnet {
    /// The same fields for a `.torrent` file fetched from `uri`.
    pub fn from_torrent(t: crate::bencode::TorrentInfo, uri: &str) -> Magnet {
        Magnet { info_hash: t.info_hash, name: t.name, trackers: t.trackers, web_seeds: t.web_seeds, size: t.size, exact_source: Some(uri.to_string()), uri: uri.to_string() }
    }
}

fn base32_to_hex(s: &str) -> Option<String> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = Vec::new();
    for c in s.to_ascii_uppercase().bytes() {
        let v = A.iter().position(|&x| x == c)? as u64;
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push(((bits >> n) & 0xff) as u8);
        }
    }
    (out.len() == 20).then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn parse(raw: &str) -> Result<Magnet, String> {
    let raw = raw.trim();
    if !raw.to_ascii_lowercase().starts_with("magnet:?") {
        return Err("not a magnet link".into());
    }
    let u = Url::parse(raw).map_err(|e| format!("bad magnet link: {e}"))?;
    let mut m = Magnet { info_hash: String::new(), name: None, trackers: vec![], web_seeds: vec![], size: None, exact_source: None, uri: raw.to_string() };
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "xt" => {
                if let Some(h) = v.strip_prefix("urn:btih:") {
                    let h = h.trim();
                    if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
                        m.info_hash = h.to_ascii_lowercase();
                    } else if h.len() == 32 {
                        m.info_hash = base32_to_hex(h).ok_or("bad base32 info-hash")?;
                    }
                } else if let Some(h) = v.strip_prefix("urn:btmh:") {
                    if m.info_hash.is_empty() {
                        m.info_hash = h.to_ascii_lowercase();
                    }
                }
            }
            "dn" => m.name = Some(v.into_owned()),
            "tr" => m.trackers.push(v.into_owned()),
            "ws" => m.web_seeds.push(v.into_owned()),
            "xl" => m.size = v.parse().ok(),
            "xs" if v.starts_with("https://") || v.starts_with("http://") => m.exact_source = Some(v.into_owned()),
            _ => {}
        }
    }
    if m.info_hash.is_empty() {
        return Err("the magnet link has no info-hash (xt=urn:btih:…)".into());
    }
    Ok(m)
}

/// Percent-encode a magnet parameter value (RFC 3986 unreserved characters stay).
fn enc(v: &str) -> String {
    v.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Rebuild the link without `udp://` trackers: UDP cannot go through SOCKS5,
/// so over Tor or a SOCKS route they would leak the real address.
/// `xt` stays literal (`urn:btih:…`): clients do not decode it.
pub fn proxy_safe(m: &Magnet) -> String {
    let kind = if m.info_hash.len() == 40 { "btih" } else { "btmh" };
    let mut out = format!("magnet:?xt=urn:{kind}:{}", m.info_hash);
    if let Some(n) = &m.name {
        out.push_str(&format!("&dn={}", enc(n)));
    }
    if let Some(n) = m.size {
        out.push_str(&format!("&xl={n}"));
    }
    for t in m.trackers.iter().filter(|t| !t.to_ascii_lowercase().starts_with("udp:")) {
        out.push_str(&format!("&tr={}", enc(t)));
    }
    for w in &m.web_seeds {
        out.push_str(&format!("&ws={}", enc(w)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINTEL: &str = "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel&tr=udp%3A%2F%2Fexplodie.org%3A6969&tr=https%3A%2F%2Ftracker.gbitt.info%2Fannounce&ws=https%3A%2F%2Fwebtorrent.io%2Ftorrents%2F";

    #[test]
    fn parses_and_strips_udp() {
        let m = parse(SINTEL).unwrap();
        assert_eq!(m.info_hash, "08ada5a7a6183aae1e09d831df6748d566095a10");
        assert_eq!(m.name.as_deref(), Some("Sintel"));
        assert_eq!(m.trackers.len(), 2);
        assert_eq!(m.web_seeds, vec!["https://webtorrent.io/torrents/"]);
        assert_eq!(parse(&format!("{SINTEL}&xs=https%3A%2F%2Fwebtorrent.io%2Ftorrents%2Fsintel.torrent")).unwrap().exact_source.as_deref(), Some("https://webtorrent.io/torrents/sintel.torrent"));
        assert_eq!(parse(&format!("{SINTEL}&xs=urn%3Abtpk%3Aabc")).unwrap().exact_source, None);
        let safe = proxy_safe(&m);
        assert!(safe.starts_with("magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel&tr=https%3A%2F%2F"), "{safe}");
        assert!(!safe.contains("udp"));
        assert!(proxy_safe(&Magnet { name: Some("a b+c".into()), ..m.clone() }).contains("&dn=a%20b%2Bc"));
        assert!(safe.contains("tracker.gbitt.info"));
        assert_eq!(parse(&safe).unwrap().info_hash, m.info_hash);
        assert!(parse("http://x").is_err());
        assert!(parse("magnet:?dn=nohash").is_err());
        // base32 form of the same hash
        assert_eq!(parse("magnet:?xt=urn:btih:BCW2LJ5GDA5K4HQJ3AY56Z2I2VTASWQQ").unwrap().info_hash, "08ada5a7a6183aae1e09d831df6748d566095a10");
    }
}
