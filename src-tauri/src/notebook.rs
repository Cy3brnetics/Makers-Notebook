//! Executable Markdown cells (Phase 12, ADR 0023): run a cell, approve a
//! note's capabilities, restart its kernels. One `Session` per note, so a
//! long cell in one note doesn't block another; the panic switch and closing
//! the project stop every kernel.

use super::{AppState, CmdResult};
use mn_notebook::{caps, cells, sandbox, Session};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::State;

type Sessions = Mutex<HashMap<(PathBuf, String), Arc<Mutex<Session>>>>;

fn sessions() -> &'static Sessions {
    static S: OnceLock<Sessions> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn session(root: &Path, note: &str) -> Arc<Mutex<Session>> {
    sessions().lock().unwrap().entry((root.to_path_buf(), note.to_string())).or_default().clone()
}

/// Stop every kernel now (panic switch, project closed): kill the kernel
/// processes and interrupt embedded engines mid-cell, then forget sessions.
pub fn stop_all() -> usize {
    let n = mn_notebook::abort_all();
    sessions().lock().unwrap().clear();
    n
}

fn note_path(root: &Path, path: &str) -> CmdResult<String> {
    // Same rules as every other file command: inside the project.
    super::resolve(root, path)?;
    Ok(path.trim_start_matches("./").to_string())
}

#[tauri::command]
pub fn nb_info(path: String, text: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let note = note_path(&root, &path)?;
    let declared = cells::declared_caps(&text);
    let running = sessions().lock().unwrap().get(&(root.clone(), note.clone())).map(|s| s.lock().map(|s| s.running(&note)).unwrap_or_default()).unwrap_or_default();
    Ok(json!({
        "cells": cells::parse(&text),
        "declared": declared,
        "approved": caps::approved(&root, &note),
        "known": caps::KNOWN.iter().map(|(k, d)| json!({ "cap": k, "meaning": d, "refused": caps::REFUSED.contains(k) })).collect::<Vec<_>>(),
        "sandbox": sandbox::bwrap().is_some(),
        "running": running,
    }))
}

#[tauri::command]
pub async fn nb_run(path: String, text: String, index: usize, compiled: Option<mn_notebook::session::CompiledCell>, state: State<'_, AppState>) -> CmdResult<mn_notebook::RunResult> {
    let root = state.root()?;
    let note = note_path(&root, &path)?;
    let s = session(&root, &note);
    tauri::async_runtime::spawn_blocking(move || s.lock().unwrap().run_prepared_cell(&root, &note, &text, index, compiled)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn nb_approve(path: String, caps: Vec<String>, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let note = note_path(&root, &path)?;
    for c in &caps {
        if !caps::KNOWN.iter().any(|(k, _)| k == c) || caps::REFUSED.contains(&c.as_str()) {
            return Err(format!("`{c}` can't be granted"));
        }
    }
    caps::approve(&root, &note, &caps).map_err(|e| e.to_string())?;
    // Kernels started under the old grants are replaced on the next run.
    Ok(())
}

#[tauri::command]
pub fn nb_revoke(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let note = note_path(&root, &path)?;
    caps::revoke(&root, &note).map_err(|e| e.to_string())?;
    sessions().lock().unwrap().remove(&(root, note));
    Ok(())
}

#[tauri::command]
pub fn nb_restart(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let note = note_path(&root, &path)?;
    sessions().lock().unwrap().remove(&(root, note));
    Ok(())
}

#[tauri::command]
pub fn nb_clear(text: String) -> String {
    cells::clear_outputs(&text)
}
