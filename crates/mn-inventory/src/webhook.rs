//! Webhook payloads and signatures (§3.15.9, §4.2.6). Delivery (HTTP,
//! retries) lives in the app; this module is pure.
//!
//! Signature: `X-Maker-Signature: sha256=<hex HMAC-SHA256 of the exact body>`
//! with the webhook's secret. The body also carries `signature_hmac_sha256`
//! as the schema asks; that field is computed over the body without it.

use crate::db::{Event, EventKind, InvError, Inventory};
use hmac::{Hmac, Mac};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Webhook {
    pub id: i64,
    pub url: String,
    /// Never sent to the UI in full; see [`Webhook::redacted`].
    pub secret: String,
    pub events: Vec<EventKind>,
    pub enabled: bool,
}

impl Webhook {
    pub fn redacted(&self) -> Value {
        json!({ "id": self.id, "url": self.url, "events": self.events, "enabled": self.enabled, "secret": format!("{}…", self.secret.chars().take(4).collect::<String>()) })
    }
}

pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    m.update(body);
    m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time check of a `sha256=<hex>` header (for the inbound listener).
pub fn verify(secret: &str, body: &[u8], header: &str) -> bool {
    let Some(hex) = header.trim().strip_prefix("sha256=") else { return false };
    let Some(bytes) = (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<Vec<u8>>>() else { return false };
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("any key length");
    m.update(body);
    m.verify_slice(&bytes).is_ok()
}

fn iso(ms: i64) -> String {
    // Civil date from days since the epoch (Howard Hinnant's algorithm), UTC.
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem % 3600 / 60, rem % 60, ms.rem_euclid(1000))
}

/// The JSON body for one event; `event_id` must be unique per event.
pub fn payload(e: &Event, event_id: &str, secret: &str) -> String {
    let mut v = json!({
        "event_id": event_id,
        "event_type": e.kind.wire(),
        "timestamp_iso": iso(e.ts_ms),
        "sku": e.sku,
        "mpn": e.mpn,
        "previous_quantity": e.previous_quantity,
        "new_quantity": e.new_quantity,
        "delta": e.delta,
        "trigger_source": e.trigger_source,
        "location_path": e.location_path,
    });
    let unsigned = v.to_string();
    v["signature_hmac_sha256"] = Value::String(sign(secret, unsigned.as_bytes()));
    v.to_string()
}

/// Delay before attempt `n` (1-based) after a failure; `None` = give up.
pub fn retry_delay_ms(attempt: u32) -> Option<u64> {
    [1_000, 5_000, 30_000, 120_000, 600_000].get(attempt.saturating_sub(1) as usize).copied()
}

fn kinds(s: &str) -> Vec<EventKind> {
    serde_json::from_str(s).unwrap_or_default()
}

impl Inventory {
    pub fn add_webhook(&mut self, url: &str, secret: &str, events: &[EventKind]) -> crate::Result<Webhook> {
        let u = url.trim();
        if !(u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost") || u.starts_with("http://")) || u.len() > 2000 {
            return Err(InvError::Invalid("the URL must start with http:// or https://".into()));
        }
        if secret.len() < 16 {
            return Err(InvError::Invalid("use a secret of at least 16 characters".into()));
        }
        if events.is_empty() {
            return Err(InvError::Invalid("pick at least one event".into()));
        }
        self.conn.execute("INSERT INTO webhooks (url, secret, events, enabled) VALUES (?1,?2,?3,1)", params![u, secret, serde_json::to_string(events).expect("ser")])?;
        Ok(self.webhooks()?.pop().expect("just inserted"))
    }

    pub fn webhooks(&self) -> crate::Result<Vec<Webhook>> {
        let mut st = self.conn.prepare("SELECT id, url, secret, events, enabled FROM webhooks ORDER BY id")?;
        let v = st
            .query_map([], |r| Ok(Webhook { id: r.get(0)?, url: r.get(1)?, secret: r.get(2)?, events: kinds(&r.get::<_, String>(3)?), enabled: r.get::<_, i64>(4)? != 0 }))?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn set_webhook_enabled(&mut self, id: i64, enabled: bool) -> crate::Result<()> {
        self.conn.execute("UPDATE webhooks SET enabled = ?1 WHERE id = ?2", params![enabled as i64, id])?;
        Ok(())
    }

    pub fn delete_webhook(&mut self, id: i64) -> crate::Result<()> {
        self.conn.execute("DELETE FROM webhooks WHERE id = ?1", [id])?;
        Ok(())
    }

    /// `(webhook, body)` pairs to deliver for these events.
    pub fn deliveries(&self, events: &[Event], mut next_id: impl FnMut() -> String) -> crate::Result<Vec<(Webhook, String)>> {
        let hooks = self.webhooks()?;
        let mut out = Vec::new();
        for e in events {
            for h in hooks.iter().filter(|h| h.enabled && h.events.contains(&e.kind)) {
                out.push((h.clone(), payload(e, &next_id(), &h.secret)));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Event {
        Event { kind: EventKind::StockChanged, ts_ms: 1_700_000_000_123, sku: "R1".into(), mpn: None, previous_quantity: Some(5.0), new_quantity: 3.0, delta: Some(-2.0), trigger_source: "build #1".into(), location_path: None }
    }

    #[test]
    fn signing_matches_known_vector_and_verifies() {
        // RFC 4231 test case 2.
        assert_eq!(sign("Jefe", b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        let body = payload(&ev(), "e-1", "0123456789abcdef");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["event_type"], "inventory.stock_changed");
        assert_eq!(v["timestamp_iso"], "2023-11-14T22:13:20.123Z");
        let mut unsigned = v.clone();
        unsigned.as_object_mut().unwrap().remove("signature_hmac_sha256");
        assert_eq!(v["signature_hmac_sha256"], sign("0123456789abcdef", unsigned.to_string().as_bytes()));
        let h = format!("sha256={}", sign("0123456789abcdef", body.as_bytes()));
        assert!(verify("0123456789abcdef", body.as_bytes(), &h));
        assert!(!verify("wrong-secret-xxxxxxx", body.as_bytes(), &h));
        assert!(!verify("0123456789abcdef", b"tampered", &h));
        assert!(!verify("0123456789abcdef", body.as_bytes(), "sha256=zz"));
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn webhook_routing() {
        let (mut inv, _) = crate::db::tests::inv();
        assert!(inv.add_webhook("ftp://x", "0123456789abcdef", &[EventKind::StockChanged]).is_err());
        assert!(inv.add_webhook("https://x", "short", &[EventKind::StockChanged]).is_err());
        let h = inv.add_webhook("https://hooks.example/inv", "0123456789abcdef", &[EventKind::LowStockAlert]).unwrap();
        assert!(!h.redacted().to_string().contains("0123456789abcdef"));
        let mut n = 0;
        let d = inv.deliveries(&[ev()], || { n += 1; format!("e{n}") }).unwrap();
        assert!(d.is_empty(), "the hook did not subscribe to stock_changed");
        let low = Event { kind: EventKind::LowStockAlert, ..ev() };
        assert_eq!(inv.deliveries(&[ev(), low.clone()], || "x".into()).unwrap().len(), 1);
        inv.set_webhook_enabled(h.id, false).unwrap();
        assert!(inv.deliveries(&[low], || "x".into()).unwrap().is_empty());
        assert_eq!(retry_delay_ms(1), Some(1000));
        assert_eq!(retry_delay_ms(6), None);
    }
}
