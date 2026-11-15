//! Phase 4: transfer queue (downloads, toolchain installs, wireless OTA),
//! slicer handoff and printer telemetry. Protocol logic lives in `mn-transfer`.
//!
//! Printers are configured per user (`<app data>/printers.json`), not in the
//! project, because API keys must not end up in version control. The poller
//! only contacts printers the user added; with none configured it does nothing.

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_transfer::{discover, download, endpoint, extract, landrop, ota, printer, slicer, TransferError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ------------------------------------------------------- tools directory

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let _ = DATA_DIR.set(data_dir.to_path_buf());
}

pub(crate) fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(std::env::temp_dir)
}

fn tools_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(std::env::temp_dir).join("tools")
}

/// `arduino-cli` installed by the app (used when none is on PATH).
pub fn local_arduino_cli() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "arduino-cli.exe" } else { "arduino-cli" };
    let p = tools_dir().join("arduino-cli").join(exe);
    p.is_file().then_some(p)
}

// ----------------------------------------------------- last build output

static LAST_BUILD: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Called after a successful compile: remember the firmware image for OTA.
pub fn set_last_build(sketch: &Path, build_path: Option<&str>) {
    let Some(bp) = build_path else { return };
    let name = sketch.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = name.trim_end_matches(".ino").to_string();
    let candidates = [format!("{name}.ino.bin"), format!("{name}.bin")];
    *LAST_BUILD.lock().unwrap() = candidates.iter().map(|c| Path::new(bp).join(c)).find(|p| p.is_file());
}

#[tauri::command]
pub fn transfer_last_build() -> Option<String> {
    LAST_BUILD.lock().unwrap().as_ref().map(|p| p.display().to_string())
}

// ------------------------------------------------------------ the queue

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: u64,
    /// download | install | ota
    pub kind: String,
    pub label: String,
    /// queued | running | done | failed | cancelled
    pub state: String,
    pub done: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
    pub result: Option<String>,
    pub created_ms: u64,
}

#[derive(Clone)]
pub(crate) enum Spec {
    Download { url: String, dest: PathBuf, sha256: Option<String>, extract_to: Option<PathBuf> },
    Ota { method: String, host: String, port: u16, url: Option<String>, image: PathBuf, password: Option<String>, user: Option<String>, filesystem: bool },
    RemoteGet { ep: endpoint::Endpoint, remote: String, dest: PathBuf },
    RemotePut { ep: endpoint::Endpoint, src: PathBuf, remote: String },
    LanDrop { addr: std::net::SocketAddr, files: Vec<PathBuf> },
}

struct Entry {
    job: Job,
    spec: Spec,
    cancel: CancellationToken,
}

pub struct TransferState {
    jobs: Mutex<Vec<Entry>>,
    next: Mutex<u64>,
    client: reqwest::Client,
    printers: Mutex<HashMap<String, printer::Status>>,
}

impl TransferState {
    pub fn client(&self) -> reqwest::Client {
        self.client.clone()
    }

    pub fn new() -> Self {
        Self {
            jobs: Mutex::new(Vec::new()),
            next: Mutex::new(1),
            client: reqwest::Client::builder().user_agent("makers-notebook").connect_timeout(Duration::from_secs(10)).build().unwrap_or_default(),
            printers: Mutex::new(HashMap::new()),
        }
    }
}

fn snapshot(t: &TransferState) -> Vec<Job> {
    t.jobs.lock().unwrap().iter().map(|e| e.job.clone()).collect()
}

fn update(app: &AppHandle, id: u64, f: impl FnOnce(&mut Job)) {
    let t = app.state::<TransferState>();
    let job = {
        let mut g = t.jobs.lock().unwrap();
        let Some(e) = g.iter_mut().find(|e| e.job.id == id) else { return };
        f(&mut e.job);
        e.job.clone()
    };
    let _ = app.emit("transfer://update", &job);
}

pub(crate) fn enqueue(app: &AppHandle, kind: &str, label: String, spec: Spec) -> Job {
    let t = app.state::<TransferState>();
    let id = {
        let mut n = t.next.lock().unwrap();
        *n += 1;
        *n - 1
    };
    let job = Job { id, kind: kind.into(), label, state: "queued".into(), done: 0, total: None, error: None, result: None, created_ms: now_ms() };
    t.jobs.lock().unwrap().push(Entry { job: job.clone(), spec, cancel: CancellationToken::new() });
    let _ = app.emit("transfer://update", &job);
    start(app.clone(), id);
    job
}

fn start(app: AppHandle, id: u64) {
    tauri::async_runtime::spawn(async move {
        let (spec, cancel) = {
            let t = app.state::<TransferState>();
            let mut g = t.jobs.lock().unwrap();
            let Some(e) = g.iter_mut().find(|e| e.job.id == id) else { return };
            e.cancel = CancellationToken::new();
            (e.spec.clone(), e.cancel.clone())
        };
        update(&app, id, |j| {
            j.state = "running".into();
            j.error = None;
        });
        let last = Arc::new(Mutex::new(0u64));
        let progress = {
            let app = app.clone();
            let last = last.clone();
            move |done: u64, total: Option<u64>| {
                // At most ~10 updates a second.
                let mut l = last.lock().unwrap();
                let now = now_ms();
                if now - *l >= 100 || total == Some(done) {
                    *l = now;
                    update(&app, id, |j| {
                        j.done = done;
                        j.total = total;
                    });
                }
            }
        };
        let client = app.state::<TransferState>().client.clone();
        let res: Result<String, TransferError> = match spec {
            Spec::Download { url, dest, sha256, extract_to } => async {
                let d = download::download(&client, &url, &dest, sha256.as_deref(), &cancel, &progress).await?;
                let mut msg = format!("{} ({} bytes, sha256 {}{})", dest.display(), d.bytes, &d.sha256[..12], if d.resumed_from > 0 { ", resumed" } else { "" });
                if let Some(to) = extract_to {
                    let (src, dst) = (dest.clone(), to.clone());
                    let n = tauri::async_runtime::spawn_blocking(move || extract::extract(&src, &dst)).await.map_err(|e| TransferError::Invalid(e.to_string()))??;
                    msg = format!("extracted {n} files to {}", to.display());
                }
                Ok(msg)
            }
            .await,
            Spec::Ota { method, host, port, url, image, password, user, filesystem } => async {
                let bytes = tokio::fs::read(&image).await?;
                let target = if filesystem { ota::Target::Filesystem } else { ota::Target::Flash };
                match method.as_str() {
                    "espota" => {
                        let addr = tokio::net::lookup_host((host.as_str(), port)).await?.find(|a| a.is_ipv4()).ok_or_else(|| TransferError::Invalid(format!("cannot resolve {host}")))?;
                        ota::espota(addr, &bytes, target, password.as_deref(), &cancel, &progress).await?;
                        Ok(format!("{} bytes flashed to {host}", bytes.len()))
                    }
                    m => {
                        let flavor = if m == "elegantota" { ota::HttpFlavor::ElegantOta } else { ota::HttpFlavor::Multipart };
                        let u = url.unwrap_or_else(|| if flavor == ota::HttpFlavor::ElegantOta { format!("http://{host}:{port}") } else { format!("http://{host}:{port}/update") });
                        let auth = password.as_deref().map(|p| (user.as_deref().unwrap_or("admin"), p));
                        progress(0, Some(bytes.len() as u64));
                        let reply = ota::http_update(&client, flavor, &u, &bytes, target, auth, &cancel).await?;
                        progress(bytes.len() as u64, Some(bytes.len() as u64));
                        Ok(format!("{} bytes sent to {u}: {reply}", bytes.len()))
                    }
                }
            }
            .await,
            Spec::RemoteGet { ep, remote, dest } => endpoint::get(&client, &ep, &remote, &dest, &cancel, &progress).await.map(|n| format!("{} ({n} bytes)", dest.display())),
            Spec::RemotePut { ep, src, remote } => endpoint::put(&client, &ep, &src, &remote, &cancel, &progress).await.map(|n| format!("{remote} ({n} bytes)")),
            Spec::LanDrop { addr, files } => async {
                let (ident, name) = super::hub::landrop_identity()?;
                let app2 = app.clone();
                let r = landrop::send(&ident, &name, addr, &files, move |peer, code| {
                    update(&app2, id, |j| j.label = format!("to {} · code {code}", peer.name));
                    let _ = app2.emit("landrop://code", json!({ "job": id, "peer": peer, "code": code }));
                }, &cancel, &progress)
                .await?;
                Ok(if r.accepted { format!("{} accepted {} file(s) (code {})", r.peer.name, r.saved.len(), r.code) } else { format!("{} declined", r.peer.name) })
            }
            .await,
        };
        let st = app.state::<AppState>();
        match res {
            Ok(msg) => {
                st.publish(Topic::TransferComplete, "transfer", json!({ "id": id, "result": msg }));
                update(&app, id, |j| {
                    j.state = "done".into();
                    j.result = Some(msg);
                });
            }
            Err(TransferError::Cancelled) => update(&app, id, |j| j.state = "cancelled".into()),
            Err(e) => {
                st.publish(Topic::TransferFail, "transfer", json!({ "id": id, "error": e.to_string() }));
                update(&app, id, |j| {
                    j.state = "failed".into();
                    j.error = Some(e.to_string());
                });
            }
        }
    });
}

#[tauri::command]
pub fn transfer_list(t: State<'_, TransferState>) -> Vec<Job> {
    snapshot(&t)
}

#[tauri::command]
pub fn transfer_cancel(id: u64, t: State<'_, TransferState>) {
    if let Some(e) = t.jobs.lock().unwrap().iter().find(|e| e.job.id == id) {
        e.cancel.cancel();
    }
}

/// Retry a failed or cancelled job; downloads resume from their partial file.
#[tauri::command]
pub fn transfer_retry(id: u64, app: AppHandle) -> CmdResult<()> {
    let ok = app.state::<TransferState>().jobs.lock().unwrap().iter().any(|e| e.job.id == id && (e.job.state == "failed" || e.job.state == "cancelled"));
    if !ok {
        return Err("only failed or cancelled transfers can be retried".into());
    }
    start(app, id);
    Ok(())
}

#[tauri::command]
pub fn transfer_clear(t: State<'_, TransferState>) {
    t.jobs.lock().unwrap().retain(|e| e.job.state == "running" || e.job.state == "queued");
}

/// Download into the project (`target = "project"`, `dest` project-relative)
/// or into the app's tools folder (`target = "tools"`). `extract` unpacks a
/// zip/tar archive next to it after verification.
#[tauri::command]
pub fn transfer_download(url: String, dest: String, target: String, sha256: Option<String>, extract: bool, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Job> {
    let url = download::resolve_url(url.trim(), "https://ipfs.io");
    if let Some(h) = &sha256 {
        if !h.trim().is_empty() && (h.trim().len() != 64 || !h.trim().chars().all(|c| c.is_ascii_hexdigit())) {
            return Err("the SHA-256 must be 64 hex characters".into());
        }
    }
    let name = dest.trim().trim_matches('/').to_string();
    let file = if name.is_empty() || name.ends_with('/') { url.rsplit('/').next().unwrap_or("download").split('?').next().unwrap_or("download").to_string() } else { name };
    let full = match target.as_str() {
        "project" => super::resolve(&state.root()?, &file)?,
        "tools" => {
            let rel = mn_transfer_safe(&file)?;
            tools_dir().join("downloads").join(rel)
        }
        _ => return Err("target must be project or tools".into()),
    };
    let extract_to = extract.then(|| {
        let stem = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = ["tar.gz", "tar.zst", "tgz", "zip", "tar"].iter().fold(stem, |s, ext| s.strip_suffix(&format!(".{ext}")).map(str::to_string).unwrap_or(s));
        full.with_file_name(stem)
    });
    if extract && extract::kind_of(&full.to_string_lossy()).is_none() {
        return Err("only zip, tar, tar.gz and tar.zst archives can be extracted".into());
    }
    Ok(enqueue(&app, "download", url.clone(), Spec::Download { url, dest: full, sha256: sha256.filter(|s| !s.trim().is_empty()), extract_to }))
}

fn mn_transfer_safe(rel: &str) -> CmdResult<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(format!("'{rel}' is not a plain relative path"));
    }
    Ok(p.to_path_buf())
}

/// Install `arduino-cli` from its latest GitHub release into the tools folder,
/// verified against the release's published checksums.
#[tauri::command]
pub async fn transfer_install_arduino_cli(app: AppHandle) -> CmdResult<Job> {
    let client = app.state::<TransferState>().client.clone();
    let rel: serde_json::Value = client
        .get("https://api.github.com/repos/arduino/arduino-cli/releases/latest")
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(err)?
        .error_for_status()
        .map_err(err)?
        .json()
        .await
        .map_err(err)?;
    let tag = rel["tag_name"].as_str().ok_or("no release found")?.trim_start_matches('v').to_string();
    let suffix = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "Linux_64bit.tar.gz",
        ("linux", "aarch64") => "Linux_ARM64.tar.gz",
        ("linux", "arm") => "Linux_ARMv7.tar.gz",
        ("macos", "aarch64") => "macOS_ARM64.tar.gz",
        ("macos", _) => "macOS_64bit.tar.gz",
        ("windows", _) => "Windows_64bit.zip",
        (os, arch) => return Err(format!("no arduino-cli build for {os}/{arch}")),
    };
    let name = format!("arduino-cli_{tag}_{suffix}");
    let assets = rel["assets"].as_array().ok_or("release has no assets")?;
    let url_of = |n: &str| assets.iter().find(|a| a["name"].as_str() == Some(n)).and_then(|a| a["browser_download_url"].as_str()).map(str::to_string);
    let url = url_of(&name).ok_or(format!("{name} is not in the release"))?;
    let sums_url = url_of(&format!("arduino-cli_{tag}_checksums.txt")).ok_or("the release has no checksums file; refusing an unverified download")?;
    let sums = client.get(sums_url).send().await.map_err(err)?.text().await.map_err(err)?;
    let sha = download::checksum_for(&sums, &name).ok_or("the checksums file does not list this archive")?;
    let dest = tools_dir().join("downloads").join(&name);
    let job = enqueue(&app, "install", format!("arduino-cli {tag}"), Spec::Download { url, dest, sha256: Some(sha), extract_to: Some(tools_dir().join("arduino-cli")) });
    Ok(job)
}

// ------------------------------------------------------------------- OTA

#[tauri::command]
pub async fn ota_discover(wait_ms: Option<u64>) -> CmdResult<Vec<discover::Device>> {
    let wait = Duration::from_millis(wait_ms.unwrap_or(2500).clamp(500, 10_000));
    tauri::async_runtime::spawn_blocking(move || discover::browse(wait)).await.map_err(err)?
}

/// Queue a wireless upload. `image`: project-relative path, or empty for the last compiled firmware.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn ota_upload(method: String, host: String, port: Option<u16>, url: Option<String>, image: String, password: Option<String>, user: Option<String>, filesystem: bool, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Job> {
    let path = if image.trim().is_empty() {
        LAST_BUILD.lock().unwrap().clone().ok_or("no compiled firmware yet: run Verify first, or pick a .bin file")?
    } else {
        super::resolve(&state.root()?, image.trim())?
    };
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    if !["espota", "elegantota", "multipart"].contains(&method.as_str()) {
        return Err("method must be espota, elegantota or multipart".into());
    }
    if host.trim().is_empty() && url.as_deref().is_none_or(|u| u.trim().is_empty()) {
        return Err("give the board's address".into());
    }
    let port = port.unwrap_or(if method == "espota" { ota::ESP32_PORT } else { 80 });
    let label = format!("OTA {} → {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), if host.is_empty() { url.clone().unwrap_or_default() } else { host.clone() });
    Ok(enqueue(&app, "ota", label, Spec::Ota { method, host: host.trim().into(), port, url: url.filter(|u| !u.trim().is_empty()), image: path, password: password.filter(|p| !p.is_empty()), user, filesystem }))
}

// ---------------------------------------------------------------- slicer

#[tauri::command]
pub fn slicer_detect() -> Vec<slicer::Slicer> {
    slicer::detect()
}

/// Open a model in the slicer (detached). Returns the launch time for `slicer_recent`.
#[tauri::command]
pub fn slicer_open(path: String, slicer_id: Option<String>, state: State<'_, AppState>) -> CmdResult<u64> {
    let full = super::resolve(&state.root()?, &path)?;
    let all = slicer::detect();
    let s = match slicer_id {
        Some(id) => all.into_iter().find(|s| s.id == id),
        None => all.into_iter().next(),
    }
    .ok_or("no slicer found (OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer or Cura on PATH)")?;
    std::process::Command::new(&s.path)
        .arg(&full)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", s.label))?;
    Ok(now_ms())
}

#[derive(Serialize)]
pub struct SlicedFile {
    path: String,
    modified_ms: u64,
    bytes: u64,
    summary: Option<slicer::GcodeSummary>,
}

/// G-code files in the project written after `since_ms` (the slicer's output), newest first.
#[tauri::command]
pub async fn slicer_recent(since_ms: u64, state: State<'_, AppState>) -> CmdResult<Vec<SlicedFile>> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        let mut seen = 0;
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                seen += 1;
                if seen > 20_000 {
                    break;
                }
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    if !name.starts_with('.') && !["node_modules", "target", "build", ".pio"].contains(&name.as_str()) {
                        stack.push(p);
                    }
                    continue;
                }
                let low = name.to_lowercase();
                if !(low.ends_with(".gcode") || low.ends_with(".bgcode") || low.ends_with(".gcode.3mf")) {
                    continue;
                }
                let Ok(m) = e.metadata() else { continue };
                let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                if modified < since_ms {
                    continue;
                }
                let summary = low.ends_with(".gcode").then(|| std::fs::read(&p).ok()).flatten().map(|b| slicer::summarize(&String::from_utf8_lossy(&b)));
                out.push(SlicedFile { path: p.strip_prefix(&root).unwrap_or(&p).to_string_lossy().replace('\\', "/"), modified_ms: modified, bytes: m.len(), summary });
            }
        }
        out.sort_by_key(|f| std::cmp::Reverse(f.modified_ms));
        out
    })
    .await
    .map_err(err)
}

#[tauri::command]
pub fn gcode_summary(path: String, state: State<'_, AppState>) -> CmdResult<slicer::GcodeSummary> {
    let full = super::resolve(&state.root()?, &path)?;
    let b = std::fs::read(full).map_err(err)?;
    Ok(slicer::summarize(&String::from_utf8_lossy(&b)))
}

// --------------------------------------------------------------- printers

fn printers_file() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(std::env::temp_dir).join("printers.json")
}

fn load_printers() -> Vec<printer::PrinterConfig> {
    std::fs::read_to_string(printers_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

#[derive(Serialize, Deserialize)]
pub struct PrinterView {
    name: String,
    kind: printer::Kind,
    url: String,
    has_key: bool,
    snapshot_url: Option<String>,
    spool_slot: Option<String>,
    serial: Option<String>,
    cert_sha256: Option<String>,
}

#[tauri::command]
pub fn printer_list() -> Vec<PrinterView> {
    load_printers().into_iter().map(|p| PrinterView { has_key: p.api_key.as_deref().is_some_and(|k| !k.is_empty()), name: p.name, kind: p.kind, url: p.url, snapshot_url: p.snapshot_url, spool_slot: p.spool_slot, serial: p.serial, cert_sha256: p.cert_sha256 }).collect()
}

/// Add or replace a printer by name. An empty `api_key` keeps the stored one.
#[tauri::command]
pub fn printer_save(mut cfg: printer::PrinterConfig) -> CmdResult<()> {
    if cfg.kind == printer::Kind::Bambu {
        if cfg.name.trim().is_empty() || printer::bambu::host_of(&cfg.url).is_empty() || cfg.serial.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Err("give the printer a name, its IP address and its serial number".into());
        }
    } else if cfg.name.trim().is_empty() || !(cfg.url.starts_with("http://") || cfg.url.starts_with("https://")) {
        return Err("give the printer a name and an http(s):// address".into());
    }
    let mut all = load_printers();
    let old = all.iter().find(|p| p.name == cfg.name).cloned();
    if cfg.api_key.as_deref().is_none_or(|k| k.is_empty()) {
        cfg.api_key = old.as_ref().and_then(|p| p.api_key.clone());
    }
    // Keep the pinned certificate unless the address changed.
    if cfg.cert_sha256.is_none() {
        cfg.cert_sha256 = old.filter(|p| p.url == cfg.url).and_then(|p| p.cert_sha256);
    }
    all.retain(|p| p.name != cfg.name);
    all.push(cfg);
    write_printers(&all)
}

fn write_printers(all: &[printer::PrinterConfig]) -> CmdResult<()> {
    write_private(&printers_file(), &serde_json::to_vec_pretty(all).map_err(err)?)
}

/// Write a per-user file readable only by the owner (secrets inside).
pub(crate) fn write_private(f: &Path, bytes: &[u8]) -> CmdResult<()> {
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    // Create it 0600 from the start so the secrets are never briefly world-readable.
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        o.mode(0o600);
        let _ = std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o600));
    }
    use std::io::Write;
    o.open(f).and_then(|mut h| h.write_all(bytes)).map_err(err)
}

#[tauri::command]
pub fn printer_remove(name: String, t: State<'_, TransferState>) -> CmdResult<()> {
    let mut all = load_printers();
    all.retain(|p| p.name != name);
    t.printers.lock().unwrap().remove(&name);
    printer::bambu::stop(&name);
    write_printers(&all)
}

#[tauri::command]
pub fn printer_status(t: State<'_, TransferState>) -> HashMap<String, printer::Status> {
    t.printers.lock().unwrap().clone()
}

/// Re-run a pre-sliced G-code file from the project on a printer (§3.8.5).
/// Starts heaters and motors: the UI asks for confirmation first, and this is
/// never called by flows, schedules or the AI.
#[tauri::command]
pub async fn printer_start_job(name: String, path: String, confirmed: bool, state: State<'_, AppState>, t: State<'_, TransferState>) -> CmdResult<()> {
    if !confirmed {
        return Err("starting a print needs explicit confirmation".into());
    }
    let cfg = load_printers().into_iter().find(|p| p.name == name).ok_or("unknown printer")?;
    let full = super::resolve(&state.root()?, &path)?;
    let bytes = std::fs::read(&full).map_err(err)?;
    let file = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match t.printers.lock().unwrap().get(&name).map(|s| s.state) {
        Some(printer::State::Printing) | Some(printer::State::Paused) => return Err(format!("{name} is busy")),
        _ => {}
    }
    printer::start_print(&t.client, &cfg, &file, bytes).await.map_err(err)
}

/// Background poller: every 3 s per configured printer; turns status changes into
/// `on_print_*` events, writes the build log and charges the spool when a print ends.
pub fn spawn_poller(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut trackers: HashMap<String, printer::Tracker> = HashMap::new();
        loop {
            let cfgs = load_printers();
            if cfgs.is_empty() {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            let client = app.state::<TransferState>().client.clone();
            for cfg in &cfgs {
                let status = printer::poll(&client, cfg).await;
                // Bambu: pin the printer's self-signed certificate on first contact.
                if cfg.kind == printer::Kind::Bambu && cfg.cert_sha256.is_none() && status.state != printer::State::Offline {
                    if let Some(fp) = printer::bambu::seen_cert(&cfg.name) {
                        let mut all = load_printers();
                        if let Some(p) = all.iter_mut().find(|p| p.name == cfg.name && p.cert_sha256.is_none()) {
                            p.cert_sha256 = Some(fp);
                            let _ = write_printers(&all);
                        }
                    }
                }
                app.state::<TransferState>().printers.lock().unwrap().insert(cfg.name.clone(), status.clone());
                let _ = app.emit("printer://status", json!({ "name": cfg.name, "status": status }));
                let events = trackers.entry(cfg.name.clone()).or_default().feed(status);
                for ev in events {
                    on_print_event(&app, &client, cfg, &ev).await;
                }
            }
            trackers.retain(|k, _| cfgs.iter().any(|c| &c.name == k));
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

async fn on_print_event(app: &AppHandle, client: &reqwest::Client, cfg: &printer::PrinterConfig, ev: &printer::PrintEvent) {
    use printer::PrintEvent as E;
    let st = app.state::<AppState>();
    let topic = match ev {
        E::Start { .. } | E::Resume => Topic::PrintStart,
        E::Layer { .. } => Topic::PrintLayer,
        E::Pause => Topic::PrintPause,
        E::Finish { .. } => Topic::PrintFinish,
        E::Error { .. } => Topic::PrintError,
        E::BedTempReached { .. } => Topic::BedTempReached,
    };
    st.publish(topic, "printer", json!({ "printer": cfg.name, "parsed_json": ev }));
    let _ = app.emit("printer://event", json!({ "printer": cfg.name, "event": ev }));
    if !matches!(ev, E::Finish { .. } | E::Error { .. }) {
        return;
    }
    // Spool deduction: only for a finished print with a known filament length.
    let mut grams = None;
    if let (E::Finish { filament_mm: Some(mm), .. }, Some(slot)) = (ev, cfg.spool_slot.as_deref().filter(|s| !s.is_empty())) {
        let g = slicer::grams_for(*mm, 1.75, 1.24);
        grams = Some(g);
        if let Err(e) = super::inventory::on_print_finish(app, slot, g) {
            eprintln!("spool deduction: {e}");
        }
    }
    let Ok(root) = st.root() else { return };
    let stamp = chrono::Local::now();
    let mut image = None;
    if let Some(jpg) = printer::snapshot(client, cfg).await {
        let file = match ev {
            E::Finish { file: Some(f), .. } => f.rsplit('/').next().unwrap_or(f).trim_end_matches(".gcode").chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect::<String>(),
            _ => "print".into(),
        };
        let rel = format!("build_log/{}-{file}.jpg", stamp.format("%Y%m%d-%H%M%S"));
        let full = root.join("docs").join(&rel);
        if let Some(d) = full.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::write(&full, jpg).is_ok() {
            image = Some(rel);
        }
    }
    let entry = printer::log_entry(&stamp.format("%Y-%m-%d %H:%M").to_string(), &cfg.name, ev, grams, image.as_deref());
    let log = root.join("docs").join("build_log.md");
    let mut text = std::fs::read_to_string(&log).unwrap_or_else(|_| printer::LOG_HEADER.to_string());
    text.push_str(&entry);
    let _ = std::fs::create_dir_all(root.join("docs"));
    if std::fs::write(&log, text).is_ok() {
        let _ = app.emit("printer://build-log", json!({ "path": "docs/build_log.md", "image": image }));
    }
}
