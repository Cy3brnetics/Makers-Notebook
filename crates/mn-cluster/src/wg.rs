//! WireGuard keypair generation (`x25519-dalek`), `10.77.0.0/24` address allocation,
//! and hub/peer config file rendering (ADR 0025 §4).

use crate::{ClusterError, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};

/// WireGuard network interface name used by Maker's Notebook.
pub const WG_INTERFACE: &str = "mnwg0";

/// Default UDP listen port on the hub machine (`51877`).
pub const DEFAULT_WG_PORT: u16 = 51877;

/// Hub IPv4 address (`10.77.0.1`).
pub const HUB_IP: &str = "10.77.0.1";

/// Hub IPv4 address with `/24` prefix (`10.77.0.1/24`).
pub const HUB_CIDR: &str = "10.77.0.1/24";

/// Curve25519 key pair encoded as standard 44-character base64 strings for WireGuard.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgKeyPair {
    pub private_key: String,
    pub public_key: String,
}

impl std::fmt::Debug for WgKeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgKeyPair")
            .field("private_key", &"[REDACTED]")
            .field("public_key", &self.public_key)
            .finish()
    }
}

/// Peer descriptor for rendering the hub's `mnwg0.conf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgPeerSpec {
    pub public_key: String,
    /// Allocated node IP in `10.77.0.0/24` (e.g. `"10.77.0.2"`).
    pub ip: String,
    /// Optional `host:port` endpoint if the peer is directly reachable.
    pub endpoint: Option<String>,
}

/// Generate a fresh random WireGuard Curve25519 keypair using the OS CSPRNG.
pub fn generate_keypair() -> WgKeyPair {
    let secret = StaticSecret::random_from_rng(rand::rngs::OsRng);
    let public = PublicKey::from(&secret);
    WgKeyPair {
        private_key: B64.encode(secret.to_bytes()),
        public_key: B64.encode(public.as_bytes()),
    }
}

/// Deterministically derive a WireGuard keypair from 32 raw secret bytes.
pub fn keypair_from_secret_bytes(secret_bytes: [u8; 32]) -> WgKeyPair {
    let secret = StaticSecret::from(secret_bytes);
    let public = PublicKey::from(&secret);
    WgKeyPair {
        private_key: B64.encode(secret.to_bytes()),
        public_key: B64.encode(public.as_bytes()),
    }
}

/// Derive the base64 WireGuard public key from a base64 private key.
pub fn public_key_from_private(private_b64: &str) -> Result<String> {
    let raw = B64
        .decode(private_b64.trim())
        .map_err(|e| ClusterError::Invalid(format!("invalid WireGuard private key base64: {e}")))?;
    let bytes: [u8; 32] = raw.try_into().map_err(|_| {
        ClusterError::Invalid("WireGuard private key must decode to 32 bytes".into())
    })?;
    let secret = StaticSecret::from(bytes);
    let public = PublicKey::from(&secret);
    Ok(B64.encode(public.as_bytes()))
}

/// Allocate the next free node IPv4 address in `10.77.0.0/24` (`.2` through `.254`).
/// Hub owns `10.77.0.1`.
pub fn allocate_peer_ip(used_ips: &[String]) -> Result<String> {
    for host_octet in 2u8..=254u8 {
        let candidate = format!("10.77.0.{host_octet}");
        let taken = used_ips.iter().any(|u| {
            let clean = u.trim().split('/').next().unwrap_or("").trim();
            clean == candidate
        });
        if !taken {
            return Ok(candidate);
        }
    }
    Err(ClusterError::Invalid(
        "no free WireGuard addresses remaining in 10.77.0.0/24".into(),
    ))
}

fn strip_cidr(ip: &str) -> &str {
    ip.trim().split('/').next().unwrap_or("").trim()
}

/// Validate that the hub endpoint (`host:port`) is reachable from a remote node
/// (not empty and not a loopback address, ADR 0025 §4).
pub fn validate_hub_endpoint(endpoint: &str) -> Result<String> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err(ClusterError::Invalid(
            "hub has no reachable address for WireGuard (both behind NAT); keeping SSH tunnel"
                .into(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("127.")
        || lower.starts_with("localhost")
        || lower.starts_with("[::1]")
        || lower == "::1"
        || lower.starts_with("0.0.0.0")
    {
        return Err(ClusterError::Invalid(format!(
            "hub endpoint '{trimmed}' is a loopback or unspecified address; remote nodes cannot reach it"
        )));
    }
    if !trimmed.contains(':') {
        return Ok(format!("{trimmed}:{DEFAULT_WG_PORT}"));
    }
    Ok(trimmed.to_string())
}

/// Render the hub's WireGuard config (`<app data>/cluster/wg/mnwg0.conf`, ADR 0025 §4).
pub fn render_hub_config(
    hub_private_key: &str,
    listen_port: u16,
    peers: &[WgPeerSpec],
) -> Result<String> {
    if hub_private_key.trim().is_empty() {
        return Err(ClusterError::Invalid(
            "hub WireGuard private key must not be empty".into(),
        ));
    }
    let port = if listen_port == 0 {
        DEFAULT_WG_PORT
    } else {
        listen_port
    };
    let mut lines = vec![
        "[Interface]".to_string(),
        format!("PrivateKey = {}", hub_private_key.trim()),
        format!("Address = {HUB_CIDR}"),
        format!("ListenPort = {port}"),
    ];

    for peer in peers {
        let ip = strip_cidr(&peer.ip);
        if ip.is_empty() || peer.public_key.trim().is_empty() {
            return Err(ClusterError::Invalid(
                "peer public key and IP address are required".into(),
            ));
        }
        lines.push(String::new());
        lines.push("[Peer]".to_string());
        lines.push(format!("PublicKey = {}", peer.public_key.trim()));
        lines.push(format!("AllowedIPs = {ip}/32"));
        if let Some(ep) = peer.endpoint.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Endpoint = {ep}"));
        }
        lines.push("PersistentKeepalive = 25".to_string());
    }

    lines.push(String::new());
    Ok(lines.join("\n"))
}

/// Render a remote node's `/etc/wireguard/mnwg0.conf` (ADR 0025 §4).
pub fn render_peer_config(
    peer_private_key: &str,
    peer_ip: &str,
    hub_public_key: &str,
    hub_endpoint: &str,
) -> Result<String> {
    if peer_private_key.trim().is_empty() || hub_public_key.trim().is_empty() {
        return Err(ClusterError::Invalid(
            "peer private key and hub public key are required".into(),
        ));
    }
    let ip = strip_cidr(peer_ip);
    if !ip.starts_with("10.77.0.") || ip == HUB_IP {
        return Err(ClusterError::Invalid(format!(
            "invalid peer WireGuard IP '{peer_ip}' (expected 10.77.0.2..254)"
        )));
    }
    let endpoint = validate_hub_endpoint(hub_endpoint)?;

    let lines = [
        "[Interface]".to_string(),
        format!("PrivateKey = {}", peer_private_key.trim()),
        format!("Address = {ip}/24"),
        String::new(),
        "[Peer]".to_string(),
        format!("PublicKey = {}", hub_public_key.trim()),
        format!("AllowedIPs = {HUB_IP}/32"),
        format!("Endpoint = {endpoint}"),
        "PersistentKeepalive = 25".to_string(),
        String::new(),
    ];
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_x25519_base64_keys_and_derives_public_key() {
        let kp = generate_keypair();
        assert_eq!(B64.decode(&kp.private_key).unwrap().len(), 32);
        assert_eq!(B64.decode(&kp.public_key).unwrap().len(), 32);
        assert_eq!(
            public_key_from_private(&kp.private_key).unwrap(),
            kp.public_key
        );

        let det = keypair_from_secret_bytes([7u8; 32]);
        assert_eq!(
            public_key_from_private(&det.private_key).unwrap(),
            det.public_key
        );
    }

    #[test]
    fn allocates_10_77_0_x_addresses_starting_at_2() {
        assert_eq!(allocate_peer_ip(&[]).unwrap(), "10.77.0.2");
        let used = vec!["10.77.0.2".to_string(), "10.77.0.3/32".to_string()];
        assert_eq!(allocate_peer_ip(&used).unwrap(), "10.77.0.4");
    }

    #[test]
    fn renders_hub_and_peer_wireguard_configs_and_refuses_loopback_endpoint() {
        let hub_kp = keypair_from_secret_bytes([1u8; 32]);
        let peer_kp = keypair_from_secret_bytes([2u8; 32]);

        let hub_cfg = render_hub_config(
            &hub_kp.private_key,
            DEFAULT_WG_PORT,
            &[WgPeerSpec {
                public_key: peer_kp.public_key.clone(),
                ip: "10.77.0.2".into(),
                endpoint: Some("203.0.113.10:51820".into()),
            }],
        )
        .unwrap();
        assert!(hub_cfg.contains("[Interface]"));
        assert!(hub_cfg.contains("Address = 10.77.0.1/24"));
        assert!(hub_cfg.contains("ListenPort = 51877"));
        assert!(hub_cfg.contains("[Peer]"));
        assert!(hub_cfg.contains(&format!("PublicKey = {}", peer_kp.public_key)));
        assert!(hub_cfg.contains("AllowedIPs = 10.77.0.2/32"));
        assert!(hub_cfg.contains("PersistentKeepalive = 25"));

        let peer_cfg = render_peer_config(
            &peer_kp.private_key,
            "10.77.0.2",
            &hub_kp.public_key,
            "198.51.100.42:51877",
        )
        .unwrap();
        assert!(peer_cfg.contains("Address = 10.77.0.2/24"));
        assert!(peer_cfg.contains(&format!("PublicKey = {}", hub_kp.public_key)));
        assert!(peer_cfg.contains("AllowedIPs = 10.77.0.1/32"));
        assert!(peer_cfg.contains("Endpoint = 198.51.100.42:51877"));
        assert!(peer_cfg.contains("PersistentKeepalive = 25"));

        // Refuses empty or loopback hub endpoints (NAT / no route).
        assert!(render_peer_config(&peer_kp.private_key, "10.77.0.2", &hub_kp.public_key, "").is_err());
        assert!(render_peer_config(
            &peer_kp.private_key,
            "10.77.0.2",
            &hub_kp.public_key,
            "127.0.0.1:51877"
        )
        .is_err());
    }
}
