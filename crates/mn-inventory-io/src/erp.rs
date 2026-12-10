//! Single-response ERP snapshot. Mappings are JSON Pointers relative to each row.
use mn_inventory::db::ErpRow;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub rows: String,
    pub id: String,
    pub sku: String,
    pub name: String,
    pub quantity: String,
}

pub fn endpoint(raw: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| "Enter a full HTTP(S) endpoint URL")?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(
            "Use an HTTP(S) endpoint without embedded credentials, query or fragment".into(),
        );
    }
    Ok(url.to_string())
}

pub async fn preview(url: &str, token: &str, map: &Mapping) -> Result<Vec<ErpRow>, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut res = client
        .get(endpoint(url)?)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("ERP request failed: {e}"))?;
    if !res.status().is_success() {
        return Err(format!(
            "ERP returned HTTP {}. Check the endpoint and bearer token.",
            res.status()
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|_| "Could not read ERP response")?
    {
        if body.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err("ERP response exceeds 8 MiB".into());
        }
        body.extend_from_slice(&chunk);
    }
    let doc: Value = serde_json::from_slice(&body).map_err(|e| format!("Invalid ERP JSON: {e}"))?;
    let rows = doc
        .pointer(&map.rows)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Rows pointer {:?} must select an array", map.rows))?;
    let mut seen = HashSet::new();
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let error = |field: &str, path: &str| {
                format!("Row {}, {field} ({path}): missing or invalid value", i + 1)
            };
            let string = |field: &str, path: &str| {
                row.pointer(path)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| error(field, path))
            };
            let id = match row.pointer(&map.id) {
                Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => string("id", &map.id)?,
            };
            if !seen.insert(id.clone()) {
                return Err(format!("Row {} repeats external ID {id}", i + 1));
            }
            let sku = string("sku", &map.sku)?;
            if sku.len() > 80 || sku.contains(['(', ')', '\n']) {
                return Err(error(
                    "sku (max 80 bytes, no parentheses or newlines)",
                    &map.sku,
                ));
            }
            let quantity = row
                .pointer(&map.quantity)
                .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| error("nonnegative quantity", &map.quantity))?;
            Ok(ErpRow {
                id,
                sku,
                name: string("name", &map.name)?,
                quantity,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::serve;
    use std::sync::Arc;

    #[tokio::test]
    async fn authenticated_snapshot_and_repeat_import() {
        let site = serve(Arc::new(|req| {
            if !req
                .headers
                .to_lowercase()
                .contains("authorization: bearer demo")
            {
                return (401, "{}".into());
            }
            (
                200,
                r#"{"data":[{"key":7,"sku":"R1","label":"Resistor","stock":{"qty":"3.5"}}]}"#
                    .into(),
            )
        }))
        .await;
        let mut map = Mapping {
            rows: "/data".into(),
            id: "/key".into(),
            sku: "/sku".into(),
            name: "/label".into(),
            quantity: "/stock/qty".into(),
        };
        assert!(preview(&site, "wrong", &map)
            .await
            .unwrap_err()
            .contains("401"));
        let rows = preview(&site, "demo", &map).await.unwrap();
        let mut db = mn_inventory::Inventory::in_memory().unwrap();
        assert_eq!(db.import_erp(&site, &rows).unwrap(), 1);
        assert_eq!(db.import_erp(&site, &rows).unwrap(), 0);
        assert_eq!(db.import_erp("other", &rows).unwrap(), 1);
        assert_eq!(db.stock("R1").unwrap().on_hand, 3.5);
        let duplicated = vec![rows[0].clone(), rows[0].clone()];
        db.take_events();
        assert!(db.import_erp("rolled-back", &duplicated).is_err());
        assert!(db.take_events().is_empty());
        assert_eq!(db.import_erp("rolled-back", &rows).unwrap(), 1);
        map.quantity = "/missing".into();
        assert!(preview(&site, "demo", &map)
            .await
            .unwrap_err()
            .contains("Row 1"));
    }
}
