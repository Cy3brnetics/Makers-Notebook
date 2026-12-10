//! Phase 9 integrations for the Inventory column: barcode images and the
//! webcam, distributor sourcing, Spoolman, InvenTree, PartKeepr import,
//! WLED pick-to-light, serial counting scales, NFC readers and 3D labels.
//! Protocol code is in `mn-inventory-io`.
//!
//! Keys, tokens and URLs are per user (`<app data>/inventory-integrations.json`,
//! mode 0600), never in the project. Saved sites can opt into periodic inbound refreshes for a stockroom.

use super::inventory::{with, InventoryState};
use super::transfer::write_private;
use super::{AppState, CmdResult};
use base64::Engine as _;
use mn_inventory::{label, LotInput, PartInput};
use mn_inventory_io::{barcode, inventree, nfc, partkeepr, scale, sourcing, spoolman, wled};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub erp_url: Option<String>,
    pub erp_sites: std::collections::BTreeMap<String, ErpConfig>,
    pub mouser_key: Option<String>,
    pub nexar_client_id: Option<String>,
    pub nexar_client_secret: Option<String>,
    pub spoolman_url: Option<String>,
    pub inventree_url: Option<String>,
    pub inventree_sites: std::collections::BTreeMap<String, Option<String>>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hourly_sites: std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<String>>,
    pub refresh_minutes: std::collections::BTreeMap<PathBuf, std::collections::BTreeMap<String, u64>>,
    pub inventree_legacy_site: Option<String>,
    pub inventree_token: Option<String>,
    pub wled_host: Option<String>,
    pub api_enabled: bool,
    pub api_port: Option<u16>,
    pub api_lan: bool,
    pub api_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErpConfig {
    mapping: mn_inventory_io::erp::Mapping,
    token: Option<String>,
}

fn file(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.join("inventory-integrations.json")
}

pub fn load(app: &AppHandle) -> Settings {
    let mut s: Settings = std::fs::read_to_string(file(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for (path, sites) in std::mem::take(&mut s.hourly_sites) {
        let intervals = s.refresh_minutes.entry(path).or_default();
        for site in sites { intervals.entry(site).or_insert(60); }
    }
    if s.inventree_sites.is_empty() {
        if let Some(url) = s.inventree_url.as_deref().and_then(|v| site_url(v).ok()) {
            s.inventree_sites.insert(url.clone(), s.inventree_token.take());
            s.inventree_legacy_site = Some(url.clone());
            s.inventree_url = Some(url);
        }
    }
    s
}

fn store(app: &AppHandle, s: &Settings) -> CmdResult<()> {
    write_private(&file(app), &serde_json::to_vec_pretty(s).map_err(err)?)
}

fn set(v: &str) -> bool {
    !v.trim().is_empty()
}

/// What the UI may see: URLs and hosts, and only whether each secret is set.
#[tauri::command]
pub fn inventory_integrations(app: AppHandle) -> Value {
    let s = load(&app);
    let has = |o: &Option<String>| o.as_deref().is_some_and(set);
    json!({
        "refresh_minutes": s.refresh_minutes.get(&super::inventory::db_path(&app.state::<AppState>()).0).cloned().unwrap_or_default(),
        "erp_url": s.erp_url, "erp_sites": s.erp_sites.iter().map(|(url,c)| (url,json!({"mapping": c.mapping, "authenticated": has(&c.token)}))).collect::<std::collections::BTreeMap<_,_>>(),
        "mouser": has(&s.mouser_key), "nexar": has(&s.nexar_client_id) && has(&s.nexar_client_secret),
        "spoolman_url": s.spoolman_url, "inventree_url": s.inventree_url, "inventree_sites": s.inventree_sites.keys().collect::<Vec<_>>(),
        "inventree_authenticated_sites": s.inventree_sites.iter().filter(|(_, token)| has(token)).map(|(site, _)| site).collect::<Vec<_>>(), "inventree_token": s.inventree_url.as_ref().and_then(|url| s.inventree_sites.get(url)).is_some_and(has),
        "wled_host": s.wled_host, "api_enabled": s.api_enabled, "api_port": s.api_port.unwrap_or(7319), "api_lan": s.api_lan,
        "api_token": s.api_token, "api_running": super::invapi::running(),
    })
}

/// Update settings. Empty strings clear a value; absent fields stay as they are.
#[tauri::command]
pub fn inventory_integrations_set(patch: serde_json::Map<String, Value>, app: AppHandle) -> CmdResult<Value> {
    let mut s = load(&app);
    let txt = |v: &Value| v.as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
    if let Some(url) = patch.get("erp_url") {
        let url = mn_inventory_io::erp::endpoint(url.as_str().unwrap_or(""))?;
        let mapping: mn_inventory_io::erp::Mapping = serde_json::from_value(patch.get("erp_mapping").cloned().ok_or("Enter an ERP mapping")?)
            .map_err(|e| format!("Invalid ERP mapping: {e}"))?;
        let config = s.erp_sites.entry(url.clone()).or_insert_with(|| ErpConfig { mapping: mapping.clone(), token: None });
        config.mapping = mapping;
        if let Some(value) = patch.get("erp_token") { config.token = txt(value); }
        s.erp_url = Some(url);
    }
    if let Some(v) = patch.get("inventree_url") {
        s.inventree_url = txt(v).map(|url| site_url(&url)).transpose()?;
    }
    if let Some(url) = &s.inventree_url {
        let stored = s.inventree_sites.entry(url.clone()).or_default();
        if let Some(v) = patch.get("inventree_token") {
            *stored = txt(v);
        }
        if let Some(value) = patch.get("refresh_minutes") {
            let minutes = value.as_u64().filter(|m| *m <= 1440).ok_or("use 0 to disable or 1–1440 minutes")?;
            let sites = s.refresh_minutes.entry(super::inventory::db_path(&app.state::<AppState>()).0).or_default();
            if minutes == 0 {
                sites.remove(url);
            } else {
                if stored.is_none() { return Err("save a site token first".into()); }
                sites.insert(url.clone(), minutes);
            }
        }
        if stored.is_none() {
            for sites in s.refresh_minutes.values_mut() { sites.remove(url); }
        }
    } else if patch.contains_key("inventree_token") || patch.contains_key("refresh_minutes") {
        return Err("select an InvenTree site first".into());
    }
    for (k, v) in &patch {
        match k.as_str() {
            "mouser_key" => s.mouser_key = txt(v),
            "nexar_client_id" => s.nexar_client_id = txt(v),
            "nexar_client_secret" => s.nexar_client_secret = txt(v),
            "spoolman_url" => s.spoolman_url = txt(v),
            "inventree_url" | "inventree_token" | "refresh_minutes" => {},
            "wled_host" => s.wled_host = txt(v),
            "api_port" => s.api_port = v.as_u64().map(|p| p as u16).filter(|p| *p >= 1024),
            "api_lan" => s.api_lan = v.as_bool().unwrap_or(false),
            other => return Err(format!("unknown setting '{other}'")),
        }
    }
    store(&app, &s)?;
    Ok(inventory_integrations(app))
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().user_agent("makers-notebook").build().unwrap_or_default()
}

// ---------------------------------------------------------------- barcodes

#[derive(Serialize)]
pub struct ImageScan {
    codes: Vec<barcode::Decoded>,
    receipts: Vec<mn_inventory::ingest::Receipt>,
}

/// Decode barcodes in an image: a project file (`path`) or a webcam frame (`data`, base64 PNG/JPEG).
#[tauri::command]
pub async fn inventory_decode_image(path: Option<String>, data: Option<String>, state: State<'_, AppState>) -> CmdResult<ImageScan> {
    let bytes = match (path.filter(|p| set(p)), data) {
        (Some(p), _) => std::fs::read(super::resolve(&state.root()?, p.trim())?).map_err(err)?,
        (None, Some(d)) => base64::engine::general_purpose::STANDARD.decode(d.split(',').next_back().unwrap_or("")).map_err(err)?,
        _ => return Err("give an image file or a camera frame".into()),
    };
    let codes = tauri::async_runtime::spawn_blocking(move || barcode::decode_image(&bytes)).await.map_err(err)??;
    let receipts = codes.iter().filter_map(|c| mn_inventory::ingest::parse_barcode(&c.text)).collect();
    Ok(ImageScan { codes, receipts })
}

// ---------------------------------------------------------------- sourcing

#[derive(Serialize)]
pub struct SourcingReply {
    offers: Vec<sourcing::Offer>,
    errors: Vec<String>,
}

#[tauri::command]
pub async fn inventory_sourcing(sku: String, app: AppHandle, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<SourcingReply> {
    let part = with(&state, &inv, |db| db.part(&sku))?;
    let s = load(&app);
    let keys = sourcing::Keys { mouser_key: s.mouser_key, nexar_client_id: s.nexar_client_id, nexar_client_secret: s.nexar_client_secret };
    let (offers, errors) = sourcing::search(&client(), &endpoints(), &keys, part.mpn.as_deref().unwrap_or("")).await;
    Ok(SourcingReply { offers, errors })
}

fn endpoints() -> sourcing::Endpoints {
    // Tests point these at local mocks.
    let mut e = sourcing::Endpoints::default();
    if let Ok(b) = std::env::var("MN_SOURCING_BASE") {
        e = sourcing::Endpoints { mouser: b.clone(), nexar_token: format!("{b}/token"), nexar_api: format!("{b}/graphql") };
    }
    e
}

/// Copy lifecycle, datasheet and the unit price at `qty` from an offer into the part.
#[tauri::command]
pub fn inventory_sourcing_apply(sku: String, lifecycle: Option<String>, datasheet: Option<String>, unit_cost: Option<f64>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<mn_inventory::Part> {
    with(&state, &inv, |db| {
        let p = db.part(&sku)?;
        let mut input = part_input(&p);
        if let Some(l) = lifecycle.filter(|l| ["active", "nrnd", "eol", "obsolete"].contains(&l.as_str())) {
            input.lifecycle = Some(l);
        }
        if input.datasheet_url.is_none() {
            input.datasheet_url = datasheet;
        }
        if unit_cost.is_some() {
            input.unit_cost = unit_cost;
        }
        db.upsert_part(&input)
    })
}

fn part_input(p: &mn_inventory::Part) -> PartInput {
    PartInput {
        sku: p.sku.clone(),
        mpn: p.mpn.clone(),
        manufacturer: p.manufacturer.clone(),
        name: p.name.clone(),
        category: p.category.clone(),
        package: p.package.clone(),
        description: p.description.clone(),
        datasheet_url: p.datasheet_url.clone(),
        lifecycle: Some(p.lifecycle.clone()),
        unit_cost: p.unit_cost,
        min_stock: Some(p.min_stock),
        msl: p.msl.clone(),
        value: p.value_text.clone(),
        tolerance_pct: p.tolerance_pct,
        voltage_v: p.voltage_v,
        power_w: p.power_w,
        dielectric: p.dielectric.clone(),
        fastener: match (&p.thread, p.length_mm) {
            (Some(t), Some(l)) => Some(format!("{t}x{l}")),
            _ => None,
        },
        pin_group: p.pin_group.clone(),
        params: Some(p.params.clone()),
    }
}

// ---------------------------------------------------------------- Spoolman

#[tauri::command]
pub async fn inventory_spoolman_import(app: AppHandle, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let url = load(&app).spoolman_url.ok_or("set the Spoolman address first")?;
    let list = spoolman::spools(&client(), &url).await?;
    with(&state, &inv, |db| {
        let (mut added, mut updated, mut skipped) = (0, 0, 0);
        for s in list.iter() {
            if s.archived {
                skipped += 1;
                continue;
            }
            match db.spool_by_external(&spoolman::external_id(s.id))? {
                Some(ours) => {
                    if (ours.remaining_g - s.remaining_g).abs() > 0.05 {
                        db.sync_spool_remaining(ours.id, s.remaining_g, "spoolman")?;
                        updated += 1;
                    }
                }
                None => {
                    db.add_spool(&s.to_input())?;
                    added += 1;
                }
            }
        }
        Ok(json!({ "added": added, "updated": updated, "skipped_archived": skipped }))
    })
}

/// After a deduction on a Spoolman-linked spool, report the use to Spoolman (best effort).
pub fn spoolman_used(app: &AppHandle, external_id: Option<&str>, grams: f64) {
    let Some(id) = external_id.and_then(|e| e.strip_prefix("spoolman:")).and_then(|n| n.parse::<i64>().ok()) else { return };
    let Some(url) = load(app).spoolman_url else { return };
    tauri::async_runtime::spawn(async move {
        if let Err(e) = spoolman::use_weight(&client(), &url, id, grams).await {
            eprintln!("Spoolman: {e}");
        }
    });
}

// ---------------------------------------------------------------- InvenTree

fn site_url(value: &str) -> CmdResult<String> {
    let u = reqwest::Url::parse(value.trim()).map_err(|_| "invalid InvenTree address")?;
    if !matches!(u.scheme(), "https" | "http") || !u.has_host() || !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() {
        return Err("use an HTTP(S) site address without credentials, query or fragment".into());
    }
    Ok(u.as_str().trim_end_matches('/').to_string())
}

fn inventree_cfg(app: &AppHandle, site: Option<String>) -> CmdResult<(String, String, bool)> {
    let s = load(app);
    let url = site.map(|v| site_url(&v)).transpose()?.or(s.inventree_url).ok_or("select an InvenTree site")?;
    let token = s.inventree_sites.get(&url).cloned().flatten().ok_or("set the token for this InvenTree site")?;
    let legacy = s.inventree_legacy_site.as_ref() == Some(&url);
    Ok((url, token, legacy))
}

fn inventree_client() -> CmdResult<reqwest::Client> {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(err)
}

/// Import InvenTree parts. New parts get a lot with InvenTree's stock;
/// already linked parts are left alone (their counts are reported).
#[tauri::command]
pub async fn inventory_inventree_pull(site: Option<String>, search: Option<String>, app: AppHandle, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let (url, token, legacy) = inventree_cfg(&app, site)?;
    let path = super::inventory::db_path(&state).0;
    pull_into(&state, &inv, path, url, token, legacy, search).await
}

pub fn start_refresh(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        use std::time::{Duration, Instant};
        let mut attempts = std::collections::HashMap::<_, (Instant, tokio::task::JoinHandle<()>)>::new();
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let settings = load(&app);
            let path = super::inventory::db_path(&app.state::<AppState>()).0;
            attempts.retain(|(room, site), (_, task)| !task.is_finished() ||
                settings.refresh_minutes.get(room).is_some_and(|sites| sites.contains_key(site)));
            for (site, minutes) in settings.refresh_minutes.get(&path).into_iter().flatten() {
                let key = (path.clone(), site.clone());
                if attempts.get(&key).is_some_and(|(last, task)| !task.is_finished() ||
                    last.elapsed() < Duration::from_secs(minutes.saturating_mul(60))) { continue; }
                let Some(Some(token)) = settings.inventree_sites.get(site) else { continue; };
                let (app, path, site, token) = (app.clone(), path.clone(), site.clone(), token.clone());
                let legacy = settings.inventree_legacy_site.as_ref() == Some(&site);
                let task = tokio::spawn(async move {
                    if pull_into(&app.state::<AppState>(), &app.state::<InventoryState>(), path, site.clone(), token, legacy, None).await.is_err() {
                        eprintln!("Scheduled InvenTree pull failed for {site}");
                    }
                });
                attempts.insert(key, (Instant::now(), task));
            }
        }
    });
}

async fn pull_into(state: &AppState, inv: &InventoryState, path: PathBuf, url: String, token: String, legacy: bool, search: Option<String>) -> CmdResult<Value> {
    let parts = inventree::parts(&inventree_client()?, &url, &token, search.as_deref().unwrap_or(""), usize::MAX).await?;
    super::inventory::with_path(state, inv, path, |db| {
        let (mut added, mut linked, mut differ) = (0, 0, Vec::new());
        let rows = parts.iter().map(|p| (p.pk, PartInput { sku: p.sku(), name: p.name.clone(), category: p.category.clone().map(|c| c.to_lowercase()).unwrap_or_else(|| "misc".into()), description: p.description.clone(), params: Some(json!({ "inventree_pk": p.pk })), ..Default::default() }, p.in_stock));
        let imported = db.import_inventree_batch(&url, rows, legacy)?;
        for (p, (sku, new, on)) in parts.iter().zip(imported) {
            if new { added += 1; } else { linked += 1; }
            if (on - p.in_stock).abs() > 1e-6 {
                differ.push(json!({ "sku": sku, "here": on, "inventree": p.in_stock }));
            }
        }
        Ok(json!({ "added": added, "linked": linked, "differences": differ }))
    })
}

/// Push this stockroom's on-hand counts to InvenTree for linked parts that
/// have exactly one stock item there (others are listed, not guessed).
#[tauri::command]
pub async fn inventory_inventree_push(site: Option<String>, app: AppHandle, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let (url, token, _) = inventree_cfg(&app, site)?;
    let linked = with(&state, &inv, |db| db.inventree_counts(&url))?;
    let c = inventree_client()?;
    let (mut pushed, mut skipped) = (0, Vec::new());
    for (sku, pk, qty) in linked {
        let items = inventree::stock_items(&c, &url, &token, pk).await?;
        match items.as_slice() {
            [one] if (one.quantity - qty).abs() > 1e-6 => {
                inventree::count(&c, &url, &token, one.pk, qty, "Maker's Notebook stock count").await?;
                pushed += 1;
            }
            [_] => {}
            _ => skipped.push(json!({ "sku": sku, "stock_items": items.len() })),
        }
    }
    Ok(json!({ "pushed": pushed, "skipped": skipped }))
}

// ---------------------------------------------------------------- PartKeepr

#[tauri::command]
pub fn inventory_partkeepr_import(path: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, path.trim())?).map_err(err)?;
    let parsed = partkeepr::parse(&text)?;
    with(&state, &inv, |db| {
        let (mut added, mut existing) = (0, 0);
        for r in &parsed.rows {
            if db.find_part(&r.part.sku)?.is_some() {
                existing += 1;
                continue;
            }
            db.upsert_part(&r.part)?;
            if r.quantity > 0.0 {
                db.receive(&LotInput { sku: r.part.sku.clone(), quantity: r.quantity, location: r.location.clone(), unit_cost: r.part.unit_cost, ..Default::default() }, "partkeepr import")?;
            }
            added += 1;
        }
        Ok(json!({ "added": added, "already_present": existing, "skipped": parsed.skipped }))
    })
}

// ---------------------------------------------------------------- WLED

/// Light the bins holding these parts (LED index set on the bin). Returns the bins lit.
#[tauri::command]
pub async fn inventory_light(skus: Vec<String>, color: Option<String>, app: AppHandle, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let host = load(&app).wled_host.ok_or("set the WLED controller address first")?;
    let (leds, unlit) = with(&state, &inv, |db| {
        let locs = db.locations()?;
        let mut leds = Vec::new();
        let mut unlit = Vec::new();
        for sku in &skus {
            let mut any = false;
            for lot in db.lots(sku)? {
                if let Some(l) = lot.location.as_deref().and_then(|p| locs.iter().find(|x| x.path == p)) {
                    if let Some(i) = l.led_index {
                        leds.push((i as u32, wled::color(color.as_deref())));
                        any = true;
                    }
                }
            }
            if !any {
                unlit.push(sku.clone());
            }
        }
        leds.sort();
        leds.dedup();
        Ok((leds, unlit))
    })?;
    let n = wled::show(&client(), &host, &leds).await?;
    Ok(json!({ "lit": n, "no_led": unlit }))
}

#[tauri::command]
pub async fn inventory_light_clear(app: AppHandle) -> CmdResult<()> {
    let host = load(&app).wled_host.ok_or("set the WLED controller address first")?;
    wled::clear(&client(), &host).await
}

// ---------------------------------------------------------------- scale & NFC

#[tauri::command]
pub async fn inventory_scale_read(port: String, baud: Option<u32>, command: Option<String>) -> CmdResult<scale::Reading> {
    tauri::async_runtime::spawn_blocking(move || scale::read(port.trim(), baud.unwrap_or(9600), command.as_deref(), std::time::Duration::from_secs(4))).await.map_err(err)?
}

#[tauri::command]
pub async fn inventory_nfc_read(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    let (uid, reader) = tauri::async_runtime::spawn_blocking(nfc::read_uid).await.map_err(err)??;
    let spool = with(&state, &inv, |db| db.spool_by_tag(&uid))?;
    Ok(json!({ "uid": uid, "reader": reader, "spool": spool }))
}

#[tauri::command]
pub fn inventory_spool_tag(id: i64, uid: Option<String>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<mn_inventory::spool::Spool> {
    with(&state, &inv, |db| db.set_spool_tag(id, uid.as_deref()))
}

// ---------------------------------------------------------------- 3D labels

/// Write a printable 3D label for a part to `labels/<sku>.scad` and return its path.
#[tauri::command]
pub fn inventory_label_3d(sku: String, units: Option<u32>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<String> {
    let row = with(&state, &inv, |db| db.stock(&sku))?;
    let p = &row.part;
    let title = match (&p.value_text, &p.package) {
        (Some(v), Some(pk)) => format!("{v} {pk}"),
        (Some(v), None) => v.clone(),
        _ => p.name.clone(),
    };
    let spec = [p.tolerance_pct.map(|t| format!("{t}%")), p.voltage_v.map(|v| format!("{v} V")), p.dielectric.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let text = label::label_scad(units.unwrap_or(1), &title, &[spec.as_str(), p.sku.as_str()])?;
    let name: String = p.sku.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let rel = format!("labels/{name}.scad");
    let full = super::resolve(&state.root()?, &rel)?;
    std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    std::fs::write(&full, text).map_err(err)?;
    Ok(rel)
}

#[tauri::command]
pub fn inventory_purchase_list(
    state: State<'_, AppState>,
    inv: State<'_, InventoryState>,
) -> CmdResult<Vec<mn_inventory::purchase::Draft>> {
    with(&state, &inv, |db| db.purchase_drafts())
}

#[tauri::command]
pub async fn inventory_purchase_generate(
    site: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let (site, token, _) = inventree_cfg(&app, Some(site))?;
    let path = super::inventory::db_path(&state).0;
    let (low, links) = {
        let db = mn_inventory::Inventory::open(&path).map_err(err)?;
        (
            db.low_stock().map_err(err)?,
            db.inventree_counts(&site).map_err(err)?,
        )
    };
    let client = inventree_client()?;
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    let mut skipped = Vec::new();
    for row in low {
        let sku = row.part.sku;
        if let Some((_, part, _)) = links.iter().find(|(s, _, _)| s == &sku) {
            if let Some((supplier, supplier_part)) =
                inventree::purchase_supplier(&client, &site, &token, *part).await?
            {
                groups
                    .entry(supplier)
                    .or_default()
                    .push(mn_inventory::purchase::Line {
                        sku,
                        supplier_part,
                        quantity: row.part.min_stock - row.on_hand,
                    });
                continue;
            }
        }
        skipped.push(sku);
    }
    mn_inventory::Inventory::open(&path)
        .map_err(err)?
        .save_purchase_batch(&site, groups)
        .map_err(err)?;
    Ok(skipped)
}

#[tauri::command]
pub fn inventory_purchase_discard(
    id: String,
    state: State<'_, AppState>,
    inv: State<'_, InventoryState>,
) -> CmdResult<()> {
    with(&state, &inv, |db| {
        db.purchase_transition(&id, "draft", "discarded", "")
    })
}

#[tauri::command]
pub async fn inventory_purchase_submit(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let path = super::inventory::db_path(&state).0;
    let open_db = || mn_inventory::Inventory::open(&path).map_err(err);
    let draft = open_db()?
        .purchase_drafts()
        .map_err(err)?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or("Unknown order")?;
    let (_, token, _) = inventree_cfg(&app, Some(draft.site.clone()))?;
    let client = inventree_client()?;
    open_db()?
        .purchase_transition(
            &id,
            "draft",
            "sending",
            "Check the remote site before creating another order.",
        )
        .map_err(err)?;
    let (status, detail) = match inventree::create_purchase(&client, &draft, &token).await {
        Ok(pk) => ("created", format!("Remote PO {pk}")),
        Err(e) => ("check remote", e),
    };
    open_db()?
        .purchase_transition(&id, "sending", status, &detail)
        .map_err(err)
}

#[tauri::command]
pub async fn inventory_erp_preview(site: String, app: AppHandle) -> CmdResult<Vec<mn_inventory::db::ErpRow>> {
    let site = mn_inventory_io::erp::endpoint(&site)?;
    let settings = load(&app);
    let config = settings.erp_sites.get(&site).ok_or("Save the ERP mapping first")?;
    let token = config.token.as_deref().ok_or("Enter a bearer token for this ERP endpoint")?;
    mn_inventory_io::erp::preview(&site, token, &config.mapping).await
}

#[tauri::command]
pub fn inventory_erp_import(site: String, rows: Vec<mn_inventory::db::ErpRow>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<usize> {
    let site = mn_inventory_io::erp::endpoint(&site)?;
    with(&state, &inv, |db| db.import_erp(&site, &rows))
}
