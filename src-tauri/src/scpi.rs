//! Phase 10: SCPI bench instruments (multimeters, power supplies, loads).
//! Protocol logic lives in `mn-scpi`; this module holds connections, emits
//! readings and runs sweeps for the Lab tools column.
//!
//! Safety: setting an output, switching it on and running a sweep are only
//! reachable from the UI with `confirmed: true` (the UI asks first). Flows,
//! triggers and schedules have no path here. The AI reaches supplies only
//! through the MCP gateway (approval + `.maker/devices` limits).

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_scpi::profile::{self, Kind, Profile};
use mn_scpi::{sweep, Conn, Transport};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Inst {
    conn: Arc<Mutex<Conn>>,
    profile: Option<Profile>,
    transport: Transport,
    idn: String,
    sweep: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub struct ScpiState {
    insts: Mutex<HashMap<u64, Inst>>,
    next: Mutex<u64>,
}

#[derive(Serialize, Clone)]
pub struct ProfileInfo {
    #[serde(flatten)]
    profile: Profile,
    source: String,
}

/// Profiles: project `.maker/scpi/`, then `<app data>/scpi/`, then built in (first id wins).
pub fn profiles(app: &AppHandle) -> (Vec<ProfileInfo>, Vec<String>) {
    let mut out: Vec<ProfileInfo> = Vec::new();
    let mut problems = Vec::new();
    let mut dirs = Vec::new();
    if let Ok(root) = app.state::<AppState>().root() {
        dirs.push((root.join(".maker").join("scpi"), "project"));
    }
    dirs.push((app.state::<AppState>().data_dir.join("scpi"), "user"));
    for (dir, src) in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".maker-scpi.json")).collect();
        files.sort();
        for f in files {
            match std::fs::read_to_string(&f).map_err(err).and_then(|t| Profile::parse(&t).map_err(err)) {
                Ok(p) if !out.iter().any(|x| x.profile.id == p.id) => out.push(ProfileInfo { profile: p, source: src.into() }),
                Ok(_) => {}
                Err(e) => problems.push(format!("{}: {e}", f.display())),
            }
        }
    }
    for p in profile::builtin() {
        if !out.iter().any(|x| x.profile.id == p.id) {
            out.push(ProfileInfo { profile: p, source: "built in".into() });
        }
    }
    (out, problems)
}

#[tauri::command]
pub fn scpi_profiles(app: AppHandle) -> Value {
    let (p, problems) = profiles(&app);
    json!({ "profiles": p, "problems": problems })
}

fn inst(s: &ScpiState, id: u64) -> CmdResult<(Arc<Mutex<Conn>>, Option<Profile>)> {
    let g = s.insts.lock().unwrap();
    let x = g.get(&id).ok_or("that instrument is disconnected")?;
    Ok((x.conn.clone(), x.profile.clone()))
}

fn profile_of(s: &ScpiState, id: u64) -> CmdResult<(Arc<Mutex<Conn>>, Profile)> {
    let (c, p) = inst(s, id)?;
    Ok((c, p.ok_or("pick an instrument profile first")?))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

/// Open a connection, ask `*IDN?` and pick a profile (the given one, or the first whose match list fits).
#[tauri::command]
pub async fn scpi_connect(transport: Transport, profile_id: Option<String>, app: AppHandle, s: State<'_, ScpiState>) -> CmdResult<Value> {
    let all: Vec<Profile> = profiles(&app).0.into_iter().map(|p| p.profile).collect();
    let chosen = profile_id.filter(|p| !p.is_empty()).map(|id| all.iter().find(|p| p.id == id).cloned().ok_or(format!("no profile '{id}'"))).transpose()?;
    let t2 = transport.clone();
    let (conn, idn, prof) = blocking(move || {
        let mut c = Conn::open(&t2, Duration::from_millis(1500)).map_err(err)?;
        if let Some(p) = &chosen {
            p.configure(&mut c);
        }
        let idn = c.query("*IDN?").map_err(|e| format!("{e}. Check the address, baud rate and profile (some supplies need their own profile to answer)."))?;
        let prof = chosen.or_else(|| all.into_iter().find(|p| p.matches(&idn)));
        if let Some(p) = &prof {
            p.configure(&mut c);
        }
        Ok((c, idn, prof))
    })
    .await?;
    let id = {
        let mut n = s.next.lock().unwrap();
        *n += 1;
        *n
    };
    s.insts.lock().unwrap().insert(id, Inst { conn: Arc::new(Mutex::new(conn)), profile: prof.clone(), transport: transport.clone(), idn: idn.clone(), sweep: None });
    Ok(json!({ "id": id, "idn": idn, "profile": prof, "transport": transport.describe() }))
}

#[tauri::command]
pub fn scpi_set_profile(id: u64, profile_id: String, app: AppHandle, s: State<'_, ScpiState>) -> CmdResult<Profile> {
    let p = profiles(&app).0.into_iter().map(|p| p.profile).find(|p| p.id == profile_id).ok_or("no such profile")?;
    let mut g = s.insts.lock().unwrap();
    let x = g.get_mut(&id).ok_or("that instrument is disconnected")?;
    p.configure(&mut x.conn.lock().unwrap());
    x.profile = Some(p.clone());
    Ok(p)
}

#[tauri::command]
pub async fn scpi_disconnect(id: u64, s: State<'_, ScpiState>) -> CmdResult<()> {
    if let Some(x) = s.insts.lock().unwrap().remove(&id) {
        if let Some(c) = x.sweep {
            c.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Console: send a line; if it ends in `?`, wait for the reply. Typed by the user.
#[tauri::command]
pub async fn scpi_console(id: u64, line: String, app: AppHandle, s: State<'_, ScpiState>) -> CmdResult<Option<String>> {
    let (c, _) = inst(&s, id)?;
    let l = line.trim().to_string();
    if l.is_empty() || l.contains(['\n', '\r']) {
        return Err("one command per line".into());
    }
    let reply = blocking(move || {
        let mut c = c.lock().unwrap();
        if l.ends_with('?') {
            c.query(&l).map(Some).map_err(err)
        } else {
            c.write(&l).map(|_| None).map_err(err)
        }
    })
    .await?;
    if let Some(r) = &reply {
        app.state::<AppState>().publish(Topic::ScpiResponse, "scpi", json!({ "instrument": id, "command": line.trim(), "reply": r }));
    }
    Ok(reply)
}

/// Read what the profile can measure on `channel` (`function` picks one for a DMM).
#[tauri::command]
pub async fn scpi_measure(id: u64, channel: u32, function: Option<String>, app: AppHandle, s: State<'_, ScpiState>) -> CmdResult<Value> {
    let (c, p) = profile_of(&s, id)?;
    let out = blocking(move || {
        let mut c = c.lock().unwrap();
        let mut out = serde_json::Map::new();
        let actions: Vec<String> = match (&p.kind, function) {
            (Kind::Dmm, Some(f)) => vec![f],
            (Kind::Dmm, None) => vec!["measure_voltage".into()],
            _ => ["measure_voltage", "measure_current"].iter().filter(|a| p.supports(a)).map(|a| a.to_string()).collect(),
        };
        for a in actions {
            let v = p.measure(&mut c, &a, channel).map_err(err)?;
            out.insert(a.trim_start_matches("measure_").to_string(), json!(v));
        }
        Ok(Value::Object(out))
    })
    .await?;
    app.state::<AppState>().publish(Topic::ScpiResponse, "scpi", json!({ "instrument": id, "channel": channel, "parsed_json": out }));
    Ok(out)
}

/// Change a setting or output. `confirmed` must come from a person in the UI.
#[tauri::command]
pub async fn scpi_set(id: u64, channel: u32, action: String, value: Option<f64>, confirmed: bool, s: State<'_, ScpiState>) -> CmdResult<()> {
    if !confirmed {
        return Err("changing an instrument output needs confirmation in the app".into());
    }
    if !matches!(action.as_str(), "set_voltage" | "set_current" | "output_on" | "output_off") {
        return Err(format!("unknown action {action}"));
    }
    let (c, p) = profile_of(&s, id)?;
    blocking(move || p.send(&mut c.lock().unwrap(), &action, channel, value).map_err(err)).await
}

/// Run a sweep in the background; emits `scpi://point` per step and `scpi://done`, and logs to CSV.
#[tauri::command]
pub fn scpi_sweep(id: u64, plan: sweep::Plan, confirmed: bool, app: AppHandle, state: State<'_, AppState>, s: State<'_, ScpiState>) -> CmdResult<String> {
    if !confirmed {
        return Err("a sweep switches an output on and needs confirmation in the app".into());
    }
    plan.steps().map_err(err)?;
    let (c, p) = profile_of(&s, id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut g = s.insts.lock().unwrap();
        let x = g.get_mut(&id).ok_or("that instrument is disconnected")?;
        if x.sweep.as_ref().is_some_and(|c| !c.load(Ordering::Relaxed)) {
            return Err("a sweep is already running".into());
        }
        x.sweep = Some(cancel.clone());
    }
    let root = state.root()?;
    let rel = format!("logs/scpi-sweep-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&root, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let mut f = std::fs::File::create(&full).map_err(err)?;
    let unit = if p.kind == Kind::Load { "A" } else { "V" };
    writeln!(f, "ms,set_{unit},volts,amps").map_err(err)?;
    let rel2 = rel.clone();
    std::thread::spawn(move || {
        let mut c = c.lock().unwrap();
        let n = |v: Option<f64>| v.map(|x| x.to_string()).unwrap_or_default();
        let r = sweep::run(&mut c, &p, &plan, &cancel, |pt| {
            let _ = writeln!(f, "{},{},{},{}", pt.ms, pt.set, n(pt.volts), n(pt.amps));
            let _ = app.emit("scpi://point", json!({ "id": id, "point": pt }));
        });
        cancel.store(true, Ordering::Relaxed);
        let (ok, error) = match r {
            Ok(_) => (true, None),
            Err(mn_scpi::ScpiError::Cancelled) => (false, Some("stopped".to_string())),
            Err(e) => (false, Some(e.to_string())),
        };
        let _ = app.emit("scpi://done", json!({ "id": id, "ok": ok, "error": error, "log": rel2 }));
    });
    Ok(rel)
}

#[tauri::command]
pub fn scpi_sweep_stop(id: u64, s: State<'_, ScpiState>) {
    if let Some(c) = s.insts.lock().unwrap().get(&id).and_then(|x| x.sweep.clone()) {
        c.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn scpi_list(s: State<'_, ScpiState>) -> Vec<Value> {
    s.insts.lock().unwrap().iter().map(|(id, x)| json!({ "id": id, "idn": x.idn, "transport": x.transport.describe(), "profile": x.profile.as_ref().map(|p| p.id.clone()) })).collect()
}

// ------------------------------------------------------------ MCP host side

/// The connected instrument whose profile id is `instrument`.
fn by_profile(s: &ScpiState, instrument: &str) -> Result<(Arc<Mutex<Conn>>, Profile), String> {
    let g = s.insts.lock().unwrap();
    g.values()
        .find_map(|x| x.profile.as_ref().filter(|p| p.id == instrument).map(|p| (x.conn.clone(), p.clone())))
        .ok_or_else(|| format!("no connected instrument with profile \"{instrument}\" (connect it in Lab tools → Instruments)"))
}

/// Called by the MCP gateway after its checks (read-only).
pub fn mcp_measure(s: &ScpiState, instrument: &str, channel: u32) -> Result<Value, String> {
    let (c, p) = by_profile(s, instrument)?;
    let mut c = c.lock().unwrap();
    let mut out = serde_json::Map::new();
    for a in ["measure_voltage", "measure_current"].iter().filter(|a| p.supports(a)) {
        out.insert(a.trim_start_matches("measure_").into(), json!(p.measure(&mut c, a, channel).map_err(err)?));
    }
    Ok(Value::Object(out))
}

/// Called by the MCP gateway only after approval and the device profile's
/// voltage/current ceilings were checked (Safety::Actuating). Order: limits
/// first, output last, so a supply is never switched on with old settings.
pub fn mcp_set_power(s: &ScpiState, instrument: &str, channel: u32, voltage: Option<f64>, current: Option<f64>, output: Option<bool>) -> Result<Value, String> {
    let (c, p) = by_profile(s, instrument)?;
    if p.kind != Kind::Psu {
        return Err(format!("{} is not a power supply", p.name));
    }
    let mut c = c.lock().unwrap();
    if output == Some(false) {
        p.send(&mut c, "output_off", channel, None).map_err(err)?;
    }
    if let Some(i) = current {
        p.send(&mut c, "set_current", channel, Some(i)).map_err(err)?;
    }
    if let Some(v) = voltage {
        p.send(&mut c, "set_voltage", channel, Some(v)).map_err(err)?;
    }
    if output == Some(true) {
        p.send(&mut c, "output_on", channel, None).map_err(err)?;
    }
    Ok(json!({ "instrument": instrument, "channel": channel, "voltage": voltage, "current": current, "output": output }))
}

// ------------------------------------------------------- scope and battery

/// Read the on-screen waveform of a scope channel; with `save`, also write it as CSV.
/// The reply is decimated (min/max pairs) to at most 4000 points for drawing.
#[tauri::command]
pub async fn scpi_wave(id: u64, channel: u32, save: Option<String>, state: State<'_, AppState>, s: State<'_, ScpiState>) -> CmdResult<Value> {
    let (c, p) = profile_of(&s, id)?;
    let out = match save.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        Some(x) => Some(super::resolve(&state.root()?, x)?),
        None => None,
    };
    blocking(move || {
        let w = mn_scpi::scope::capture(&mut c.lock().unwrap(), &p, channel).map_err(err)?;
        if let Some(o) = &out {
            if let Some(d) = o.parent() {
                std::fs::create_dir_all(d).map_err(err)?;
            }
            std::fs::write(o, w.to_csv()).map_err(err)?;
        }
        let (lo, hi, mean) = w.stats();
        let n = w.volts.len();
        let step = n.div_ceil(2000).max(1);
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for (k, chunk) in w.volts.chunks(step).enumerate() {
            let t = w.t0 + w.dt * (k * step) as f64;
            if step == 1 {
                pts.push([t, chunk[0] as f64]);
            } else {
                let (a, b) = chunk.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
                pts.push([t, a as f64]);
                pts.push([t, b as f64]);
            }
        }
        Ok(json!({ "channel": channel, "points": n, "dt": w.dt, "t0": w.t0, "min": lo, "max": hi, "mean": mean, "trace": pts }))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BatteryJob {
    Discharge(mn_scpi::battery::Discharge),
    Charge(mn_scpi::battery::Charge),
    Resistance(mn_scpi::battery::Pulse),
}

/// Run a battery job in the background. Emits `scpi://battery` samples and
/// `scpi://battery-done`. Each sample goes to `logs/battery-<cell>-<time>.csv`;
/// finished discharges are appended to `logs/battery-cells.csv` for the
/// capacity-over-tests (state of health) chart.
#[tauri::command]
pub fn scpi_battery(id: u64, job: BatteryJob, cell: String, confirmed: bool, app: AppHandle, state: State<'_, AppState>, s: State<'_, ScpiState>) -> CmdResult<String> {
    if !confirmed {
        return Err("a battery test switches an instrument on and needs confirmation in the app".into());
    }
    match &job {
        BatteryJob::Charge(c) => mn_scpi::battery::check_charge(c).map_err(err)?,
        BatteryJob::Discharge(d) if d.setpoint <= 0.0 || d.cutoff_v <= 0.0 => return Err("setpoint and cutoff must be > 0".into()),
        _ => {}
    }
    let (c, p) = profile_of(&s, id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut g = s.insts.lock().unwrap();
        let x = g.get_mut(&id).ok_or("that instrument is disconnected")?;
        if x.sweep.as_ref().is_some_and(|c| !c.load(Ordering::Relaxed)) {
            return Err("a run is already in progress on this instrument".into());
        }
        x.sweep = Some(cancel.clone());
    }
    let label: String = cell.trim().chars().map(|ch| if ch.is_alphanumeric() || ch == '-' || ch == '_' { ch } else { '-' }).collect();
    let label = if label.is_empty() { "cell".to_string() } else { label };
    let root = state.root()?;
    let rel = format!("logs/battery-{label}-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&root, &rel)?;
    let cells = super::resolve(&root, "logs/battery-cells.csv")?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let mut f = std::fs::File::create(&full).map_err(err)?;
    writeln!(f, "seconds,volts,amps,mah,wh").map_err(err)?;
    let rel2 = rel.clone();
    std::thread::spawn(move || {
        let mut c = c.lock().unwrap();
        let mut on = |x: &mn_scpi::battery::Sample| {
            let _ = writeln!(f, "{:.3},{},{},{:.4},{:.5}", x.s, x.volts, x.amps, x.mah, x.wh);
            let _ = app.emit("scpi://battery", json!({ "id": id, "sample": x }));
        };
        let r: Result<Value, mn_scpi::ScpiError> = match &job {
            BatteryJob::Discharge(d) => mn_scpi::battery::discharge(&mut c, &p, d, &cancel, &mut on).map(|sum| {
                let fresh = !cells.exists();
                if let Ok(mut cf) = std::fs::OpenOptions::new().create(true).append(true).open(&cells) {
                    if fresh {
                        let _ = writeln!(cf, "time,cell,mode,setpoint,cutoff_v,mah,wh,seconds,reason,log");
                    }
                    let _ = writeln!(cf, "{},{label},{:?},{},{},{:.2},{:.4},{:.0},{},{rel2}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"), d.mode, d.setpoint, d.cutoff_v, sum.mah, sum.wh, sum.seconds, sum.reason);
                }
                json!(sum)
            }),
            BatteryJob::Charge(ch) => mn_scpi::battery::charge(&mut c, &p, ch, &cancel, &mut on).map(|s| json!(s)),
            BatteryJob::Resistance(pl) => mn_scpi::battery::internal_resistance(&mut c, &p, pl, &cancel).map(|r| json!({ "ohms": r })),
        };
        cancel.store(true, Ordering::Relaxed);
        let (result, error) = match r {
            Ok(v) => (Some(v), None),
            Err(mn_scpi::ScpiError::Cancelled) => (None, Some("stopped".to_string())),
            Err(e) => (None, Some(e.to_string())),
        };
        let _ = app.emit("scpi://battery-done", json!({ "id": id, "result": result, "error": error, "log": rel2 }));
    });
    Ok(rel)
}

/// Stop every running sweep or battery run (their stop path switches the
/// output off). Used by the thermal watchdog. Returns how many were running.
pub fn stop_all_runs(s: &ScpiState) -> usize {
    let g = s.insts.lock().unwrap();
    let mut n = 0;
    for x in g.values() {
        if let Some(c) = &x.sweep {
            if !c.load(Ordering::Relaxed) {
                c.store(true, Ordering::Relaxed);
                n += 1;
            }
        }
    }
    n
}
