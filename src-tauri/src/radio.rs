//! Phase 10: radio programmer (`mn-radio`): codeplugs as JSON or CHIRP CSV in
//! the project, migration checks against radio profiles, and a read-only
//! Quansheng UV-K5 cable download. Nothing is written to a radio.

use super::{AppState, CmdResult};
use mn_radio::codeplug::{self, Codeplug};
use mn_radio::{bf17pro, chirp, uvk5};
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub fn radio_profiles() -> Value {
    json!(codeplug::PROFILES)
}

#[tauri::command]
pub fn codeplug_load(path: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    let cp: Codeplug = if path.to_ascii_lowercase().ends_with(".csv") { chirp::import(&text, &name)? } else { serde_json::from_str(&text).map_err(err)? };
    let issues = codeplug::validate(&cp);
    Ok(json!({ "codeplug": cp, "issues": issues }))
}

#[tauri::command]
pub fn codeplug_save(path: String, codeplug: Codeplug, state: State<'_, AppState>) -> CmdResult<Value> {
    let issues = codeplug::validate(&codeplug);
    let full = super::resolve(&state.root()?, &path)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let text = if path.to_ascii_lowercase().ends_with(".csv") { chirp::export(&codeplug) } else { serde_json::to_string_pretty(&codeplug).map_err(err)? + "\n" };
    std::fs::write(full, text).map_err(err)?;
    Ok(json!({ "issues": issues }))
}

#[tauri::command]
pub fn codeplug_check(codeplug: Codeplug, profile: String) -> CmdResult<Value> {
    let p = codeplug::PROFILES.iter().find(|p| p.id == profile).ok_or("unknown radio")?;
    let (out, issues) = codeplug::migrate(&codeplug, p);
    Ok(json!({ "codeplug": out, "issues": issues }))
}

/// Download a UV-K5's EEPROM over the programming cable (read only). Saves `radio/uvk5-<time>.img`.
#[tauri::command]
pub async fn uvk5_read(port: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || {
        let p = serialport::new(port.trim(), 38_400).timeout(Duration::from_millis(50)).open().map_err(err)?;
        let mut r = uvk5::Radio::new(p);
        let version = r.hello()?;
        let img = r.read_all(|f| {
            let _ = app.emit("radio://progress", f);
        })?;
        let rel = format!("radio/uvk5-{}.img", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let full = super::resolve(&root, &rel)?;
        std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
        std::fs::write(&full, &img).map_err(err)?;
        let cp = uvk5::decode(&img, "UV-K5");
        Ok(json!({ "version": version, "image": rel, "codeplug": cp }))
    })
    .await
    .map_err(err)?
}

/// Download a Baofeng UV-17Pro-family radio (UV-21Pro, UV-17ProGPS, 5RM…) over
/// the programming cable, read only. Saves `radio/<model>-<time>.img`.
#[tauri::command]
pub async fn bf17pro_read(port: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || {
        let p = serialport::new(port.trim(), bf17pro::BAUD).timeout(Duration::from_millis(50)).open().map_err(err)?;
        let mut r = bf17pro::Radio::new(p);
        let id = r.hello()?;
        let img = r.read_all(|f| {
            let _ = app.emit("radio://progress", f);
        })?;
        let model: String = id.model.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let rel = format!("radio/{}-{}.img", if model.is_empty() { "bf17pro".into() } else { model.to_lowercase() }, chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let full = super::resolve(&root, &rel)?;
        std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
        std::fs::write(&full, &img).map_err(err)?;
        let cp = bf17pro::decode(&img, &id.model);
        Ok(json!({ "version": id.model, "bands": id.bands, "image": rel, "codeplug": cp }))
    })
    .await
    .map_err(err)?
}
