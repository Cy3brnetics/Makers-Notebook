//! Live sourcing (§3.15.5): stock, price breaks, lead times and lifecycle
//! from distributors, with the user's own API keys. Mouser (Search API,
//! API key) and Octopart through Nexar (OAuth client credentials, GraphQL).
//! Nothing is queried until the user asks; keys are stored per user by the app.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub source: String,
    pub distributor: String,
    pub sku: Option<String>,
    pub mpn: String,
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub stock: Option<i64>,
    pub moq: Option<i64>,
    pub lead_days: Option<i64>,
    /// active | nrnd | eol | obsolete | new | unknown
    pub lifecycle: String,
    pub url: Option<String>,
    pub datasheet: Option<String>,
    pub currency: Option<String>,
    /// (quantity, unit price)
    pub breaks: Vec<(i64, f64)>,
}

impl Offer {
    /// Unit price at `qty` from the price breaks.
    pub fn price_at(&self, qty: i64) -> Option<f64> {
        self.breaks.iter().filter(|(q, _)| *q <= qty).max_by_key(|(q, _)| *q).map(|(_, p)| *p).or_else(|| self.breaks.first().map(|(_, p)| *p))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Keys {
    #[serde(default)]
    pub mouser_key: Option<String>,
    #[serde(default)]
    pub nexar_client_id: Option<String>,
    #[serde(default)]
    pub nexar_client_secret: Option<String>,
}

/// API base URLs (overridable for tests).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub mouser: String,
    pub nexar_token: String,
    pub nexar_api: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints { mouser: "https://api.mouser.com".into(), nexar_token: "https://identity.nexar.com/connect/token".into(), nexar_api: "https://api.nexar.com/graphql".into() }
    }
}

fn lifecycle(s: Option<&str>) -> String {
    let l = s.unwrap_or("").to_lowercase();
    if l.contains("not recommended") || l.contains("nrnd") {
        "nrnd"
    } else if l.contains("end of life") || l.contains("eol") || l.contains("last time buy") {
        "eol"
    } else if l.contains("obsolete") || l.contains("discontinued") {
        "obsolete"
    } else if l.contains("new") {
        "new"
    } else if l.contains("active") || l.contains("production") || l.is_empty() {
        "active"
    } else {
        "unknown"
    }
    .into()
}

/// "$1,234.50" / "1.234,50 €" → 1234.5
pub fn money(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    if t.is_empty() {
        return None;
    }
    // A comma followed by exactly two digits at the end is a decimal comma.
    let t = match t.rfind(',') {
        Some(i) if t.len() - i == 3 && !t[i..].contains('.') => t[..i].replace(['.', ','], "") + "." + &t[i + 1..],
        _ => t.replace(',', ""),
    };
    t.parse().ok()
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().ok()))
}

/// Parse a Mouser `search/partnumber` reply.
pub fn parse_mouser(v: &Value) -> Result<Vec<Offer>, String> {
    if let Some(e) = v["Errors"].as_array().and_then(|a| a.first()) {
        return Err(format!("Mouser: {}", e["Message"].as_str().unwrap_or("error")));
    }
    let parts = v["SearchResults"]["Parts"].as_array().cloned().unwrap_or_default();
    Ok(parts
        .iter()
        .map(|p| {
            let lead = p["LeadTime"].as_str().and_then(|s| {
                let n: i64 = s.split_whitespace().next()?.parse().ok()?;
                Some(if s.to_lowercase().contains("week") { n * 7 } else { n })
            });
            Offer {
                source: "mouser".into(),
                distributor: "Mouser".into(),
                sku: p["MouserPartNumber"].as_str().map(str::to_string),
                mpn: p["ManufacturerPartNumber"].as_str().unwrap_or("").to_string(),
                manufacturer: p["Manufacturer"].as_str().map(str::to_string),
                description: p["Description"].as_str().map(str::to_string),
                stock: int(&p["AvailabilityInStock"]).or_else(|| int(&p["Availability"])),
                moq: int(&p["Min"]),
                lead_days: lead,
                lifecycle: lifecycle(p["LifecycleStatus"].as_str()),
                url: p["ProductDetailUrl"].as_str().map(str::to_string),
                datasheet: p["DataSheetUrl"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                currency: p["PriceBreaks"][0]["Currency"].as_str().map(str::to_string),
                breaks: p["PriceBreaks"].as_array().map(|a| a.iter().filter_map(|b| Some((int(&b["Quantity"])?, money(b["Price"].as_str()?)?))).collect()).unwrap_or_default(),
            }
        })
        .collect())
}

pub async fn mouser(client: &reqwest::Client, ep: &Endpoints, key: &str, mpn: &str) -> Result<Vec<Offer>, String> {
    let r = client
        .post(format!("{}/api/v1/search/partnumber", ep.mouser.trim_end_matches('/')))
        .query(&[("apiKey", key)])
        .json(&json!({ "SearchByPartRequest": { "mouserPartNumber": mpn, "partSearchOptions": "Exact" } }))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Mouser: {e}"))?;
    let status = r.status();
    let v: Value = r.json().await.map_err(|e| format!("Mouser: {e}"))?;
    if !status.is_success() && v["Errors"].as_array().is_none_or(|a| a.is_empty()) {
        return Err(format!("Mouser: HTTP {status}"));
    }
    parse_mouser(&v)
}

pub const NEXAR_QUERY: &str = "query($q: String!) { supSearchMpn(q: $q, limit: 3) { results { part { mpn manufacturer { name } shortDescription bestDatasheet { url } \
sellers(authorizedOnly: true) { company { name } offers { sku inventoryLevel moq factoryLeadDays clickUrl prices { quantity price currency } } } } } } }";

/// Parse a Nexar `supSearchMpn` reply: one offer per seller offer.
pub fn parse_nexar(v: &Value) -> Result<Vec<Offer>, String> {
    if let Some(e) = v["errors"].as_array().and_then(|a| a.first()) {
        return Err(format!("Nexar: {}", e["message"].as_str().unwrap_or("error")));
    }
    let mut out = Vec::new();
    for r in v["data"]["supSearchMpn"]["results"].as_array().cloned().unwrap_or_default() {
        let p = &r["part"];
        for s in p["sellers"].as_array().cloned().unwrap_or_default() {
            for o in s["offers"].as_array().cloned().unwrap_or_default() {
                out.push(Offer {
                    source: "nexar".into(),
                    distributor: s["company"]["name"].as_str().unwrap_or("?").to_string(),
                    sku: o["sku"].as_str().map(str::to_string),
                    mpn: p["mpn"].as_str().unwrap_or("").to_string(),
                    manufacturer: p["manufacturer"]["name"].as_str().map(str::to_string),
                    description: p["shortDescription"].as_str().map(str::to_string),
                    stock: o["inventoryLevel"].as_i64(),
                    moq: o["moq"].as_i64(),
                    lead_days: o["factoryLeadDays"].as_i64(),
                    lifecycle: "unknown".into(),
                    url: o["clickUrl"].as_str().map(str::to_string),
                    datasheet: p["bestDatasheet"]["url"].as_str().map(str::to_string),
                    currency: o["prices"][0]["currency"].as_str().map(str::to_string),
                    breaks: o["prices"].as_array().map(|a| a.iter().filter_map(|b| Some((b["quantity"].as_i64()?, b["price"].as_f64()?))).collect()).unwrap_or_default(),
                });
            }
        }
    }
    Ok(out)
}

pub async fn nexar(client: &reqwest::Client, ep: &Endpoints, id: &str, secret: &str, mpn: &str) -> Result<Vec<Offer>, String> {
    let t: Value = client
        .post(&ep.nexar_token)
        .form(&[("grant_type", "client_credentials"), ("client_id", id), ("client_secret", secret), ("scope", "supply.domain")])
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Nexar sign-in: {e}"))?
        .json()
        .await
        .map_err(|e| format!("Nexar sign-in: {e}"))?;
    let token = t["access_token"].as_str().ok_or_else(|| format!("Nexar sign-in failed: {}", t["error"].as_str().unwrap_or("no token")))?;
    let v: Value = client
        .post(&ep.nexar_api)
        .bearer_auth(token)
        .json(&json!({ "query": NEXAR_QUERY, "variables": { "q": mpn } }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Nexar: {e}"))?
        .json()
        .await
        .map_err(|e| format!("Nexar: {e}"))?;
    parse_nexar(&v)
}

/// Query every configured source; errors from one source do not hide the others.
pub async fn search(client: &reqwest::Client, ep: &Endpoints, keys: &Keys, mpn: &str) -> (Vec<Offer>, Vec<String>) {
    let mut offers = Vec::new();
    let mut errors = Vec::new();
    if mpn.trim().is_empty() {
        return (offers, vec!["the part has no manufacturer part number".into()]);
    }
    if let Some(k) = keys.mouser_key.as_deref().filter(|k| !k.is_empty()) {
        match mouser(client, ep, k, mpn.trim()).await {
            Ok(o) => offers.extend(o),
            Err(e) => errors.push(e),
        }
    }
    if let (Some(i), Some(s)) = (keys.nexar_client_id.as_deref().filter(|k| !k.is_empty()), keys.nexar_client_secret.as_deref().filter(|k| !k.is_empty())) {
        match nexar(client, ep, i, s, mpn.trim()).await {
            Ok(o) => offers.extend(o),
            Err(e) => errors.push(e),
        }
    }
    if keys.mouser_key.is_none() && keys.nexar_client_id.is_none() {
        errors.push("no sourcing keys configured (Mouser API key or Nexar client id/secret)".into());
    }
    (offers, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mouser_and_nexar() {
        let m = json!({"Errors": [], "SearchResults": {"NumberOfResult": 1, "Parts": [{
            "AvailabilityInStock": "15234", "Availability": "15234 In Stock", "DataSheetUrl": "https://x/ds.pdf", "Description": "Thick Film Resistors 10K 1%",
            "Manufacturer": "YAGEO", "ManufacturerPartNumber": "RC0603FR-0710KL", "MouserPartNumber": "603-RC0603FR-0710KL", "Min": "1", "LeadTime": "8 Weeks",
            "LifecycleStatus": null, "ProductDetailUrl": "https://mouser/p", "PriceBreaks": [{"Quantity": 1, "Price": "$0.10", "Currency": "USD"}, {"Quantity": 100, "Price": "$0.012", "Currency": "USD"}, {"Quantity": 1000, "Price": "$1,005.00", "Currency": "USD"}]}]}});
        let o = &parse_mouser(&m).unwrap()[0];
        assert_eq!((o.stock, o.moq, o.lead_days, o.lifecycle.as_str()), (Some(15234), Some(1), Some(56), "active"));
        assert_eq!(o.breaks, vec![(1, 0.10), (100, 0.012), (1000, 1005.0)]);
        assert_eq!(o.price_at(250), Some(0.012));
        assert_eq!(o.price_at(1), Some(0.10));
        assert!(parse_mouser(&json!({"Errors": [{"Message": "Invalid unique identifier."}]})).unwrap_err().contains("Invalid unique"));

        let n = json!({"data": {"supSearchMpn": {"results": [{"part": {"mpn": "NE555DR", "manufacturer": {"name": "Texas Instruments"}, "shortDescription": "Timer", "bestDatasheet": {"url": "https://ti/ds"},
            "sellers": [{"company": {"name": "Digi-Key"}, "offers": [{"sku": "296-1411-1-ND", "inventoryLevel": 98000, "moq": 1, "factoryLeadDays": 42, "clickUrl": "https://dk", "prices": [{"quantity": 1, "price": 0.45, "currency": "USD"}, {"quantity": 10, "price": 0.32, "currency": "USD"}]}]}]}}]}}});
        let o = parse_nexar(&n).unwrap();
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].distributor.as_str(), o[0].stock, o[0].price_at(25)), ("Digi-Key", Some(98000), Some(0.32)));
        assert_eq!(lifecycle(Some("Not Recommended for New Designs")), "nrnd");
        assert_eq!(lifecycle(Some("End of Life")), "eol");
        assert_eq!(money("1.234,50 €"), Some(1234.5));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn queries_mock_endpoints() {
        let srv = crate::testserver::serve(std::sync::Arc::new(|req: &crate::testserver::Req| match req.path.as_str() {
            p if p.starts_with("/api/v1/search/partnumber?apiKey=mk") => (200, json!({"Errors": [], "SearchResults": {"Parts": [{"ManufacturerPartNumber": "X1", "AvailabilityInStock": "5", "PriceBreaks": []}]}}).to_string()),
            "/token" if String::from_utf8_lossy(&req.body).contains("client_secret=sec") => (200, json!({"access_token": "tok"}).to_string()),
            "/graphql" if req.headers.contains("authorization: bearer tok") => (200, json!({"data": {"supSearchMpn": {"results": []}}}).to_string()),
            _ => (401, json!({"error": "invalid_client"}).to_string()),
        }))
        .await;
        let ep = Endpoints { mouser: srv.clone(), nexar_token: format!("{srv}/token"), nexar_api: format!("{srv}/graphql") };
        let keys = Keys { mouser_key: Some("mk".into()), nexar_client_id: Some("id".into()), nexar_client_secret: Some("sec".into()) };
        let (o, e) = search(&reqwest::Client::new(), &ep, &keys, "X1").await;
        assert!(e.is_empty(), "{e:?}");
        assert_eq!(o[0].stock, Some(5));
        let bad = Keys { nexar_client_secret: Some("nope".into()), ..keys };
        let (_, e) = search(&reqwest::Client::new(), &ep, &bad, "X1").await;
        assert!(e.iter().any(|x| x.contains("Nexar sign-in failed")), "{e:?}");
    }
}
