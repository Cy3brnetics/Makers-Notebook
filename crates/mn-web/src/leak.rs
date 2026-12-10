//! Leak check (ADR 0027 §2): is traffic on this route really leaving somewhere
//! else than the direct connection?

use crate::route::{client, Resolved};
use serde::Serialize;
use std::time::Duration;

pub const TOR_CHECK: &str = "https://check.torproject.org/api/ip";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LeakReport {
    pub route: String,
    pub route_ip: String,
    pub direct_ip: Option<String>,
    pub is_tor: Option<bool>,
    pub ok: bool,
    pub message: String,
}

/// `{"ip":"1.2.3.4"}`, `{"IP":"…","IsTor":true}` or plain text.
pub fn parse_ip(body: &str) -> (Option<String>, Option<bool>) {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        let ip = v.get("ip").or_else(|| v.get("IP")).and_then(|x| x.as_str()).map(str::to_string);
        let tor = v.get("IsTor").and_then(|x| x.as_bool());
        return (ip, tor);
    }
    let t = body.trim();
    (t.parse::<std::net::IpAddr>().ok().map(|_| t.to_string()), None)
}

/// The verdict, separate from the network calls so it can be tested.
pub fn evaluate(route: &str, route_ip: Option<String>, direct_ip: Option<String>, is_tor: Option<bool>, expect_tor: bool) -> LeakReport {
    let Some(rip) = route_ip else {
        return LeakReport { route: route.into(), route_ip: String::new(), direct_ip, is_tor, ok: false, message: "could not learn the exit address through this route".into() };
    };
    let (ok, message) = if expect_tor {
        match is_tor {
            Some(true) => (true, format!("Traffic leaves through Tor (exit {rip}).")),
            _ => (false, "check.torproject.org says this traffic is NOT coming from Tor".into()),
        }
    } else {
        match &direct_ip {
            Some(d) if *d == rip => (false, format!("LEAK: this route exits from the same address as your direct connection ({rip})")),
            Some(_) => (true, format!("Traffic leaves from {rip}, not your own address.")),
            None => (true, format!("Traffic leaves from {rip} (your direct address could not be checked).")),
        }
    };
    LeakReport { route: route.into(), route_ip: rip, direct_ip, is_tor, ok, message }
}

async fn get(r: &Resolved, url: &str) -> Result<String, String> {
    let c = client(r, Duration::from_secs(30))?;
    let resp = c.get(url).send().await.map_err(|e| crate::download::error_chain(&e))?;
    if !resp.status().is_success() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

/// Run the check. `tor` marks a route that must exit through Tor.
pub async fn check(r: &Resolved, tor: bool, echo_url: &str) -> LeakReport {
    if *r == Resolved::Direct {
        return LeakReport { route: "direct".into(), route_ip: String::new(), direct_ip: None, is_tor: None, ok: true, message: "Direct connection: no route to check.".into() };
    }
    if tor {
        let (ip, is_tor) = match get(r, TOR_CHECK).await {
            Ok(b) => parse_ip(&b),
            Err(e) => return LeakReport { route: r.label(), route_ip: String::new(), direct_ip: None, is_tor: None, ok: false, message: format!("Tor check failed: {e}") },
        };
        return evaluate(&r.label(), ip, None, is_tor, true);
    }
    let (via, direct) = tokio::join!(get(r, echo_url), get(&Resolved::Direct, echo_url));
    let route_ip = via.ok().and_then(|b| parse_ip(&b).0);
    let direct_ip = direct.ok().and_then(|b| parse_ip(&b).0);
    let mut rep = evaluate(&r.label(), route_ip, direct_ip, None, false);
    // A full-tunnel VPN carries the "direct" request too, so both addresses match.
    if let Resolved::Device(d) = r {
        if !rep.ok && !rep.route_ip.is_empty() && crate::route::direct_device().as_deref() == Some(d.as_str()) {
            rep.ok = true;
            rep.message = format!("All your traffic already goes through {d} (exit {}), so the direct check sees the same address. Nothing leaves outside {d}.", rep.route_ip);
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts() {
        assert_eq!(parse_ip(r#"{"IsTor":true,"IP":"185.220.101.1"}"#), (Some("185.220.101.1".into()), Some(true)));
        assert_eq!(parse_ip("203.0.113.9\n").0.as_deref(), Some("203.0.113.9"));
        assert!(evaluate("x", Some("1.1.1.1".into()), Some("1.1.1.1".into()), None, false).message.starts_with("LEAK"));
        assert!(evaluate("x", Some("2.2.2.2".into()), Some("1.1.1.1".into()), None, false).ok);
        assert!(!evaluate("tor", Some("2.2.2.2".into()), None, Some(false), true).ok);
        assert!(evaluate("tor", Some("2.2.2.2".into()), None, Some(true), true).ok);
        assert!(!evaluate("x", None, None, None, false).ok);
    }
}
