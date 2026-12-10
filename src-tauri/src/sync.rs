//! Desktop sync client (ADR 0017): settings, the background loop and the
//! commands behind Settings → Sync.
//!
//! Settings live in the project config's `sync` section. `server`, `project`,
//! `device` and `enabled` are saved to the device-local config.local.json by
//! the UI. `include`, `exclude` and `max_file_mb` are shared. The device token
//! is kept in the OS keychain only.

use super::{err, keychain, AppState, CmdResult};
use mn_sync::{Report, Rules, SyncConfig};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Settings {
    enabled: bool,
    server: Option<String>,
    project: Option<String>,
    device: Option<String>,
    include: Vec<String>,
    exclude: Vec<String>,
    max_file_mb: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// off | unconfigured | inactive | idle | syncing | error
    state: String,
    server: Option<String>,
    project: Option<String>,
    device: String,
    vcs: String,
    last_ok: Option<u64>,
    error: Option<String>,
    last: Option<Report>,
    /// Conflict copies made since the user last dismissed them.
    conflicts: Vec<(String, String)>,
}

struct Inner {
    status: Mutex<Status>,
    held: Mutex<BTreeSet<String>>,
    wake: (Mutex<bool>, Condvar),
    running: Mutex<()>,
}

static INNER: OnceLock<Arc<Inner>> = OnceLock::new();

fn inner() -> &'static Arc<Inner> {
    INNER.get_or_init(|| {
        Arc::new(Inner { status: Mutex::new(Status { state: "off".into(), ..Default::default() }), held: Mutex::new(BTreeSet::new()), wake: (Mutex::new(false), Condvar::new()), running: Mutex::new(()) })
    })
}

/// Wake the loop soon (after a save).
pub fn poke() {
    let (m, c) = &inner().wake;
    *m.lock().unwrap() = true;
    c.notify_one();
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn default_device() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "desktop".into())
}

fn token_key(server: &str, project: &str) -> String {
    format!("sync:{}|{project}", server.trim_end_matches('/'))
}

fn settings(st: &AppState) -> Option<(PathBuf, Settings)> {
    let root = st.root().ok()?;
    let cfg = st.config().ok()?;
    let s = cfg.extra.get("sync").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    Some((root, s))
}

/// The project's sync server and its device token: the relay for code-protected shares (ADR 0028 §7).
pub(crate) fn relay_target(st: &AppState) -> Option<(String, Option<String>)> {
    let (_, s) = settings(st)?;
    let server = s.server.filter(|v| !v.trim().is_empty())?;
    let token = s.project.as_deref().and_then(|p| keychain::get(&token_key(&server, p)));
    Some((server.trim_end_matches('/').to_string(), token))
}

fn set_status(app: &AppHandle, f: impl FnOnce(&mut Status)) {
    let snapshot = {
        let mut s = inner().status.lock().unwrap();
        f(&mut s);
        s.clone()
    };
    let _ = app.emit("sync://status", &snapshot);
}

/// One sync (repeating while the hub changed underneath, at most 3 passes).
fn run_pass(app: &AppHandle) {
    let _guard = inner().running.lock().unwrap();
    let st = app.state::<AppState>();
    let Some((root, s)) = settings(&st) else {
        set_status(app, |x| x.state = "off".into());
        return;
    };
    let device = s.device.clone().filter(|d| !d.trim().is_empty()).unwrap_or_else(default_device);
    let vcs = format!("{:?}", mn_sync::rules::detect_vcs(&root)).to_lowercase();
    set_status(app, |x| {
        x.server = s.server.clone();
        x.project = s.project.clone();
        x.device = device.clone();
        x.vcs = vcs.clone();
    });
    if !s.enabled {
        set_status(app, |x| x.state = "off".into());
        return;
    }
    let (Some(server), Some(project)) = (s.server.clone().filter(|v| !v.is_empty()), s.project.clone().filter(|v| !v.is_empty())) else {
        set_status(app, |x| x.state = "unconfigured".into());
        return;
    };
    let Some(token) = keychain::get(&token_key(&server, &project)) else {
        set_status(app, |x| {
            x.state = "error".into();
            x.error = Some("no device token saved for this server: paste one in Settings → Sync".into());
        });
        return;
    };
    let rules = match Rules::new(&root, &SyncConfig { include: s.include.clone(), exclude: s.exclude.clone(), max_file_mb: s.max_file_mb }) {
        Ok(r) => r,
        Err(e) => {
            set_status(app, |x| {
                x.state = "error".into();
                x.error = Some(e.to_string());
            });
            return;
        }
    };
    if !rules.active() {
        set_status(app, |x| {
            x.state = "inactive".into();
            x.error = None;
        });
        return;
    }
    set_status(app, |x| x.state = "syncing".into());
    let held = inner().held.lock().unwrap().clone();
    let result = (|| -> Result<Report, String> {
        let mut remote = mn_sync::http::HttpRemote::new(&server, &project, &token).map_err(err)?;
        let mut total = Report::default();
        for _ in 0..3 {
            let r = mn_sync::sync_held(&root, &rules, &mut remote, &device, &held).map_err(err)?;
            let again = r.retry;
            merge(&mut total, r);
            if !again {
                break;
            }
        }
        Ok(total)
    })();
    match result {
        Ok(rep) => {
            let changed = rep.changed_local();
            refresh_search(&st, &root, &changed);
            if !changed.is_empty() || !rep.uploaded.is_empty() || !rep.deleted_remote.is_empty() {
                let _ = app.emit("sync://changed", json!({ "paths": changed, "conflicts": rep.conflicts }));
            }
            set_status(app, |x| {
                x.state = "idle".into();
                x.error = None;
                x.last_ok = Some(now_secs());
                x.conflicts.extend(rep.conflicts.iter().cloned());
                x.last = Some(rep);
            });
        }
        Err(e) => set_status(app, |x| {
            x.state = "error".into();
            x.error = Some(e);
        }),
    }
}

fn merge(t: &mut Report, r: Report) {
    t.rev = r.rev;
    t.uploaded.extend(r.uploaded);
    t.downloaded.extend(r.downloaded);
    t.trashed.extend(r.trashed);
    t.deleted_remote.extend(r.deleted_remote);
    t.merged.extend(r.merged);
    t.conflicts.extend(r.conflicts);
    t.skipped = r.skipped;
    t.retry = r.retry;
    t.inactive = r.inactive;
}

/// Keep the search index current for files sync wrote or removed.
fn refresh_search(st: &AppState, root: &std::path::Path, paths: &[String]) {
    let mut g = st.search.lock().unwrap();
    let Some(idx) = g.as_mut() else { return };
    for p in paths {
        match std::fs::read(root.join(p)) {
            Ok(b) => {
                if let (_, Some(text)) = mn_file_engine::profile(&b) {
                    let _ = idx.put(p, &text, 0, b.len() as i64);
                }
            }
            Err(_) => {
                let _ = idx.remove(p);
            }
        }
    }
}

/// Background loop: every 30 s, and 1.5 s after a save.
pub fn spawn_loop(app: AppHandle) {
    std::thread::spawn(move || loop {
        let (m, c) = &inner().wake;
        let woken = {
            let g = m.lock().unwrap();
            let (mut g, _) = c.wait_timeout_while(g, Duration::from_secs(30), |w| !*w).unwrap();
            std::mem::take(&mut *g)
        };
        if woken {
            std::thread::sleep(Duration::from_millis(1500));
            *m.lock().unwrap() = false;
        }
        let enabled = settings(&app.state::<AppState>()).is_some_and(|(_, s)| s.enabled);
        if enabled {
            run_pass(&app);
        }
    });
}

// ------------------------------------------------------------------ commands

#[tauri::command]
pub fn sync_status() -> Status {
    inner().status.lock().unwrap().clone()
}

#[tauri::command]
pub async fn sync_now(app: AppHandle) -> CmdResult<Status> {
    tauri::async_runtime::spawn_blocking(move || {
        run_pass(&app);
        inner().status.lock().unwrap().clone()
    })
    .await
    .map_err(err)
}

#[tauri::command]
pub fn sync_has_token(server: String, project: String) -> bool {
    keychain::get(&token_key(&server, &project)).is_some()
}

/// Save (or with `None`, forget) the device token in the OS keychain.
#[tauri::command]
pub fn sync_set_token(server: String, project: String, token: Option<String>) -> CmdResult<()> {
    let key = token_key(&server, &project);
    match token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        Some(t) => keychain::set(&key, &t),
        None => keychain::delete(&key),
    }
}

/// Check the server, project and token without syncing.
#[tauri::command]
pub async fn sync_test(server: String, project: String, token: Option<String>) -> CmdResult<serde_json::Value> {
    let token = token.filter(|t| !t.trim().is_empty()).or_else(|| keychain::get(&token_key(&server, &project))).ok_or("paste the device token first")?;
    tauri::async_runtime::spawn_blocking(move || {
        use mn_sync::Remote;
        let mut r = mn_sync::http::HttpRemote::new(&server, &project, token.trim()).map_err(err)?;
        let m = r.manifest().map_err(err)?;
        Ok(json!({ "files": m.files.len(), "rev": m.rev }))
    })
    .await
    .map_err(err)?
}

/// Files open in an editor with unsaved edits (never overwritten by sync).
#[tauri::command]
pub fn sync_hold(paths: Vec<String>) {
    *inner().held.lock().unwrap() = paths.into_iter().collect();
}

#[tauri::command]
pub fn sync_dismiss_conflicts(app: AppHandle) {
    set_status(&app, |x| x.conflicts.clear());
}

#[tauri::command]
pub fn sync_device_default() -> String {
    default_device()
}
