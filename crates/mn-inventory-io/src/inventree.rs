//! InvenTree (§3.15.10): pull parts and stock totals from an InvenTree
//! server, and push this stockroom's counts back for linked parts. Uses an
//! site-specific API token (`Authorization: Token …`). The stockroom links
//! each remote part to a local SKU by site address and remote primary key.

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
    let mut seen = std::collections::HashSet::new();
    while out.len() < max {
        let mut page_url = reqwest::Url::parse(&format!("{}/api/part/", base(url))).map_err(|_| "invalid InvenTree URL")?;
        page_url.query_pairs_mut().append_pair("limit", "100").append_pair("offset", &offset.to_string()).append_pair("search", search);
        let v = get(client, page_url.as_str(), token).await?;
        let rows = v["results"].as_array().or(v.as_array()).ok_or("invalid InvenTree part list")?;
        if rows.iter().any(|row| !num(&row["in_stock"]).or_else(|| num(&row["total_in_stock"])).is_some_and(|n| n.is_finite() && n >= 0.0)
            || !row["pk"].as_i64().is_some_and(|id| id > 0)) {
            return Err("invalid InvenTree part ID or stock total".into());
        }
        let (page, count) = parse_parts(&v);
        let n = page.len();
        if page.iter().any(|p| !seen.insert(p.pk)) {
            return Err("InvenTree returned a duplicate part while paging; retry the pull".into());
        }
        if n == 0 && count.is_some_and(|total| total > offset as i64) {
            return Err("InvenTree returned an incomplete part list".into());
        }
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
    let rows = v["results"].as_array().or(v.as_array()).ok_or("invalid InvenTree stock list")?;
    if !v["next"].is_null() || v.get("count").is_some_and(|count| count.as_u64() != Some(rows.len() as u64)) {
        return Err("incomplete InvenTree stock list; count cancelled".into());
    }
    rows.iter().map(|s| {
        if s.get("part").is_some_and(|value| value.as_i64() != Some(part)) {
            return Err("InvenTree returned stock for a different part".into());
        }
        Ok(ItStock {
            pk: s["pk"].as_i64().filter(|pk| *pk > 0).ok_or("invalid stock item ID")?,
            quantity: num(&s["quantity"]).filter(|q| q.is_finite() && *q >= 0.0).ok_or("invalid stock quantity")?,
            location: s["location_name"].as_str().or(s["location_detail"]["name"].as_str()).map(str::to_string),
        })
    }).collect()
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

    #[tokio::test]
    async fn purchase_lookup_and_partial_order() {
        let site = crate::testserver::serve(std::sync::Arc::new(|req: &crate::testserver::Req| {
            let body = serde_json::from_slice::<Value>(&req.body).unwrap_or_default();
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/api/company/part/?part=1&limit=2") => (200, json!({"count": 1, "results": [{"part":1, "supplier":3, "pk":8}]}).to_string()),
                ("GET", "/api/company/part/?part=2&limit=2") => (200, json!({"count": 2, "results": [{"part":2, "supplier":3, "pk":9}]}).to_string()),
                ("POST", "/api/order/po/") if body["supplier"] == 3 => (201, r#"{"pk":42}"#.into()),
                ("POST", "/api/order/po-line/") if body == json!({"order":42,"part":8,"quantity":4.0}) => (400, "{}".into()),
                _ => (404, "{}".into()),
            }
        })).await;
        let client = reqwest::Client::new();
        assert_eq!(purchase_supplier(&client, &site, "test", 1).await.unwrap(), Some((3,8)));
        assert_eq!(purchase_supplier(&client, &site, "test", 2).await.unwrap(), None);
        use mn_inventory::purchase::{Draft, Line};
        let draft = Draft { id: "test".into(), site, supplier: 3, status: "draft".into(), detail: String::new(),
            lines: vec![Line { sku: "R1".into(), supplier_part: 8, quantity: 4.0 }] };
        let failure = create_purchase(&client, &draft, "test").await.unwrap_err();
        assert!(failure.contains("PO 42, line R1: HTTP 400"), "{failure}");
    }

    #[test]
    fn invalid_batch_rolls_back_rows_and_stock_events() {
        use mn_inventory::{Inventory, PartInput};
        let mut db = Inventory::in_memory().unwrap();
        let part = PartInput { sku: "TEST".into(), name: "Test".into(), category: "misc".into(), ..Default::default() };
        let rows = [(1, part.clone(), 3.0), (2, part, -1.0)];
        assert!(db.import_inventree_batch("site", rows, false).is_err());
        assert!(db.inventree_counts("site").unwrap().is_empty());
        assert!(db.find_part("TEST").unwrap().is_none());
        assert!(db.take_events().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_sites_reuse_ids_without_sharing_credentials_or_stock() {
        use mn_inventory::{Inventory, PartInput};
        use std::sync::{Arc, Mutex};

        async fn site(key: &'static str, qty: f64) -> (String, Arc<Mutex<Vec<f64>>>) {
            let writes = Arc::new(Mutex::new(Vec::new()));
            let captured = writes.clone();
            let url = crate::testserver::serve(Arc::new(move |r| {
                if !r.headers.lines().any(|line| line == format!("authorization: token {key}")) {
                    return (401, "{}".into());
                }
                let data = match (r.method.as_str(), r.path.as_str()) {
                    ("GET", "/api/part/?limit=100&offset=0&search=A%26B") =>
                        json!([{"pk": 7, "IPN": "PART", "name": "Part", "in_stock": qty}]),
                    ("GET", "/api/stock/?part=7&limit=200") =>
                        json!({"count": 1, "results": [{"pk": 3, "part": 7, "quantity": qty}]}),
                    ("POST", "/api/stock/count/") => {
                        let body: Value = serde_json::from_slice(&r.body).unwrap();
                        assert_eq!(body["items"][0]["pk"], 3);
                        captured.lock().unwrap().push(body["items"][0]["quantity"].as_f64().unwrap());
                        json!({})
                    }
                    _ => return (404, "{}".into()),
                };
                (200, data.to_string())
            })).await;
            (url, writes)
        }

        let (a, writes_a) = site("key-a", 3.0).await;
        let (b, writes_b) = site("key-b", 12.0).await;
        let client = reqwest::Client::new();
        let mut db = Inventory::in_memory().unwrap();
        for (url, token) in [(&a, "key-a"), (&b, "key-b")] {
            let p = parts(&client, url, token, "A&B", 100).await.unwrap().pop().unwrap();
            let input = PartInput { sku: p.sku(), name: p.name, category: "misc".into(), ..Default::default() };
            let (sku, new, qty) = db.import_inventree(url, p.pk, input.clone(), p.in_stock, false).unwrap();
            assert!(new);
            assert_eq!(db.import_inventree(url, p.pk, input, 99.0, false).unwrap(), (sku, false, qty));
        }
        for (url, token) in [(&a, "key-a"), (&b, "key-b")] {
            let linked = db.inventree_counts(url).unwrap();
            assert_eq!(linked.len(), 1);
            let (_, pk, qty) = &linked[0];
            let items = stock_items(&client, url, token, *pk).await.unwrap();
            count(&client, url, token, items[0].pk, *qty, "test").await.unwrap();
        }
        assert_eq!(*writes_a.lock().unwrap(), vec![3.0]);
        assert_eq!(*writes_b.lock().unwrap(), vec![12.0]);
        assert!(parts(&client, &b, "key-a", "", 1).await.is_err());
    }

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

/// Resolve only unambiguous supplier mappings. Multiple offers require manual sourcing.
pub async fn purchase_supplier(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    part: i64,
) -> Result<Option<(i64, i64)>, String> {
    let data = get(
        client,
        &format!("{}/api/company/part/?part={part}&limit=2", base(url)),
        token,
    )
    .await?;
    let rows = data
        .as_array()
        .or(data["results"].as_array())
        .ok_or("Invalid supplier part list")?;
    if rows.len() != 1 || !data["next"].is_null() || data["count"].as_u64().is_some_and(|n| n != 1)
    {
        return Ok(None);
    }
    let row = &rows[0];
    if row["part"].as_i64() != Some(part) {
        return Err("Supplier part belongs to a different part".into());
    }
    Ok(row["supplier"]
        .as_i64()
        .filter(|n| *n > 0)
        .zip(row["pk"].as_i64().filter(|n| *n > 0)))
}

pub async fn create_purchase(
    client: &reqwest::Client,
    draft: &mn_inventory::purchase::Draft,
    token: &str,
) -> Result<i64, String> {
    let post = |path: &str, body: Value| {
        auth(client.post(format!("{}{path}", base(&draft.site))), token)
            .json(&body)
            .send()
    };
    let order: Value = post(
        "/api/order/po/",
        json!({"supplier":draft.supplier,"description":format!("Maker's Notebook {}", draft.id)}),
    )
    .await
    .map_err(|e| e.to_string())?
    .error_for_status()
    .map_err(|e| e.to_string())?
    .json()
    .await
    .map_err(|e| e.to_string())?;
    let pk = order["pk"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or("Missing purchase order ID")?;
    for line in &draft.lines {
        let response = post(
            "/api/order/po-line/",
            json!({"order":pk,"part":line.supplier_part,"quantity":line.quantity}),
        )
        .await
        .map_err(|e| format!("Check remote PO {pk}, line {}: {e}", line.sku))?;
        if !response.status().is_success() {
            return Err(format!(
                "Check remote PO {pk}, line {}: HTTP {}",
                line.sku,
                response.status()
            ));
        }
    }
    Ok(pk)
}
