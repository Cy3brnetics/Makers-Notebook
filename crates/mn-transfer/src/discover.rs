//! mDNS discovery of OTA-capable boards (§3.8.2): `_arduino._tcp` (ArduinoOTA
//! advertises its port and whether it needs a password) and `_http._tcp`
//! (boards with an update page, Moonraker and OctoPrint hosts).

use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Device {
    /// `arduino` or `http`.
    pub kind: String,
    pub name: String,
    pub host: String,
    pub addresses: Vec<String>,
    pub port: u16,
    /// ArduinoOTA TXT: `board`.
    pub board: Option<String>,
    /// ArduinoOTA TXT `auth_upload=yes`.
    pub needs_password: bool,
}

/// Instance name from `My Board._arduino._tcp.local.`.
pub fn instance_name(fullname: &str, ty: &str) -> String {
    fullname.strip_suffix(ty).map(|s| s.trim_end_matches('.')).unwrap_or(fullname).to_string()
}

/// Browse for `wait` and return what answered. Blocking; run it off the UI thread.
pub fn browse(wait: Duration) -> Result<Vec<Device>, String> {
    let d = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    let mut out: Vec<Device> = Vec::new();
    let types = [("arduino", "_arduino._tcp.local."), ("http", "_http._tcp.local.")];
    let rxs: Vec<_> = types.iter().map(|(k, t)| d.browse(t).map(|rx| (*k, *t, rx))).collect::<Result<_, _>>().map_err(|e| format!("mDNS: {e}"))?;
    let end = Instant::now() + wait;
    while Instant::now() < end {
        for (kind, ty, rx) in &rxs {
            while let Ok(ev) = rx.try_recv() {
                if let mdns_sd::ServiceEvent::ServiceResolved(s) = ev {
                    let mut addresses: Vec<String> = s.get_addresses_v4().into_iter().map(|a| a.to_string()).collect();
                    addresses.sort();
                    let dev = Device {
                        kind: kind.to_string(),
                        name: instance_name(s.get_fullname(), ty),
                        host: s.get_hostname().trim_end_matches('.').to_string(),
                        addresses,
                        port: s.get_port(),
                        board: s.get_property_val_str("board").map(str::to_string),
                        needs_password: s.get_property_val_str("auth_upload") == Some("yes"),
                    };
                    if !out.iter().any(|o| o.kind == dev.kind && o.name == dev.name) {
                        out.push(dev);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for (_, t, _) in &rxs {
        let _ = d.stop_browse(t);
    }
    let _ = d.shutdown();
    out.sort_by(|a, b| (a.kind.as_str(), a.name.as_str()).cmp(&(b.kind.as_str(), b.name.as_str())));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(instance_name("esp32-bench._arduino._tcp.local.", "_arduino._tcp.local."), "esp32-bench");
        assert_eq!(instance_name("odd", "_http._tcp.local."), "odd");
    }

    /// Advertise a fake ArduinoOTA board and find it (multicast on the host).
    #[test]
    #[ignore = "needs multicast on the host network; run with --ignored"]
    fn finds_an_advertised_board() {
        let d = mdns_sd::ServiceDaemon::new().unwrap();
        let info = mdns_sd::ServiceInfo::new("_arduino._tcp.local.", "mn-test-board", "mn-test-board.local.", "127.0.0.1", 3232, &[("board", "esp32"), ("auth_upload", "yes")][..]).unwrap();
        d.register(info).unwrap();
        let found = browse(Duration::from_secs(3)).unwrap();
        let b = found.iter().find(|x| x.name == "mn-test-board").expect("advertised board");
        assert_eq!((b.port, b.board.as_deref(), b.needs_password), (3232, Some("esp32"), true));
        let _ = d.shutdown();
    }
}
