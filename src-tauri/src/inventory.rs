//! Phase 9: Tauri glue for `mn-inventory` (stockroom, BOM builds, receiving,
//! audits, spools, labels, webhooks).
//!
//! Database location (ADR 0008): `<app data>/inventory/inventory.db`, one
//! stockroom shared by every project. `"inventory": {"database": "project"}`
//! in `.maker/config.json` switches a project to `.maker/inventory.db`.
//!
//! After every change the pending inventory events go to the event bus and
//! to matching webhooks (HMAC-SHA256 signed, retried with backoff).

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_inventory::{
    audit::{AuditReport, CountItem},
    bom,
    build::{Build, Plan, ScrapStat},
    calc,
    ingest::{self, Receipt, ReceiveReport},
    label,
    msl::{ExpiryAlert, MslStatus},
    spool::{Spool, SpoolInput},
    webhook, Event, EventKind, Inventory, Location, LocationInput, Lot, LotInput, Part, PartInput, StockRow,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};

pub struct InventoryState {
    db: Mutex<Option<(PathBuf, Inventory)>>,
    app: AppHandle,
}

impl InventoryState {
    pub fn new(app: AppHandle) -> Self {
        Self { db: Mutex::new(None), app }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Where the open project's stockroom lives.
pub(crate) fn db_path(state: &AppState) -> (PathBuf, &'static str) {
    let per_project = state
        .config()
        .ok()
        .and_then(|c| c.extra.get("inventory").and_then(|i| i.get("database")).and_then(|d| d.as_str().map(str::to_string)))
        .is_some_and(|d| d == "project");
    match (per_project, state.root()) {
        (true, Ok(root)) => (root.join(".maker").join("inventory.db"), "project"),
        _ => (state.data_dir.join("inventory").join("inventory.db"), "user"),
    }
}

/// Run `f` on the stockroom, then forward any events it produced.
pub(crate) fn with<R>(state: &AppState, inv: &InventoryState, f: impl FnOnce(&mut Inventory) -> mn_inventory::Result<R>) -> CmdResult<R> {
    let (path, _) = db_path(state);
    with_path(state, inv, path, f)
}

pub(crate) fn with_path<R>(state: &AppState, inv: &InventoryState, path: PathBuf, f: impl FnOnce(&mut Inventory) -> mn_inventory::Result<R>) -> CmdResult<R> {
    let mut g = inv.db.lock().unwrap();
    if g.as_ref().is_none_or(|(p, _)| *p != path) {
        *g = Some((path.clone(), Inventory::open(&path).map_err(err)?));
    }
    let db = &mut g.as_mut().expect("opened").1;
    let out = f(db).map_err(err);
    let events = db.take_events();
    if !events.is_empty() {
        dispatch(state, &inv.app, db, &events);
    }
    out
}

fn topic(k: EventKind) -> Topic {
    match k {
        EventKind::StockChanged | EventKind::CycleCountMismatch => Topic::InventoryStockChange,
        EventKind::LowStockAlert => Topic::InventoryLowStock,
        EventKind::BomReserved => Topic::InventoryBomReserve,
        EventKind::PartScanned => Topic::InventoryPartScan,
        EventKind::SpoolDepleted => Topic::InventorySpoolDeduct,
    }
}

fn event_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:016x}", ts, h.finish())
}

fn dispatch(state: &AppState, app: &AppHandle, db: &Inventory, events: &[Event]) {
    for e in events {
        state.publish(topic(e.kind), "inventory", json!({ "event_type": e.kind.wire(), "sku": e.sku, "new_quantity": e.new_quantity, "delta": e.delta, "source": e.trigger_source }));
    }
    let deliveries = match db.deliveries(events, event_id) {
        Ok(d) => d,
        Err(e) => return eprintln!("inventory webhooks: {e}"),
    };
    for (hook, body) in deliveries {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { deliver(app, hook, body).await });
    }
}

/// POST with retries (1 s, 5 s, 30 s, 2 min, 10 min). Failures surface as a UI event.
async fn deliver(app: AppHandle, hook: webhook::Webhook, body: String) {
    use tauri::Emitter;
    let client = match reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).build() {
        Ok(c) => c,
        Err(e) => return eprintln!("webhook client: {e}"),
    };
    let sig = format!("sha256={}", webhook::sign(&hook.secret, body.as_bytes()));
    let mut attempt = 0;
    loop {
        attempt += 1;
        let r = client.post(&hook.url).header("content-type", "application/json").header("x-maker-signature", &sig).header("user-agent", "makers-notebook").body(body.clone()).send().await;
        let outcome = match r {
            Ok(resp) if resp.status().is_success() => return,
            Ok(resp) => format!("HTTP {}", resp.status()),
            Err(e) => e.to_string(),
        };
        match webhook::retry_delay_ms(attempt) {
            Some(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
            None => {
                let _ = app.emit("inventory://webhook-failed", json!({ "url": hook.url, "error": outcome, "attempts": attempt }));
                return;
            }
        }
    }
}

fn project_key(state: &AppState) -> CmdResult<String> {
    let root = state.root()?;
    let name = state.config().ok().map(|c| c.project_name).filter(|n| !n.is_empty());
    Ok(match name {
        Some(n) => format!("{n} ({})", root.display()),
        None => root.display().to_string(),
    })
}

/// Read a BOM file inside the project (4 MiB cap).
fn loader(root: &Path) -> impl Fn(&str) -> Result<String, String> + '_ {
    move |rel: &str| {
        let full = super::resolve(root, rel)?;
        let meta = std::fs::metadata(&full).map_err(|e| format!("{rel}: {e}"))?;
        if meta.len() > 4 * 1024 * 1024 {
            return Err(format!("{rel} is too large for a BOM"));
        }
        std::fs::read_to_string(&full).map_err(|e| format!("{rel}: {e}"))
    }
}

// ------------------------------------------------------------------ info

#[derive(Serialize)]
pub struct InvInfo {
    path: String,
    scope: &'static str,
    parts: usize,
    locations: usize,
}

#[tauri::command]
pub fn inventory_info(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<InvInfo> {
    let (path, scope) = db_path(&state);
    with(&state, &inv, |db| {
        Ok(InvInfo { path: path.display().to_string(), scope, parts: db.search(&Default::default(), usize::MAX)?.len(), locations: db.locations()?.len() })
    })
}

// ----------------------------------------------------------------- parts

#[tauri::command]
pub fn inventory_search(query: String, in_stock: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<StockRow>> {
    let mut f = mn_inventory::db::parse_filter(&query);
    f.in_stock = in_stock;
    with(&state, &inv, |db| db.search(&f, 500))
}

#[tauri::command]
pub fn inventory_part_upsert(part: PartInput, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Part> {
    with(&state, &inv, |db| db.upsert_part(&part))
}

#[derive(Serialize)]
pub struct PartDetail {
    stock: StockRow,
    lots: Vec<Lot>,
    msl: Vec<MslStatus>,
    ledger: Vec<Value>,
}

#[tauri::command]
pub fn inventory_part_get(sku: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<PartDetail> {
    with(&state, &inv, |db| {
        let lots = db.lots(&sku)?;
        let msl = lots.iter().filter(|l| l.quantity > 0.0).map(|l| db.msl_status(l.id)).collect::<Result<Vec<_>, _>>()?.into_iter().filter(|s| s.floor_life_h.is_some()).collect();
        Ok(PartDetail { stock: db.stock(&sku)?, lots, msl, ledger: db.ledger(&sku, 100)? })
    })
}

#[tauri::command]
pub fn inventory_part_delete(sku: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| db.delete_part(&sku))
}

#[tauri::command]
pub fn inventory_alternatives(sku: String, need: f64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<mn_inventory::alt::Alternative>> {
    with(&state, &inv, |db| db.alternatives(&sku, need))
}

/// Stock rows for every `@part-sku(...)` in a note (hover cards / BOM preview).
#[tauri::command]
pub fn inventory_refs(text: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<Value>> {
    let lines = bom::parse_markdown(&text)?;
    with(&state, &inv, |db| {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for l in lines {
            if let bom::Item::Part(bom::PartKey::Sku(s)) = &l.item {
                if seen.insert(s.clone()) {
                    out.push(match db.find_part(s)? {
                        Some(p) => json!({ "sku": s, "found": true, "stock": db.stock_row(p)? }),
                        None => json!({ "sku": s, "found": false }),
                    });
                }
            }
        }
        Ok(out)
    })
}

// -------------------------------------------------------------- stock ops

#[tauri::command]
pub fn inventory_receive(lot: LotInput, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Lot> {
    with(&state, &inv, |db| db.receive(&lot, "received"))
}

#[tauri::command]
pub fn inventory_consume(sku: String, qty: f64, reason: String, force: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    let project = project_key(&state).ok();
    let reason = if reason.trim().is_empty() { "used".to_string() } else { reason };
    with(&state, &inv, |db| db.consume(&sku, qty, &reason, project.as_deref(), force).map(|_| ()))
}

#[tauri::command]
pub fn inventory_lot_set(lot_id: i64, qty: f64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Lot> {
    with(&state, &inv, |db| db.set_lot_quantity(lot_id, qty, "manual correction"))
}

#[tauri::command]
pub fn inventory_lot_move(lot_id: i64, qty: f64, to: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Lot> {
    with(&state, &inv, |db| db.move_lot(lot_id, qty, &to))
}

// -------------------------------------------------------------- locations

#[tauri::command]
pub fn inventory_locations(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<Location>> {
    with(&state, &inv, |db| db.locations())
}

#[tauri::command]
pub fn inventory_location_upsert(location: LocationInput, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Location> {
    with(&state, &inv, |db| db.upsert_location(&location))
}

#[tauri::command]
pub fn inventory_location_delete(path: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| db.delete_location(&path))
}

// ------------------------------------------------------------ BOM, builds

#[derive(Serialize)]
pub struct BomPlan {
    plan: Plan,
    variants: Vec<String>,
}

#[tauri::command]
pub fn inventory_bom_plan(path: String, variant: Option<String>, units: u64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<BomPlan> {
    let root = state.root()?;
    let load = loader(&root);
    let flat = bom::expand(&path, variant.as_deref(), &load)?;
    let variants = bom::variants(&path, &load)?;
    with(&state, &inv, |db| Ok(BomPlan { plan: db.plan(&flat, units.max(1), None)?, variants }))
}

#[tauri::command]
pub fn inventory_build_create(path: String, variant: Option<String>, units: u64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Build> {
    let root = state.root()?;
    let flat = bom::expand(&path, variant.as_deref(), &loader(&root))?;
    let project = project_key(&state)?;
    with(&state, &inv, |db| db.create_build(&project, &path, variant.as_deref(), units, &flat))
}

#[tauri::command]
pub fn inventory_builds(all: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<Build>> {
    let project = if all { None } else { project_key(&state).ok() };
    with(&state, &inv, |db| db.builds(project.as_deref()))
}

#[tauri::command]
pub fn inventory_build_plan(id: i64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Plan> {
    with(&state, &inv, |db| db.build_plan(id))
}

#[tauri::command]
pub fn inventory_build_reserve(id: i64, allow_short: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Plan> {
    with(&state, &inv, |db| db.reserve_build(id, allow_short))
}

#[tauri::command]
pub fn inventory_build_release(id: i64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| db.release_build(id))
}

/// Mark built: consumes the parts. Returns the material cost.
#[tauri::command]
pub fn inventory_build_complete(id: i64, force: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<f64> {
    with(&state, &inv, |db| db.complete_build(id, force))
}

#[tauri::command]
pub fn inventory_build_cancel(id: i64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| db.cancel_build(id))
}

// ------------------------------------------------------- scrap and alerts

#[tauri::command]
pub fn inventory_scrap(sku: String, qty: f64, cause: String, note: Option<String>, from_stock: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<f64> {
    let project = project_key(&state).ok();
    with(&state, &inv, |db| db.record_scrap(&sku, qty, &cause, note.as_deref(), project.as_deref(), from_stock))
}

#[tauri::command]
pub fn inventory_scrap_stats(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<ScrapStat>> {
    with(&state, &inv, |db| db.scrap_stats())
}

#[derive(Serialize)]
pub struct Alerts {
    low: Vec<StockRow>,
    msl: Vec<MslStatus>,
    expiring: Vec<ExpiryAlert>,
}

#[tauri::command]
pub fn inventory_alerts(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Alerts> {
    with(&state, &inv, |db| Ok(Alerts { low: db.low_stock()?, msl: db.msl_watch()?, expiring: db.expiring(30.0)? }))
}

/// `action`: open | reseal | bake (bake needs `temp_c` and `hours`).
#[tauri::command]
pub fn inventory_msl(lot_id: i64, action: String, temp_c: Option<f64>, hours: Option<f64>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<MslStatus> {
    with(&state, &inv, |db| match action.as_str() {
        "open" => db.open_bag(lot_id),
        "reseal" => db.reseal_bag(lot_id),
        "bake" => db.log_bake(lot_id, temp_c.unwrap_or(125.0), hours.unwrap_or(24.0)),
        other => Err(mn_inventory::InvError::Invalid(format!("unknown MSL action '{other}'"))),
    })
}

// ------------------------------------------------------------------ audits

#[tauri::command]
pub fn inventory_audit_start(scope: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<(i64, Vec<CountItem>)> {
    with(&state, &inv, |db| db.start_audit(&scope))
}

#[tauri::command]
pub fn inventory_audit_count(audit_id: i64, lot_id: i64, counted: f64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| db.record_count(audit_id, lot_id, counted))
}

#[tauri::command]
pub fn inventory_audit_finish(audit_id: i64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<AuditReport> {
    with(&state, &inv, |db| db.finish_audit(audit_id))
}

// --------------------------------------------------------------- receiving

/// Parse a packing slip (CSV text) or one or more scanned barcodes (one per line).
#[tauri::command]
pub fn inventory_ingest_parse(text: String, kind: String) -> CmdResult<Vec<Receipt>> {
    match kind.as_str() {
        "csv" => ingest::parse_packing_slip(&text),
        "barcode" => {
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            let mut out = Vec::new();
            for (i, l) in lines.iter().enumerate() {
                out.push(ingest::parse_barcode(l).ok_or(format!("scan {} is not a DigiKey/Mouser DataMatrix or LCSC QR code", i + 1))?);
            }
            Ok(out)
        }
        other => Err(format!("unknown kind '{other}'")),
    }
}

/// Check receipts in. Also records a scan event per barcode line.
#[tauri::command]
pub fn inventory_ingest_commit(receipts: Vec<Receipt>, location: Option<String>, create_missing: bool, scanned: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<ReceiveReport> {
    with(&state, &inv, |db| {
        let rep = db.receive_all(&receipts, location.as_deref(), create_missing)?;
        if scanned {
            for r in &rep.received {
                db.note_scan(&r.sku, "barcode")?;
            }
        }
        Ok(rep)
    })
}

/// Look up what a scanned code refers to without receiving anything.
#[tauri::command]
pub fn inventory_scan_lookup(code: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Option<StockRow>> {
    let code = code.trim().to_string();
    with(&state, &inv, |db| {
        let part = match ingest::parse_barcode(&code) {
            Some(r) => db.match_receipt(&r)?,
            None => db.find_part(&code)?.or(db.find_by_mpn(&code)?),
        };
        match part {
            Some(p) => Ok(Some(db.note_scan(&p.sku, "scan")?)),
            None => Ok(None),
        }
    })
}

// ------------------------------------------------------------- calculators

#[tauri::command]
pub fn inventory_calc_tape(length_mm: f64, package: String, pitch_mm: Option<f64>) -> CmdResult<calc::TapeCount> {
    calc::cut_tape(length_mm, &package, pitch_mm).ok_or_else(|| format!("no standard tape pitch for '{package}': enter the pitch"))
}

#[tauri::command]
pub fn inventory_calc_scale(sample_g: f64, sample_n: u32, total_g: f64, tare_g: f64, resolution_g: f64) -> CmdResult<calc::ScaleCount> {
    calc::count_by_weight(sample_g, sample_n, total_g, tare_g, resolution_g).ok_or_else(|| "check the weights: the sample must weigh more than the tare".into())
}

// ------------------------------------------------------------------ spools

#[tauri::command]
pub fn inventory_spools(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<Spool>> {
    with(&state, &inv, |db| db.spools())
}

#[tauri::command]
pub fn inventory_spool_add(spool: SpoolInput, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Spool> {
    with(&state, &inv, |db| db.add_spool(&spool))
}

/// `action`: deduct (grams) | weigh (gross grams) | slot (slot name, empty = unload).
#[tauri::command]
pub fn inventory_spool_update(id: i64, action: String, grams: Option<f64>, slot: Option<String>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Spool> {
    with(&state, &inv, |db| match action.as_str() {
        "deduct" => {
            let s = db.deduct_spool(id, grams.unwrap_or(0.0), "manual")?;
            super::invio::spoolman_used(&inv.app, s.external_id.as_deref(), grams.unwrap_or(0.0));
            Ok(s)
        }
        "weigh" => db.weigh_spool(id, grams.unwrap_or(0.0)),
        "slot" => db.assign_slot(id, slot.as_deref()),
        other => Err(mn_inventory::InvError::Invalid(format!("unknown spool action '{other}'"))),
    })
}

// ------------------------------------------------------------------ labels

/// SVG label. `kind`: tape (needs `tape_mm`) | gridfinity (needs `units`).
#[tauri::command]
pub fn inventory_label(sku: String, kind: String, tape_mm: Option<f64>, units: Option<u32>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<String> {
    let row = with(&state, &inv, |db| db.stock(&sku))?;
    let p = &row.part;
    let title = match (&p.value_text, &p.package) {
        (Some(v), Some(pk)) => format!("{v} {pk}"),
        (Some(v), None) => v.clone(),
        _ => p.name.clone(),
    };
    let spec = [p.tolerance_pct.map(|t| format!("±{t}%")), p.voltage_v.map(|v| format!("{v} V")), p.dielectric.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let details = [p.sku.as_str(), spec.as_str()];
    match kind.as_str() {
        "tape" => label::tape_svg(tape_mm.unwrap_or(12.0), &title, &details),
        "gridfinity" => label::gridfinity_svg(units.unwrap_or(1), &title, &details),
        other => Err(format!("unknown label kind '{other}'")),
    }
}

// ---------------------------------------------------------------- webhooks

#[tauri::command]
pub fn inventory_webhooks(state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Vec<Value>> {
    with(&state, &inv, |db| Ok(db.webhooks()?.iter().map(|h| h.redacted()).collect()))
}

#[tauri::command]
pub fn inventory_webhook_add(url: String, secret: String, events: Vec<EventKind>, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<Value> {
    with(&state, &inv, |db| Ok(db.add_webhook(&url, &secret, &events)?.redacted()))
}

#[tauri::command]
pub fn inventory_webhook_set(id: i64, enabled: Option<bool>, delete: bool, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<()> {
    with(&state, &inv, |db| if delete { db.delete_webhook(id) } else { db.set_webhook_enabled(id, enabled.unwrap_or(true)) })
}

/// Send a signed test event to one webhook now; returns the HTTP status.
#[tauri::command]
pub async fn inventory_webhook_test(id: i64, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<u16> {
    let hook = with(&state, &inv, |db| Ok(db.webhooks()?.into_iter().find(|h| h.id == id)))?.ok_or("unknown webhook")?;
    let e = Event { kind: EventKind::StockChanged, ts_ms: 0, sku: "TEST".into(), mpn: None, previous_quantity: Some(0.0), new_quantity: 0.0, delta: Some(0.0), trigger_source: "test".into(), location_path: None };
    let body = webhook::payload(&e, &event_id(), &hook.secret);
    let sig = format!("sha256={}", webhook::sign(&hook.secret, body.as_bytes()));
    let r = reqwest::Client::new().post(&hook.url).header("content-type", "application/json").header("x-maker-signature", sig).body(body).timeout(std::time::Duration::from_secs(10)).send().await.map_err(err)?;
    Ok(r.status().as_u16())
}

// ----------------------------------------------------------------- export

/// Write a plain JSON snapshot of the stockroom into the project (for version control).
#[tauri::command]
pub fn inventory_export(path: String, state: State<'_, AppState>, inv: State<'_, InventoryState>) -> CmdResult<String> {
    let root = state.root()?;
    let full = super::resolve(&root, &path)?;
    let v = with(&state, &inv, |db| db.export_json())?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let tmp = full.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).map_err(err)?).map_err(err)?;
    std::fs::rename(&tmp, &full).map_err(err)?;
    Ok(path)
}

/// Called by the printer telemetry listener (`transfer.rs`) when a print
/// finishes: deduct the filament used from the spool in `slot`.
pub fn on_print_finish(app: &AppHandle, slot: &str, grams: f64) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let inv = app.state::<InventoryState>();
    let after = with(&state, &inv, |db| {
        let Some(s) = db.spools()?.into_iter().find(|s| s.slot.as_deref() == Some(slot)) else { return Ok(None) };
        let after = db.deduct_spool(s.id, grams, "on_print_finish")?;
        super::invio::spoolman_used(app, s.external_id.as_deref(), grams);
        Ok(Some((s.remaining_g, after)))
    })?;
    // An ordinary deduction raises no inventory event (only running the spool
    // empty does, and that one is already published): announce it so open
    // views reload.
    if let Some((before, s)) = after {
        let depleted = s.remaining_g < mn_inventory::spool::DEPLETED_G && before >= mn_inventory::spool::DEPLETED_G;
        if !depleted {
            state.publish(Topic::InventorySpoolDeduct, "inventory", json!({ "event_type": "spool_deduct", "sku": format!("spool:{}", s.id), "new_quantity": s.remaining_g, "delta": s.remaining_g - before, "source": "on_print_finish" }));
        }
    }
    Ok(())
}
