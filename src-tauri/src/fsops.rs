//! File-tree operations for the context menu: new folder, rename/move,
//! duplicate, delete to the project trash (`.maker/trash/`, recoverable),
//! restore, and reveal in the system file manager.

use super::{resolve, AppState, CmdResult};
use mn_events::Topic;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::State;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn check_not_root(rel: &str) -> CmdResult<()> {
    let r = rel.trim().trim_matches('/');
    if r.is_empty() || r == "." {
        return Err("not on the project folder itself".into());
    }
    if r == ".maker" || r.starts_with(".maker/trash") {
        return Err("that folder is managed by the app".into());
    }
    Ok(())
}

#[tauri::command]
pub fn create_dir(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    check_not_root(&path)?;
    let full = resolve(&state.root()?, &path)?;
    if full.exists() {
        return Err(format!("{path} already exists"));
    }
    fs::create_dir_all(&full).map_err(err)
}

/// Rename or move within the project. Refuses to overwrite.
#[tauri::command]
pub fn rename_path(from: String, to: String, state: State<'_, AppState>) -> CmdResult<()> {
    check_not_root(&from)?;
    check_not_root(&to)?;
    let root = state.root()?;
    let (a, b) = (resolve(&root, &from)?, resolve(&root, &to)?);
    if !a.exists() {
        return Err(format!("{from} does not exist"));
    }
    if b.exists() {
        return Err(format!("{to} already exists"));
    }
    if b.starts_with(&a) {
        return Err("cannot move a folder into itself".into());
    }
    if let Some(d) = b.parent() {
        fs::create_dir_all(d).map_err(err)?;
    }
    fs::rename(&a, &b).map_err(err)?;
    state.publish(Topic::FileDelete, "file_tree", json!({ "file": from, "renamed_to": to }));
    state.publish(Topic::FileCreate, "file_tree", json!({ "file": to, "renamed_from": from }));
    Ok(())
}

fn copy_tree(a: &Path, b: &Path) -> std::io::Result<()> {
    if a.is_dir() {
        fs::create_dir_all(b)?;
        for e in fs::read_dir(a)? {
            let e = e?;
            copy_tree(&e.path(), &b.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(a, b).map(|_| ())
    }
}

/// "name copy.ext", "name copy 2.ext", … next to the original. Returns the new path.
#[tauri::command]
pub fn duplicate_path(path: String, state: State<'_, AppState>) -> CmdResult<String> {
    check_not_root(&path)?;
    let root = state.root()?;
    let a = resolve(&root, &path)?;
    let (dir, file) = path.rsplit_once('/').map(|(d, f)| (format!("{d}/"), f.to_string())).unwrap_or((String::new(), path.clone()));
    let (stem, ext) = if a.is_dir() { (file.clone(), String::new()) } else { file.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map(|(s, e)| (s.to_string(), format!(".{e}"))).unwrap_or((file.clone(), String::new())) };
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") };
        let rel = format!("{dir}{name}");
        let b = resolve(&root, &rel)?;
        if !b.exists() {
            copy_tree(&a, &b).map_err(err)?;
            state.publish(Topic::FileCreate, "file_tree", json!({ "file": rel }));
            return Ok(rel);
        }
    }
    Err("too many copies".into())
}

fn trash_dir(root: &Path) -> PathBuf {
    root.join(".maker").join("trash")
}

/// Move to `.maker/trash/<time>/<path>` (recoverable with `restore_trash`). Returns the trash entry.
#[tauri::command]
pub fn trash_path(path: String, state: State<'_, AppState>) -> CmdResult<String> {
    check_not_root(&path)?;
    let root = state.root()?;
    let a = resolve(&root, &path)?;
    if !a.exists() {
        return Err(format!("{path} does not exist"));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f").to_string();
    let b = trash_dir(&root).join(&stamp).join(&path);
    fs::create_dir_all(b.parent().unwrap()).map_err(err)?;
    fs::rename(&a, &b).map_err(err)?;
    state.publish(Topic::FileDelete, "file_tree", json!({ "file": path, "trash": stamp }));
    Ok(format!("{stamp}/{path}"))
}

/// Put a trashed entry (`<stamp>/<path>`) back where it was.
#[tauri::command]
pub fn restore_trash(entry: String, state: State<'_, AppState>) -> CmdResult<String> {
    let root = state.root()?;
    let (stamp, path) = entry.split_once('/').ok_or("bad trash entry")?;
    if stamp.contains("..") || stamp.contains('/') {
        return Err("bad trash entry".into());
    }
    let from = trash_dir(&root).join(stamp).join(path);
    let to = resolve(&root, path)?;
    if !from.exists() {
        return Err("that item is no longer in the trash".into());
    }
    if to.exists() {
        return Err(format!("{path} exists again; rename it first"));
    }
    if let Some(d) = to.parent() {
        fs::create_dir_all(d).map_err(err)?;
    }
    fs::rename(&from, &to).map_err(err)?;
    let _ = fs::remove_dir(trash_dir(&root).join(stamp));
    state.publish(Topic::FileCreate, "file_tree", json!({ "file": path, "restored": true }));
    Ok(path.to_string())
}

/// Show the item in the system file manager.
#[tauri::command]
pub fn reveal_path(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let full = resolve(&state.root()?, &path)?;
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg("-R").arg(&full).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(format!("/select,{}", full.display())).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let r = std::process::Command::new("xdg-open").arg(if full.is_dir() { full.clone() } else { full.parent().map(Path::to_path_buf).unwrap_or(full.clone()) }).spawn();
    r.map(|_| ()).map_err(err)
}

/// Absolute path (for "Copy full path").
#[tauri::command]
pub fn absolute_path(path: String, state: State<'_, AppState>) -> CmdResult<String> {
    Ok(resolve(&state.root()?, &path)?.display().to_string())
}
