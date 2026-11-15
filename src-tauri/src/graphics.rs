//! First-run graphics self-test support (§2.5 R2).
//!
//! The webview runs the test (WebGL2 context, a clear-and-read-back, WebGPU
//! detection); this module stores the outcome and applies WebKitGTK's safe
//! rendering switches at the next start when asked. On Linux with the
//! NVIDIA proprietary driver under Wayland, DMA-BUF rendering is disabled
//! automatically (a known blank-window bug) unless the user opts out.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphicsPrefs {
    /// `Some(true)`: always safe rendering; `Some(false)`: never (opt out of the NVIDIA rule); `None`: automatic.
    #[serde(default)]
    pub safe: Option<bool>,
    /// Last self-test result reported by the webview.
    #[serde(default)]
    pub last_test: Option<serde_json::Value>,
}

/// Same place Tauri uses for app data: `$XDG_DATA_HOME/<identifier>` (Linux),
/// `~/Library/Application Support/<identifier>` (macOS), `%APPDATA%\<identifier>` (Windows).
pub fn early_data_dir() -> Option<PathBuf> {
    const ID: &str = "dev.makersnotebook.app";
    if cfg!(target_os = "macos") {
        return std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support").join(ID));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(ID));
    }
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))).map(|d| d.join(ID))
}

pub fn file(dir: &Path) -> PathBuf {
    dir.join("graphics.json")
}

pub fn load(dir: &Path) -> GraphicsPrefs {
    std::fs::read_to_string(file(dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(dir: &Path, p: &GraphicsPrefs) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(file(dir), serde_json::to_vec_pretty(p).unwrap_or_default())
}

/// Should the safe switches be applied? `nvidia_wayland` is the auto rule's input.
pub fn want_safe(prefs: &GraphicsPrefs, env_force: bool, nvidia_wayland: bool) -> bool {
    env_force || prefs.safe.unwrap_or(nvidia_wayland)
}

fn nvidia_wayland() -> bool {
    cfg!(target_os = "linux") && Path::new("/proc/driver/nvidia/version").exists() && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Called first thing in `run()`, before WebKitGTK starts. Returns whether safe mode is on.
pub fn apply_at_startup() -> bool {
    let prefs = early_data_dir().map(|d| load(&d)).unwrap_or_default();
    let force = std::env::var("MN_SAFE_GRAPHICS").is_ok_and(|v| v == "1");
    let safe = want_safe(&prefs, force, nvidia_wayland());
    if safe && cfg!(target_os = "linux") {
        // SAFETY: single-threaded at this point (before the Tauri runtime starts).
        for (k, v) in [("WEBKIT_DISABLE_DMABUF_RENDERER", "1"), ("WEBKIT_DISABLE_COMPOSITING_MODE", "1")] {
            if std::env::var_os(k).is_none() {
                unsafe { std::env::set_var(k, v) };
            }
        }
    }
    safe
}

static SAFE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn remember(safe: bool) {
    let _ = SAFE.set(safe);
}

#[derive(Serialize)]
pub struct GraphicsStatus {
    /// Safe switches are active in this run.
    active: bool,
    prefs: GraphicsPrefs,
    nvidia_wayland: bool,
}

#[tauri::command]
pub fn graphics_status(state: tauri::State<'_, super::AppState>) -> GraphicsStatus {
    GraphicsStatus { active: *SAFE.get().unwrap_or(&false), prefs: load(&state.data_dir), nvidia_wayland: nvidia_wayland() }
}

/// Store the self-test result and/or the safe-mode choice (takes effect at the next start).
#[tauri::command]
/// `safe`: "auto" | "on" | "off".
pub fn graphics_set(safe: Option<String>, test: Option<serde_json::Value>, state: tauri::State<'_, super::AppState>) -> super::CmdResult<()> {
    let mut p = load(&state.data_dir);
    match safe.as_deref() {
        None => {}
        Some("auto") => p.safe = None,
        Some("on") => p.safe = Some(true),
        Some("off") => p.safe = Some(false),
        Some(o) => return Err(format!("unknown safe mode '{o}'")),
    }
    if let Some(t) = test {
        p.last_test = Some(t);
    }
    save(&state.data_dir, &p).map_err(super::err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_and_persistence() {
        let auto = GraphicsPrefs::default();
        assert!(!want_safe(&auto, false, false));
        assert!(want_safe(&auto, false, true), "NVIDIA + Wayland turns it on automatically");
        let off = GraphicsPrefs { safe: Some(false), ..Default::default() };
        assert!(!want_safe(&off, false, true), "the user can opt out");
        assert!(want_safe(&off, true, false), "MN_SAFE_GRAPHICS=1 always wins");
        let d = tempfile::tempdir().unwrap();
        let p = GraphicsPrefs { safe: Some(true), last_test: Some(serde_json::json!({"webgl2": false})) };
        save(d.path(), &p).unwrap();
        assert_eq!(load(d.path()), p);
        assert_eq!(load(&d.path().join("missing")), GraphicsPrefs::default());
    }
}
