//! `circuits/<name>.circuit.json` files, with a per-file lock so the UI and
//! AI tools never interleave a read-modify-write.

use crate::{apply_all, ApplyReport, Circuit, Origin};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const EXT: &str = ".circuit.json";

fn lock_for(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let m = LOCKS.get_or_init(Default::default);
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(path.to_path_buf()).or_default().clone()
}

fn full(root: &Path, path: &str) -> Result<PathBuf, String> {
    if !path.ends_with(EXT) {
        return Err(format!("circuits are saved as <name>{EXT}"));
    }
    mn_project::resolve(root, path)
}

pub fn load(root: &Path, path: &str) -> Result<Circuit, String> {
    let f = full(root, path)?;
    let text = std::fs::read_to_string(&f).map_err(|e| format!("{path}: {e}"))?;
    Circuit::from_json(&text).map_err(|e| format!("{path}: {e}"))
}

pub fn save(root: &Path, path: &str, c: &Circuit) -> Result<(), String> {
    let f = full(root, path)?;
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    mn_project::atomic_write(&f, c.to_json().as_bytes()).map_err(|e| format!("{path}: {e}"))
}

/// A new, empty circuit file (fails if it exists).
pub fn create(root: &Path, path: &str, name: &str) -> Result<Circuit, String> {
    let f = full(root, path)?;
    if f.exists() {
        return Err(format!("{path} already exists"));
    }
    let c = Circuit::new(name);
    save(root, path, &c)?;
    Ok(c)
}

/// Load, apply ops as `actor`, save: one locked read-modify-write.
pub fn apply_to_file(
    root: &Path,
    path: &str,
    ops: Vec<Value>,
    actor: &Origin,
) -> Result<(Circuit, ApplyReport), String> {
    let f = full(root, path)?;
    let lock = lock_for(&f);
    let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = load(root, path)?;
    let rep = apply_all(&mut c, ops, actor);
    if rep.applied > 0 {
        save(root, path, &c)?;
    }
    Ok((c, rep))
}

/// Run `f` on the file's circuit under its lock and save the result.
pub fn update<T>(
    root: &Path,
    path: &str,
    f: impl FnOnce(&mut Circuit) -> T,
) -> Result<(Circuit, T), String> {
    let full = full(root, path)?;
    let lock = lock_for(&full);
    let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = load(root, path)?;
    let out = f(&mut c);
    c.rev += 1;
    save(root, path, &c)?;
    Ok((c, out))
}
