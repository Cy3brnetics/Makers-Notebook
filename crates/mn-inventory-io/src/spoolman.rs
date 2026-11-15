//! Spoolman (§3.15.8): import spools from a Spoolman server and report
//! filament use back to it. Spools stay linked by Spoolman id.

use mn_inventory::spool::SpoolInput;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SmSpool {
    pub id: i64,
    pub name: String,
    pub material: String,
    pub vendor: Option<String>,
    pub color_hex: Option<String>,
    pub diameter_mm: Option<f64>,
    pub initial_g: f64,
    pub remaining_g: f64,
    pub tare_g: Option<f64>,
    pub location: Option<String>,
    pub archived: bool,
}

impl SmSpool {
    pub fn to_input(&self) -> SpoolInput {
        SpoolInput {
            material: if self.material.is_empty() { "PLA".into() } else { self.material.clone() },
            brand: self.vendor.clone(),
            color_name: Some(self.name.clone()).filter(|n| !n.is_empty()),
            color_hex: self.color_hex.clone(),
            diameter_mm: self.diameter_mm,
            initial_g: self.initial_g.max(1.0),
            remaining_g: Some(self.remaining_g.max(0.0)),
            tare_g: self.tare_g,
            nfc_uid: None,
            location: self.location.clone(),
            external_id: Some(external_id(self.id)),
        }
    }
}

pub fn external_id(id: i64) -> String {
    format!("spoolman:{id}")
}

pub fn parse_spools(v: &Value) -> Result<Vec<SmSpool>, String> {
    let a = v.as_array().ok_or("Spoolman: expected a list of spools")?;
    Ok(a.iter()
        .filter_map(|s| {
            let f = &s["filament"];
            let initial = s["initial_weight"].as_f64().or_else(|| f["weight"].as_f64()).unwrap_or(1000.0);
            let remaining = s["remaining_weight"].as_f64().unwrap_or_else(|| initial - s["used_weight"].as_f64().unwrap_or(0.0));
            let hex = f["color_hex"].as_str().map(|h| h.trim_start_matches('#').chars().take(6).collect::<String>()).filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
            Some(SmSpool {
                id: s["id"].as_i64()?,
                name: f["name"].as_str().unwrap_or("").to_string(),
                material: f["material"].as_str().unwrap_or("").to_uppercase(),
                vendor: f["vendor"]["name"].as_str().map(str::to_string),
                color_hex: hex,
                diameter_mm: f["diameter"].as_f64(),
                initial_g: initial,
                remaining_g: remaining,
                tare_g: s["spool_weight"].as_f64().or_else(|| f["spool_weight"].as_f64()),
                location: s["location"].as_str().filter(|l| !l.is_empty()).map(str::to_string),
                archived: s["archived"].as_bool().unwrap_or(false),
            })
        })
        .collect())
}

fn base(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

pub async fn spools(client: &reqwest::Client, url: &str) -> Result<Vec<SmSpool>, String> {
    let r = client.get(format!("{}/api/v1/spool", base(url))).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("Spoolman: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Spoolman: HTTP {}", r.status()));
    }
    parse_spools(&r.json().await.map_err(|e| format!("Spoolman: {e}"))?)
}

/// Record `grams` used on a Spoolman spool.
pub async fn use_weight(client: &reqwest::Client, url: &str, id: i64, grams: f64) -> Result<(), String> {
    let r = client.put(format!("{}/api/v1/spool/{id}/use", base(url))).json(&json!({ "use_weight": grams })).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("Spoolman: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Spoolman: HTTP {}", r.status()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn imports_and_reports_use() {
        let url = crate::testserver::serve(std::sync::Arc::new(|r: &crate::testserver::Req| match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/api/v1/spool") => (200, json!([
                {"id": 7, "filament": {"name": "Galaxy Black", "material": "pla", "vendor": {"name": "Prusament"}, "color_hex": "1A1A1A", "diameter": 1.75, "weight": 1000.0, "spool_weight": 201.0},
                 "remaining_weight": 612.5, "location": "Dry box", "archived": false},
                {"id": 8, "filament": {"material": "PETG", "weight": 750.0}, "used_weight": 50.0, "archived": true}
            ]).to_string()),
            ("PUT", "/api/v1/spool/7/use") if String::from_utf8_lossy(&r.body).contains("\"use_weight\":12.5") => (200, "{}".into()),
            _ => (404, "{}".into()),
        }))
        .await;
        let c = reqwest::Client::new();
        let s = spools(&c, &url).await.unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].material.as_str(), s[0].remaining_g, s[0].tare_g, s[0].color_hex.as_deref()), ("PLA", 612.5, Some(201.0), Some("1A1A1A")));
        assert_eq!(s[1].remaining_g, 700.0);
        assert!(s[1].archived);
        let i = s[0].to_input();
        assert_eq!((i.external_id.as_deref(), i.brand.as_deref()), (Some("spoolman:7"), Some("Prusament")));
        use_weight(&c, &url, 7, 12.5).await.unwrap();
        assert!(use_weight(&c, &url, 99, 1.0).await.is_err());
    }
}
