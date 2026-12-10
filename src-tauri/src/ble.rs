//! Phase 10: Bluetooth LE bench devices (meters, sensors). Scan, explore
//! GATT, stream notifications, decode them with `.maker-ble-driver.json`
//! drivers, log to CSV in the project, and publish `on_ble_value`.
//!
//! Drivers come from the app (built in), `<app data>/ble-drivers/` and the
//! project's `.maker/ble-drivers/`. Read and notify only: nothing here writes
//! to a device. Streaming starts and stops on user actions only.
//!
//! `MN_BLE_REPLAY=<file>` replaces the radio with a fake "Bluetooth DMM"
//! that plays recorded packets (tests, demos, no hardware).

use super::{AppState, CmdResult};
use mn_ble::driver::{self, Assembler, Driver, Reading};
use mn_ble::link::{self, Ble, CharInfo, Conn, Device};
use mn_events::Topic;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The open CSV log of a session: file and its project-relative path.
type Log = Arc<Mutex<Option<(std::fs::File, String)>>>;

struct Session {
    device: Device,
    conn: Arc<Conn>,
    stream: Option<CancellationToken>,
    log: Log,
}

#[derive(Default)]
pub struct BleState {
    ble: tokio::sync::Mutex<Option<Ble>>,
    sessions: Mutex<HashMap<u64, Session>>,
    next: Mutex<u64>,
    seen: Mutex<HashMap<String, Device>>,
    /// Latest decoded reading per streaming device (name → reading, when), for the MCP tool.
    latest: Arc<Mutex<HashMap<String, (serde_json::Value, std::time::Instant)>>>,
}

/// Latest readings, newest first; `device` filters by name or address. Readings older than 10 s are skipped.
pub fn latest(s: &BleState, device: Option<&str>) -> Vec<serde_json::Value> {
    let g = s.latest.lock().unwrap();
    let mut v: Vec<_> = g
        .iter()
        .filter(|(k, (r, t))| t.elapsed().as_secs() < 10 && device.is_none_or(|d| k.contains(d) || r["address"].as_str() == Some(d)))
        .map(|(_, (r, t))| { let mut r = r.clone(); r["age_ms"] = json!(t.elapsed().as_millis() as u64); r })
        .collect();
    v.sort_by_key(|r| r["age_ms"].as_u64().unwrap_or(0));
    v
}

async fn ble(s: &BleState) -> CmdResult<Ble> {
    let mut g = s.ble.lock().await;
    if g.is_none() {
        *g = Some(match std::env::var("MN_BLE_REPLAY") {
            Ok(path) => {
                let d = driver::builtin().into_iter().next().ok_or("no built-in driver")?;
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                Ble::replay(link::Replay { name: "Bluetooth DMM".into(), service: d.matcher.service.clone().unwrap_or_default(), notify: d.notify.clone(), packets: link::parse_replay(&text), interval: Duration::from_millis(300) })
            }
            Err(_) => Ble::open().await.map_err(err)?,
        });
    }
    Ok(g.clone().unwrap())
}

#[derive(Serialize, Clone)]
pub struct DriverInfo {
    id: String,
    name: String,
    source: String,
    notify: String,
}

/// All drivers: project, then user, then built in (the first with an id wins).
fn drivers(app: &AppHandle) -> (Vec<(Driver, String)>, Vec<String>) {
    let mut out: Vec<(Driver, String)> = Vec::new();
    let mut problems = Vec::new();
    let mut dirs = Vec::new();
    if let Ok(root) = app.state::<AppState>().root() {
        dirs.push((root.join(".maker").join("ble-drivers"), "project"));
    }
    dirs.push((app.state::<AppState>().data_dir.join("ble-drivers"), "user"));
    for (dir, src) in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".maker-ble-driver.json")).collect();
        files.sort();
        for f in files {
            match std::fs::read_to_string(&f).map_err(err).and_then(|t| Driver::parse(&t).map_err(err)) {
                Ok(d) if !out.iter().any(|(x, _)| x.id == d.id) => out.push((d, src.into())),
                Ok(_) => {}
                Err(e) => problems.push(format!("{}: {e}", f.display())),
            }
        }
    }
    for d in driver::builtin() {
        if !out.iter().any(|(x, _)| x.id == d.id) {
            out.push((d, "built in".into()));
        }
    }
    (out, problems)
}

#[tauri::command]
pub fn ble_drivers(app: AppHandle) -> serde_json::Value {
    let (d, problems) = drivers(&app);
    json!({ "drivers": d.iter().map(|(x, s)| DriverInfo { id: x.id.clone(), name: x.name.clone(), source: s.clone(), notify: x.notify.clone() }).collect::<Vec<_>>(), "problems": problems })
}

#[tauri::command]
pub async fn ble_scan(seconds: Option<u64>, app: AppHandle, s: State<'_, BleState>) -> CmdResult<Vec<Device>> {
    let b = ble(&s).await?;
    let ds: Vec<Driver> = drivers(&app).0.into_iter().map(|(d, _)| d).collect();
    let found = b.scan(Duration::from_secs(seconds.unwrap_or(5).clamp(1, 30)), &ds).await.map_err(err)?;
    let mut seen = s.seen.lock().unwrap();
    let st = app.state::<AppState>();
    for d in &found {
        seen.insert(d.id.clone(), d.clone());
        // Flows: one `on_ble_advertisement` per device a scan heard.
        st.publish(Topic::BleAdvertisement, "ble", json!({ "address": d.id, "name": d.name, "rssi": d.rssi, "services": d.services, "driver": d.driver }));
    }
    Ok(found)
}

#[derive(Serialize)]
pub struct Connected {
    session: u64,
    device: Device,
    characteristics: Vec<CharInfo>,
}

#[tauri::command]
pub async fn ble_connect(id: String, s: State<'_, BleState>) -> CmdResult<Connected> {
    let b = ble(&s).await?;
    let conn = b.connect(id.trim()).await.map_err(err)?;
    let characteristics = conn.characteristics().await;
    let device = s.seen.lock().unwrap().get(id.trim()).cloned().unwrap_or(Device { id: id.trim().into(), name: None, rssi: None, services: vec![], driver: None });
    let n = {
        let mut n = s.next.lock().unwrap();
        *n += 1;
        *n
    };
    s.sessions.lock().unwrap().insert(n, Session { device: device.clone(), conn: Arc::new(conn), stream: None, log: Arc::new(Mutex::new(None)) });
    Ok(Connected { session: n, device, characteristics })
}

fn conn(s: &BleState, session: u64) -> CmdResult<(Arc<Conn>, Device, Log)> {
    let g = s.sessions.lock().unwrap();
    let x = g.get(&session).ok_or("that connection is closed")?;
    Ok((x.conn.clone(), x.device.clone(), x.log.clone()))
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

#[tauri::command]
pub async fn ble_read(session: u64, uuid: String, s: State<'_, BleState>) -> CmdResult<String> {
    let (c, _, _) = conn(&s, session)?;
    c.read(&uuid).await.map(|b| hexs(&b)).map_err(err)
}

/// Stream notifications from `uuid`, decoding them with `driver` (or raw
/// only). Emits `ble://data` per packet and `ble://closed` when it ends.
#[tauri::command]
pub fn ble_stream(session: u64, uuid: String, driver_id: Option<String>, app: AppHandle, s: State<'_, BleState>) -> CmdResult<()> {
    let (c, device, log) = conn(&s, session)?;
    let drv = match driver_id.filter(|d| !d.is_empty()) {
        Some(id) => Some(drivers(&app).0.into_iter().map(|(d, _)| d).find(|d| d.id == id).ok_or(format!("no driver '{id}'"))?),
        None => None,
    };
    let cancel = CancellationToken::new();
    {
        let mut g = s.sessions.lock().unwrap();
        let x = g.get_mut(&session).ok_or("that connection is closed")?;
        if let Some(old) = x.stream.replace(cancel.clone()) {
            old.cancel();
        }
    }
    let latest = s.latest.clone();
    tauri::async_runtime::spawn(async move {
        let mut asm = Assembler::default();
        let a2 = app.clone();
        let started = std::time::Instant::now();
        let mut last_pub: Option<(String, std::time::Instant)> = None;
        let r = c
            .stream(&uuid, &cancel, |pkt| {
                let frames = match &drv {
                    Some(d) => asm.push(d.frame.as_ref(), &pkt),
                    None => vec![pkt.clone()],
                };
                for f in frames {
                    let readings: Vec<Reading> = drv.as_ref().map(|d| d.decode(&f)).unwrap_or_default();
                    let ms = started.elapsed().as_millis() as u64;
                    let _ = a2.emit("ble://data", json!({ "session": session, "ms": ms, "raw": hexs(&f), "readings": readings }));
                    if let Some((file, _)) = log.lock().unwrap().as_mut() {
                        let _ = write_row(file, ms, &f, readings.first());
                    }
                    // Events for triggers and flows: on every change, or once a second.
                    if let Some(rd) = readings.first() {
                        let dev_name = device.name.clone().unwrap_or(device.id.clone());
                        latest.lock().unwrap().insert(dev_name.clone(), (json!({ "device": dev_name, "address": device.id, "reading": rd }), std::time::Instant::now()));
                        let key = format!("{}|{}|{}", rd.text, rd.unit, rd.acdc);
                        let due = last_pub.as_ref().is_none_or(|(k, t)| *k != key || t.elapsed() >= Duration::from_secs(1));
                        if due {
                            a2.state::<AppState>().publish(Topic::BleValue, "ble", json!({ "device": device.name.clone().unwrap_or(device.id.clone()), "address": device.id, "reading": rd }));
                            last_pub = Some((key, std::time::Instant::now()));
                        }
                    }
                }
            })
            .await;
        let _ = app.emit("ble://closed", json!({ "session": session, "error": r.err().map(|e| e.to_string()) }));
    });
    Ok(())
}

const CSV_HEADER: &str = "time,ms,raw,text,value,unit,base_value,base_unit,acdc,function,flags\n";

fn write_row(f: &mut std::fs::File, ms: u64, raw: &[u8], r: Option<&Reading>) -> std::io::Result<()> {
    let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f");
    let q = |s: &str| if s.contains([',', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let n = |v: Option<f64>| v.map(|x| format!("{x}")).unwrap_or_default();
    match r {
        Some(r) => writeln!(f, "{now},{ms},{},{},{},{},{},{},{},{},{}", hexs(raw), q(&r.text), n(r.value), q(&r.unit), n(r.base_value), q(&r.base_unit), r.acdc, q(&r.function), r.flags.join(" ")),
        None => writeln!(f, "{now},{ms},{},,,,,,,,", hexs(raw)),
    }
}

/// Start (with a project path, default `logs/ble-<device>-<time>.csv`) or stop CSV logging.
#[tauri::command]
pub fn ble_log(session: u64, enable: bool, path: Option<String>, state: State<'_, AppState>, s: State<'_, BleState>) -> CmdResult<Option<String>> {
    let (_, device, log) = conn(&s, session)?;
    let mut g = log.lock().unwrap();
    if !enable {
        return Ok(g.take().map(|(_, p)| p));
    }
    let name: String = device.name.clone().unwrap_or(device.id.clone()).chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let rel = path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).unwrap_or_else(|| format!("logs/ble-{}-{}.csv", name.trim_matches('-'), chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let full = super::resolve(&state.root()?, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let fresh = !full.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&full).map_err(err)?;
    if fresh {
        f.write_all(CSV_HEADER.as_bytes()).map_err(err)?;
    }
    *g = Some((f, rel.clone()));
    Ok(Some(rel))
}

#[tauri::command]
pub async fn ble_disconnect(session: u64, s: State<'_, BleState>) -> CmdResult<()> {
    let x = s.sessions.lock().unwrap().remove(&session);
    if let Some(x) = x {
        if let Some(c) = x.stream {
            c.cancel();
        }
        x.log.lock().unwrap().take();
        x.conn.disconnect().await;
    }
    Ok(())
}

#[tauri::command]
pub fn ble_stop(session: u64, s: State<'_, BleState>) -> CmdResult<()> {
    if let Some(x) = s.sessions.lock().unwrap().get_mut(&session) {
        if let Some(c) = x.stream.take() {
            c.cancel();
        }
    }
    Ok(())
}
