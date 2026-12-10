//! Attach to `blade-daemon` (docs/integration.md §33).
//!
//! On start-up and then every few seconds the app looks for a running
//! daemon (`<app data>/daemon/daemon.json` + the 0600 token file). When it
//! finds one it attaches with the open project, pings it, pulls the
//! daemon's observations into the assistant (`assistant::observe`), answers
//! phone chat messages with the chat model (text only), and reports check
//! results. When no daemon runs, the Channels panel starts an in-process
//! one that only runs the phone channels (`Config::embedded`).

use crate::{AppState, CmdResult};
use mn_daemon::client::Client;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager};

#[derive(Default)]
pub struct DaemonState {
    /// The real background service, when one runs.
    client: Mutex<Option<Client>>,
    /// The in-process channels-only daemon (no background service running).
    embedded: Mutex<Option<mn_daemon::Daemon>>,
    last_obs: AtomicU64,
    last_ping_ms: AtomicU64,
}

impl DaemonState {
    /// Whoever runs the channels now: the background service, else the in-process one.
    pub fn target(&self) -> Option<Client> {
        if let Some(c) = self.client.lock().unwrap().clone() {
            return Some(c);
        }
        self.embedded.lock().unwrap().as_ref().map(|d| Client::direct(d.port(), d.token()))
    }

    pub fn service_running(&self) -> bool {
        self.client.lock().unwrap().is_some()
    }

    /// Start the in-process channels-only daemon if nothing runs yet.
    pub fn ensure_target(&self, app: &AppHandle) -> CmdResult<Client> {
        if let Some(c) = self.target() {
            return Ok(c);
        }
        let data = app.state::<AppState>().data_dir.clone();
        let mut cfg = mn_daemon::Config::new(&data);
        cfg.embedded = true;
        let d = mn_daemon::Daemon::start(cfg)?;
        let c = Client::direct(d.port(), d.token());
        let _ = c.post("/attach", &json!({ "client": "app (in-process)" }));
        *self.embedded.lock().unwrap() = Some(d);
        Ok(c)
    }
}

fn now_ms() -> u64 {
    mn_daemon::now_ms()
}

fn project(app: &AppHandle) -> Option<String> {
    app.state::<AppState>().root().ok().map(|p| p.to_string_lossy().into_owned())
}

/// One round: find/attach, ping, pull observations, answer phone chat.
fn round(app: &AppHandle) {
    let st = app.state::<DaemonState>();
    let data = app.state::<AppState>().data_dir.clone();
    let have = st.client.lock().unwrap().is_some();
    if !have {
        if let Some(c) = Client::discover(&data) {
            if c.post("/attach", &json!({ "client": "app", "project": project(app) })).is_ok() {
                st.last_obs.store(c.get("/status").ok().and_then(|s| s["observations"].as_u64()).unwrap_or(0).saturating_sub(50), Ordering::Relaxed);
                // The background service takes over the channels: stop the in-process one.
                if let Some(d) = st.embedded.lock().unwrap().take() {
                    d.stop();
                    crate::channels::push_token(app, &c);
                }
                *st.client.lock().unwrap() = Some(c);
            }
        }
    } else if now_ms().saturating_sub(st.last_ping_ms.load(Ordering::Relaxed)) > 30_000 {
        st.last_ping_ms.store(now_ms(), Ordering::Relaxed);
        let c = st.client.lock().unwrap().clone();
        let alive = c.as_ref().map(|c| c.post("/ping", &json!({}))).map(|r| match r {
            Ok(v) if v["attached"] == false => c.as_ref().map(|c| c.post("/attach", &json!({ "client": "app", "project": project(app) })).is_ok()).unwrap_or(false),
            Ok(_) => true,
            Err(_) => false,
        });
        if alive != Some(true) {
            *st.client.lock().unwrap() = None;
        }
    }
    if let Some(c) = st.client.lock().unwrap().clone() {
        let since = st.last_obs.load(Ordering::Relaxed);
        if let Ok(v) = c.get(&format!("/observations?since={since}")) {
            for o in v["items"].as_array().cloned().unwrap_or_default() {
                if let Ok(kind) = serde_json::from_value::<mn_assistant::ambient::ObsKind>(o["kind"].clone()) {
                    crate::assistant::observe(app, kind, o["subject"].as_str().unwrap_or("blade-daemon"));
                }
            }
            st.last_obs.store(v["next"].as_u64().unwrap_or(since), Ordering::Relaxed);
        }
    }
    if let Some(c) = st.target() {
        crate::channels::answer_chat(app, &c);
    }
}

pub fn spawn(app: AppHandle) {
    // Check results feed the daemon's heartbeat.
    let a2 = app.clone();
    app.listen("checks://finished", move |e| {
        let Ok(v) = serde_json::from_str::<Value>(e.payload()) else { return };
        let r = &v["result"];
        let Some(c) = a2.state::<DaemonState>().client.lock().unwrap().clone() else { return };
        let body = json!({
            "project": project(&a2).unwrap_or_default(),
            "id": r["id"], "label": r["label"],
            "ok": r["status"] == "passed",
            "errors": r["errors"].as_u64().unwrap_or(0),
            "at_ms": now_ms(),
        });
        std::thread::spawn(move || {
            let _ = c.post("/report/check", &body);
        });
    });
    std::thread::Builder::new()
        .name("blade-daemon-attach".into())
        .spawn(move || loop {
            // spawn() runs during setup, before AppState is managed: wait for it.
            if app.try_state::<crate::AppState>().is_some() {
                round(&app);
            }
            std::thread::sleep(Duration::from_secs(2));
        })
        .ok();
}

/// Detach when the app closes (the daemon also times out after 90 s).
pub fn detach(app: &AppHandle) {
    if let Some(st) = app.try_state::<DaemonState>() {
        if let Some(c) = st.client.lock().unwrap().take() {
            let _ = c.post("/detach", &json!({}));
        }
        if let Some(d) = st.embedded.lock().unwrap().take() {
            d.stop();
        }
    }
}

#[tauri::command]
pub fn daemon_status(app: AppHandle) -> Value {
    let st = app.state::<DaemonState>();
    let c = st.client.lock().unwrap().clone();
    match c {
        Some(c) => json!({ "running": true, "embedded": false, "status": c.get("/status").ok() }),
        None => json!({ "running": false, "embedded": st.embedded.lock().unwrap().is_some(), "status": Value::Null }),
    }
}

#[tauri::command]
pub fn daemon_pending(app: AppHandle) -> CmdResult<Value> {
    let c = app.state::<DaemonState>().client.lock().unwrap().clone().ok_or("The background service is not running.")?;
    c.get("/pending")
}

/// The user clicked Approve or Deny on a waiting item.
#[tauri::command]
pub fn daemon_decide(n: u32, approve: bool, app: AppHandle) -> CmdResult<Value> {
    let c = app.state::<DaemonState>().client.lock().unwrap().clone().ok_or("The background service is not running.")?;
    c.post(if approve { "/pending/approve" } else { "/pending/deny" }, &json!({ "n": n }))
}

/// Agent CLIs the background service may start for the manager while the
/// window is closed. The user sets this in the manager panel; each one
/// added is a permission the user raised (audited by the assistant).
#[tauri::command]
pub fn daemon_workers_set(workers: Vec<String>, app: AppHandle) -> CmdResult<Value> {
    let mut clean: Vec<String> = Vec::new();
    for w in workers.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
        if mn_daemon::manager::cli_kind(w).is_none() {
            return Err(format!("{w}: {}", mn_daemon::manager::NEEDS_APP));
        }
        if !clean.iter().any(|c| c == w) {
            clean.push(w.to_string());
        }
    }
    let data = app.state::<AppState>().data_dir.clone();
    let mut cfg = mn_daemon::settings::FileConfig::load(&data);
    for w in clean.iter().filter(|w| !cfg.closed_workers.contains(w)) {
        crate::assistant::audit_permission(&app, &format!("closed-window worker {w}"), true);
    }
    for w in cfg.closed_workers.iter().filter(|w| !clean.contains(w)) {
        crate::assistant::audit_permission(&app, &format!("closed-window worker {w}"), false);
    }
    cfg.closed_workers = clean;
    cfg.save(&data)?;
    if let Some(c) = app.state::<DaemonState>().client.lock().unwrap().clone() {
        let _ = c.post("/config/reload", &json!({}));
    }
    Ok(json!({ "closed_workers": cfg.closed_workers }))
}

/// The daemon's own settings the panel shows (no secrets).
#[tauri::command]
pub fn daemon_settings(app: AppHandle) -> Value {
    let cfg = mn_daemon::settings::FileConfig::load(&app.state::<AppState>().data_dir);
    json!({ "closed_workers": cfg.closed_workers, "closed_autonomy": cfg.closed_autonomy, "choices": ["claude-code", "antigravity", "codex"] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_finds_attaches_and_detaches_from_a_daemon() {
        let d = tempfile::tempdir().unwrap();
        assert!(Client::discover(d.path()).is_none());
        let mut cfg = mn_daemon::Config::new(d.path());
        cfg.heartbeat_ms = Some(100);
        cfg.tick_ms = 20;
        let daemon = mn_daemon::Daemon::start(cfg).unwrap();
        let c = Client::discover(d.path()).expect("found");
        let s = c.post("/attach", &json!({ "client": "app" })).unwrap();
        assert_eq!(s["attached"]["client"], "app");
        c.post("/detach", &json!({})).unwrap();
        assert!(c.get("/status").unwrap()["attached"].is_null());
        daemon.stop();
        assert!(Client::discover(d.path()).is_none());
    }
}
