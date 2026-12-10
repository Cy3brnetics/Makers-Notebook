//! Phase 4, the rest of the transfer hub: saved remote endpoints (FTP/FTPS,
//! WebDAV, S3, TFTP, rsync) with browse/get/put through the transfer queue,
//! a TFTP server, MQTT publish/subscribe and Lan-Drop. Protocol code is in
//! `mn-transfer`.
//!
//! Endpoints and their passwords are per user (`<app data>/endpoints.json`,
//! mode 0600), never in the project. Nothing here runs on its own: every
//! transfer, publish, server and receiver starts from a user action, and
//! flows, schedules and the AI cannot call these commands.

use super::transfer::{self, data_dir, enqueue, write_private, Job, Spec};
use super::{AppState, CmdResult};
use mn_transfer::endpoint::{self, Endpoint, RemoteEntry};
use mn_transfer::{landrop, mqtt, tftp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ------------------------------------------------------------- endpoints

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    name: String,
    endpoint: Endpoint,
}

fn endpoints_file() -> PathBuf {
    data_dir().join("endpoints.json")
}

fn load() -> Vec<Saved> {
    std::fs::read_to_string(endpoints_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn store(all: &[Saved]) -> CmdResult<()> {
    write_private(&endpoints_file(), &serde_json::to_vec_pretty(all).map_err(err)?)
}

fn find(name: &str) -> CmdResult<Endpoint> {
    load().into_iter().find(|s| s.name == name).map(|s| s.endpoint).ok_or_else(|| format!("no endpoint named '{name}'"))
}

#[derive(Serialize)]
pub struct EndpointView {
    name: String,
    endpoint: Endpoint,
    has_secret: bool,
}

#[tauri::command]
pub fn endpoint_list() -> Vec<EndpointView> {
    load().into_iter().map(|s| EndpointView { has_secret: s.endpoint.secret().is_some(), endpoint: s.endpoint.redacted(), name: s.name }).collect()
}

/// Add or replace an endpoint by name. An empty password keeps the stored one.
#[tauri::command]
pub fn endpoint_save(name: String, mut endpoint: Endpoint) -> CmdResult<()> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("give the endpoint a name".into());
    }
    endpoint.validate().map_err(err)?;
    let mut all = load();
    if endpoint.secret().is_none() {
        if let Some(old) = all.iter().find(|s| s.name == name && std::mem::discriminant(&s.endpoint) == std::mem::discriminant(&endpoint)) {
            endpoint.set_secret(old.endpoint.secret().map(str::to_string));
        }
    }
    all.retain(|s| s.name != name);
    all.push(Saved { name, endpoint });
    store(&all)
}

#[tauri::command]
pub fn endpoint_remove(name: String) -> CmdResult<()> {
    let mut all = load();
    all.retain(|s| s.name != name);
    store(&all)
}

#[tauri::command]
pub async fn endpoint_browse(name: String, dir: String, t: State<'_, transfer::TransferState>) -> CmdResult<Vec<RemoteEntry>> {
    let ep = find(&name)?;
    endpoint::list(&t.client(), &ep, dir.trim()).await.map_err(err)
}

/// Download a remote file into the project. `dest` is a project folder
/// (empty = the project root) or a file path.
#[tauri::command]
pub fn endpoint_get(name: String, remote: String, dest: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Job> {
    let ep = find(&name)?;
    let root = state.root()?;
    let d = dest.trim().trim_matches('/');
    let mut full = if d.is_empty() { root.clone() } else { super::resolve(&root, d)? };
    if full.is_dir() || d.is_empty() || dest.ends_with('/') {
        full = full.join(endpoint::local_name(&remote));
    }
    super::resolve(&root, &full.strip_prefix(&root).map_err(err)?.to_string_lossy())?;
    Ok(enqueue(&app, "remote", format!("{name}: {remote} → {}", full.strip_prefix(&root).unwrap_or(&full).display()), Spec::RemoteGet { ep, remote, dest: full }))
}

/// Upload a project file to `remote` (a full remote path).
#[tauri::command]
pub fn endpoint_put(name: String, src: String, remote: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Job> {
    let ep = find(&name)?;
    let full = super::resolve(&state.root()?, src.trim())?;
    if !full.is_file() {
        return Err(format!("{src} is not a file"));
    }
    let remote = if remote.trim().is_empty() || remote.ends_with('/') { endpoint::join(remote.trim(), &endpoint::local_name(&src).to_string_lossy()) } else { remote.trim().to_string() };
    Ok(enqueue(&app, "remote", format!("{src} → {name}: {remote}"), Spec::RemotePut { ep, src: full, remote }))
}

#[tauri::command]
pub fn rsync_available() -> bool {
    endpoint::rsync_available()
}

// ------------------------------------------------------------ TFTP server

#[derive(Default)]
pub struct HubState {
    tftp: Mutex<Option<(CancellationToken, TftpStatus)>>,
    subs: Mutex<HashMap<u64, CancellationToken>>,
    next_sub: Mutex<u64>,
    landrop: Mutex<Option<Receiver>>,
    offers: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<bool>>>,
    next_offer: Mutex<u64>,
}

struct Receiver {
    cancel: CancellationToken,
    port: u16,
    dir: PathBuf,
    mdns: Option<mdns_sd::ServiceDaemon>,
    mdns_error: Option<String>,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(d) = self.mdns.take() {
            let _ = d.shutdown();
        }
    }
}

#[derive(Clone, Serialize)]
pub struct TftpStatus {
    address: String,
    dir: String,
    allow_write: bool,
}

#[tauri::command]
pub fn tftp_status(h: State<'_, HubState>) -> Option<TftpStatus> {
    h.tftp.lock().unwrap().as_ref().map(|(_, s)| s.clone())
}

/// Serve a project folder over TFTP. Port 69 needs privileges on most
/// systems; the default is 6969.
#[tauri::command]
pub async fn tftp_start(dir: String, port: Option<u16>, allow_write: bool, bind_all: bool, app: AppHandle, state: State<'_, AppState>, h: State<'_, HubState>) -> CmdResult<TftpStatus> {
    tftp_stop(h.clone());
    let root = state.root()?;
    let d = dir.trim().trim_matches('/');
    let full = if d.is_empty() { root.clone() } else { super::resolve(&root, d)? };
    if !full.is_dir() {
        return Err(format!("{dir} is not a folder"));
    }
    let ip = if bind_all { "0.0.0.0" } else { "127.0.0.1" };
    let bind: std::net::SocketAddr = format!("{ip}:{}", port.unwrap_or(6969)).parse().map_err(err)?;
    let cancel = CancellationToken::new();
    let app2 = app.clone();
    let addr = tftp::serve(bind, full, allow_write, cancel.clone(), move |e| {
        let _ = app2.emit("tftp://event", &e);
    })
    .await
    .map_err(|e| if e.to_string().contains("ermission") { format!("{e} (ports below 1024 need privileges; try 6969)") } else { e.to_string() })?;
    let st = TftpStatus { address: addr.to_string(), dir: if d.is_empty() { ".".into() } else { d.to_string() }, allow_write };
    *h.tftp.lock().unwrap() = Some((cancel, st.clone()));
    Ok(st)
}

#[tauri::command]
pub fn tftp_stop(h: State<'_, HubState>) {
    if let Some((c, _)) = h.tftp.lock().unwrap().take() {
        c.cancel();
    }
}

// ------------------------------------------------------------------- MQTT

#[tauri::command]
pub async fn mqtt_publish(broker: mqtt::Broker, topic: String, payload: String, qos: u8, retain: bool) -> CmdResult<()> {
    mqtt::publish(&broker, topic.trim(), payload.as_bytes(), qos, retain).await.map_err(err)
}

/// Subscribe; messages arrive as `mqtt://message` events with this id.
#[tauri::command]
pub fn mqtt_subscribe(broker: mqtt::Broker, filters: Vec<String>, app: AppHandle, h: State<'_, HubState>) -> CmdResult<u64> {
    let filters: Vec<String> = filters.into_iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    if filters.is_empty() {
        return Err("give at least one topic".into());
    }
    let id = {
        let mut n = h.next_sub.lock().unwrap();
        *n += 1;
        *n
    };
    let cancel = CancellationToken::new();
    h.subs.lock().unwrap().insert(id, cancel.clone());
    tauri::async_runtime::spawn(async move {
        let a = app.clone();
        let r = mqtt::subscribe(&broker, &filters, &cancel, move |m| {
            // Flows and other bus listeners: `on_mqtt_topic_receive`.
            a.state::<AppState>().publish(mn_events::Topic::MqttTopicReceive, "mqtt", mqtt_event(id, &m));
            let _ = a.emit("mqtt://message", json!({ "id": id, "message": m }));
        })
        .await;
        let _ = app.emit("mqtt://closed", json!({ "id": id, "error": r.err().map(|e| e.to_string()) }));
        app.state::<HubState>().subs.lock().unwrap().remove(&id);
    });
    Ok(id)
}

/// The `on_mqtt_topic_receive` payload: `{ subscription, topic, payload,
/// retained, bytes }`, plus `parsed_json` when the payload is JSON.
pub fn mqtt_event(subscription: u64, m: &mqtt::Message) -> serde_json::Value {
    let mut v = json!({ "subscription": subscription, "topic": m.topic, "payload": m.payload, "retained": m.retained, "bytes": m.bytes });
    if let Ok(j) = serde_json::from_str::<serde_json::Value>(&m.payload) {
        v["parsed_json"] = j;
    }
    v
}

#[tauri::command]
pub fn mqtt_unsubscribe(id: u64, h: State<'_, HubState>) {
    if let Some(c) = h.subs.lock().unwrap().remove(&id) {
        c.cancel();
    }
}

// --------------------------------------------------------------- Lan-Drop

fn landrop_dir() -> PathBuf {
    data_dir().join("landrop")
}

fn device_name() -> String {
    if let Ok(n) = std::fs::read_to_string(landrop_dir().join("name")) {
        if !n.trim().is_empty() {
            return n.trim().to_string();
        }
    }
    std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).or_else(|| std::env::var("COMPUTERNAME").ok()).unwrap_or_else(|| "Maker's Notebook".into())
}

pub fn landrop_identity() -> Result<(landrop::Identity, String), mn_transfer::TransferError> {
    Ok((landrop::Identity::load_or_create(&landrop_dir().join("identity"))?, device_name()))
}

#[derive(Serialize)]
pub struct LandropStatus {
    name: String,
    fingerprint: String,
    receiving: bool,
    port: Option<u16>,
    dir: Option<String>,
    mdns_error: Option<String>,
}

#[tauri::command]
pub fn landrop_status(h: State<'_, HubState>) -> CmdResult<LandropStatus> {
    let (id, name) = landrop_identity().map_err(err)?;
    let g = h.landrop.lock().unwrap();
    Ok(LandropStatus { name, fingerprint: id.fingerprint(), receiving: g.is_some(), port: g.as_ref().map(|r| r.port), dir: g.as_ref().map(|r| r.dir.display().to_string()), mdns_error: g.as_ref().and_then(|r| r.mdns_error.clone()) })
}

#[tauri::command]
pub fn landrop_set_name(name: String) -> CmdResult<()> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    std::fs::create_dir_all(landrop_dir()).map_err(err)?;
    std::fs::write(landrop_dir().join("name"), n).map_err(err)
}

/// Start or stop receiving. Received files go to `lan-drop/` in the open
/// project. Every offer still needs an explicit accept (`landrop_answer`).
#[tauri::command]
pub async fn landrop_receive(enable: bool, app: AppHandle, state: State<'_, AppState>, h: State<'_, HubState>) -> CmdResult<LandropStatus> {
    drop(h.landrop.lock().unwrap().take());
    if enable {
        let dir = state.root()?.join("lan-drop");
        let (id, name) = landrop_identity().map_err(err)?;
        let fp = id.fingerprint();
        let l = tokio::net::TcpListener::bind("0.0.0.0:0").await.map_err(err)?;
        let port = l.local_addr().map_err(err)?.port();
        let (mdns, mdns_error) = match landrop::advertise(&name, &fp, port) {
            Ok(d) => (Some(d), None),
            Err(e) => (None, Some(e)),
        };
        let cancel = CancellationToken::new();
        *h.landrop.lock().unwrap() = Some(Receiver { cancel: cancel.clone(), port, dir: dir.clone(), mdns, mdns_error });
        tauri::async_runtime::spawn(accept_loop(app.clone(), l, dir, cancel));
    }
    landrop_status(h)
}

async fn accept_loop(app: AppHandle, l: tokio::net::TcpListener, dir: PathBuf, cancel: CancellationToken) {
    loop {
        let conn = tokio::select! {
            _ = cancel.cancelled() => break,
            c = l.accept() => c,
        };
        let Ok((stream, _)) = conn else { continue };
        let (app, dir, cancel) = (app.clone(), dir.clone(), cancel.clone());
        tauri::async_runtime::spawn(async move {
            let Ok((id, name)) = landrop_identity() else { return };
            let a = app.clone();
            let offer_id = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let oid = offer_id.clone();
            let decide = move |o: landrop::IncomingOffer| {
                let h = a.state::<HubState>();
                let n = {
                    let mut n = h.next_offer.lock().unwrap();
                    *n += 1;
                    *n
                };
                oid.store(n, std::sync::atomic::Ordering::Relaxed);
                let (tx, rx) = tokio::sync::oneshot::channel();
                h.offers.lock().unwrap().insert(n, tx);
                let _ = a.emit("landrop://offer", json!({ "id": n, "offer": o }));
                async move { tokio::time::timeout(Duration::from_secs(120), rx).await.ok().and_then(Result::ok).unwrap_or(false) }
            };
            let a2 = app.clone();
            let pid = offer_id.clone();
            // `id` is the accepted offer's id (as in `landrop://offer` and `landrop://received`).
            let progress = move |done: u64, total: Option<u64>| {
                let _ = a2.emit("landrop://progress", json!({ "id": pid.load(std::sync::atomic::Ordering::Relaxed), "done": done, "total": total }));
            };
            let r = landrop::receive(&id, &name, stream, &dir, decide, &cancel, &progress).await;
            let n = offer_id.load(std::sync::atomic::Ordering::Relaxed);
            app.state::<HubState>().offers.lock().unwrap().remove(&n);
            let root = app.state::<AppState>().root().ok();
            let rel = |p: &PathBuf| root.as_ref().and_then(|r| p.strip_prefix(r).ok()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
            let _ = app.emit(
                "landrop://received",
                match r {
                    Ok(paths) => json!({ "id": n, "saved": paths.iter().map(rel).collect::<Vec<_>>() }),
                    Err(e) => json!({ "id": n, "error": e.to_string() }),
                },
            );
        });
    }
}

#[tauri::command]
pub fn landrop_answer(id: u64, accept: bool, h: State<'_, HubState>) -> CmdResult<()> {
    let tx = h.offers.lock().unwrap().remove(&id).ok_or("that offer has expired")?;
    let _ = tx.send(accept);
    Ok(())
}

#[tauri::command]
pub async fn landrop_peers(wait_ms: Option<u64>) -> CmdResult<Vec<landrop::Found>> {
    let (id, _) = landrop_identity().map_err(err)?;
    let fp = id.fingerprint();
    let wait = Duration::from_millis(wait_ms.unwrap_or(2500).clamp(500, 10_000));
    tauri::async_runtime::spawn_blocking(move || landrop::browse(wait, &fp)).await.map_err(err)?
}

/// Send project files to a receiver at `address` (`ip:port`).
#[tauri::command]
pub async fn landrop_send(address: String, files: Vec<String>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Job> {
    let root = state.root()?;
    let mut paths = Vec::new();
    for f in &files {
        let p = super::resolve(&root, f.trim())?;
        if !p.is_file() {
            return Err(format!("{f} is not a file"));
        }
        paths.push(p);
    }
    if paths.is_empty() {
        return Err("pick at least one file".into());
    }
    let addr = tokio::net::lookup_host(address.trim()).await.map_err(|e| format!("{address}: {e}"))?.next().ok_or("cannot resolve the address")?;
    Ok(enqueue(&app, "landrop", format!("Lan-Drop to {addr}: {} file(s)", paths.len()), Spec::LanDrop { addr, files: paths }))
}
