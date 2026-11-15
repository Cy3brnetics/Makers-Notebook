//! Phase 10: SDR lab. A worker thread reads 8-bit I/Q from an `rtl_tcp`
//! server and emits spectrum frames (~15/s) and 48 kHz audio; it records
//! raw I/Q to SigMF on request. ADS-B comes from a dump1090/readsb SBS port
//! (30003); `rtl_433` runs as a separate program (`MN_RTL433` overrides the
//! path). Receive only: nothing here transmits.

use super::{AppState, CmdResult};
use mn_dsp::sdr::{self, Demod, Mode, RtlTcp};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

enum Tune {
    Freq(u32),
    Offset(f32),
    Mode(Mode),
    Gain(Option<u32>),
    Squelch(Option<f32>),
    Audio(bool),
    Record(Option<(PathBuf, String)>),
    Stop,
}

#[derive(Default)]
pub struct SdrState {
    tx: Mutex<Option<Sender<Tune>>>,
    adsb: Mutex<Option<Arc<AtomicBool>>>,
    r433: Mutex<Option<Child>>,
}

fn send(s: &SdrState, t: Tune) -> CmdResult<()> {
    s.tx.lock().unwrap().as_ref().ok_or("the receiver is not running")?.send(t).map_err(|_| "the receiver stopped".to_string())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn sdr_start(addr: String, freq: u32, rate: u32, gain: Option<u32>, mode: Mode, offset: f32, app: AppHandle, s: State<'_, SdrState>) -> CmdResult<Value> {
    if let Some(old) = s.tx.lock().unwrap().take() {
        let _ = old.send(Tune::Stop);
    }
    if !(225_001..=3_200_000).contains(&rate) {
        return Err("sample rate 225 kS/s – 3.2 MS/s".into());
    }
    let mut rtl = tauri::async_runtime::spawn_blocking(move || -> CmdResult<RtlTcp> {
        let mut r = RtlTcp::connect(addr.trim()).map_err(|e| format!("{e} (is rtl_tcp running? e.g. rtl_tcp -a 127.0.0.1)"))?;
        r.set_rate(rate).map_err(err)?;
        r.set_freq(freq).map_err(err)?;
        r.set_gain(gain).map_err(err)?;
        Ok(r)
    })
    .await
    .map_err(err)??;
    let info = json!({ "tuner": rtl.tuner, "gains": rtl.gains });
    let (tx, rx) = channel::<Tune>();
    *s.tx.lock().unwrap() = Some(tx);
    std::thread::spawn(move || {
        let mut center = freq;
        let mut demod = Demod::new(mode, rate as f32, offset);
        let mut audio = false;
        let mut rec: Option<(std::fs::File, PathBuf, String, u32, Instant)> = None;
        let mut buf = vec![0u8; 32768];
        let mut last_spec = Instant::now() - Duration::from_secs(1);
        let mut error = None;
        'run: loop {
            while let Ok(t) = rx.try_recv() {
                match t {
                    Tune::Stop => break 'run,
                    Tune::Freq(f) => {
                        center = f;
                        let _ = rtl.set_freq(f);
                    }
                    Tune::Offset(o) => demod.offset = o,
                    Tune::Mode(m) => {
                        let (o, sq) = (demod.offset, demod.squelch_db);
                        demod = Demod::new(m, rate as f32, o);
                        demod.squelch_db = sq;
                    }
                    Tune::Gain(g) => {
                        let _ = rtl.set_gain(g);
                    }
                    Tune::Squelch(q) => demod.squelch_db = q,
                    Tune::Audio(on) => audio = on,
                    Tune::Record(Some((full, rel))) => {
                        if let Ok(f) = std::fs::File::create(&full) {
                            rec = Some((f, full, rel, center, Instant::now()));
                        }
                    }
                    Tune::Record(None) => {
                        if let Some((_, full, rel, fc, t0)) = rec.take() {
                            write_meta(&full, rate, fc);
                            let _ = app.emit("sdr://recorded", json!({ "path": rel, "seconds": t0.elapsed().as_secs_f32() }));
                        }
                    }
                }
            }
            let n = match rtl.read(&mut buf) {
                Ok(0) => {
                    error = Some("rtl_tcp closed the connection".to_string());
                    break;
                }
                Ok(n) => n & !1,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            };
            if let Some((f, ..)) = rec.as_mut() {
                let _ = f.write_all(&buf[..n]);
            }
            let iq = sdr::iq_u8(&buf[..n]);
            if last_spec.elapsed() >= Duration::from_millis(66) && iq.len() >= 1024 {
                last_spec = Instant::now();
                let db = sdr::spectrum(&iq, 1024);
                let _ = app.emit("sdr://spectrum", json!({ "center": center, "rate": rate, "db": db }));
            }
            if audio {
                let a = demod.process(&iq);
                if !a.is_empty() {
                    let _ = app.emit("sdr://audio", a);
                }
            }
        }
        if let Some((_, full, rel, fc, _)) = rec.take() {
            write_meta(&full, rate, fc);
            let _ = app.emit("sdr://recorded", json!({ "path": rel }));
        }
        let _ = app.emit("sdr://closed", json!({ "error": error }));
    });
    Ok(info)
}

fn write_meta(data: &std::path::Path, rate: u32, fc: u32) {
    let meta = data.with_extension("sigmf-meta");
    let v = json!({
        "global": { "core:datatype": "cu8", "core:sample_rate": rate, "core:version": "1.0.0", "core:recorder": "Maker's Notebook (rtl_tcp)" },
        "captures": [{ "core:sample_start": 0, "core:frequency": fc, "core:datetime": chrono::Utc::now().to_rfc3339() }],
        "annotations": []
    });
    let _ = std::fs::write(meta, serde_json::to_string_pretty(&v).unwrap_or_default());
}

#[tauri::command]
pub fn sdr_tune(freq: Option<u32>, offset: Option<f32>, mode: Option<Mode>, gain: Option<Option<u32>>, squelch: Option<Option<f32>>, audio: Option<bool>, s: State<'_, SdrState>) -> CmdResult<()> {
    if let Some(f) = freq {
        if !(24_000_000..=1_766_000_000).contains(&f) {
            return Err("RTL-SDR tuners cover about 24 MHz – 1.766 GHz".into());
        }
        send(&s, Tune::Freq(f))?;
    }
    if let Some(o) = offset {
        send(&s, Tune::Offset(o))?;
    }
    if let Some(m) = mode {
        send(&s, Tune::Mode(m))?;
    }
    if let Some(g) = gain {
        send(&s, Tune::Gain(g))?;
    }
    if let Some(q) = squelch {
        send(&s, Tune::Squelch(q))?;
    }
    if let Some(a) = audio {
        send(&s, Tune::Audio(a))?;
    }
    Ok(())
}

/// Start (returns the project path, `signals/sdr-<MHz>-<time>.sigmf-data`) or stop recording raw I/Q.
#[tauri::command]
pub fn sdr_record(on: bool, freq: u32, state: State<'_, AppState>, s: State<'_, SdrState>) -> CmdResult<Option<String>> {
    if !on {
        send(&s, Tune::Record(None))?;
        return Ok(None);
    }
    let rel = format!("signals/sdr-{:.3}MHz-{}.sigmf-data", freq as f64 / 1e6, chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&state.root()?, &rel)?;
    std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    send(&s, Tune::Record(Some((full, rel.clone()))))?;
    Ok(Some(rel))
}

#[tauri::command]
pub fn sdr_stop(s: State<'_, SdrState>) {
    if let Some(t) = s.tx.lock().unwrap().take() {
        let _ = t.send(Tune::Stop);
    }
}

// ------------------------------------------------------------------ ADS-B

#[derive(Default, Clone, serde::Serialize)]
struct Plane {
    hex: String,
    callsign: String,
    altitude: Option<i64>,
    speed: Option<f64>,
    track: Option<f64>,
    lat: Option<f64>,
    lon: Option<f64>,
    vrate: Option<i64>,
    squawk: String,
    seen: u64,
    messages: u64,
}

/// Read a dump1090/readsb BaseStation (SBS) feed and emit the aircraft list each second.
#[tauri::command]
pub fn adsb_start(addr: String, app: AppHandle, s: State<'_, SdrState>) -> CmdResult<()> {
    if let Some(old) = s.adsb.lock().unwrap().take() {
        old.store(true, Ordering::Relaxed);
    }
    let a = if addr.contains(':') { addr.trim().to_string() } else { format!("{}:30003", addr.trim()) };
    let sock = TcpStream::connect(&a).map_err(|e| format!("{e} (start dump1090 or readsb with --net)"))?;
    sock.set_read_timeout(Some(Duration::from_millis(500))).map_err(err)?;
    let stop = Arc::new(AtomicBool::new(false));
    *s.adsb.lock().unwrap() = Some(stop.clone());
    std::thread::spawn(move || {
        let mut planes: HashMap<String, Plane> = HashMap::new();
        let mut r = BufReader::new(sock);
        let mut line = String::new();
        let mut last = Instant::now();
        let t0 = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            line.clear();
            match r.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let f: Vec<&str> = line.trim().split(',').collect();
                    if f.len() >= 11 && f[0] == "MSG" && !f[4].is_empty() {
                        let p = planes.entry(f[4].to_string()).or_insert_with(|| Plane { hex: f[4].to_string(), ..Default::default() });
                        let g = |i: usize| f.get(i).map(|x| x.trim()).filter(|x| !x.is_empty());
                        if let Some(c) = g(10) {
                            p.callsign = c.to_string();
                        }
                        p.altitude = g(11).and_then(|x| x.parse().ok()).or(p.altitude);
                        p.speed = g(12).and_then(|x| x.parse().ok()).or(p.speed);
                        p.track = g(13).and_then(|x| x.parse().ok()).or(p.track);
                        p.lat = g(14).and_then(|x| x.parse().ok()).or(p.lat);
                        p.lon = g(15).and_then(|x| x.parse().ok()).or(p.lon);
                        p.vrate = g(16).and_then(|x| x.parse().ok()).or(p.vrate);
                        if let Some(sq) = g(17) {
                            p.squawk = sq.to_string();
                        }
                        p.seen = t0.elapsed().as_secs();
                        p.messages += 1;
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
            if last.elapsed() >= Duration::from_secs(1) {
                last = Instant::now();
                let now = t0.elapsed().as_secs();
                planes.retain(|_, p| now.saturating_sub(p.seen) < 60);
                let mut list: Vec<Plane> = planes.values().cloned().collect();
                list.sort_by(|a, b| a.hex.cmp(&b.hex));
                let _ = app.emit("adsb://planes", list);
            }
        }
        let _ = app.emit("adsb://closed", Value::Null);
    });
    Ok(())
}

#[tauri::command]
pub fn adsb_stop(s: State<'_, SdrState>) {
    if let Some(c) = s.adsb.lock().unwrap().take() {
        c.store(true, Ordering::Relaxed);
    }
}

// ----------------------------------------------------------------- rtl_433

#[tauri::command]
pub fn r433_start(freq: Option<String>, app: AppHandle, s: State<'_, SdrState>) -> CmdResult<()> {
    if let Some(mut c) = s.r433.lock().unwrap().take() {
        let _ = c.kill();
    }
    let mut cmd = Command::new(std::env::var("MN_RTL433").unwrap_or_else(|_| "rtl_433".into()));
    cmd.args(["-F", "json", "-M", "level"]);
    if let Some(f) = freq.filter(|f| !f.trim().is_empty()) {
        if !f.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') {
            return Err("frequency like 433.92M or 868M".into());
        }
        cmd.args(["-f", f.trim()]);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { "rtl_433 is not installed; the app runs it as a separate program".to_string() } else { e.to_string() }
    })?;
    let out = child.stdout.take().unwrap();
    *s.r433.lock().unwrap() = Some(child);
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                let _ = app.emit("r433://event", v);
            }
        }
        let _ = app.emit("r433://closed", Value::Null);
    });
    Ok(())
}

#[tauri::command]
pub fn r433_stop(s: State<'_, SdrState>) {
    if let Some(mut c) = s.r433.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}
