//! Torrents through rqbit (ADR 0027 §6): one static binary the app downloads
//! and checks. Leech-only by default. Over SOCKS/Tor: no DHT, no UDP trackers,
//! no listening, so nothing leaves outside the proxy. Over a VPN interface:
//! every socket is bound to that device.

use crate::magnet::{proxy_safe, Magnet};
use crate::route::Resolved;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const RQBIT_VERSION: &str = "9.1.0";
const PINNED: &[(&str, &str)] = &[
    ("rqbit-linux-amd64", "921061a82ee6a6b26754c6367886b5b6b4ce5916d3edd5db79c6cd5f2c23499f"),
    ("rqbit-linux-arm64", "5247a363df062f429e53661b7242373bf70603e93efc4d0b459017e6fd209def"),
];

pub fn asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("rqbit-linux-amd64"),
        ("linux", "aarch64") => Some("rqbit-linux-arm64"),
        _ => None,
    }
}

pub fn binary(web_dir: &Path) -> PathBuf {
    web_dir.join("rqbit").join(format!("rqbit-{RQBIT_VERSION}"))
}

pub async fn install(web_dir: &Path) -> Result<PathBuf, String> {
    let a = asset().ok_or("no pinned rqbit build for this platform")?;
    let expected = PINNED.iter().find(|(n, _)| *n == a).map(|(_, h)| *h).ok_or("no checksum for this build")?;
    let url = format!("https://github.com/ikatson/rqbit/releases/download/v{RQBIT_VERSION}/{a}");
    let client = crate::route::client(&Resolved::Direct, std::time::Duration::from_secs(600))?;
    // GitHub answers release downloads with a redirect to its CDN.
    let mut cur = url::Url::parse(&url).map_err(|e| e.to_string())?;
    let mut resp = client.get(cur.clone()).send().await.map_err(|e| e.to_string())?;
    for _ in 0..5 {
        if !resp.status().is_redirection() {
            break;
        }
        let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("redirect without a Location")?.to_string();
        cur = cur.join(&loc).map_err(|e| e.to_string())?;
        resp = client.get(cur.clone()).send().await.map_err(|e| e.to_string())?;
    }
    if !resp.status().is_success() {
        return Err(format!("{a}: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got != expected {
        return Err(format!("checksum mismatch for {a}: expected {expected}, got {got}"));
    }
    let dest = binary(web_dir);
    std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(dest)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Plan {
    pub args: Vec<String>,
    /// What rqbit is given: a `.torrent` path, or the magnet (UDP trackers removed on proxy routes).
    pub source: String,
    pub notes: Vec<String>,
}

/// Arguments for one download. `api` is the loopback HTTP API port for progress.
/// `file` is a `.torrent` to use instead of the magnet; on SOCKS routes it must
/// already be stripped of UDP trackers ([`crate::bencode::strip_udp_trackers`]).
pub fn plan(m: &Magnet, route: &Resolved, out_dir: &Path, api: u16, seed: bool, file: Option<&Path>) -> Result<Plan, String> {
    let mut args = vec![
        "--http-api-listen-addr".to_string(),
        format!("127.0.0.1:{api}"),
        "--disable-upnp-port-forward".into(),
        "--disable-dht-persistence".into(),
    ];
    let mut notes = Vec::new();
    let mut source = file.map(|f| f.display().to_string()).unwrap_or_else(|| m.uri.clone());
    if file.is_some() {
        notes.push("using the .torrent file, so no metadata has to come from peers first".into());
    }
    match route {
        Resolved::Direct => {
            if !seed {
                args.push("--disable-tcp-listen".into());
            }
            notes.push("direct connection: DHT and local peer discovery on for speed".into());
        }
        Resolved::Socks(u) => {
            args.extend(["--socks-url".into(), u.clone(), "--disable-dht".into(), "--disable-lsd".into(), "--disable-tcp-listen".into()]);
            let removed = m.trackers.iter().filter(|t| t.to_ascii_lowercase().starts_with("udp:")).count();
            if file.is_none() {
                source = proxy_safe(m);
            }
            notes.push(format!("through {}: DHT, LAN discovery and listening off; {removed} UDP tracker(s) removed so nothing bypasses the proxy", route.label()));
            if m.trackers.len() == removed && m.web_seeds.is_empty() {
                notes.push("this torrent only has UDP trackers: over a proxy it may find no peers".into());
            } else if file.is_none() {
                notes.push("without DHT, a magnet's metadata must come from the trackers' peers: a .torrent link is more reliable".into());
            }
        }
        Resolved::Device(d) => {
            args.extend(["--bind-device".into(), d.clone(), "--disable-lsd".into()]);
            if !seed {
                args.push("--disable-tcp-listen".into());
            }
            notes.push(format!("every socket (DHT, peers, trackers) is bound to {d}; if it goes down, the download stops instead of leaking"));
        }
        Resolved::HttpProxy(_) => return Err("I2P torrents need an I2P-aware client; they are not supported here".into()),
    }
    args.extend(["download".into(), "-o".into(), out_dir.display().to_string()]);
    if !seed {
        args.push("--exit-on-finish".into());
        notes.push("leech only: stops when the download completes".into());
    } else {
        notes.push("keeps seeding until you stop it".into());
    }
    args.push(source.clone());
    Ok(Plan { args, source, notes })
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Stats {
    pub name: String,
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub uploaded: u64,
    pub finished: bool,
    pub mib_per_s: f64,
    pub peers: u64,
    pub peers_via_socks: u64,
    pub error: Option<String>,
}

/// Read rqbit's `/torrents/0/stats/v1` (and the name from `/torrents`).
pub fn parse_stats(stats: &serde_json::Value, list: Option<&serde_json::Value>) -> Stats {
    let live = stats.get("live");
    let peers = live.and_then(|l| l.pointer("/snapshot/peer_stats"));
    Stats {
        name: list.and_then(|l| l.pointer("/torrents/0/name")).and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        state: stats.get("state").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        done: stats.get("progress_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
        total: stats.get("total_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
        uploaded: stats.get("uploaded_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
        finished: stats.get("finished").and_then(|v| v.as_bool()).unwrap_or(false),
        mib_per_s: live.and_then(|l| l.pointer("/download_speed/mbps")).and_then(|v| v.as_f64()).unwrap_or(0.0),
        peers: peers.and_then(|p| p.get("live")).and_then(|v| v.as_u64()).unwrap_or(0),
        peers_via_socks: peers.and_then(|p| p.get("live_socks")).and_then(|v| v.as_u64()).unwrap_or(0),
        error: stats.get("error").and_then(|v| v.as_str()).map(str::to_string),
    }
}

pub async fn poll(api: u16) -> Result<Option<Stats>, String> {
    let c = crate::route::client(&Resolved::Direct, std::time::Duration::from_secs(3))?;
    let list: serde_json::Value = match c.get(format!("http://127.0.0.1:{api}/torrents")).send().await {
        Ok(r) => serde_json::from_str(&r.text().await.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?,
        Err(_) => return Ok(None),
    };
    if list.pointer("/torrents/0").is_none() {
        return Ok(None);
    }
    let body = c.get(format!("http://127.0.0.1:{api}/torrents/0/stats/v1")).send().await.map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    let stats: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(Some(parse_stats(&stats, Some(&list))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::magnet::parse;

    const M: &str = "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel&tr=udp%3A%2F%2Fexplodie.org%3A6969&tr=https%3A%2F%2Ftracker.gbitt.info%2Fannounce";

    #[test]
    fn plans_per_route() {
        let m = parse(M).unwrap();
        let out = Path::new("/p/downloads");
        let d = plan(&m, &Resolved::Direct, out, 4000, false, None).unwrap();
        assert!(d.args.contains(&"--exit-on-finish".into()) && d.args.contains(&"--disable-tcp-listen".into()) && !d.args.contains(&"--disable-dht".into()));
        let s = plan(&m, &Resolved::Socks("socks5h://127.0.0.1:19050".into()), out, 4000, false, None).unwrap();
        assert!(s.args.windows(2).any(|w| w == ["--socks-url", "socks5h://127.0.0.1:19050"]));
        assert!(s.args.contains(&"--disable-dht".into()) && s.args.contains(&"--disable-tcp-listen".into()) && s.args.contains(&"--disable-lsd".into()));
        assert!(!s.source.contains("udp") && s.source.contains("xt=urn:btih:") && s.args.last() == Some(&s.source));
        let f = plan(&m, &Resolved::Socks("socks5h://127.0.0.1:19050".into()), out, 4000, false, Some(Path::new("/d/x.torrent"))).unwrap();
        assert_eq!(f.args.last().map(String::as_str), Some("/d/x.torrent"));
        let v = plan(&m, &Resolved::Device("wg0".into()), out, 4000, true, None).unwrap();
        assert!(v.args.windows(2).any(|w| w == ["--bind-device", "wg0"]) && v.args.contains(&"--disable-lsd".into()));
        assert!(!d.args.contains(&"--disable-lsd".into()), "direct keeps LAN discovery");
        assert!(!v.args.contains(&"--exit-on-finish".into()), "seeding keeps running");
        assert!(plan(&m, &Resolved::HttpProxy("http://127.0.0.1:4444".into()), out, 4000, false, None).is_err());
        // the global flags come before the subcommand
        let i = s.args.iter().position(|a| a == "download").unwrap();
        assert!(s.args[..i].contains(&"--socks-url".into()));
    }

    #[test]
    fn reads_stats() {
        let stats = serde_json::json!({"state":"live","progress_bytes":125370231,"total_bytes":129302391,"finished":false,"uploaded_bytes":0,"error":null,
            "live":{"download_speed":{"mbps":19.83},"snapshot":{"peer_stats":{"live":36,"live_socks":0}}}});
        let list = serde_json::json!({"torrents":[{"id":0,"name":"Sintel"}]});
        let s = parse_stats(&stats, Some(&list));
        assert_eq!((s.name.as_str(), s.done, s.total, s.peers), ("Sintel", 125370231, 129302391, 36));
        assert!((s.mib_per_s - 19.83).abs() < 1e-9);
    }
}
