//! InvenTree (§3.15.10): pull parts and stock totals from an InvenTree
//! server, and push this stockroom's counts back for linked parts. Uses an
//! API token (`Authorization: Token …`). Linked parts carry
//! `params.inventree_pk`.

use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItPart {
    pub pk: i64,
    pub name: String,
    pub ipn: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub in_stock: f64,
    pub units: Option<String>,
}

impl ItPart {
    /// SKU in this stockroom: the IPN, or `IT-<pk>`.
    pub fn sku(&self) -> String {
        self.ipn.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("IT-{}", self.pk))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItStock {
    pub pk: i64,
    pub quantity: f64,
    pub location: Option<String>,
}

fn base(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

fn auth(r: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    r.header("authorization", format!("Token {token}")).header("accept", "application/json").timeout(Duration::from_secs(20))
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

pub fn parse_parts(v: &Value) -> (Vec<ItPart>, Option<i64>) {
    let rows = v["results"].as_array().or(v.as_array()).cloned().unwrap_or_default();
    let parts = rows
        .iter()
        .filter_map(|p| {
            Some(ItPart {
                pk: p["pk"].as_i64()?,
                name: p["name"].as_str().unwrap_or("").to_string(),
                ipn: p["IPN"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                description: p["description"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                category: p["category_name"].as_str().or(p["category_detail"]["name"].as_str()).map(str::to_string),
                in_stock: num(&p["in_stock"]).or_else(|| num(&p["total_in_stock"])).unwrap_or(0.0),
                units: p["units"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            })
        })
        .collect();
    (parts, v["count"].as_i64())
}

async fn get(client: &reqwest::Client, url: &str, token: &str) -> Result<Value, String> {
    let r = auth(client.get(url), token).send().await.map_err(|e| format!("InvenTree: {e}"))?;
    match r.status().as_u16() {
        200 => r.json().await.map_err(|e| format!("InvenTree: {e}")),
        401 | 403 => Err("InvenTree: the token was refused".into()),
        s => Err(format!("InvenTree: HTTP {s}")),
    }
}

/// All parts (paged, up to `max`), optionally filtered by a search term.
pub async fn parts(client: &reqwest::Client, url: &str, token: &str, search: &str, max: usize) -> Result<Vec<ItPart>, String> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let v = get(client, &format!("{}/api/part/?limit=100&offset={offset}&search={}", base(url), search.replace(' ', "%20")), token).await?;
        let (page, count) = parse_parts(&v);
        let n = page.len();
        out.extend(page);
        offset += n;
        if n == 0 || out.len() >= max || count.is_some_and(|c| offset as i64 >= c) || count.is_none() {
            break;
        }
    }
    out.truncate(max);
    Ok(out)
}

pub async fn stock_items(client: &reqwest::Client, url: &str, token: &str, part: i64) -> Result<Vec<ItStock>, String> {
    let v = get(client, &format!("{}/api/stock/?part={part}&limit=200", base(url)), token).await?;
    let rows = v["results"].as_array().or(v.as_array()).cloned().unwrap_or_default();
    Ok(rows.iter().filter_map(|s| Some(ItStock { pk: s["pk"].as_i64()?, quantity: num(&s["quantity"]).unwrap_or(0.0), location: s["location_name"].as_str().or(s["location_detail"]["name"].as_str()).map(str::to_string) })).collect())
}

/// Set the count of one InvenTree stock item (a stocktake), with a note.
pub async fn count(client: &reqwest::Client, url: &str, token: &str, stock_pk: i64, quantity: f64, note: &str) -> Result<(), String> {
    let r = auth(client.post(format!("{}/api/stock/count/", base(url))), token).json(&json!({ "items": [{ "pk": stock_pk, "quantity": quantity }], "notes": note })).send().await.map_err(|e| format!("InvenTree: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("InvenTree: stock count refused (HTTP {})", r.status()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn pulls_and_counts() {
        let url = crate::testserver::serve(std::sync::Arc::new(|r: &crate::testserver::Req| {
            if !r.headers.contains("authorization: token t0k") {
                return (401, "{}".into());
            }
            match (r.method.as_str(), r.path.as_str()) {
                ("GET", p) if p.starts_with("/api/part/?limit=100&offset=0") => (200, json!({"count": 2, "results": [
                    {"pk": 11, "name": "10k 0603", "IPN": "R-10K-0603", "description": "Resistor", "category_name": "Resistors", "in_stock": 240.0, "units": ""},
                    {"pk": 12, "name": "ESP32-C3 module", "IPN": "", "in_stock": "3"}]}).to_string()),
                ("GET", "/api/stock/?part=11&limit=200") => (200, json!({"results": [{"pk": 501, "quantity": 240.0, "location_name": "Drawer A"}]}).to_string()),
                ("POST", "/api/stock/count/") if String::from_utf8_lossy(&r.body).contains("\"pk\":501") => (201, "{}".into()),
                _ => (404, "{}".into()),
            }
        }))
        .await;
        let c = reqwest::Client::new();
        let p = parts(&c, &url, "t0k", "", 500).await.unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].sku().as_str(), p[0].in_stock, p[0].category.as_deref()), ("R-10K-0603", 240.0, Some("Resistors")));
        assert_eq!((p[1].sku().as_str(), p[1].in_stock), ("IT-12", 3.0));
        let s = stock_items(&c, &url, "t0k", 11).await.unwrap();
        assert_eq!(s, vec![ItStock { pk: 501, quantity: 240.0, location: Some("Drawer A".into()) }]);
        count(&c, &url, "t0k", 501, 230.0, "Maker's Notebook count").await.unwrap();
        assert!(parts(&c, &url, "bad", "", 10).await.unwrap_err().contains("refused"));
    }
}
