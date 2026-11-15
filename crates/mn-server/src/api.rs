//! Projects, the sync hub endpoints (ADR 0017) and the browser's command
//! subset (`/api/invoke/<cmd>`, mirroring the desktop's Tauri commands).

use crate::auth::{bad, principal, ApiError, ApiResult, Principal, Shared};
use crate::state::{App, Role};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine as _;
use mn_sync::PutResult;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::sync::{Arc, Mutex};

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

// ------------------------------------------------------------------ projects

pub async fn projects_list(State(app): State<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::GET)?;
    let mut out = Vec::new();
    for id in app.list_projects() {
        if let Ok(s) = app.store(&id) {
            let m = s.lock().unwrap().manifest();
            out.push(json!({ "id": id, "files": m.files.len(), "rev": m.rev }));
        }
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
pub struct NewProject {
    id: String,
}

pub async fn projects_create(State(app): State<Shared>, h: HeaderMap, Json(n): Json<NewProject>) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::POST)?.need(Role::Maker)?;
    app.create_project(&n.id).map_err(bad)?;
    Ok(Json(json!({ "id": n.id })))
}

// ------------------------------------------------------------------ sync hub

#[derive(Deserialize)]
pub struct PathQ {
    path: String,
    #[serde(default)]
    hash: Option<String>,
}

fn store_for(app: &App, project: &str) -> ApiResult<Arc<Mutex<mn_sync::Store>>> {
    app.store(project).map_err(|e| ApiError(StatusCode::NOT_FOUND, e))
}

pub async fn sync_manifest(State(app): State<Shared>, h: HeaderMap, Path(project): Path<String>) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::GET)?;
    let s = store_for(&app, &project)?;
    let m = s.lock().unwrap().manifest();
    Ok(Json(serde_json::to_value(m).map_err(internal)?))
}

fn octets(b: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "application/octet-stream"), (header::CACHE_CONTROL, "no-store")], b).into_response()
}

pub async fn sync_get(State(app): State<Shared>, h: HeaderMap, Path(project): Path<String>, Query(q): Query<PathQ>) -> ApiResult<Response> {
    principal(&app, &h, &Method::GET)?;
    let s = store_for(&app, &project)?;
    let b = s.lock().unwrap().read(&q.path).map_err(|e| ApiError(StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(octets(b))
}

pub async fn sync_blob(State(app): State<Shared>, h: HeaderMap, Path((project, hash)): Path<(String, String)>) -> ApiResult<Response> {
    principal(&app, &h, &Method::GET)?;
    let s = store_for(&app, &project)?;
    let b = s.lock().unwrap().blob(&hash).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such version".into()))?;
    Ok(octets(b))
}

fn if_match(h: &HeaderMap) -> ApiResult<Option<String>> {
    match h.get(header::IF_MATCH).and_then(|v| v.to_str().ok()).map(|v| v.trim().trim_matches('"')) {
        None => Err(bad("If-Match is required (use * for a new file)")),
        Some("*") => Ok(None),
        Some(v) => Ok(Some(v.to_string())),
    }
}

fn put_response(r: PutResult) -> Response {
    let code = match r {
        PutResult::Ok { .. } => StatusCode::OK,
        PutResult::Conflict { .. } => StatusCode::CONFLICT,
        PutResult::NeedData => StatusCode::PRECONDITION_REQUIRED,
    };
    (code, Json(r)).into_response()
}

pub async fn sync_put(State(app): State<Shared>, h: HeaderMap, Path(project): Path<String>, Query(q): Query<PathQ>, body: Bytes) -> ApiResult<Response> {
    let p = principal(&app, &h, &Method::PUT)?;
    p.need(Role::Maker)?;
    let base = if_match(&h)?;
    let hash = q.hash.ok_or_else(|| bad("hash is required"))?;
    let no_data = h.get("x-mn-no-data").is_some();
    let s = store_for(&app, &project)?;
    let r = s
        .lock()
        .unwrap()
        .put(&q.path, &hash, (!no_data).then_some(&body[..]), base.as_deref(), &p.device)
        .map_err(|e| bad(e.to_string()))?;
    if matches!(r, PutResult::Ok { .. }) {
        reindex_one(&app, &project, &q.path);
    }
    Ok(put_response(r))
}

pub async fn sync_delete(State(app): State<Shared>, h: HeaderMap, Path(project): Path<String>, Query(q): Query<PathQ>) -> ApiResult<Response> {
    let p = principal(&app, &h, &Method::DELETE)?;
    p.need(Role::Maker)?;
    let base = if_match(&h)?.ok_or_else(|| bad("If-Match must name the current hash"))?;
    let s = store_for(&app, &project)?;
    let r = s.lock().unwrap().delete(&q.path, &base, &p.device).map_err(|e| bad(e.to_string()))?;
    if matches!(r, PutResult::Ok { .. }) {
        reindex_one(&app, &project, &q.path);
    }
    Ok(put_response(r))
}

pub async fn sync_history(State(app): State<Shared>, h: HeaderMap, Path(project): Path<String>) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::GET)?;
    let s = store_for(&app, &project)?;
    let mut log = s.lock().unwrap().history();
    let n = log.len();
    let log = log.split_off(n.saturating_sub(200));
    Ok(Json(serde_json::to_value(log).map_err(internal)?))
}

// ------------------------------------------------------------------ search

fn search_index(app: &App, project: &str) -> Result<Arc<Mutex<mn_search::SearchIndex>>, String> {
    let mut m = app.search.lock().unwrap();
    if let Some(i) = m.get(project) {
        return Ok(i.clone());
    }
    let files = app.store(project)?.lock().unwrap().files_dir();
    let mut idx = mn_search::SearchIndex::open(&app.projects_dir().join(project).join("meta/search.db")).map_err(|e| e.to_string())?;
    idx.index_dir(&files).map_err(|e| e.to_string())?;
    let i = Arc::new(Mutex::new(idx));
    m.insert(project.to_string(), i.clone());
    Ok(i)
}

fn reindex_one(app: &App, project: &str, path: &str) {
    let Some(idx) = app.search.lock().unwrap().get(project).cloned() else { return };
    let Ok(store) = app.store(project) else { return };
    let abs = store.lock().unwrap().files_dir().join(path);
    let mut idx = idx.lock().unwrap();
    match fs::read(&abs) {
        Ok(b) => {
            let (_, text) = mn_file_engine::profile(&b);
            if let Some(t) = text {
                let _ = idx.put(path, &t, 0, b.len() as i64);
            }
        }
        Err(_) => {
            let _ = idx.remove(path);
        }
    }
}

// ------------------------------------------------------------------ invoke

fn arg<T: serde::de::DeserializeOwned>(a: &Value, k: &str) -> ApiResult<T> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| bad(format!("{k}: {e}")))
}

fn check_not_root(rel: &str) -> ApiResult<()> {
    let r = rel.trim().trim_matches('/');
    if r.is_empty() || r == "." {
        return Err(bad("not on the project folder itself"));
    }
    if r == ".maker" || r.starts_with(".maker/trash") {
        return Err(bad("that folder is managed by the app"));
    }
    Ok(())
}

/// The project for this request: the session's open project, or the
/// `X-MN-Project` header (token clients).
fn project_of(app: &App, p: &Principal, h: &HeaderMap) -> ApiResult<String> {
    if let Some(v) = h.get("x-mn-project").and_then(|v| v.to_str().ok()) {
        return Ok(v.to_string());
    }
    let sid = p.session.clone().unwrap_or_default();
    app.sessions.lock().unwrap().get(&sid).and_then(|s| s.project.clone()).ok_or_else(|| bad("no project is open"))
}

/// Commands that work on the open project.
const PROJECT_CMDS: &[&str] = &[
    "list_dir", "read_file", "read_bytes", "absolute_path", "write_file", "write_bytes", "create_file", "create_dir", "rename_path",
    "duplicate_path", "trash_path", "search", "reindex", "project_tasks", "save_config", "save_local_config",
];

/// Commands the browser version can't run, with the reason shown to the user.
pub const DESKTOP_ONLY: &str = "is not available in the browser version: use the desktop app, or a tool the server provides";

pub async fn invoke(State(app): State<Shared>, h: HeaderMap, Path(cmd): Path<String>, body: Bytes) -> ApiResult<Response> {
    let p = principal(&app, &h, &Method::POST)?;
    let args: Value = if body.is_empty() { json!({}) } else { serde_json::from_slice(&body).map_err(|e| bad(e.to_string()))? };
    let app2 = app.clone();
    let h2 = h.clone();
    // File work is blocking; keep it off the async workers.
    tokio::task::spawn_blocking(move || run(&app2, &p, &h2, &cmd, &args)).await.map_err(internal)?
}

fn view(app: &App, id: &str) -> ApiResult<Value> {
    let files = app.store(id).map_err(bad)?.lock().unwrap().files_dir();
    let loaded = mn_config::load(&files).map_err(|e| bad(e.to_string()))?;
    Ok(json!({
        "root": id,
        "name": loaded.config.project_name.clone(),
        "build_actions": false,
        "loaded": loaded,
    }))
}

fn run(app: &App, p: &Principal, h: &HeaderMap, cmd: &str, a: &Value) -> ApiResult<Response> {
    let ok = |v: Value| Ok(Json(v).into_response());
    match cmd {
        "app_info" => {
            return ok(json!({ "version": env!("CARGO_PKG_VERSION"), "milestone": "server", "arduino_cli": null, "ai": "not available in the browser version" }))
        }
        "open_project" => {
            let id: String = arg(a, "path")?;
            let v = view(app, &id)?;
            if let Some(sid) = &p.session {
                if let Some(s) = app.sessions.lock().unwrap().get_mut(sid) {
                    s.project = Some(id.clone());
                }
            }
            // Warm the search index in the background.
            let _ = search_index(app, &id);
            return ok(v);
        }
        "md_kanban" => return ok(json!(mn_markdown::kanban::parse(&arg::<String>(a, "text")?))),
        "md_outline" => return ok(json!(mn_markdown::outline::parse(&arg::<String>(a, "text")?))),
        "md_kanban_edit" => return ok(json!(mn_markdown::ops::kanban_edit(&arg::<String>(a, "text")?, arg(a, "op")?).map_err(bad)?)),
        "md_outline_edit" => return ok(json!(mn_markdown::ops::outline_edit(&arg::<String>(a, "text")?, arg(a, "op")?).map_err(bad)?)),
        "emit_ui_event" | "secure_touch" => return ok(Value::Null),
        "git_status" => return ok(Value::Null),
        "secure_status" => return ok(json!({ "notes": { "configured": false, "unlocked": false }, "vault": { "configured": false, "unlocked": false }, "idle_minutes": 0 })),
        "serial_status" => return ok(Value::Null),
        "serial_ports" => {
            p.need(Role::Maker)?;
            let mut ports = serde_json::to_value(mn_serial::list_ports().map_err(|e| bad(e.to_string()))?).map_err(internal)?;
            if let (Some(list), Ok(extra)) = (ports.as_array_mut(), std::env::var("MN_SERIAL_EXTRA")) {
                for name in extra.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    list.push(json!({ "name": name, "kind": "virtual", "vid": null, "pid": null, "manufacturer": null, "product": "configured on the server", "serial_number": null }));
                }
            }
            return ok(ports);
        }
        "project_create" => {
            p.need(Role::Maker)?;
            let clean = mn_project::clean_name(&arg::<String>(a, "name")?).map_err(bad)?;
            let id: String = clean.to_lowercase().replace(' ', "-").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
            app.create_project(&id).map_err(bad)?;
            let store = app.store(&id).map_err(bad)?;
            let mut st = store.lock().unwrap();
            let root = st.files_dir();
            for (rel, text) in mn_project::template_files(&clean, &arg::<String>(a, "template").unwrap_or_default(), false) {
                let full = root.join(&rel);
                fs::create_dir_all(full.parent().expect("parent")).map_err(internal)?;
                mn_project::atomic_write(&full, text.as_bytes()).map_err(internal)?;
                st.note_disk(&rel, &p.device).map_err(|e| bad(e.to_string()))?;
            }
            return ok(json!(id));
        }
        c if !PROJECT_CMDS.contains(&c) => return Err(ApiError(StatusCode::NOT_IMPLEMENTED, format!("{cmd} {DESKTOP_ONLY}"))),
        _ => {}
    }
    let id = project_of(app, p, h)?;
    let store = app.store(&id).map_err(bad)?;
    let root = store.lock().unwrap().files_dir();
    let device = p.device.clone();
    // Writes hold the store lock from the disk write until the change is
    // recorded as a sync revision, so a concurrent sync upload can't slip in
    // between; then search is refreshed.
    let commit = |paths: &[String], f: &mut dyn FnMut() -> std::io::Result<()>| -> ApiResult<()> {
        {
            let mut st = store.lock().unwrap();
            f().map_err(internal)?;
            for path in paths {
                st.note_disk(path, &device).map_err(|e| bad(e.to_string()))?;
            }
        }
        for path in paths {
            reindex_one(app, &id, path);
        }
        Ok(())
    };
    let resolve = |rel: &str| mn_project::resolve(&root, rel).map_err(bad);
    let write_role = || p.need(Role::Maker);
    match cmd {
        "list_dir" => {
            let path: String = arg(a, "path")?;
            ok(json!(mn_project::list_dir(&resolve(&path)?, &path).map_err(bad)?))
        }
        "read_file" => {
            let path: String = arg(a, "path")?;
            let enc: Option<String> = arg(a, "encoding")?;
            let full = resolve(&path)?;
            let b = fs::read(&full).map_err(|e| bad(format!("{path}: {e}")))?;
            ok(json!(mn_project::file_view(path, &b, enc).map_err(bad)?))
        }
        "read_bytes" => {
            let full = resolve(&arg::<String>(a, "path")?)?;
            let len = fs::metadata(&full).map_err(|e| bad(e.to_string()))?.len();
            if len > mn_project::READ_BYTES_MAX {
                return Err(bad("file too large"));
            }
            Ok(octets(fs::read(&full).map_err(|e| bad(e.to_string()))?))
        }
        "absolute_path" => ok(json!(arg::<String>(a, "path")?)),
        "write_file" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            let full = resolve(&path)?;
            if let Ok(b) = fs::read(&full) {
                if mn_vault::note::is_armored_bytes(&b) {
                    return Err(bad("encrypted notes can't be edited in the browser version"));
                }
            }
            let (_, bytes) = mn_project::encode_text(&arg::<String>(a, "text")?, &arg::<String>(a, "encoding")?, &arg::<String>(a, "lineEnding")?).map_err(bad)?;
            if let Some(d) = full.parent() {
                fs::create_dir_all(d).map_err(internal)?;
            }
            commit(&[path], &mut || mn_project::atomic_write(&full, &bytes))?;
            ok(Value::Null)
        }
        "write_bytes" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            let full = resolve(&path)?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(arg::<String>(a, "data")?.trim()).map_err(|e| bad(e.to_string()))?;
            if let Some(d) = full.parent() {
                fs::create_dir_all(d).map_err(internal)?;
            }
            commit(&[path], &mut || mn_project::atomic_write(&full, &bytes))?;
            ok(Value::Null)
        }
        "create_file" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            let full = resolve(&path)?;
            if full.exists() {
                return Err(bad(format!("{path} already exists")));
            }
            if let Some(d) = full.parent() {
                fs::create_dir_all(d).map_err(internal)?;
            }
            commit(&[path], &mut || fs::write(&full, b""))?;
            ok(Value::Null)
        }
        "create_dir" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            check_not_root(&path)?;
            let full = resolve(&path)?;
            if full.exists() {
                return Err(bad(format!("{path} already exists")));
            }
            fs::create_dir_all(&full).map_err(internal)?;
            ok(Value::Null)
        }
        "rename_path" => {
            write_role()?;
            let (from, to): (String, String) = (arg(a, "from")?, arg(a, "to")?);
            check_not_root(&from)?;
            check_not_root(&to)?;
            let (fa, ta) = (resolve(&from)?, resolve(&to)?);
            if !fa.exists() {
                return Err(bad(format!("{from} does not exist")));
            }
            if ta.exists() {
                return Err(bad(format!("{to} already exists")));
            }
            if ta.starts_with(&fa) {
                return Err(bad("cannot move a folder into itself"));
            }
            if let Some(d) = ta.parent() {
                fs::create_dir_all(d).map_err(internal)?;
            }
            let moved = files_under(&root, &from);
            let mut paths: Vec<String> = moved.iter().map(|f| format!("{to}{}", &f[from.len()..])).collect();
            paths.extend(moved);
            commit(&paths, &mut || fs::rename(&fa, &ta))?;
            ok(Value::Null)
        }
        "duplicate_path" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            check_not_root(&path)?;
            let fa = resolve(&path)?;
            if fa.is_dir() {
                return Err(bad("duplicating folders is not available in the browser version"));
            }
            let (dir, file) = path.rsplit_once('/').map(|(d, f)| (format!("{d}/"), f.to_string())).unwrap_or((String::new(), path.clone()));
            let (stem, ext) = file.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map(|(s, e)| (s.to_string(), format!(".{e}"))).unwrap_or((file.clone(), String::new()));
            for n in 1..1000 {
                let rel = if n == 1 { format!("{dir}{stem} copy{ext}") } else { format!("{dir}{stem} copy {n}{ext}") };
                let b = resolve(&rel)?;
                if !b.exists() {
                    commit(std::slice::from_ref(&rel), &mut || fs::copy(&fa, &b).map(|_| ()))?;
                    return ok(json!(rel));
                }
            }
            Err(bad("too many copies"))
        }
        "trash_path" => {
            write_role()?;
            let path: String = arg(a, "path")?;
            check_not_root(&path)?;
            let fa = resolve(&path)?;
            if !fa.exists() {
                return Err(bad(format!("{path} does not exist")));
            }
            // Old versions stay in the hub's version store; the file itself
            // goes to a server-side trash outside the synced tree.
            let stamp = format!("{}", crate::state::now_secs());
            let to = app.projects_dir().join(&id).join("trash").join(&stamp).join(&path);
            fs::create_dir_all(to.parent().expect("parent")).map_err(internal)?;
            let gone = files_under(&root, &path);
            commit(&gone, &mut || fs::rename(&fa, &to))?;
            ok(json!(format!("{stamp}/{path}")))
        }
        "search" => {
            let q: String = arg(a, "query")?;
            let idx = search_index(app, &id).map_err(bad)?;
            let hits = idx.lock().unwrap().search(&q, 50).map_err(|e| bad(e.to_string()))?;
            ok(json!({ "status": "ready", "hits": hits.into_iter().map(|h| json!({ "path": h.path, "snippet": h.snippet, "rank": h.rank })).collect::<Vec<_>>() }))
        }
        "reindex" => {
            let idx = search_index(app, &id).map_err(bad)?;
            let s = idx.lock().unwrap().rebuild(&root).map_err(|e| bad(e.to_string()))?;
            ok(json!({ "indexed": s.indexed, "skipped": s.skipped }))
        }
        "project_tasks" => {
            let mut out = Vec::new();
            for f in files_under(&root, "") {
                if !f.to_lowercase().ends_with(".md") || f.starts_with(".maker/") {
                    continue;
                }
                let Ok(b) = fs::read(root.join(&f)) else { continue };
                let (prof, text) = mn_file_engine::profile(&b);
                let Some(text) = text.filter(|t| !t.contains("#encrypted") && prof.kind == mn_file_engine::FileKind::Text) else { continue };
                for mut t in mn_markdown::tasks::extract(&text) {
                    t.file = f.clone();
                    out.push(t);
                }
            }
            out.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
            ok(json!(out))
        }
        "save_config" => {
            write_role()?;
            let cfg: mn_config::ProjectConfig = arg(a, "config")?;
            let mut res = Ok(());
            commit(&[".maker/config.json".to_string()], &mut || {
                res = mn_config::save(&root, &cfg).map(|_| ()).map_err(|e| e.to_string());
                Ok(())
            })?;
            res.map_err(bad)?;
            ok(view(app, &id)?)
        }
        // Device-local settings have no meaning on the server; keep the view.
        "save_local_config" => ok(view(app, &id)?),
        _ => Err(ApiError(StatusCode::NOT_IMPLEMENTED, format!("{cmd} {DESKTOP_ONLY}"))),
    }
}

/// Project-relative paths of all files under `rel` (or `rel` itself if a file).
fn files_under(root: &std::path::Path, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let abs = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
    if abs.is_file() {
        return vec![rel.to_string()];
    }
    let mut stack = vec![(abs, rel.to_string())];
    while let Some((d, r)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let p = if r.is_empty() { name } else { format!("{r}/{name}") };
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push((e.path(), p)),
                Ok(t) if t.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    out
}

