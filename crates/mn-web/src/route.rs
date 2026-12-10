//! Routes (ADR 0027 §1): which way each kind of traffic leaves the machine.
//! Hidden services are opt-in and always go through their own network; a route
//! that is not up is an error, never a reason to go direct.

use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteChoice {
    #[default]
    Direct,
    Tor,
    Socks,
    Interface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Search,
    Browse,
    Download,
    Torrent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Routes {
    #[serde(default)]
    pub search: RouteChoice,
    #[serde(default)]
    pub browse: RouteChoice,
    #[serde(default)]
    pub download: RouteChoice,
    #[serde(default)]
    pub torrent: RouteChoice,
}

impl Routes {
    pub fn get(&self, p: Purpose) -> RouteChoice {
        match p {
            Purpose::Search => self.search,
            Purpose::Browse => self.browse,
            Purpose::Download => self.download,
            Purpose::Torrent => self.torrent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TorProvider {
    /// The app's own Tor (Expert Bundle), else system tor (9050), else Tor Browser (9150).
    #[default]
    Auto,
    Managed,
    System,
    Browser,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebSettings {
    #[serde(default)]
    pub routes: Routes,
    #[serde(default)]
    pub tor_provider: TorProvider,
    /// `host:port` of a Tor SOCKS port when the provider is Custom.
    #[serde(default)]
    pub tor_custom: String,
    #[serde(default)]
    pub allow_onion: bool,
    #[serde(default)]
    pub allow_i2p: bool,
    #[serde(default = "default_i2p")]
    pub i2p_proxy: String,
    /// The user's SOCKS5 proxy for the `socks` route (VPN provider, SSH -D …).
    #[serde(default)]
    pub socks_url: String,
    /// The network device for the `interface` route (wg0, tun0 …).
    #[serde(default)]
    pub interface: String,
    #[serde(default = "yes")]
    pub leak_check: bool,
    #[serde(default = "default_echo")]
    pub ip_echo_url: String,
    #[serde(default = "default_searx")]
    pub searx_url: String,
    #[serde(default)]
    pub agents_search: bool,
    #[serde(default)]
    pub agents_hidden: bool,
    /// Keep seeding after a torrent completes (off: leech only).
    #[serde(default)]
    pub seed: bool,
    #[serde(default = "default_dir")]
    pub download_dir: String,
    /// Start the app's Tor when the app starts (it is installed and a route or .onion needs it).
    #[serde(default)]
    pub tor_autostart: bool,
}

fn yes() -> bool {
    true
}
fn default_i2p() -> String {
    "127.0.0.1:4444".into()
}
fn default_echo() -> String {
    "https://api.ipify.org?format=json".into()
}
fn default_searx() -> String {
    "http://127.0.0.1:8888".into()
}
fn default_dir() -> String {
    "downloads".into()
}

impl Default for WebSettings {
    fn default() -> Self {
        serde_json::from_str("{}").expect("defaults")
    }
}

/// Where one request actually goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "via", content = "at", rename_all = "snake_case")]
pub enum Resolved {
    Direct,
    /// `socks5h://host:port` (DNS through the proxy).
    Socks(String),
    /// `http://host:port` (the I2P HTTP proxy).
    HttpProxy(String),
    /// Bind sockets to this device.
    Device(String),
}

impl Resolved {
    pub fn label(&self) -> String {
        match self {
            Resolved::Direct => "direct".into(),
            Resolved::Socks(u) => format!("SOCKS {}", u.trim_start_matches("socks5h://")),
            Resolved::HttpProxy(u) => format!("proxy {}", u.trim_start_matches("http://")),
            Resolved::Device(d) => format!("device {d}"),
        }
    }
}

pub fn is_onion(host: &str) -> bool {
    host.ends_with(".onion")
}
pub fn is_i2p(host: &str) -> bool {
    host.ends_with(".i2p")
}

/// `127.0.0.1:1080`, `socks5://…` or `socks5h://…` → `socks5h://host:port` (remote DNS, no leak).
pub fn socks_url(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    let rest = t.strip_prefix("socks5h://").or_else(|| t.strip_prefix("socks5://")).unwrap_or(t);
    if rest.is_empty() || rest.contains('/') || !rest.contains(':') {
        return Err(format!("'{raw}' is not a SOCKS address (host:port)"));
    }
    Ok(format!("socks5h://{rest}"))
}

/// Pick the route for a URL. `tor_socks` is the live Tor SOCKS address, if any.
pub fn resolve(s: &WebSettings, purpose: Purpose, url: &Url, tor_socks: Option<&str>) -> Result<Resolved, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("only http and https URLs can be fetched (got {}:)", url.scheme()));
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let tor = || -> Result<String, String> {
        socks_url(tor_socks.ok_or("Tor is not running: start it in the Web column's settings (no root needed)")?)
    };
    if is_onion(&host) {
        if !s.allow_onion {
            return Err("this is a .onion address: turn on \"Allow .onion\" in the Web settings first".into());
        }
        return Ok(Resolved::Socks(tor()?));
    }
    if is_i2p(&host) {
        if !s.allow_i2p {
            return Err("this is a .i2p address: turn on \"Allow .i2p\" in the Web settings first".into());
        }
        return Ok(Resolved::HttpProxy(format!("http://{}", s.i2p_proxy.trim().trim_start_matches("http://"))));
    }
    match s.routes.get(purpose) {
        RouteChoice::Direct => Ok(Resolved::Direct),
        RouteChoice::Tor => Ok(Resolved::Socks(tor()?)),
        RouteChoice::Socks => Ok(Resolved::Socks(socks_url(&s.socks_url)?)),
        RouteChoice::Interface => {
            let d = s.interface.trim();
            if d.is_empty() {
                return Err("choose the VPN interface for this route in the Web settings".into());
            }
            Ok(Resolved::Device(d.to_string()))
        }
    }
}

fn host_port(u: &str) -> Option<String> {
    let rest = u.split("://").nth(1).unwrap_or(u);
    Some(rest.rsplit_once('@').map(|(_, h)| h).unwrap_or(rest).trim_end_matches('/').to_string())
}

/// Is the proxy accepting connections?
pub fn proxy_up(addr: &str) -> bool {
    let Some(hp) = host_port(addr) else { return false };
    let Ok(mut addrs) = hp.to_socket_addrs() else { return false };
    addrs.any(|a: SocketAddr| TcpStream::connect_timeout(&a, Duration::from_millis(1500)).is_ok())
}

/// Addresses of a network device, from getifaddrs (empty when the device is down or gone).
pub fn device_addrs(dev: &str) -> Vec<std::net::IpAddr> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy();
            if name == dev && !ifa.ifa_addr.is_null() && (ifa.ifa_flags & libc::IFF_UP as u32) != 0 {
                match (*ifa.ifa_addr).sa_family as i32 {
                    libc::AF_INET => {
                        let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                        out.push(std::net::IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr))));
                    }
                    libc::AF_INET6 => {
                        let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                        out.push(std::net::IpAddr::V6(std::net::Ipv6Addr::from(sa.sin6_addr.s6_addr)));
                    }
                    _ => {}
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// The device an ordinary (unbound, unproxied) connection to the internet leaves
/// through, asked of the kernel with a connected UDP socket (no packet is sent).
/// This follows policy routing, so a wg-quick full tunnel reports its wg device.
pub fn direct_device() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:53").ok()?;
    let local = sock.local_addr().ok()?.ip();
    let mut found = None;
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                if std::net::IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr))) == local {
                    found = Some(std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned());
                    break;
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    found
}

/// Network devices that look like VPNs, for the settings menu.
pub fn vpn_devices() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.retain(|n| ["wg", "tun", "tap", "ppp", "proton", "mullvad", "nordlynx", "tailscale", "zt", "ipsec", "utun"].iter().any(|p| n.starts_with(p)));
    v.sort();
    v
}

/// The fail-closed check before a route is used.
pub fn check(r: &Resolved) -> Result<(), String> {
    match r {
        Resolved::Direct => Ok(()),
        Resolved::Socks(u) | Resolved::HttpProxy(u) => {
            if proxy_up(u) {
                Ok(())
            } else {
                Err(format!("{} is not accepting connections, so nothing was sent (no fallback to direct)", r.label()))
            }
        }
        Resolved::Device(d) => {
            if device_addrs(d).is_empty() {
                Err(format!("network device {d} is down or has no address, so nothing was sent (no fallback to direct)"))
            } else {
                Ok(())
            }
        }
    }
}

/// An HTTP client that only goes the resolved way. Redirects are not followed (callers re-resolve each hop).
pub fn client(r: &Resolved, timeout: Duration) -> Result<reqwest::Client, String> {
    let b = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0");
    let b = match r {
        Resolved::Direct => b.no_proxy(),
        Resolved::Socks(u) | Resolved::HttpProxy(u) => b.proxy(reqwest::Proxy::all(u).map_err(|e| e.to_string())?),
        Resolved::Device(d) => b.no_proxy().interface(d),
    };
    b.build().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn hidden_services_are_opt_in_and_never_direct() {
        let mut s = WebSettings::default();
        let onion = u("http://2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion/");
        assert!(resolve(&s, Purpose::Browse, &onion, Some("127.0.0.1:19050")).unwrap_err().contains("Allow .onion"));
        s.allow_onion = true;
        assert!(resolve(&s, Purpose::Browse, &onion, None).unwrap_err().contains("Tor is not running"));
        assert_eq!(resolve(&s, Purpose::Browse, &onion, Some("127.0.0.1:19050")).unwrap(), Resolved::Socks("socks5h://127.0.0.1:19050".into()));
        let eep = u("http://stats.i2p/");
        assert!(resolve(&s, Purpose::Browse, &eep, None).is_err());
        s.allow_i2p = true;
        assert_eq!(resolve(&s, Purpose::Browse, &eep, None).unwrap(), Resolved::HttpProxy("http://127.0.0.1:4444".into()));
    }

    #[test]
    fn routes_per_purpose() {
        let mut s = WebSettings { socks_url: "10.64.0.1:1080".into(), interface: "wg0".into(), ..Default::default() };
        s.routes = Routes { search: RouteChoice::Tor, browse: RouteChoice::Direct, download: RouteChoice::Socks, torrent: RouteChoice::Interface };
        let x = u("https://example.com/file.zip");
        assert_eq!(resolve(&s, Purpose::Search, &x, Some("127.0.0.1:9050")).unwrap(), Resolved::Socks("socks5h://127.0.0.1:9050".into()));
        assert_eq!(resolve(&s, Purpose::Browse, &x, None).unwrap(), Resolved::Direct);
        assert_eq!(resolve(&s, Purpose::Download, &x, None).unwrap(), Resolved::Socks("socks5h://10.64.0.1:1080".into()));
        assert_eq!(resolve(&s, Purpose::Torrent, &x, None).unwrap(), Resolved::Device("wg0".into()));
        assert!(resolve(&s, Purpose::Search, &x, None).is_err(), "Tor route without Tor fails closed");
        assert!(resolve(&s, Purpose::Browse, &u("file:///etc/passwd"), None).is_err());
        assert!(socks_url("socks5://user:pw@h:1").is_ok());
        assert!(socks_url("nonsense").is_err());
    }

    #[test]
    fn checks_fail_closed() {
        assert!(check(&Resolved::Socks("socks5h://127.0.0.1:1".into())).unwrap_err().contains("no fallback"));
        assert!(check(&Resolved::Device("no-such-dev0".into())).unwrap_err().contains("no fallback"));
        assert!(!device_addrs("lo").is_empty());
        assert!(check(&Resolved::Device("lo".into())).is_ok());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(check(&Resolved::Socks(format!("socks5h://{}", l.local_addr().unwrap()))).is_ok());
    }
}
