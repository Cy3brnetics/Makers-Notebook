//! Phase 2 calendar completion: editing task lines from the calendar,
//! two-way CalDAV sync, and the trigger scheduler.

use super::{err, resolve, AppState, CmdResult};
use mn_planner::caldav::{self, ItemState, SyncState};
use mn_planner::triggers::{self, Action, TriggerFile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, State};

fn now_local() -> chrono::NaiveDateTime {
    chrono::Local::now().naive_local()
}

// -------------------------------------------------------------- task edits

/// Change one task line (due, start, done) in place, keeping the file's encoding and line endings.
#[tauri::command]
pub fn task_edit(file: String, line: usize, edit: mn_markdown::tasks::TaskEdit, state: State<'_, AppState>) -> CmdResult<()> {
    apply_edit(&state, &file, line, &edit)
}

fn apply_edit(state: &AppState, file: &str, line: usize, edit: &mn_markdown::tasks::TaskEdit) -> CmdResult<()> {
    let root = state.root()?;
    let full = resolve(&root, file)?;
    let bytes = std::fs::read(&full).map_err(err)?;
    if mn_vault::note::is_armored_bytes(&bytes) {
        return Err("encrypted notes are not edited from the calendar".into());
    }
    let (profile, text) = mn_file_engine::profile(&bytes);
    let text = text.ok_or(format!("{file} is not a text file"))?;
    // Work in LF like the editor, restore the file's style on write.
    let lf = text.replace("\r\n", "\n");
    let new = mn_markdown::tasks::edit_line(&lf, line, edit)?;
    super::write_file_impl(state, file, &new, super::encoding_id(profile.encoding), super::eol_id(profile.line_endings.style()))
}

// ------------------------------------------------------------------ CalDAV

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CalDavFile {
    url: String,
    user: String,
    #[serde(default)]
    state: SyncState,
    #[serde(default)]
    last_sync: Option<String>,
}

fn caldav_path(root: &Path) -> PathBuf {
    root.join(".maker").join("caldav.json")
}

fn load_caldav(root: &Path) -> CalDavFile {
    std::fs::read_to_string(caldav_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_caldav(root: &Path, c: &CalDavFile) -> CmdResult<()> {
    std::fs::create_dir_all(root.join(".maker")).map_err(err)?;
    super::atomic_write(&caldav_path(root), &serde_json::to_vec_pretty(c).map_err(err)?).map_err(err)
}

#[tauri::command]
pub fn caldav_status(state: State<'_, AppState>) -> CmdResult<Value> {
    let c = load_caldav(&state.root()?);
    Ok(json!({ "url": c.url, "user": c.user, "items": c.state.items.len(), "last_sync": c.last_sync }))
}

#[tauri::command]
pub fn caldav_configure(url: String, user: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let u = url.trim().trim_end_matches('/').to_string() + "/";
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        return Err("the calendar URL must start with https://".into());
    }
    let mut c = load_caldav(&root);
    if c.url != u {
        c.state = SyncState::default(); // a different calendar: start over
    }
    c.url = u;
    c.user = user.trim().to_string();
    save_caldav(&root, &c)
}

#[derive(Serialize)]
pub struct CalDavReport {
    uploaded: usize,
    updated_locally: Vec<String>,
    inbox: usize,
    conflicts: Vec<String>,
    errors: Vec<String>,
}

/// Two-way sync with the configured CalDAV collection. The password is used for this sync only
/// (or comes from the OS keychain when stored there).
#[tauri::command]
pub async fn caldav_sync(password: Option<String>, state: State<'_, AppState>) -> CmdResult<CalDavReport> {
    let root = state.root()?;
    let mut c = load_caldav(&root);
    if c.url.is_empty() {
        return Err("set the calendar URL first".into());
    }
    let pw = match password.filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => super::keychain::get(&format!("caldav:{}", c.url)).unwrap_or_default(),
    };
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().map_err(err)?;
    let auth = |r: reqwest::RequestBuilder| if c.user.is_empty() { r } else { r.basic_auth(&c.user, Some(&pw)) };
    let report = auth(client.request(reqwest::Method::from_bytes(b"REPORT").expect("method"), &c.url))
        .header("Depth", "1")
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(caldav::REPORT_VTODO)
        .send()
        .await
        .map_err(err)?;
    if report.status().as_u16() == 401 {
        return Err("the server refused the user name or password".into());
    }
    if !report.status().is_success() {
        return Err(format!("calendar query failed: HTTP {}", report.status()));
    }
    let remote = caldav::parse_multistatus(&report.text().await.map_err(err)?);
    let tasks = super::project_tasks(state.clone()).await?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let plan = caldav::plan(&tasks, &remote, &c.state, &stamp);
    let mut errors = Vec::new();
    let mut uploaded = 0;
    for u in &plan.uploads {
        let url = format!("{}{}", c.url, u.name);
        match auth(client.put(&url)).header("Content-Type", "text/calendar; charset=utf-8").body(u.ics.clone()).send().await {
            Ok(r) if r.status().is_success() => {
                uploaded += 1;
                let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                let t = tasks.iter().filter(|t| t.meta.due.is_some()).find(|t| caldav::uid_for(&t.file, &t.text) == u.uid);
                c.state.items.insert(u.uid.clone(), ItemState { local_hash: t.map(caldav::task_hash).unwrap_or_default(), etag, href: u.name.clone() });
            }
            Ok(r) => errors.push(format!("{}: HTTP {}", u.name, r.status())),
            Err(e) => errors.push(format!("{}: {e}", u.name)),
        }
    }
    let mut updated = Vec::new();
    for e in &plan.local_edits {
        match apply_edit(&state, &e.file, e.line, &e.edit) {
            Ok(()) => updated.push(e.summary.clone()),
            Err(x) => errors.push(format!("{}: {x}", e.summary)),
        }
    }
    if !plan.inbox.is_empty() {
        let inbox = root.join("calendar-inbox.md");
        let mut text = std::fs::read_to_string(&inbox).unwrap_or_else(|_| "# Calendar inbox\n\nTasks created on another device. Move them where they belong.\n\n".into());
        for l in &plan.inbox {
            text.push_str(l);
            text.push('\n');
        }
        super::atomic_write(&inbox, text.as_bytes()).map_err(err)?;
    }
    // Remember the server's current version of everything we saw, and the local hash after edits.
    let tasks_now = super::project_tasks(state.clone()).await?;
    for r in &remote {
        // Same selection as the plan: only dated tasks sync (an undated task may share the text).
        let local = tasks_now.iter().filter(|t| t.meta.due.is_some()).find(|t| caldav::uid_for(&t.file, &t.text) == r.uid).map(caldav::task_hash);
        let e = c.state.items.entry(r.uid.clone()).or_default();
        if !plan.uploads.iter().any(|u| u.uid == r.uid) {
            e.etag = r.etag.clone();
        }
        e.href = r.href.clone();
        if let Some(h) = local {
            e.local_hash = h;
        }
    }
    c.last_sync = Some(chrono::Local::now().format("%Y-%m-%d %H:%M").to_string());
    save_caldav(&root, &c)?;
    if !updated.is_empty() || !plan.inbox.is_empty() {
        state.publish(mn_events::Topic::FileSave, "caldav", json!({ "file": "calendar" }));
    }
    Ok(CalDavReport { uploaded, updated_locally: updated, inbox: plan.inbox.len(), conflicts: plan.conflicts, errors })
}

// ---------------------------------------------------------------- triggers

fn triggers_path(root: &Path) -> PathBuf {
    root.join(".maker").join("triggers.json")
}

fn load_triggers(root: &Path) -> TriggerFile {
    std::fs::read_to_string(triggers_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn log_path(state: &AppState, root: &Path) -> PathBuf {
    state.data_dir.join("triggers").join(format!("{}.jsonl", mn_history::key(&root.to_string_lossy())))
}

#[tauri::command]
pub fn triggers_get(state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let log: Vec<Value> = std::fs::read_to_string(log_path(&state, &root)).unwrap_or_default().lines().rev().take(50).filter_map(|l| serde_json::from_str(l).ok()).collect();
    Ok(json!({ "triggers": load_triggers(&root).triggers, "log": log, "refused": triggers::REFUSED }))
}

#[tauri::command]
pub fn triggers_save(file: TriggerFile, state: State<'_, AppState>) -> CmdResult<()> {
    for t in &file.triggers {
        t.validate().map_err(|e| format!("{}: {e}", t.name))?;
    }
    let root = state.root()?;
    std::fs::create_dir_all(root.join(".maker")).map_err(err)?;
    super::atomic_write(&triggers_path(&root), &serde_json::to_vec_pretty(&file).map_err(err)?).map_err(err)
}

/// Run one trigger now (also used by the "Run now" button).
#[tauri::command]
pub async fn trigger_run(id: String, app: AppHandle) -> CmdResult<String> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let t = load_triggers(&root).triggers.into_iter().find(|t| t.id == id).ok_or("unknown trigger")?;
    run_action(&app, &t, "manual").await
}

/// Set while a trigger action runs (and briefly after): events it causes do not fire triggers.
static BUSY_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn quiet() -> bool {
    BUSY_UNTIL.lock().unwrap().is_some_and(|t| std::time::Instant::now() < t)
}

async fn run_action(app: &AppHandle, t: &triggers::Trigger, cause: &str) -> CmdResult<String> {
    *BUSY_UNTIL.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(600));
    let r = run_action_inner(app, t, cause).await;
    *BUSY_UNTIL.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
    r
}

async fn run_action_inner(app: &AppHandle, t: &triggers::Trigger, cause: &str) -> CmdResult<String> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let now = now_local();
    let result: CmdResult<String> = match &t.action {
        Action::Compile => {
            let tc = st.config()?.build.toolchain;
            if tc == mn_config::Toolchain::ArduinoCli {
                super::arduino_compile(app.state()).await.map(|r| if r.success { "compiled".into() } else { format!("compile failed ({} diagnostics)", r.diagnostics.len()) })
            } else {
                super::code::build_run(mn_build::Action::Verify, None, app.clone()).await.map(|r| if r.success { "built".into() } else { "build failed".into() })
            }
        }
        Action::Snapshot => super::backups::snapshot_now(&st, &format!("trigger-{}", t.id)).map(|c| format!("snapshot of {} files", c.files)),
        Action::CommitAll { message } => super::vcs::vcs_commit_all(triggers::render(message, now), app.state()).await.map(|r| {
            let n = r.iter().filter(|c| matches!(c.result, mn_vcs::routing::RouteResult::Committed { .. })).count();
            format!("{n} route(s) committed")
        }),
        Action::Notify { text } => {
            let msg = triggers::render(text, now);
            let _ = app.emit("trigger://notify", json!({ "name": t.name, "text": msg }));
            Ok(msg)
        }
    };
    // `action` lets the UI skip a second toast for a notify action.
    let action = serde_json::to_value(&t.action).ok().and_then(|v| v["type"].as_str().map(str::to_string));
    let line = json!({ "ts": now.format("%Y-%m-%d %H:%M:%S").to_string(), "id": t.id, "name": t.name, "cause": cause, "action": action, "ok": result.is_ok(), "result": result.as_ref().map_or_else(|e| e.clone(), |s| s.clone()) });
    let p = log_path(&st, &root);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{line}");
    }
    let _ = app.emit("trigger://ran", &line);
    result
}

/// Background loop: time-based triggers every 30 s; event triggers from the bus.
/// Only the open project's triggers run, and only while the app is open.
pub fn spawn_scheduler(app: AppHandle) {
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last: HashMap<(PathBuf, String), chrono::NaiveDateTime> = HashMap::new();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let Ok(root) = a.state::<AppState>().root() else { continue };
            for t in load_triggers(&root).triggers {
                let key = (root.clone(), t.id.clone());
                // A fresh app start does not replay a whole day of missed interval runs.
                let prev = *last.entry(key.clone()).or_insert_with(|| if matches!(t.when, triggers::When::Interval { .. }) { now_local() } else { now_local() - chrono::Duration::days(1) });
                if t.due(now_local(), Some(prev)) {
                    last.insert(key, now_local());
                    let _ = run_action(&a, &t, "schedule").await;
                }
            }
        }
    });
    let mut rx = app.state::<AppState>().bus.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            let v = ev.to_json();
            // Our own actions publish events too; never let a trigger fire from a trigger.
            if quiet() || v["source"].as_str().is_some_and(|s| s == "trigger" || s == "caldav") {
                continue;
            }
            let topic = v["topic"].as_str().unwrap_or("").to_string();
            let file = v["payload"]["file"].as_str().map(str::to_string);
            let Ok(root) = app.state::<AppState>().root() else { continue };
            for t in load_triggers(&root).triggers {
                if t.matches_event(&topic, file.as_deref()) {
                    let _ = run_action(&app, &t, &topic).await;
                }
            }
        }
    });
}
