//! Phase 10: CAN (slcan / SocketCAN, DBC decoding, CSV log, attended
//! transmit) and a Modbus RTU/TCP master. Sends and writes need
//! `confirmed: true` from the UI; nothing else in the app can reach them.

use super::{AppState, CmdResult};
use mn_bus::can::{Bus, Frame};
use mn_bus::dbc::{self, Dbc};
use mn_bus::modbus::{self, Master, Table};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

enum Cmd {
    Send(Frame),
    Stop,
}

#[derive(Default)]
pub struct BusState {
    can: Mutex<Option<Sender<Cmd>>>,
    dbc: Arc<Mutex<Option<Dbc>>>,
    log: Arc<Mutex<Option<(std::fs::File, String)>>>,
    cyclic: Mutex<Vec<Arc<AtomicBool>>>,
    modbus: Arc<Mutex<Option<Master>>>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CanLink {
    Slcan { port: String, bitrate: u32, #[serde(default)] listen_only: bool },
    Socketcan { iface: String },
}

#[tauri::command]
pub async fn can_open(link: CanLink, app: AppHandle, s: State<'_, BusState>) -> CmdResult<()> {
    if let Some(tx) = s.can.lock().unwrap().take() {
        let _ = tx.send(Cmd::Stop);
    }
    let mut bus = tauri::async_runtime::spawn_blocking(move || -> CmdResult<Bus> {
        match link {
            CanLink::Slcan { port, bitrate, listen_only } => Bus::slcan(&port, bitrate, listen_only).map_err(err),
            #[cfg(target_os = "linux")]
            CanLink::Socketcan { iface } => Bus::socketcan(&iface).map_err(err),
            #[cfg(not(target_os = "linux"))]
            CanLink::Socketcan { .. } => Err("SocketCAN is Linux-only; use an slcan adapter".into()),
        }
    })
    .await
    .map_err(err)??;
    let (tx, rx) = channel::<Cmd>();
    *s.can.lock().unwrap() = Some(tx);
    let dbc = s.dbc.clone();
    let log = s.log.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut batch: Vec<Value> = Vec::new();
        let mut last_emit = Instant::now();
        let mut error: Option<String> = None;
        'outer: loop {
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Stop => break 'outer,
                    Cmd::Send(f) => {
                        if let Err(e) = bus.send(&f) {
                            let _ = app.emit("can://error", json!({ "error": e.to_string() }));
                        }
                    }
                }
            }
            match bus.recv() {
                Ok(Some(f)) => {
                    let ms = start.elapsed().as_secs_f64() * 1000.0;
                    if let Some((file, _)) = log.lock().unwrap().as_mut() {
                        let hex: String = f.data.iter().map(|b| format!("{b:02X}")).collect();
                        let _ = writeln!(file, "{:.3},{:X},{},{},{}", ms / 1000.0, f.id, if f.extended { "ext" } else { "std" }, f.data.len(), hex);
                    }
                    if batch.len() < 2000 {
                        let decoded = dbc.lock().unwrap().as_ref().and_then(|d| d.decode(f.id, f.extended, &f.data));
                        batch.push(json!({ "ms": ms, "id": f.id, "ext": f.extended, "rtr": f.rtr, "data": f.data, "msg": decoded.as_ref().map(|x| &x.0), "signals": decoded.map(|x| x.1) }));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            }
            if !batch.is_empty() && last_emit.elapsed() >= Duration::from_millis(100) {
                let _ = app.emit("can://frames", std::mem::take(&mut batch));
                last_emit = Instant::now();
            }
        }
        bus.close();
        let _ = app.emit("can://closed", json!({ "error": error }));
    });
    Ok(())
}

#[tauri::command]
pub fn can_close(s: State<'_, BusState>) {
    for c in s.cyclic.lock().unwrap().drain(..) {
        c.store(true, Ordering::Relaxed);
    }
    if let Some(tx) = s.can.lock().unwrap().take() {
        let _ = tx.send(Cmd::Stop);
    }
    s.log.lock().unwrap().take();
}

/// Load a DBC from the project (empty path clears it). Returns its messages.
#[tauri::command]
pub fn can_dbc(path: String, state: State<'_, AppState>, s: State<'_, BusState>) -> CmdResult<Value> {
    if path.trim().is_empty() {
        s.dbc.lock().unwrap().take();
        return Ok(json!([]));
    }
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let d = dbc::parse(&text)?;
    let list = json!(d.messages.iter().map(|m| json!({ "id": m.id, "ext": m.extended, "name": m.name, "signals": m.signals.iter().map(|x| x.name.clone()).collect::<Vec<_>>() })).collect::<Vec<_>>());
    *s.dbc.lock().unwrap() = Some(d);
    Ok(list)
}

#[tauri::command]
pub fn can_log(enable: bool, state: State<'_, AppState>, s: State<'_, BusState>) -> CmdResult<Option<String>> {
    let mut g = s.log.lock().unwrap();
    if !enable {
        return Ok(g.take().map(|(_, p)| p));
    }
    let rel = format!("logs/can-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&state.root()?, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let mut f = std::fs::File::create(&full).map_err(err)?;
    writeln!(f, "time_s,id_hex,format,dlc,data_hex").map_err(err)?;
    *g = Some((f, rel.clone()));
    Ok(Some(rel))
}

fn frame(id: u32, extended: bool, data: &[u8]) -> CmdResult<Frame> {
    Frame::new(id, extended, data).map_err(err)
}

/// Send one frame. `confirmed` must come from a person in the UI.
#[tauri::command]
pub fn can_send(id: u32, extended: bool, data: Vec<u8>, confirmed: bool, s: State<'_, BusState>) -> CmdResult<()> {
    if !confirmed {
        return Err("sending on a CAN bus needs confirmation in the app".into());
    }
    let f = frame(id, extended, &data)?;
    s.can.lock().unwrap().as_ref().ok_or("no CAN interface is open")?.send(Cmd::Send(f)).map_err(err)
}

/// Repeat a frame every `period_ms` until stopped (or the bus closes). Returns its index for stopping.
#[tauri::command]
pub fn can_cyclic(id: u32, extended: bool, data: Vec<u8>, period_ms: u64, confirmed: bool, s: State<'_, BusState>) -> CmdResult<usize> {
    if !confirmed {
        return Err("cyclic transmit needs confirmation in the app".into());
    }
    if !(10..=60_000).contains(&period_ms) {
        return Err("period must be 10 ms – 60 s".into());
    }
    let f = frame(id, extended, &data)?;
    let tx = s.can.lock().unwrap().clone().ok_or("no CAN interface is open")?;
    let stop = Arc::new(AtomicBool::new(false));
    let mut g = s.cyclic.lock().unwrap();
    g.push(stop.clone());
    let idx = g.len() - 1;
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if tx.send(Cmd::Send(f.clone())).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(period_ms));
        }
    });
    Ok(idx)
}

#[tauri::command]
pub fn can_cyclic_stop(index: Option<usize>, s: State<'_, BusState>) {
    let g = s.cyclic.lock().unwrap();
    for (i, c) in g.iter().enumerate() {
        if index.is_none_or(|x| x == i) {
            c.store(true, Ordering::Relaxed);
        }
    }
}

// ------------------------------------------------------------------ Modbus

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

#[tauri::command]
pub async fn modbus_connect(link: modbus::Link, s: State<'_, BusState>) -> CmdResult<()> {
    let m = s.modbus.clone();
    blocking(move || {
        *m.lock().unwrap() = Some(Master::open(&link, Duration::from_millis(1500)).map_err(err)?);
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn modbus_close(s: State<'_, BusState>) {
    s.modbus.lock().unwrap().take();
}

#[tauri::command]
pub async fn modbus_read(unit: u8, table: Table, addr: u16, count: u16, kind: Option<String>, swap: bool, s: State<'_, BusState>) -> CmdResult<Value> {
    let m = s.modbus.clone();
    blocking(move || {
        let mut g = m.lock().unwrap();
        let words = g.as_mut().ok_or("no Modbus connection")?.read(unit, table, addr, count).map_err(err)?;
        let vals = modbus::interpret(&words, kind.as_deref().unwrap_or("u16"), swap);
        Ok(json!({ "words": words, "values": vals }))
    })
    .await
}

/// Write one coil or holding register. `confirmed` must come from a person in the UI.
#[tauri::command]
pub async fn modbus_write(unit: u8, coil: bool, addr: u16, value: u16, confirmed: bool, s: State<'_, BusState>) -> CmdResult<()> {
    if !confirmed {
        return Err("writing to a Modbus device needs confirmation in the app".into());
    }
    let m = s.modbus.clone();
    blocking(move || {
        let mut g = m.lock().unwrap();
        let m = g.as_mut().ok_or("no Modbus connection")?;
        if coil { m.write_coil(unit, addr, value != 0) } else { m.write_register(unit, addr, value) }.map_err(err)
    })
    .await
}
