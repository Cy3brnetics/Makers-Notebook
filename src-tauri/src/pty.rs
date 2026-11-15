//! Host terminal commands (dock "Terminal" tab). Output arrives as
//! `pty://data` events with base64 data, or `closed: true` on exit.

use super::{err, AppState, CmdResult};
use base64::Engine as _;
use mn_pty::Pty;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct PtyState {
    ptys: Mutex<HashMap<u64, Arc<Pty>>>,
    next: AtomicU64,
}

fn get(ps: &PtyState, id: u64) -> CmdResult<Arc<Pty>> {
    ps.ptys.lock().unwrap().get(&id).cloned().ok_or_else(|| "terminal closed".into())
}

/// Start the user's shell in the open project (or the home directory).
#[tauri::command]
pub fn pty_open(cols: u16, rows: u16, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PtyState>) -> CmdResult<u64> {
    let cwd = state
        .root()
        .ok()
        .or_else(|| std::env::var_os("HOME").map(Into::into))
        .unwrap_or_else(std::env::temp_dir);
    let id = ps.next.fetch_add(1, Ordering::Relaxed) + 1;
    let shell = mn_pty::default_shell();
    let p = Pty::spawn(&shell, &[], &cwd, cols.max(2), rows.max(2), move |o| {
        let payload = match o {
            Some(b) => json!({ "id": id, "data": base64::engine::general_purpose::STANDARD.encode(b) }),
            None => json!({ "id": id, "closed": true }),
        };
        let _ = app.emit("pty://data", payload);
    })
    .map_err(err)?;
    ps.ptys.lock().unwrap().insert(id, p);
    Ok(id)
}

#[tauri::command]
pub fn pty_write(id: u64, data: String, ps: State<'_, PtyState>) -> CmdResult<()> {
    get(&ps, id)?.write(data.as_bytes()).map_err(err)
}

#[tauri::command]
pub fn pty_resize(id: u64, cols: u16, rows: u16, ps: State<'_, PtyState>) -> CmdResult<()> {
    get(&ps, id)?.resize(cols.max(2), rows.max(2)).map_err(err)
}

#[tauri::command]
pub fn pty_close(id: u64, ps: State<'_, PtyState>) {
    if let Some(p) = ps.ptys.lock().unwrap().remove(&id) {
        p.kill();
    }
}
