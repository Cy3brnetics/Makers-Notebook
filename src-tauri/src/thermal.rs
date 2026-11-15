//! Phase 10: thermal camera (`mn-thermal`). A reader thread turns a serial
//! sensor's frame lines (or the demo source) into `thermal://frame` events,
//! at most ~8 per second, and runs the watchdog: when the hottest pixel
//! passes the threshold it publishes `on_thermal_alarm` (at most every 5 s),
//! and, if asked, stops running SCPI sweeps and battery runs through their
//! own stop path (which switches their output off). It never switches
//! anything else.

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_thermal::{self as th, Frame};
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default, Clone, Copy)]
struct Alarm {
    threshold: Option<f32>,
    stop_runs: bool,
}

#[derive(Default)]
pub struct ThermalState {
    stop: Mutex<Option<Arc<AtomicBool>>>,
    alarm: Arc<Mutex<Alarm>>,
}

fn pump(app: AppHandle, stop: Arc<AtomicBool>, alarm: Arc<Mutex<Alarm>>, mut next: impl FnMut() -> Result<Option<Frame>, String>) {
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut last_alarm: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let f = match next() {
            Ok(Some(f)) => f,
            Ok(None) => continue,
            Err(e) => {
                // A port that closes after Stop is expected, not an error.
                if !stop.load(Ordering::Relaxed) {
                    let _ = app.emit("thermal://closed", json!({ "error": e }));
                }
                return;
            }
        };
        let Some(s) = th::stats(&f, None) else { continue };
        let a = *alarm.lock().unwrap();
        if let Some(limit) = a.threshold {
            if s.max >= limit && last_alarm.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
                last_alarm = Some(Instant::now());
                let stopped = if a.stop_runs { super::scpi::stop_all_runs(&app.state::<super::scpi::ScpiState>()) } else { 0 };
                app.state::<AppState>().publish(Topic::ThermalAlarm, "thermal", json!({ "max_c": s.max, "threshold_c": limit, "at": [s.max_at.0, s.max_at.1], "stopped_runs": stopped }));
                let _ = app.emit("thermal://alarm", json!({ "max": s.max, "threshold": limit, "stopped": stopped }));
                log_alarm(&app, s.max, limit, stopped);
            }
        }
        if last_emit.elapsed() >= Duration::from_millis(120) {
            last_emit = Instant::now();
            let _ = app.emit("thermal://frame", json!({ "w": f.w, "h": f.h, "t": f.t, "stats": s }));
        }
    }
}

fn log_alarm(app: &AppHandle, max: f32, limit: f32, stopped: usize) {
    let Ok(root) = app.state::<AppState>().root() else { return };
    let p = root.join("logs").join("thermal-alarms.csv");
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let fresh = !p.exists();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        use std::io::Write;
        if fresh {
            let _ = writeln!(f, "time,max_c,threshold_c,stopped_runs");
        }
        let _ = writeln!(f, "{},{max:.1},{limit:.1},{stopped}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"));
    }
}

fn start(s: &ThermalState) -> Arc<AtomicBool> {
    if let Some(old) = s.stop.lock().unwrap().take() {
        old.store(true, Ordering::Relaxed);
    }
    let stop = Arc::new(AtomicBool::new(false));
    *s.stop.lock().unwrap() = Some(stop.clone());
    stop
}

/// Read frames from a serial sensor that prints one frame per line.
#[tauri::command]
pub fn thermal_open(port: String, baud: u32, width: Option<usize>, height: Option<usize>, app: AppHandle, s: State<'_, ThermalState>) -> CmdResult<()> {
    let p = serialport::new(&port, baud).timeout(Duration::from_millis(500)).open().map_err(|e| e.to_string())?;
    let dims = width.zip(height);
    let stop = start(&s);
    let alarm = s.alarm.clone();
    std::thread::spawn(move || {
        let mut r = BufReader::with_capacity(1 << 20, p);
        let mut line = String::new();
        pump(app, stop, alarm, move || {
            line.clear();
            match r.read_line(&mut line) {
                Ok(0) => Err("the sensor port closed".into()),
                Ok(_) => Ok(th::parse_line(line.trim(), dims)),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        });
    });
    Ok(())
}

/// A synthetic sensor (moving, warming hot spot) for trying the tool.
#[tauri::command]
pub fn thermal_demo(app: AppHandle, s: State<'_, ThermalState>) {
    let stop = start(&s);
    let alarm = s.alarm.clone();
    std::thread::spawn(move || {
        let mut k = 0u32;
        pump(app, stop, alarm, move || {
            std::thread::sleep(Duration::from_millis(125));
            k += 1;
            Ok(Some(th::demo(k)))
        });
    });
}

#[tauri::command]
pub fn thermal_close(s: State<'_, ThermalState>) {
    if let Some(c) = s.stop.lock().unwrap().take() {
        c.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn thermal_alarm(threshold: Option<f32>, stop_runs: bool, s: State<'_, ThermalState>) {
    *s.alarm.lock().unwrap() = Alarm { threshold, stop_runs };
}

/// One frame from a CSV file in the project.
#[tauri::command]
pub fn thermal_load(path: String, state: State<'_, AppState>) -> CmdResult<serde_json::Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(|e| e.to_string())?;
    let f = th::parse_csv(&text).ok_or("not a rectangular CSV of temperatures")?;
    let s = th::stats(&f, None);
    Ok(json!({ "w": f.w, "h": f.h, "t": f.t, "stats": s }))
}
