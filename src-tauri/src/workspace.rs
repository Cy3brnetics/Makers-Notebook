//! Encrypted workspaces (§3.4.3 layer 3, §2.5 R13): a project inside a
//! LUKS2 image, mounted through udisks2 when it opens and locked when it
//! closes. Local history and snapshots for these projects are kept inside
//! the workspace, so nothing about them lands unencrypted on the host disk.

use super::CmdResult;
use mn_workspace::{linux, Mounted, Opts};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Known {
    image: PathBuf,
    name: String,
}

fn mounted() -> &'static Mutex<Vec<Mounted>> {
    static M: OnceLock<Mutex<Vec<Mounted>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Vec::new()))
}

/// The workspace mount that contains `root`, if any (history and snapshots go inside it).
pub fn inside(root: &Path) -> Option<PathBuf> {
    mounted().lock().ok()?.iter().find(|m| root.starts_with(&m.mount)).map(|m| m.mount.clone())
}

fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

fn registry(app: &AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir()).join("workspaces.json")
}

fn load(app: &AppHandle) -> Vec<Known> {
    std::fs::read(registry(app)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn remember(app: &AppHandle, image: &Path, name: &str) {
    let mut k = load(app);
    k.retain(|x| x.image != image);
    k.insert(0, Known { image: image.to_path_buf(), name: name.to_string() });
    if let Some(d) = registry(app).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(registry(app), serde_json::to_vec_pretty(&k).unwrap_or_default());
}

fn track(m: &Mounted) {
    let mut v = mounted().lock().unwrap();
    v.retain(|x| x.image != m.image);
    v.push(m.clone());
}

#[tauri::command]
pub fn workspace_available() -> Value {
    if !cfg!(target_os = "linux") {
        return json!({ "ok": false, "reason": "encrypted workspaces are built for Linux (udisks2); macOS sparse bundles and Windows BitLocker VHDX are not available yet" });
    }
    match linux::available() {
        Ok(()) => json!({ "ok": true }),
        Err(x) => json!({ "ok": false, "reason": x.to_string() }),
    }
}

/// Create an encrypted workspace and a project inside it. Returns the mount
/// path (the new project root).
#[tauri::command]
pub async fn workspace_create(app: AppHandle, image: String, size_gb: u64, passphrase: String, name: String, template: String) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean = mn_project::clean_name(&name)?;
        let img = PathBuf::from(&image);
        if !img.is_absolute() {
            return Err("choose a full path for the workspace image".into());
        }
        // Unique per image, so a stale mount of another image can't collide.
        let tag = img.to_string_lossy().bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        let label: String = format!("mn-{}-{:04x}", clean.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>(), tag & 0xffff);
        let m = linux::create(&img, size_gb.clamp(1, 4096) << 30, &passphrase, &label, &Opts::default()).map_err(e)?;
        for (rel, text) in mn_project::template_files(&clean, &template, true) {
            let p = m.mount.join(&rel);
            std::fs::create_dir_all(p.parent().expect("parent")).map_err(e)?;
            std::fs::write(&p, text).map_err(e)?;
        }
        track(&m);
        remember(&app, &img, &clean);
        Ok(m.mount.to_string_lossy().into_owned())
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub async fn workspace_open(app: AppHandle, image: String, passphrase: String) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let img = PathBuf::from(&image);
        let m = linux::open(&img, &passphrase, &Opts::default()).map_err(e)?;
        track(&m);
        let name = load(&app).into_iter().find(|k| k.image == img).map(|k| k.name).unwrap_or_else(|| img.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        remember(&app, &img, &name);
        Ok(m.mount.to_string_lossy().into_owned())
    })
    .await
    .map_err(e)?
}

/// Unmount and lock. The app first lets go of the project if it is open
/// (search index, current project); it fails (staying open) if other
/// programs still use files inside.
#[tauri::command]
pub async fn workspace_close(app: AppHandle, image: String) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let img = PathBuf::from(&image);
        let m = mounted().lock().unwrap().iter().find(|m| m.image == img).cloned().or_else(|| linux::find(&img).ok().flatten()).ok_or("that workspace is not open")?;
        crate::release_project_under(&app, &m.mount);
        linux::close(&m, &Opts::default()).map_err(e)?;
        mounted().lock().unwrap().retain(|x| x.image != img);
        Ok(())
    })
    .await
    .map_err(e)?
}

/// Known workspaces with their live state (open ones are found again after a restart).
#[tauri::command]
pub fn workspace_list(app: AppHandle) -> Value {
    let list: Vec<Value> = load(&app)
        .into_iter()
        .map(|k| {
            let live = linux::find(&k.image).ok().flatten();
            if let Some(m) = &live {
                track(m);
            }
            json!({ "image": k.image, "name": k.name, "exists": k.image.exists(), "mount": live.map(|m| m.mount) })
        })
        .collect();
    json!(list)
}

#[tauri::command]
pub fn workspace_forget(app: AppHandle, image: String) {
    let mut k = load(&app);
    k.retain(|x| x.image != Path::new(&image));
    let _ = std::fs::write(registry(&app), serde_json::to_vec_pretty(&k).unwrap_or_default());
}

/// Panic switch / idle lock: try to lock every open workspace.
pub fn close_all() -> Vec<String> {
    let open: Vec<Mounted> = mounted().lock().unwrap().clone();
    let mut failed = Vec::new();
    for m in open {
        match linux::close(&m, &Opts { allow_prompt: false }) {
            Ok(()) => mounted().lock().unwrap().retain(|x| x.image != m.image),
            Err(x) => failed.push(format!("{}: {x}", m.image.display())),
        }
    }
    failed
}
