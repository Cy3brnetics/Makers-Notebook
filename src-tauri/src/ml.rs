//! Phase 10: TinyML studio (`mn-ml`). Datasets live in `datasets/<name>/`.
//! Recording taps the serial monitor's plotter values (the board prints
//! `ax:0.1,ay:0.9` or space-separated numbers), so whatever the monitor plots
//! can become labelled samples.

use super::{AppState, CmdResult};
use mn_ml::dataset::{self, Meta};
use mn_ml::features::{extract, FeatureSpec};
use mn_ml::{export, model};
use mn_serial::PlotValue;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Capture {
    dir: PathBuf,
    name: String,
    label: String,
    until: Instant,
    channels: Vec<String>,
    rows: Vec<Vec<f32>>,
    first_t: u64,
    last_t: u64,
    app: AppHandle,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Called by the serial monitor for every plotted line.
pub fn capture_push(plot: &[PlotValue], t: u64) {
    let mut g = CAPTURE.lock().unwrap();
    let Some(c) = g.as_mut() else { return };
    if !plot.is_empty() {
        if c.channels.is_empty() {
            c.channels = plot.iter().enumerate().map(|(i, p)| p.label.clone().unwrap_or_else(|| format!("ch{}", i + 1))).collect();
        }
        if plot.len() >= c.channels.len() {
            if c.rows.is_empty() {
                c.first_t = t;
            }
            c.rows.push(plot[..c.channels.len()].iter().map(|p| p.value as f32).collect());
            c.last_t = t;
        }
    }
    if Instant::now() >= c.until {
        let c = g.take().unwrap();
        finish(c);
    }
}

fn finish(c: Capture) {
    let r = (|| -> Result<Value, String> {
        if c.rows.len() < 4 {
            return Err("fewer than 4 plotted lines arrived; is the board printing numbers?".into());
        }
        let rate = if c.last_t > c.first_t { (c.rows.len() - 1) as f64 / ((c.last_t - c.first_t) as f64 / 1000.0) } else { 50.0 };
        let meta = match dataset::read_meta(&c.dir) {
            Some(m) if m.channels != c.channels => return Err(format!("this dataset has channels {:?} but the board sent {:?}", m.channels, c.channels)),
            Some(m) => m,
            None => {
                let m = Meta { channels: c.channels.clone(), rate: (rate * 10.0).round() / 10.0 };
                dataset::write_meta(&c.dir, &m).map_err(err)?;
                m
            }
        };
        let file = dataset::write_sample(&c.dir, &c.label, &meta.channels, &c.rows).map_err(err)?;
        Ok(json!({ "file": file, "rows": c.rows.len(), "rate": rate }))
    })();
    let _ = c.app.emit("ml://captured", json!({ "dataset": c.name, "result": r.as_ref().ok(), "error": r.err() }));
}

fn ds_dir(state: &AppState, name: &str) -> CmdResult<PathBuf> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err("dataset names use letters, digits, - and _".into());
    }
    super::resolve(&state.root()?, &format!("datasets/{name}"))
}

#[tauri::command]
pub fn ml_datasets(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let dir = super::resolve(&state.root()?, "datasets")?;
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().filter(|e| e.path().join("meta.json").exists()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    Ok(v)
}

#[tauri::command]
pub fn ml_dataset(name: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let dir = ds_dir(&state, &name)?;
    if !dir.join("meta.json").exists() {
        return Ok(json!({ "meta": null, "samples": [] }));
    }
    let (meta, samples) = dataset::load(&dir)?;
    Ok(json!({ "meta": meta, "samples": samples.iter().map(|s| json!({ "label": s.label, "file": s.file, "rows": s.data.len() })).collect::<Vec<_>>() }))
}

#[tauri::command]
pub fn ml_sample(name: String, file: String, state: State<'_, AppState>) -> CmdResult<Vec<Vec<f32>>> {
    let dir = ds_dir(&state, &name)?;
    let (_, samples) = dataset::load(&dir)?;
    samples.into_iter().find(|s| s.file == file).map(|s| s.data).ok_or_else(|| "no such sample".into())
}

/// Record `seconds` of the serial monitor's plotter values as one sample.
#[tauri::command]
pub fn ml_record(name: String, label: String, seconds: f64, app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    if state.serial.current().is_none() {
        return Err("connect the serial monitor first (the board should print numbers for the plotter)".into());
    }
    if label.trim().is_empty() || !(0.2..=60.0).contains(&seconds) {
        return Err("give a label and 0.2–60 s".into());
    }
    let dir = ds_dir(&state, &name)?;
    let channels = dataset::read_meta(&dir).map(|m| m.channels).unwrap_or_default();
    *CAPTURE.lock().unwrap() = Some(Capture { dir, name, label: label.trim().into(), until: Instant::now() + std::time::Duration::from_secs_f64(seconds), channels, rows: Vec::new(), first_t: 0, last_t: 0, app });
    Ok(())
}

#[tauri::command]
pub fn ml_relabel(name: String, file: String, label: String, state: State<'_, AppState>) -> CmdResult<String> {
    let dir = ds_dir(&state, &name)?;
    let (meta, samples) = dataset::load(&dir)?;
    let s = samples.into_iter().find(|s| s.file == file).ok_or("no such sample")?;
    let new = dataset::write_sample(&dir, &label, &meta.channels, &s.data).map_err(err)?;
    std::fs::remove_file(dir.join(&file)).map_err(err)?;
    Ok(new)
}

#[tauri::command]
pub fn ml_delete(name: String, file: String, state: State<'_, AppState>) -> CmdResult<()> {
    let dir = ds_dir(&state, &name)?;
    if file.contains("..") {
        return Err("bad sample name".into());
    }
    std::fs::remove_file(dir.join(file)).map_err(err)
}

/// Copy a CSV from the project into the dataset under `label` (header row = channel names).
#[tauri::command]
pub fn ml_import(name: String, label: String, path: String, rate: f64, state: State<'_, AppState>) -> CmdResult<String> {
    let dir = ds_dir(&state, &name)?;
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let mut lines = text.lines();
    let head: Vec<String> = lines.next().ok_or("empty CSV")?.split(',').map(|s| s.trim().to_string()).collect();
    let rows: Vec<Vec<f32>> = lines.filter_map(|l| { let v: Vec<f32> = l.split(',').filter_map(|x| x.trim().parse().ok()).collect(); (v.len() >= head.len()).then(|| v[..head.len()].to_vec()) }).collect();
    let meta = match dataset::read_meta(&dir) {
        Some(m) if m.channels != head => return Err(format!("dataset channels are {:?}, the CSV has {:?}", m.channels, head)),
        Some(m) => m,
        None => {
            let m = Meta { channels: head, rate };
            dataset::write_meta(&dir, &m).map_err(err)?;
            m
        }
    };
    dataset::write_sample(&dir, &label, &meta.channels, &rows).map_err(err)
}

fn spec_for(meta: &Meta, bands: Vec<f64>) -> FeatureSpec {
    FeatureSpec { rate: meta.rate, bands: bands.into_iter().filter(|b| *b > 0.0 && *b < meta.rate / 2.0).collect() }
}

/// Train and save `datasets/<name>/model.json`.
#[tauri::command]
pub async fn ml_train(name: String, bands: Vec<f64>, hidden: usize, epochs: usize, state: State<'_, AppState>) -> CmdResult<Value> {
    let dir = ds_dir(&state, &name)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (meta, samples) = dataset::load(&dir)?;
        let mut labels: Vec<String> = samples.iter().map(|s| s.label.clone()).collect();
        labels.dedup();
        let spec = spec_for(&meta, bands);
        let nch = meta.channels.len();
        let x: Vec<Vec<f32>> = samples.iter().map(|s| extract(&s.data, nch, &spec)).collect();
        let y: Vec<usize> = samples.iter().map(|s| labels.iter().position(|l| *l == s.label).unwrap()).collect();
        let (m, report) = model::train(&x, &y, &labels, hidden.clamp(2, 128), epochs.clamp(10, 2000))?;
        std::fs::write(dir.join("model.json"), serde_json::to_string(&json!({ "model": m, "spec": spec })).map_err(err)?).map_err(err)?;
        Ok(json!({ "report": report, "labels": labels, "features": spec.names(&meta.channels).len(), "weights_bytes": m.w1.len() + m.w2.len() }))
    })
    .await
    .map_err(err)?
}

/// Write the C header (default `firmware/<name>_model.h`).
#[tauri::command]
pub fn ml_export(name: String, out: Option<String>, state: State<'_, AppState>) -> CmdResult<String> {
    let dir = ds_dir(&state, &name)?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("model.json")).map_err(|_| "train a model first")?).map_err(err)?;
    let m: model::Mlp = serde_json::from_value(v["model"].clone()).map_err(err)?;
    let spec: FeatureSpec = serde_json::from_value(v["spec"].clone()).map_err(err)?;
    let meta = dataset::read_meta(&dir).ok_or("dataset has no meta.json")?;
    let rel = out.filter(|o| !o.trim().is_empty()).unwrap_or_else(|| format!("firmware/{name}_model.h"));
    let full = super::resolve(&state.root()?, &rel)?;
    std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    std::fs::write(full, export::c_header(&m, &spec, &meta.channels, &name)).map_err(err)?;
    Ok(rel)
}
