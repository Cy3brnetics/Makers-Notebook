//! Phase 10: CNC / laser workbench (GRBL 1.1, FluidNC). A worker thread owns
//! the serial port: it polls status, streams jobs with character counting,
//! and passes realtime commands straight through.
//!
//! Safety: motion (jog, MDI moves, homing, jobs, probing) needs `confirmed`
//! from the UI, i.e. a person's click. Feed hold, resume, status and reset
//! are always accepted. A job pauses (feed hold) on the first error or alarm.
//! Nothing here is reachable from flows, schedules or the AI.

use super::{AppState, CmdResult};
use mn_cnc::grbl::{self, Counter, Machine, Reply};
use mn_cnc::{drill, level, svg};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

enum Cmd {
    Line(String),
    Realtime(u8),
    Stream(Vec<String>, bool),
    Abort,
    Quit,
}

#[derive(Default)]
pub struct CncState {
    tx: Mutex<Option<Sender<Cmd>>>,
}

fn send(s: &CncState, c: Cmd) -> CmdResult<()> {
    s.tx.lock().unwrap().as_ref().ok_or("no machine is connected")?.send(c).map_err(|_| "the machine connection closed".to_string())
}

fn worker(mut m: Machine, rx: Receiver<Cmd>, app: AppHandle) {
    let mut wco = None;
    let mut job: Vec<String> = Vec::new();
    let mut probing = false;
    let mut probes: Vec<f64> = Vec::new();
    let (mut next, mut acked, mut total) = (0usize, 0usize, 0usize);
    let mut counter = Counter::default();
    let mut manual = 0usize; // manual lines awaiting ok (not counted in the job)
    let mut last_poll = Instant::now();
    let started = Instant::now();
    loop {
        // Commands from the UI.
        while let Ok(c) = rx.try_recv() {
            match c {
                Cmd::Quit => return,
                Cmd::Realtime(b) => {
                    let _ = m.realtime(b);
                }
                Cmd::Line(l) => {
                    if m.line(&l).is_ok() {
                        manual += 1;
                    }
                }
                Cmd::Stream(lines, probe) => {
                    total = lines.len();
                    job = lines;
                    (next, acked) = (0, 0);
                    counter = Counter::default();
                    probing = probe;
                    probes.clear();
                    let _ = app.emit("cnc://progress", json!({ "sent": 0, "acked": 0, "total": total, "running": true }));
                }
                Cmd::Abort => {
                    job.clear();
                    total = 0;
                    counter = Counter::default();
                    let _ = app.emit("cnc://progress", json!({ "sent": next, "acked": acked, "total": 0, "running": false, "stopped": true }));
                }
            }
        }
        // Feed the job while it fits in GRBL's receive buffer.
        while next < job.len() && counter.fits(&job[next]) {
            if m.line(&job[next]).is_err() {
                break;
            }
            counter.sent(&job[next]);
            next += 1;
        }
        if last_poll.elapsed() >= Duration::from_millis(250) {
            let _ = m.realtime(b'?');
            last_poll = Instant::now();
        }
        match m.read_line(Duration::from_millis(20)) {
            Ok(Some(l)) => {
                let r = grbl::classify(&l, &mut wco);
                let mut finished = false;
                match &r {
                    Reply::Ok | Reply::Error { .. } => {
                        if manual > 0 {
                            manual -= 1;
                        } else if !counter.idle() {
                            counter.acked();
                            acked += 1;
                            finished = acked == total && total > 0;
                            if acked % 10 == 0 || finished {
                                let _ = app.emit("cnc://progress", json!({ "sent": next, "acked": acked, "total": total, "running": !finished, "seconds": started.elapsed().as_secs() }));
                            }
                        }
                    }
                    Reply::Probe { pos, ok } if probing => {
                        if *ok {
                            probes.push(pos[2]);
                        } else {
                            let _ = m.realtime(b'!');
                            job.clear();
                            total = 0;
                            let _ = app.emit("cnc://reply", json!({ "kind": "error", "code": 0, "text": "probe did not touch: probing stopped" }));
                        }
                    }
                    _ => {}
                }
                // Pause a running job on the first error or alarm.
                if matches!(r, Reply::Error { .. } | Reply::Alarm { .. }) && total > 0 {
                    let _ = m.realtime(b'!');
                    job.clear();
                    total = 0;
                    counter = Counter::default();
                    let _ = app.emit("cnc://progress", json!({ "sent": next, "acked": acked, "total": 0, "running": false, "stopped": true }));
                }
                if finished && probing {
                    let _ = app.emit("cnc://probed", json!({ "z": probes }));
                    probing = false;
                }
                if finished {
                    job.clear();
                    total = 0;
                }
                match r {
                    Reply::Status(st) => {
                        let _ = app.emit("cnc://status", st);
                    }
                    Reply::Ok => {}
                    other => {
                        let _ = app.emit("cnc://reply", other);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                let _ = app.emit("cnc://closed", json!({ "error": e.to_string() }));
                return;
            }
        }
    }
}

#[tauri::command]
pub async fn cnc_connect(port: String, baud: Option<u32>, app: AppHandle, s: State<'_, CncState>) -> CmdResult<()> {
    if let Some(old) = s.tx.lock().unwrap().take() {
        let _ = old.send(Cmd::Quit);
    }
    let m = tauri::async_runtime::spawn_blocking(move || Machine::open(&port, baud.unwrap_or(115_200))).await.map_err(err)?.map_err(err)?;
    let (tx, rx) = channel();
    *s.tx.lock().unwrap() = Some(tx);
    std::thread::spawn(move || worker(m, rx, app));
    Ok(())
}

#[tauri::command]
pub fn cnc_disconnect(s: State<'_, CncState>) {
    if let Some(t) = s.tx.lock().unwrap().take() {
        let _ = t.send(Cmd::Quit);
    }
}

/// Always allowed: status, feed hold, resume, soft reset, jog cancel.
#[tauri::command]
pub fn cnc_realtime(cmd: String, s: State<'_, CncState>) -> CmdResult<()> {
    let b = match cmd.as_str() {
        "status" => b'?',
        "hold" => b'!',
        "resume" => b'~',
        "reset" => 0x18,
        "jog_cancel" => 0x85,
        _ => return Err(format!("unknown realtime command {cmd}")),
    };
    if b == 0x18 {
        send(&s, Cmd::Abort)?;
    }
    send(&s, Cmd::Realtime(b))
}

/// A console line. Queries (`$$`, `$#`, `$G`, `$I`, `$N`) need no confirmation; anything that can move does.
#[tauri::command]
pub fn cnc_send(line: String, confirmed: bool, s: State<'_, CncState>) -> CmdResult<()> {
    let l = line.trim().to_ascii_uppercase();
    if l.is_empty() || l.contains('\n') {
        return Err("one line at a time".into());
    }
    let query = matches!(l.as_str(), "$$" | "$#" | "$G" | "$I" | "$N" | "$" | "$C");
    if !query && !confirmed {
        return Err("this command can move the machine; confirm it in the app".into());
    }
    send(&s, Cmd::Line(l))
}

/// Jog (`$J=`, cancellable with jog_cancel). The button press is the confirmation.
#[tauri::command]
pub fn cnc_jog(axis: String, distance: f64, feed: f64, confirmed: bool, s: State<'_, CncState>) -> CmdResult<()> {
    if !confirmed {
        return Err("jogging needs a click in the app".into());
    }
    let a = axis.to_ascii_uppercase();
    if !matches!(a.as_str(), "X" | "Y" | "Z") || !distance.is_finite() || distance.abs() > 1000.0 || !(1.0..=20_000.0).contains(&feed) {
        return Err("axis X/Y/Z, distance up to 1000 mm, feed 1–20000 mm/min".into());
    }
    send(&s, Cmd::Line(format!("$J=G91 G21 {a}{} F{}", mn_cnc::num(distance), mn_cnc::num(feed))))
}

/// Stream a G-code file from the project.
#[tauri::command]
pub fn cnc_run(path: String, confirmed: bool, state: State<'_, AppState>, s: State<'_, CncState>) -> CmdResult<usize> {
    if !confirmed {
        return Err("starting a job moves the machine; confirm it in the app".into());
    }
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let lines = grbl::prepare(&text);
    if lines.is_empty() {
        return Err("no G-code lines in that file".into());
    }
    let n = lines.len();
    send(&s, Cmd::Stream(lines, false))?;
    Ok(n)
}

/// Stop a job: feed hold, then soft reset (GRBL drops its buffer; re-home if it asks).
#[tauri::command]
pub fn cnc_stop(s: State<'_, CncState>) -> CmdResult<()> {
    send(&s, Cmd::Realtime(b'!'))?;
    send(&s, Cmd::Abort)?;
    std::thread::sleep(Duration::from_millis(200));
    send(&s, Cmd::Realtime(0x18))
}

fn out_path(src: &str, suffix: &str) -> String {
    let stem = src.rsplit('/').next().unwrap_or(src);
    let stem = stem.rsplit_once('.').map(|x| x.0).unwrap_or(stem);
    format!("cnc/{stem}-{suffix}.gcode")
}

fn write(state: &AppState, rel: &str, text: &str) -> CmdResult<()> {
    let full = super::resolve(&state.root()?, rel)?;
    std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    std::fs::write(full, text).map_err(err)
}

fn drawing(root: &Path, path: &str) -> CmdResult<svg::Drawing> {
    let file = super::resolve(root, path)?;
    if path.to_ascii_lowercase().ends_with(".dxf") {
        let mut text = String::new();
        std::fs::File::open(file).map_err(err)?
            .take(mn_cnc::dxf::MAX_BYTES as u64 + 1)
            .read_to_string(&mut text).map_err(err)?;
        mn_cnc::dxf::parse(&text)
    } else {
        svg::parse(&std::fs::read_to_string(file).map_err(err)?, 0.05)
    }
}

/// Drawing layers with shape counts and size.
#[tauri::command]
pub fn svg_layers(path: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let d = drawing(&state.root()?, &path)?;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for s in &d.shapes {
        *counts.entry(s.color.clone()).or_default() += 1;
    }
    Ok(json!({ "width_mm": d.width_mm, "height_mm": d.height_mm, "layers": counts }))
}

#[tauri::command]
pub fn cnc_laser(path: String, layers: BTreeMap<String, svg::Layer>, s_max: f64, travel: f64, state: State<'_, AppState>) -> CmdResult<Value> {
    let d = drawing(&state.root()?, &path)?;
    let job = svg::laser_gcode(&d, &layers, s_max.max(1.0), travel.max(100.0));
    let out = out_path(&path, "laser");
    write(&state, &out, &job.gcode)?;
    Ok(json!({ "path": out, "cut_mm": job.cut_mm, "travel_mm": job.travel_mm, "est_seconds": job.est_seconds }))
}

#[tauri::command]
pub fn cnc_drill(path: String, safe_z: f64, depth: f64, plunge: f64, rpm: f64, state: State<'_, AppState>) -> CmdResult<Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let d = drill::parse(&text)?;
    let g = drill::gcode(&d, &drill::DrillParams { safe_z, depth, plunge, rpm });
    let out = out_path(&path, "drill");
    write(&state, &out, &g)?;
    let holes: usize = d.tools.values().map(|t| t.1.len()).sum();
    Ok(json!({ "path": out, "tools": d.tools.len(), "holes": holes }))
}

/// Probe the grid (G38.2 at each point). Results arrive as `cnc://probed`.
#[tauri::command]
pub fn cnc_probe(grid: level::Grid, safe: f64, depth: f64, feed: f64, confirmed: bool, s: State<'_, CncState>) -> CmdResult<usize> {
    if !confirmed {
        return Err("probing moves the machine; confirm it in the app".into());
    }
    if grid.nx < 2 || grid.ny < 2 || grid.nx * grid.ny > 400 {
        return Err("grid must be 2×2 to 400 points".into());
    }
    let prog = level::probe_program(&grid, safe, depth, feed);
    let n = prog.len();
    send(&s, Cmd::Stream(prog, true))?;
    Ok(n)
}

/// Save probe results as `cnc/heightmap.json` and write a levelled copy of `path`.
#[tauri::command]
pub fn cnc_level(path: String, mut grid: level::Grid, probed: Vec<f64>, seg: f64, state: State<'_, AppState>) -> CmdResult<String> {
    grid.set_probed(&probed)?;
    write(&state, "cnc/heightmap.json", &serde_json::to_string_pretty(&grid).map_err(err)?)?;
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let out = out_path(&path, "levelled");
    write(&state, &out, &level::apply(&text, &grid, seg.max(0.5))?)?;
    Ok(out)
}
