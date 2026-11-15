//! Pick-to-light (§3.15.7): light the LEDs of storage bins through a WLED
//! controller's JSON API (`POST /json/state`). Bins store their LED index.
//! Indicator LEDs only: no power, heater, motor or relay outputs are touched.

use serde_json::{json, Value};
use std::time::Duration;

fn url(host: &str, path: &str) -> String {
    let h = host.trim().trim_end_matches('/');
    if h.starts_with("http://") || h.starts_with("https://") {
        format!("{h}{path}")
    } else {
        format!("http://{h}{path}")
    }
}

/// `#RRGGBB` or `RRGGBB` → `RRGGBB` (default green).
pub fn color(c: Option<&str>) -> String {
    let h = c.unwrap_or("00FF00").trim_start_matches('#').to_uppercase();
    if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        h
    } else {
        "00FF00".into()
    }
}

/// The state body that turns all LEDs off, then lights `leds` (index, RRGGBB).
pub fn state_body(count: u32, leds: &[(u32, String)]) -> Value {
    let mut i: Vec<Value> = vec![json!(0), json!(count), json!("000000")];
    for (idx, c) in leds {
        i.push(json!(idx));
        i.push(json!(c));
    }
    json!({ "on": true, "bri": 255, "seg": [{ "id": 0, "fx": 0, "i": i }] })
}

async fn led_count(client: &reqwest::Client, host: &str) -> Result<u32, String> {
    let v: Value = client.get(url(host, "/json/info")).timeout(Duration::from_secs(5)).send().await.map_err(|e| format!("WLED: {e}"))?.json().await.map_err(|e| format!("WLED: {e}"))?;
    v["leds"]["count"].as_u64().map(|n| n as u32).ok_or_else(|| "WLED: no LED count in /json/info (is this a WLED controller?)".into())
}

/// Light exactly these LEDs (all others off). Indexes past the strip are refused.
pub async fn show(client: &reqwest::Client, host: &str, leds: &[(u32, String)]) -> Result<u32, String> {
    let n = led_count(client, host).await?;
    if let Some((i, _)) = leds.iter().find(|(i, _)| *i >= n) {
        return Err(format!("LED {i} is past the end of the strip ({n} LEDs)"));
    }
    let r = client.post(url(host, "/json/state")).json(&state_body(n, leds)).timeout(Duration::from_secs(5)).send().await.map_err(|e| format!("WLED: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("WLED: HTTP {}", r.status()));
    }
    Ok(leds.len() as u32)
}

pub async fn clear(client: &reqwest::Client, host: &str) -> Result<(), String> {
    show(client, host, &[]).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn lights_bins() {
        let host = crate::testserver::serve(std::sync::Arc::new(|r: &crate::testserver::Req| match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/json/info") => (200, json!({"leds": {"count": 60}, "name": "Shelf A"}).to_string()),
            ("POST", "/json/state") => (200, json!({"success": true}).to_string()),
            _ => (404, "{}".into()),
        }))
        .await;
        let c = reqwest::Client::new();
        assert_eq!(show(&c, &host, &[(3, color(Some("#ff0000"))), (17, color(None))]).await.unwrap(), 2);
        let last = crate::testserver::LOG.lock().unwrap().iter().rev().find(|r| r.path == "/json/state").cloned().unwrap();
        let body: Value = serde_json::from_slice(&last.body).unwrap();
        assert_eq!(body["seg"][0]["i"], json!([0, 60, "000000", 3, "FF0000", 17, "00FF00"]));
        assert!(show(&c, &host, &[(60, "00FF00".into())]).await.unwrap_err().contains("past the end"));
        clear(&c, &host).await.unwrap();
        assert_eq!(color(Some("zz")), "00FF00");
    }
}
