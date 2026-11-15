//! Phase 10: RF bench (NanoVNA / TinySA, Touchstone files). Analysis lives in `mn-rf`.

use super::{AppState, CmdResult};
use mn_rf::analysis::{self, Match};
use mn_rf::device::Shell;
use mn_rf::{touchstone, Sweep};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tauri::State;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct RfState {
    shell: Arc<Mutex<Option<Shell>>>,
    last: Arc<Mutex<Option<Sweep>>>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

/// Everything the UI draws for a sweep.
fn view(s: &Sweep, vf: f64) -> Value {
    let pts: Vec<_> = (0..s.freq.len()).map(|i| analysis::point(s, i)).collect();
    json!({
        "z0": s.z0,
        "points": pts,
        "gamma": s.s11.iter().map(|g| [g.re, g.im]).collect::<Vec<_>>(),
        "resonance": analysis::resonance(s),
        "tdr": analysis::tdr(s, vf, 400),
        "two_port": !s.s21.is_empty(),
    })
}

#[tauri::command]
pub async fn rf_open(port: String, s: State<'_, RfState>) -> CmdResult<String> {
    let sh = s.shell.clone();
    blocking(move || {
        let shell = Shell::open(&port).map_err(err)?;
        let v = shell.version.clone();
        *sh.lock().unwrap() = Some(shell);
        Ok(v)
    })
    .await
}

#[tauri::command]
pub fn rf_close(s: State<'_, RfState>) {
    s.shell.lock().unwrap().take();
}

#[tauri::command]
pub async fn rf_sweep(start: f64, stop: f64, points: usize, two_port: bool, vf: f64, max_points: Option<usize>, s: State<'_, RfState>) -> CmdResult<Value> {
    let (sh, last) = (s.shell.clone(), s.last.clone());
    blocking(move || {
        let mut g = sh.lock().unwrap();
        let shell = g.as_mut().ok_or("no VNA is connected")?;
        if let Some(m) = max_points {
            shell.max_points = m.clamp(11, 10_001);
        }
        let sw = shell.vna_sweep(start, stop, points, two_port).map_err(err)?;
        let v = view(&sw, vf);
        *last.lock().unwrap() = Some(sw);
        Ok(v)
    })
    .await
}

#[tauri::command]
pub async fn rf_spectrum(start: f64, stop: f64, points: usize, s: State<'_, RfState>) -> CmdResult<Value> {
    let sh = s.shell.clone();
    blocking(move || {
        let mut g = sh.lock().unwrap();
        let (f, l) = g.as_mut().ok_or("no TinySA is connected")?.spectrum(start, stop, points).map_err(err)?;
        let gap = (stop - start) / 50.0;
        Ok(json!({ "freq": f, "level": l, "peaks": analysis::peaks(&f, &l, 8, gap) }))
    })
    .await
}

/// L-network matches at the sweep point nearest `freq`.
#[tauri::command]
pub fn rf_match(freq: f64, s: State<'_, RfState>) -> CmdResult<Value> {
    let g = s.last.lock().unwrap();
    let sw = g.as_ref().ok_or("sweep or open a file first")?;
    let i = (0..sw.freq.len()).min_by(|&a, &b| (sw.freq[a] - freq).abs().total_cmp(&(sw.freq[b] - freq).abs())).ok_or("empty sweep")?;
    let zl = analysis::impedance(sw.s11[i], sw.z0);
    let m: Vec<Match> = analysis::l_match(zl, sw.z0, sw.freq[i]);
    Ok(json!({ "freq": sw.freq[i], "z": [zl.re, zl.im], "matches": m }))
}

#[tauri::command]
pub fn rf_save(path: String, state: State<'_, AppState>, s: State<'_, RfState>) -> CmdResult<String> {
    let g = s.last.lock().unwrap();
    let sw = g.as_ref().ok_or("nothing to save yet")?;
    let ext = if sw.s21.is_empty() { "s1p" } else { "s2p" };
    let rel = if path.trim().is_empty() { format!("rf/sweep-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M%S")) } else { path.trim().to_string() };
    let full = super::resolve(&state.root()?, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    std::fs::write(&full, touchstone::write(sw)).map_err(err)?;
    Ok(rel)
}

#[tauri::command]
pub fn rf_load(path: String, vf: f64, state: State<'_, AppState>, s: State<'_, RfState>) -> CmdResult<Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let sw = touchstone::parse(&text, path.to_ascii_lowercase().ends_with(".s2p")).map_err(err)?;
    let v = view(&sw, vf);
    *s.last.lock().unwrap() = Some(sw);
    Ok(v)
}
