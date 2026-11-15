//! Local file history and project snapshots (Phase 1 Backup & Snapshot
//! Manager, micro-versioning).

use super::{atomic_write, err, resolve, AppState, CmdResult};
use mn_history::backup;
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::State;

#[tauri::command]
pub fn history_versions(path: String, state: State<'_, AppState>) -> CmdResult<Vec<mn_history::history::Version>> {
    state.history()?.versions(&path).map_err(err)
}

#[tauri::command]
pub fn history_get(path: String, index: usize, state: State<'_, AppState>) -> CmdResult<String> {
    state.history()?.get(&path, index).map_err(err)
}

/// Diff from version `index` to the file on disk.
#[tauri::command]
pub fn history_diff(path: String, index: usize, state: State<'_, AppState>) -> CmdResult<Vec<mn_vcs::diff::FileDiff>> {
    let full = resolve(&state.root()?, &path)?;
    let current = std::fs::read_to_string(full).unwrap_or_default();
    let text = state.history()?.diff(&path, index, &current).map_err(err)?;
    Ok(mn_vcs::diff::parse(&text))
}

/// Snapshot the project now. Pre-action snapshots use labels starting with
/// `auto-` and are pruned to the newest 20.
pub(crate) fn snapshot_now(state: &AppState, label: &str) -> CmdResult<backup::Created> {
    let root = state.root()?;
    let dir = state.snapshot_dir()?;
    let c = backup::create(&root, &dir, label, backup::DEFAULT_EXCLUDES).map_err(err)?;
    if label.starts_with("auto") {
        let _ = backup::prune(&dir, "auto", 20);
    }
    Ok(c)
}

#[tauri::command]
pub async fn snapshot_create(label: String, state: State<'_, AppState>) -> CmdResult<backup::Created> {
    let label = if label.trim().is_empty() { "manual".to_string() } else { label };
    snapshot_now(&state, &label)
}

#[tauri::command]
pub fn snapshot_list(state: State<'_, AppState>) -> CmdResult<Value> {
    let dir = state.snapshot_dir()?;
    Ok(json!({ "dir": dir, "snapshots": backup::list(&dir).map_err(err)? }))
}

fn snapshot_path(state: &AppState, file: &str) -> CmdResult<PathBuf> {
    if file.contains('/') || file.contains('\\') || !file.ends_with(".tar.zst") {
        return Err("invalid snapshot name".into());
    }
    let p = state.snapshot_dir()?.join(file);
    if !p.is_file() {
        return Err("snapshot not found".into());
    }
    Ok(p)
}

#[tauri::command]
pub fn snapshot_files(file: String, state: State<'_, AppState>) -> CmdResult<Vec<(String, u64)>> {
    backup::files(&snapshot_path(&state, &file)?).map_err(err)
}

/// Restore everything into `target`, a new folder the user picked.
#[tauri::command]
pub async fn snapshot_restore_all(file: String, target: String, state: State<'_, AppState>) -> CmdResult<usize> {
    let p = snapshot_path(&state, &file)?;
    let target = PathBuf::from(target);
    if !target.is_absolute() {
        return Err("target must be an absolute folder".into());
    }
    tauri::async_runtime::spawn_blocking(move || backup::restore_all(&p, &target).map_err(err)).await.map_err(err)?
}

/// Put one file back into the project. The current text goes into local
/// history first, so the restore itself can be undone.
#[tauri::command]
pub fn snapshot_restore_file(file: String, path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let p = snapshot_path(&state, &file)?;
    let full = resolve(&state.root()?, &path)?;
    if let Ok(cur) = std::fs::read_to_string(&full) {
        let _ = state.history()?.record(&path, &cur);
    }
    let bytes = backup::read_file(&p, &path).map_err(err)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    atomic_write(&full, &bytes).map_err(err)?;
    if let Ok(t) = String::from_utf8(bytes) {
        let _ = state.history()?.record(&path, &t);
    }
    Ok(())
}
