//! Integration tier: Spoolman import and filament deduction against a real
//! Spoolman server (tests/integration/compose.yaml).
//!   MN_IT=1 cargo test -p mn-inventory-io --test it_spoolman -- --ignored
use serde_json::{json, Value};

const URL: &str = "http://127.0.0.1:17912";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn import_and_use_weight() {
    if std::env::var("MN_IT").is_err() {
        return;
    }
    let c = reqwest::Client::new();
    // Seed through Spoolman's own API: a vendor, a filament, a spool.
    let post = |path: &'static str, body: Value| {
        let c = c.clone();
        async move {
            let r = c.post(format!("{URL}/api/v1/{path}")).json(&body).send().await.expect("spoolman reachable");
            assert!(r.status().is_success(), "{path}: {}", r.status());
            r.json::<Value>().await.unwrap()
        }
    };
    let vendor = post("vendor", json!({ "name": "Prusament IT" })).await;
    let fil = post("filament", json!({ "name": "Galaxy Black IT", "material": "PLA", "vendor_id": vendor["id"], "density": 1.24, "diameter": 1.75, "weight": 1000, "spool_weight": 201, "color_hex": "1A1A1A" })).await;
    let spool = post("spool", json!({ "filament_id": fil["id"], "location": "Shelf A2" })).await;
    let id = spool["id"].as_i64().unwrap();

    let spools = mn_inventory_io::spoolman::spools(&c, URL).await.expect("list spools");
    let s = spools.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("spool {id} not imported: {spools:?}"));
    assert_eq!(s.material, "PLA");
    assert_eq!(s.vendor.as_deref(), Some("Prusament IT"));
    assert_eq!(s.location.as_deref(), Some("Shelf A2"));
    assert!((s.remaining_g - 1000.0).abs() < 0.01, "{s:?}");

    mn_inventory_io::spoolman::use_weight(&c, URL, id, 23.5).await.expect("use weight");
    let after = mn_inventory_io::spoolman::spools(&c, URL).await.unwrap();
    let s = after.iter().find(|s| s.id == id).unwrap();
    assert!((s.remaining_g - 976.5).abs() < 0.01, "after use: {s:?}");
}
