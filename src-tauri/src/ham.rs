//! Phase 10: ham station (rig and rotator through Hamlib daemons, satellite
//! passes and tracking, ADIF logbook, space weather). Protocol and maths are
//! in `mn-ham`.
//!
//! Transmit: PTT is keyed only while the UI keeps sending keep-alives (the
//! operator holds the button), and a watchdog thread unkeys after
//! `MAX_TX` or a missed keep-alive. Rotator moves and satellite tracking are
//! started by a person with a confirmation. Nothing here is reachable from
//! flows, schedules or the AI.

use super::{AppState, CmdResult};
use mn_ham::rig::{self, Ctl, RigStatus, Watchdog};
use mn_ham::sat::{self, Observer, Sat};
use mn_ham::{adif, grid, wx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

const MAX_TX: Duration = Duration::from_secs(180);
const BEAT_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct HamState {
    rig: Arc<Mutex<Option<Ctl>>>,
    rot: Arc<Mutex<Option<Ctl>>>,
    dog: Arc<Mutex<Option<Watchdog>>>,
    dog_thread: Mutex<bool>,
    track: Mutex<Option<Arc<AtomicBool>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Station {
    #[serde(default)]
    pub call: String,
    #[serde(default)]
    pub locator: String,
    #[serde(default)]
    pub alt_m: f64,
}

fn station_path(app: &AppHandle) -> CmdResult<std::path::PathBuf> {
    Ok(app.state::<AppState>().root()?.join(".maker").join("ham").join("station.json"))
}

fn station(app: &AppHandle) -> Station {
    station_path(app).ok().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn observer(app: &AppHandle) -> CmdResult<Observer> {
    let st = station(app);
    let (lat, lon) = grid::to_latlon(&st.locator).ok_or("set your Maidenhead locator in the station settings first")?;
    Ok(Observer { lat, lon, alt_m: st.alt_m })
}

#[tauri::command]
pub fn ham_station(set: Option<Station>, app: AppHandle) -> CmdResult<Station> {
    if let Some(mut s) = set {
        s.call = s.call.trim().to_ascii_uppercase();
        s.locator = s.locator.trim().to_string();
        if !s.locator.is_empty() && grid::to_latlon(&s.locator).is_none() {
            return Err(format!("\"{}\" is not a Maidenhead locator (e.g. FN31pr)", s.locator));
        }
        let p = station_path(&app)?;
        std::fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
        std::fs::write(&p, serde_json::to_string_pretty(&s).map_err(err)?).map_err(err)?;
    }
    Ok(station(&app))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

// ------------------------------------------------------------------ rig

#[tauri::command]
pub async fn rig_connect(addr: String, s: State<'_, HamState>) -> CmdResult<RigStatus> {
    let r = s.rig.clone();
    blocking(move || {
        let mut c = Ctl::connect(addr.trim(), 4532).map_err(|e| format!("{e} (is rigctld running? e.g. rigctld -m <model> -r /dev/ttyUSB0)"))?;
        let st = rig::status(&mut c)?;
        *r.lock().unwrap() = Some(c);
        Ok(st)
    })
    .await
}

#[tauri::command]
pub async fn rig_status(s: State<'_, HamState>) -> CmdResult<RigStatus> {
    let r = s.rig.clone();
    blocking(move || rig::status(r.lock().unwrap().as_mut().ok_or("no rig connected")?)).await
}

/// Tune or change mode (receive-side settings; no transmission).
#[tauri::command]
pub async fn rig_tune(freq: Option<f64>, mode: Option<String>, passband: Option<i64>, s: State<'_, HamState>) -> CmdResult<()> {
    let r = s.rig.clone();
    blocking(move || {
        let mut g = r.lock().unwrap();
        let c = g.as_mut().ok_or("no rig connected")?;
        if let Some(f) = freq {
            if !(f > 0.0 && f < 1e11) {
                return Err("bad frequency".into());
            }
            c.set(&format!("F {}", f.round() as u64))?;
        }
        if let Some(m) = mode {
            if !m.chars().all(|ch| ch.is_ascii_alphanumeric()) || m.len() > 10 {
                return Err("bad mode".into());
            }
            c.set(&format!("M {m} {}", passband.unwrap_or(0)))?;
        }
        Ok(())
    })
    .await
}

/// Unkey the rig. Returns the rig's error if "T 0" failed (the transmitter
/// may still be keyed); the watchdog is cleared either way.
fn unkey(app: &AppHandle, reason: &str) -> Result<(), String> {
    let s = app.state::<HamState>();
    let r = match s.rig.lock().unwrap().as_mut() {
        Some(c) => c.set("T 0"),
        None => Ok(()),
    };
    s.dog.lock().unwrap().take();
    let _ = app.emit("ham://ptt", json!({ "keyed": false, "reason": reason }));
    r
}

/// PTT: `on` keys (the UI then calls `rig_ptt_beat` every ~500 ms while the
/// button is held); `off` unkeys. The watchdog unkeys on its own.
#[tauri::command]
pub fn rig_ptt(on: bool, confirmed: bool, app: AppHandle, s: State<'_, HamState>) -> CmdResult<()> {
    if !on {
        return unkey(&app, "released").map_err(|e| format!("PTT release failed: {e}"));
    }
    if !confirmed {
        return Err("transmitting needs the operator to hold the PTT button".into());
    }
    {
        let mut g = s.rig.lock().unwrap();
        g.as_mut().ok_or("no rig connected")?.set("T 1")?;
    }
    let mut w = Watchdog::new(MAX_TX, BEAT_TIMEOUT);
    w.keyed(Instant::now());
    *s.dog.lock().unwrap() = Some(w);
    let _ = app.emit("ham://ptt", json!({ "keyed": true }));
    let mut running = s.dog_thread.lock().unwrap();
    if !*running {
        *running = true;
        let app2 = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(200));
            let st = app2.state::<HamState>();
            let reason = st.dog.lock().unwrap().as_ref().and_then(|w| w.check(Instant::now()));
            if let Some(r) = reason {
                let _ = unkey(&app2, r);
            }
        });
    }
    Ok(())
}

#[tauri::command]
pub fn rig_ptt_beat(s: State<'_, HamState>) {
    if let Some(w) = s.dog.lock().unwrap().as_mut() {
        w.beat(Instant::now());
    }
}

#[tauri::command]
pub fn rig_disconnect(app: AppHandle, s: State<'_, HamState>) {
    if s.dog.lock().unwrap().is_some() {
        let _ = unkey(&app, "disconnected");
    }
    s.rig.lock().unwrap().take();
}

// -------------------------------------------------------------- rotator

#[tauri::command]
pub async fn rot_connect(addr: String, s: State<'_, HamState>) -> CmdResult<Vec<f64>> {
    let r = s.rot.clone();
    blocking(move || {
        let mut c = Ctl::connect(addr.trim(), 4533).map_err(|e| format!("{e} (is rotctld running?)"))?;
        let p: Vec<f64> = c.ask("p", 2)?.iter().filter_map(|x| x.parse().ok()).collect();
        *r.lock().unwrap() = Some(c);
        Ok(p)
    })
    .await
}

#[tauri::command]
pub async fn rot_move(az: f64, el: f64, confirmed: bool, s: State<'_, HamState>) -> CmdResult<()> {
    if !confirmed {
        return Err("moving the rotator needs confirmation".into());
    }
    if !(0.0..=450.0).contains(&az) || !(0.0..=180.0).contains(&el) {
        return Err("azimuth 0–450°, elevation 0–180°".into());
    }
    let r = s.rot.clone();
    blocking(move || r.lock().unwrap().as_mut().ok_or("no rotator connected")?.set(&format!("P {az:.1} {el:.1}"))).await
}

#[tauri::command]
pub async fn rot_stop(s: State<'_, HamState>) -> CmdResult<()> {
    let r = s.rot.clone();
    blocking(move || r.lock().unwrap().as_mut().ok_or("no rotator connected")?.set("S")).await
}

// ------------------------------------------------------------ satellites

fn tles(app: &AppHandle) -> CmdResult<Vec<Sat>> {
    let dir = app.state::<AppState>().root()?.join(".maker").join("ham");
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "tle" || e == "txt")).collect();
        files.sort();
        for f in files {
            for s in sat::parse_tles(&std::fs::read_to_string(&f).unwrap_or_default()).into_iter().flatten() {
                if !out.iter().any(|x: &Sat| x.name == s.name) {
                    out.push(s);
                }
            }
        }
    }
    Ok(out)
}

#[tauri::command]
pub fn sat_list(app: AppHandle) -> CmdResult<Value> {
    let o = observer(&app).ok();
    let now = chrono::Utc::now();
    Ok(json!(tles(&app)?
        .iter()
        .map(|s| json!({ "name": s.name, "epoch": s.epoch(), "look": o.and_then(|o| s.look(&o, now)) }))
        .collect::<Vec<_>>()))
}

#[tauri::command]
pub async fn tle_update(app: AppHandle) -> CmdResult<usize> {
    let dir = app.state::<AppState>().root()?.join(".maker").join("ham");
    let text = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(err)?
        .get("https://celestrak.org/NORAD/elements/gp.php?GROUP=amateur&FORMAT=tle")
        .send()
        .await
        .map_err(err)?
        .error_for_status()
        .map_err(err)?
        .text()
        .await
        .map_err(err)?;
    let n = sat::parse_tles(&text).into_iter().filter(|r| r.is_ok()).count();
    if n == 0 {
        return Err("Celestrak returned no usable TLEs".into());
    }
    std::fs::create_dir_all(&dir).map_err(err)?;
    std::fs::write(dir.join("amateur.tle"), text).map_err(err)?;
    Ok(n)
}

#[tauri::command]
pub fn sat_passes(name: String, hours: f64, min_el: f64, app: AppHandle) -> CmdResult<Value> {
    let o = observer(&app)?;
    let s = tles(&app)?.into_iter().find(|s| s.name == name).ok_or("unknown satellite")?;
    Ok(json!(s.passes(&o, chrono::Utc::now(), hours.clamp(1.0, 72.0), min_el)))
}

/// Track a satellite: every 2 s, point the rotator (if `rotator`) and set the
/// rig to the Doppler-corrected downlink (if `downlink_hz`). Until stopped.
#[tauri::command]
pub fn sat_track(name: String, rotator: bool, downlink_hz: Option<f64>, confirmed: bool, app: AppHandle, s: State<'_, HamState>) -> CmdResult<()> {
    if !confirmed {
        return Err("tracking moves the rotator and retunes the rig; it needs confirmation".into());
    }
    let o = observer(&app)?;
    let sat = tles(&app)?.into_iter().find(|x| x.name == name).ok_or("unknown satellite")?;
    if let Some(old) = s.track.lock().unwrap().take() {
        old.store(true, Ordering::Relaxed);
    }
    let stop = Arc::new(AtomicBool::new(false));
    *s.track.lock().unwrap() = Some(stop.clone());
    let (rig_c, rot_c) = (s.rig.clone(), s.rot.clone());
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let now = chrono::Utc::now();
            if let Some(l) = sat.look(&o, now) {
                let mut note = Value::Null;
                if rotator && l.el > 0.0 {
                    if let Some(c) = rot_c.lock().unwrap().as_mut() {
                        if let Err(e) = c.set(&format!("P {:.1} {:.1}", l.az, l.el)) {
                            note = json!(e);
                        }
                    }
                }
                let mut rx = None;
                if let Some(f) = downlink_hz {
                    let d = f * (1.0 - l.range_rate / 299_792.458);
                    rx = Some(d);
                    if let Some(c) = rig_c.lock().unwrap().as_mut() {
                        let _ = c.set(&format!("F {}", d.round() as u64));
                    }
                }
                let _ = app.emit("ham://track", json!({ "name": sat.name, "look": l, "rx_hz": rx, "error": note }));
            }
            for _ in 0..20 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn sat_track_stop(s: State<'_, HamState>) {
    if let Some(c) = s.track.lock().unwrap().take() {
        c.store(true, Ordering::Relaxed);
    }
}

// --------------------------------------------------------------- logbook

const LOGBOOK: &str = "logs/logbook.adi";

#[tauri::command]
pub fn log_qso(record: adif::Record, state: State<'_, AppState>, app: AppHandle) -> CmdResult<usize> {
    let full = super::resolve(&state.root()?, LOGBOOK)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let mut r: adif::Record = record.into_iter().map(|(k, v)| (k.to_ascii_uppercase(), v.trim().to_string())).filter(|(_, v)| !v.is_empty()).collect();
    if r.get("CALL").is_none_or(|c| c.is_empty()) {
        return Err("a QSO needs a callsign".into());
    }
    for k in ["CALL", "MODE"] {
        if let Some(v) = r.get_mut(k) {
            *v = v.to_ascii_uppercase();
        }
    }
    let now = chrono::Utc::now();
    r.entry("QSO_DATE".into()).or_insert_with(|| now.format("%Y%m%d").to_string());
    r.entry("TIME_ON".into()).or_insert_with(|| now.format("%H%M%S").to_string());
    let st = station(&app);
    if !st.call.is_empty() {
        r.entry("STATION_CALLSIGN".into()).or_insert(st.call.clone());
    }
    if !st.locator.is_empty() {
        r.entry("MY_GRIDSQUARE".into()).or_insert(st.locator.clone());
    }
    let mut text = std::fs::read_to_string(&full).unwrap_or_default();
    if text.is_empty() {
        text = adif::header();
    }
    text.push_str(&adif::record(&r));
    std::fs::write(&full, &text).map_err(err)?;
    Ok(adif::parse(&text).len())
}

#[tauri::command]
pub fn log_list(state: State<'_, AppState>, app: AppHandle) -> CmdResult<Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, LOGBOOK)?).unwrap_or_default();
    let me = grid::to_latlon(&station(&app).locator);
    let recs: Vec<Value> = adif::parse(&text)
        .into_iter()
        .rev()
        .take(500)
        .map(|r| {
            let db = me.zip(r.get("GRIDSQUARE").and_then(|g| grid::to_latlon(g))).map(|(a, b)| grid::distance_bearing(a, b));
            json!({ "record": r, "km": db.map(|x| x.0.round()), "bearing": db.map(|x| x.1.round()) })
        })
        .collect();
    Ok(json!(recs))
}

// ---------------------------------------------------------- space weather

#[tauri::command]
pub async fn space_weather() -> CmdResult<wx::SpaceWeather> {
    let c = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().map_err(err)?;
    let get = |u: &'static str| {
        let c = c.clone();
        async move { c.get(u).send().await.ok()?.text().await.ok() }
    };
    let (k, f, n) = tokio::join!(get(wx::KP_URL), get(wx::FLUX_URL), get(wx::SSN_URL));
    let mut w = wx::SpaceWeather::default();
    if let Some((kp, t, a)) = k.as_deref().and_then(wx::parse_kp) {
        w.kp = Some(kp);
        w.kp_time = Some(t);
        w.a_index = a;
        w.conditions = Some(wx::conditions(kp).into());
    }
    if let Some((sfi, t)) = f.as_deref().and_then(wx::parse_flux) {
        w.sfi = Some(sfi);
        w.sfi_time = Some(t);
    }
    if let Some((ssn, m)) = n.as_deref().and_then(wx::parse_ssn) {
        w.ssn = Some(ssn);
        w.ssn_month = Some(m);
    }
    if w.kp.is_none() && w.sfi.is_none() {
        return Err("could not reach NOAA SWPC (services.swpc.noaa.gov)".into());
    }
    Ok(w)
}
