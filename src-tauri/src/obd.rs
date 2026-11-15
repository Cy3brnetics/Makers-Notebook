//! Phase 10: OBD-II through an ELM327/STN adapter (`mn-obd`). One vehicle at
//! a time. Live PIDs are polled by the UI; while logging is on, each poll is
//! appended to `logs/obd-<time>.csv`. Clearing codes needs `confirmed` from
//! the UI (or MCP approval) and is refused unless the car reports 0 km/h.

use super::{AppState, CmdResult};
use mn_obd::elm::Link;
use mn_obd::profile::{CustomPid, Profile};
use mn_obd::session::{Codes, Info, Vehicle};
use mn_obd::{dtc, pid};
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct ObdState {
    car: Arc<Mutex<Option<Vehicle>>>,
    log: Mutex<Option<(std::fs::File, String, Vec<String>)>>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

/// Custom PIDs from `.maker/obd/*.maker-obd-profile.json`, plus problems.
fn custom(app: &AppHandle) -> (Vec<CustomPid>, Vec<String>) {
    let mut out = Vec::new();
    let mut problems = Vec::new();
    let Ok(root) = app.state::<AppState>().root() else { return (out, problems) };
    let Ok(rd) = std::fs::read_dir(root.join(".maker").join("obd")) else { return (out, problems) };
    let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".maker-obd-profile.json")).collect();
    files.sort();
    for f in files {
        match std::fs::read_to_string(&f).map_err(err).and_then(|t| Profile::parse(&t)) {
            Ok(p) => out.extend(p.pids),
            Err(e) => problems.push(format!("{}: {e}", f.display())),
        }
    }
    (out, problems)
}

fn extra_dtcs(app: &AppHandle) -> Vec<(String, String)> {
    app.state::<AppState>().root().ok().and_then(|r| std::fs::read_to_string(r.join(".maker").join("obd").join("dtc.csv")).ok()).map(|t| dtc::load_csv(&t)).unwrap_or_default()
}

#[tauri::command]
pub fn obd_pids(app: AppHandle) -> Value {
    let (c, problems) = custom(&app);
    json!({
        "standard": pid::STANDARD.iter().map(|p| json!({ "key": p.key, "name": p.name, "unit": p.unit, "pid": p.pid, "min": p.min, "max": p.max })).collect::<Vec<_>>(),
        "custom": c.iter().map(|p| json!({ "key": p.key, "name": p.name, "unit": p.unit })).collect::<Vec<_>>(),
        "problems": problems,
    })
}

#[tauri::command]
pub async fn obd_connect(link: Link, s: State<'_, ObdState>) -> CmdResult<Info> {
    let car = s.car.clone();
    blocking(move || {
        let (v, info) = Vehicle::connect(&link).map_err(err)?;
        *car.lock().unwrap() = Some(v);
        Ok(info)
    })
    .await
}

#[tauri::command]
pub fn obd_disconnect(s: State<'_, ObdState>) {
    s.car.lock().unwrap().take();
    s.log.lock().unwrap().take();
}

fn read_keys(car: &mut Vehicle, keys: &[String], custom: &[CustomPid]) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for k in keys {
        let v = match (pid::by_key(k), custom.iter().find(|c| &c.key == k)) {
            (Some(p), _) => car.read(p).map_err(err),
            (None, Some(c)) => car.read_custom(c).map_err(err),
            _ => Err(format!("unknown PID {k}")),
        };
        out.insert(k.clone(), match v {
            Ok(x) => json!(x),
            Err(e) => json!({ "error": e }),
        });
    }
    out
}

/// Read PIDs by key (standard or custom). Errors are per key.
#[tauri::command]
pub async fn obd_read(keys: Vec<String>, app: AppHandle, s: State<'_, ObdState>) -> CmdResult<Value> {
    if keys.len() > 32 {
        return Err("at most 32 PIDs per poll".into());
    }
    let car = s.car.clone();
    let (cust, _) = custom(&app);
    let vals = blocking(move || {
        let mut g = car.lock().unwrap();
        let v = g.as_mut().ok_or("no vehicle is connected")?;
        Ok(read_keys(v, &keys, &cust))
    })
    .await?;
    if let Some((f, _, cols)) = s.log.lock().unwrap().as_mut() {
        let cells: Vec<String> = cols.iter().map(|c| vals.get(c).and_then(Value::as_f64).map(|x| x.to_string()).unwrap_or_default()).collect();
        let _ = writeln!(f, "{},{}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f"), cells.join(","));
    }
    Ok(Value::Object(vals))
}

#[tauri::command]
pub fn obd_log(enable: bool, keys: Vec<String>, state: State<'_, AppState>, s: State<'_, ObdState>) -> CmdResult<Option<String>> {
    let mut g = s.log.lock().unwrap();
    if !enable {
        return Ok(g.take().map(|(_, p, _)| p));
    }
    let rel = format!("logs/obd-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&state.root()?, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let mut f = std::fs::File::create(&full).map_err(err)?;
    writeln!(f, "time,{}", keys.join(",")).map_err(err)?;
    *g = Some((f, rel.clone(), keys));
    Ok(Some(rel))
}

#[tauri::command]
pub async fn obd_codes(app: AppHandle, s: State<'_, ObdState>) -> CmdResult<Codes> {
    let car = s.car.clone();
    let extra = extra_dtcs(&app);
    blocking(move || car.lock().unwrap().as_mut().ok_or("no vehicle is connected")?.read_codes(&extra).map_err(err)).await
}

#[tauri::command]
pub async fn obd_clear(confirmed: bool, s: State<'_, ObdState>) -> CmdResult<()> {
    let car = s.car.clone();
    blocking(move || car.lock().unwrap().as_mut().ok_or("no vehicle is connected")?.clear_codes(confirmed).map_err(err)).await
}

// ---------------------------------------------------------------- MCP side

pub fn mcp_read(app: &AppHandle, keys: &[String]) -> Result<Value, String> {
    let s = app.state::<ObdState>();
    let (cust, _) = custom(app);
    let mut g = s.car.lock().unwrap();
    let v = g.as_mut().ok_or("no vehicle is connected (connect one in Lab tools → OBD-II)")?;
    Ok(Value::Object(read_keys(v, keys, &cust)))
}

pub fn mcp_codes(app: &AppHandle) -> Result<Value, String> {
    let extra = extra_dtcs(app);
    let s = app.state::<ObdState>();
    let mut g = s.car.lock().unwrap();
    let v = g.as_mut().ok_or("no vehicle is connected (connect one in Lab tools → OBD-II)")?;
    Ok(json!(v.read_codes(&extra).map_err(err)?))
}

/// Called only after the MCP gateway's approval (StateChanging).
pub fn mcp_clear(app: &AppHandle) -> Result<Value, String> {
    let s = app.state::<ObdState>();
    let mut g = s.car.lock().unwrap();
    g.as_mut().ok_or("no vehicle is connected")?.clear_codes(true).map_err(err)?;
    Ok(json!({ "cleared": true }))
}
