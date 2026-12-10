//! Circuit column (docs/circuits.md): thin wrappers over `mn_circuit::api`.
//! `circuit_apply` and `circuit_restore` are UI-only; AI changes go through
//! the `circuit_apply_ops` tool, which stamps the session's model as origin.

use super::{err, AppState, CmdResult};
use mn_circuit::api::{self, Bundle, CatalogEntry};
use mn_circuit::router::Progress;
use mn_circuit::Origin;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub struct CircuitState {
    /// Path → cancel flag for a running autoroute.
    cancel: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

fn root(app: &AppHandle) -> CmdResult<PathBuf> {
    app.state::<AppState>().root()
}

/// The UI may only act as the person at the keyboard.
pub fn manual_only(actor: &Origin) -> Result<(), String> {
    match actor {
        Origin::Manual { .. } => Ok(()),
        _ => Err("circuit_apply only accepts manual edits; AI changes go through the circuit_apply_ops tool".into()),
    }
}

#[tauri::command]
pub fn circuit_catalog() -> Vec<CatalogEntry> {
    api::catalog()
}

#[tauri::command]
pub fn circuit_create(app: AppHandle, path: String, name: String) -> CmdResult<Bundle> {
    api::create(&root(&app)?, &path, &name).map_err(err)
}

#[tauri::command]
pub fn circuit_load(app: AppHandle, path: String) -> CmdResult<Bundle> {
    api::load(&root(&app)?, &path).map_err(err)
}

#[tauri::command]
pub fn circuit_apply(app: AppHandle, path: String, ops: Vec<Value>, actor: Origin) -> CmdResult<Value> {
    manual_only(&actor).map_err(err)?;
    let (bundle, report) = api::apply_file(&root(&app)?, &path, ops, &actor).map_err(err)?;
    Ok(json!({ "bundle": bundle, "report": report }))
}

#[tauri::command]
pub fn circuit_restore(app: AppHandle, path: String, json: String) -> CmdResult<Bundle> {
    api::restore(&root(&app)?, &path, &json).map_err(err)
}

#[tauri::command]
pub async fn circuit_autoroute(app: AppHandle, path: String, passes: Option<u32>, on_progress: Channel<Progress>) -> CmdResult<Value> {
    let r = root(&app)?;
    let flag = Arc::new(AtomicBool::new(false));
    app.state::<CircuitState>().cancel.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone(), flag.clone());
    let p = path.clone();
    let out = tauri::async_runtime::spawn_blocking(move || {
        api::autoroute_file(&r, &p, passes, &mut |pr| {
            let _ = on_progress.send(pr.clone());
            !flag.load(Ordering::Relaxed)
        })
    })
    .await
    .map_err(err)?;
    app.state::<CircuitState>().cancel.lock().unwrap_or_else(|e| e.into_inner()).remove(&path);
    let (bundle, report) = out.map_err(err)?;
    Ok(json!({ "bundle": bundle, "report": report }))
}

#[tauri::command]
pub fn circuit_cancel_route(app: AppHandle, path: String) {
    if let Some(f) = app.state::<CircuitState>().cancel.lock().unwrap_or_else(|e| e.into_inner()).get(&path) {
        f.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn circuit_export(app: AppHandle, path: String, kind: String, out_dir: Option<String>) -> CmdResult<Vec<String>> {
    let r = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || api::export_file(&r, &path, &kind, out_dir.as_deref())).await.map_err(err)?.map_err(err)
}

#[tauri::command]
pub fn circuit_import_netlist(app: AppHandle, net_path: String, out: String) -> CmdResult<Bundle> {
    api::import_netlist(&root(&app)?, &net_path, &out, &Origin::manual("you")).map_err(err)
}

#[tauri::command]
pub fn circuit_ops_schema() -> Value {
    mn_circuit::ops_schema()
}

#[tauri::command]
pub fn circuit_summary(app: AppHandle, path: String) -> CmdResult<String> {
    Ok(mn_circuit::store::load(&root(&app)?, &path).map_err(err)?.summary())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_apply_rejects_non_manual_origins() {
        assert!(manual_only(&Origin::manual("you")).is_ok());
        assert!(manual_only(&Origin::ai("a1", "qwen3.5-9b")).is_err());
        assert!(manual_only(&Origin::tool("router")).is_err());
    }
}
