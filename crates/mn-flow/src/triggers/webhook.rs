//! The local webhook gate (roadmap §3.18.3a): off by default (the flow
//! needs the `webhook` capability), loopback only, a per-trigger secret
//! token (only its SHA-256 is stored in the flow file), rate-limited.
//! The HTTP listener itself belongs to the app; it calls these helpers
//! and then [`crate::triggers::match_event`] with `on_webhook_receive` and
//! `{ flow, trigger, token, body }` (that event never goes on the bus).
//! What goes on the bus is [`bus_payload`], the one shape every
//! `on_webhook_receive` producer uses.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};

/// A new secret token and its hash. Show the token to the user once; store
/// only the hash (`token_sha256` param).
pub fn issue_token() -> (String, String) {
    let token = format!("mnf_{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let hash = hash_token(&token);
    (token, hash)
}

/// The `on_webhook_receive` bus payload, for every producer (the inventory
/// API: `via: "local-api"`; the flows listener: `via: "flows"` with the flow
/// and trigger ids): `{ hook, body, signed, via, flow?, trigger? }`. Never a
/// token, so a bus event cannot start a webhook trigger.
pub fn bus_payload(hook: &str, body: Value, via: &str, signed: bool, target: Option<(&str, &str)>) -> Value {
    let mut v = json!({ "hook": hook, "body": body, "signed": signed, "via": via });
    if let Some((flow, trigger)) = target {
        v["flow"] = json!(flow);
        v["trigger"] = json!(trigger);
    }
    v
}

pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time check of a presented token against the stored hash.
/// No hash configured: always refused.
pub fn verify_token(token: &str, sha256_hex: &str) -> bool {
    if sha256_hex.len() != 64 || token.is_empty() {
        return false;
    }
    let got = hash_token(token);
    got.bytes().zip(sha256_hex.to_ascii_lowercase().bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// Only loopback listeners are allowed: `127.0.0.0/8`, `::1`, `localhost`.
pub fn is_loopback(addr: &str) -> bool {
    if let Ok(sa) = addr.parse::<SocketAddr>() {
        return sa.ip().is_loopback();
    }
    if let Ok(ip) = addr.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    host.eq_ignore_ascii_case("localhost")
}

/// Sliding one-minute window.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    per_minute: u32,
    hits: VecDeque<u64>,
}

impl RateLimiter {
    pub fn new(per_minute: u32) -> Self {
        RateLimiter { per_minute: per_minute.max(1), hits: VecDeque::new() }
    }

    pub fn allow(&mut self, now_ms: u64) -> bool {
        while self.hits.front().is_some_and(|t| now_ms.saturating_sub(*t) >= 60_000) {
            self.hits.pop_front();
        }
        if self.hits.len() as u32 >= self.per_minute {
            return false;
        }
        self.hits.push_back(now_ms);
        true
    }
}
