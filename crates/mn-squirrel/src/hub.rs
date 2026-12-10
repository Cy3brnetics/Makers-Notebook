//! The hub: hosts and their connections, per-host settings (read-only,
//! file writes), confirmations, the audit log, streams (logs, stats,
//! events, progress), exec sessions, cleanup plans and watch rules.
//!
//! The app shell needs one Tauri command, `squirrel_call(cmd, args)`, which
//! forwards to [`Hub::call`], and an [`EventSink`] that emits Tauri events.
//! Nothing here is exposed to AI agents.

use crate::alerts::{Classifier, WatchRule};
use crate::audit::Audit;
use crate::cleanup::{self, CleanupItem, Include};
use crate::compose::{self, Cli};
use crate::confirm::{self, Confirms};
use crate::containers::{self, ExecSession, LogOpts};
use crate::engine::{Engine, JSON_CAP};
use crate::error::{Result, SquirrelError};
use crate::http::{query, Method, Request};
use crate::images::{self, JsonLines};
use crate::model::{self, env_vars, mask_inspect};
use crate::registry;
use crate::security;
use crate::ssh::{ConnectError, DialStdioDialer, SshLink, StreamlocalDialer};
use crate::stats::{Ring, StatsSample};
use crate::storage;
use crate::transport::{self, Dialer};
use crate::validate;
use base64::Engine as _;
use mn_remote::{Auth, HostProfile, KnownHosts};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NOT_MINE: &str = "\u{0}not-mine";

pub const EV_LOGS: &str = "squirrel://logs";
pub const EV_STATS: &str = "squirrel://stats";
pub const EV_EVENTS: &str = "squirrel://events";
pub const EV_PROGRESS: &str = "squirrel://progress";
pub const EV_EXEC: &str = "squirrel://exec";
pub const EV_ALERT: &str = "squirrel://alert";
pub const EV_HOST: &str = "squirrel://host";

/// Where the hub's events go (the app shell emits them as Tauri events).
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: &str, payload: Value);
}

impl<F: Fn(&str, Value) + Send + Sync + 'static> EventSink for F {
    fn emit(&self, event: &str, payload: Value) {
        self(event, payload)
    }
}

/// Credentials for a Remote Lab host profile, resolved by the app shell
/// (host profiles + the key vault).
pub struct SshTarget {
    pub profile: HostProfile,
    pub auth: Auth,
    pub known_hosts: KnownHosts,
}

pub trait SshProfiles: Send + Sync + 'static {
    fn profiles(&self) -> Vec<HostProfile>;
    fn resolve(&self, profile_id: &str) -> std::result::Result<SshTarget, String>;
}

#[derive(Debug, Clone)]
pub struct HubConfig {
    /// App data folder; Squirrel keeps its files in `<data_dir>/squirrel/`.
    pub data_dir: PathBuf,
    /// Override the local engine socket (tests); `None` detects it.
    pub local_socket: Option<PathBuf>,
    /// Override the local docker/podman CLI (tests); `None` detects it.
    pub docker_cli: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostSettings {
    pub read_only: bool,
    pub allow_file_writes: bool,
    /// Remote engine socket (default `/var/run/docker.sock`).
    #[serde(default)]
    pub socket_path: Option<String>,
    /// `auto`, `streamlocal`, `dial-stdio`
    #[serde(default = "auto")]
    pub transport: String,
    /// CLI on the remote host for compose and dial-stdio (`docker` or `podman`).
    #[serde(default = "docker")]
    pub remote_cli: String,
}

fn auto() -> String {
    "auto".into()
}
fn docker() -> String {
    "docker".into()
}

impl HostSettings {
    fn default_for(host: &str) -> Self {
        let remote = host != "local";
        HostSettings { read_only: remote, allow_file_writes: !remote, socket_path: None, transport: auto(), remote_cli: docker() }
    }
}

struct Conn {
    engine: Arc<Engine>,
    link: Option<Arc<SshLink>>,
    note: Option<String>,
}

struct StoredPlan {
    host: String,
    days: u32,
    items: Vec<CleanupItem>,
}

pub struct Hub {
    cfg: HubConfig,
    sink: Arc<dyn EventSink>,
    profiles: Arc<dyn SshProfiles>,
    settings: Mutex<BTreeMap<String, HostSettings>>,
    conns: tokio::sync::Mutex<HashMap<String, Arc<Conn>>>,
    status: Mutex<HashMap<String, Value>>,
    streams: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    execs: Mutex<HashMap<u64, Arc<ExecSession>>>,
    confirms: Confirms,
    plans: Mutex<HashMap<String, StoredPlan>>,
    stats: Mutex<HashMap<(String, String), Ring>>,
    rules: Mutex<Vec<WatchRule>>,
    watchers: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    audit: Audit,
    next: AtomicU64,
}

fn arg<T: DeserializeOwned>(args: &Value) -> Result<T> {
    serde_json::from_value(args.clone()).map_err(|e| SquirrelError::invalid(format!("bad arguments: {e}")))
}

#[derive(Deserialize)]
struct HostArg {
    host: String,
}
#[derive(Deserialize)]
struct HostId {
    host: String,
    id: String,
}

impl Hub {
    pub fn new(cfg: HubConfig, sink: Arc<dyn EventSink>, profiles: Arc<dyn SshProfiles>) -> Arc<Hub> {
        let dir = cfg.data_dir.join("squirrel");
        let settings = std::fs::read_to_string(dir.join("hosts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let rules = std::fs::read_to_string(dir.join("watch.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Arc::new(Hub {
            audit: Audit::new(dir.join("audit.jsonl")),
            cfg,
            sink,
            profiles,
            settings: Mutex::new(settings),
            conns: Default::default(),
            status: Default::default(),
            streams: Default::default(),
            execs: Default::default(),
            confirms: Confirms::default(),
            plans: Default::default(),
            stats: Default::default(),
            rules: Mutex::new(rules),
            watchers: Default::default(),
            next: AtomicU64::new(1),
        })
    }

    fn dir(&self) -> PathBuf {
        self.cfg.data_dir.join("squirrel")
    }

    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn emit(&self, ev: &str, v: Value) {
        self.sink.emit(ev, v);
    }

    /// Entry point for the UI: run `cmd` with JSON `args`.
    pub async fn call(self: &Arc<Self>, cmd: &str, args: Value) -> std::result::Result<Value, String> {
        self.dispatch(cmd, &args).await.map_err(|e| e.to_string())
    }

    // ------------------------------------------------------------ hosts

    fn settings_for(&self, host: &str) -> HostSettings {
        self.settings.lock().unwrap().get(host).cloned().unwrap_or_else(|| HostSettings::default_for(host))
    }

    fn save_settings(&self) -> Result<()> {
        std::fs::create_dir_all(self.dir())?;
        let s = serde_json::to_string_pretty(&*self.settings.lock().unwrap())?;
        std::fs::write(self.dir().join("hosts.json"), s)?;
        Ok(())
    }

    fn known_host(&self, host: &str) -> Result<()> {
        if host == "local" {
            return Ok(());
        }
        if let Some(pid) = host.strip_prefix("ssh:") {
            if self.profiles.profiles().iter().any(|p| p.id == pid) {
                return Ok(());
            }
        }
        Err(SquirrelError::invalid(format!("unknown host {host:?}")))
    }

    fn hosts_list(&self) -> Value {
        let mut out = vec![("local".to_string(), "This computer".to_string(), "local", String::new())];
        for p in self.profiles.profiles() {
            out.push((format!("ssh:{}", p.id), p.name.clone(), "ssh", format!("{}@{}:{}", p.user, p.host, p.port)));
        }
        let status = self.status.lock().unwrap().clone();
        Value::Array(
            out.into_iter()
                .map(|(id, name, kind, address)| {
                    let s = self.settings_for(&id);
                    json!({
                        "id": id, "name": name, "kind": kind, "address": address,
                        "read_only": s.read_only, "allow_file_writes": s.allow_file_writes,
                        "socket_path": s.socket_path, "transport_pref": s.transport, "remote_cli": s.remote_cli,
                        "status": status.get(&id).cloned().unwrap_or(json!({"state": "disconnected"})),
                    })
                })
                .collect(),
        )
    }

    /// App start-up: connect every host that has a watch rule (which starts
    /// its watcher), so alerts work before the Squirrel column is opened.
    /// Never prompts: an SSH host with an unknown key stays unconnected.
    /// Returns each host with `Err(message)` when it could not connect.
    pub async fn autoconnect(self: &Arc<Self>) -> Vec<(String, std::result::Result<(), String>)> {
        let mut known = vec!["local".to_string()];
        known.extend(self.profiles.profiles().into_iter().map(|p| format!("ssh:{}", p.id)));
        let hosts = crate::alerts::autoconnect_hosts(&self.rules.lock().unwrap().clone(), &known);
        let mut out = Vec::new();
        for host in hosts {
            let r = match self.connect(&host, None).await {
                Ok(v) if v["status"] == "connected" => Ok(()),
                Ok(v) => Err(v["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("status {}", v["status"]))),
                Err(e) => Err(e.to_string()),
            };
            out.push((host, r));
        }
        out
    }

    fn set_status(&self, host: &str, v: Value) {
        self.status.lock().unwrap().insert(host.to_string(), v.clone());
        self.emit(EV_HOST, json!({"host": host, "status": v}));
    }

    async fn connect(self: &Arc<Self>, host: &str, accept: Option<&str>) -> Result<Value> {
        self.known_host(host)?;
        self.set_status(host, json!({"state": "connecting"}));
        let res = self.open_conn(host, accept).await;
        match res {
            Ok(conn) => {
                let e = &conn.engine;
                let v = json!({
                    "state": "connected", "engine": e.kind(), "version": e.server_version(), "api_version": e.api_version(),
                    "transport": e.transport(), "endpoint": e.describe(), "os": e.version_info().os, "arch": e.version_info().arch, "note": conn.note,
                });
                self.conns.lock().await.insert(host.to_string(), conn);
                self.set_status(host, v.clone());
                self.ensure_watcher(host);
                let mut r = v;
                r["status"] = json!("connected");
                Ok(r)
            }
            Err(ConnectError::UnknownHost { fingerprint }) => {
                self.set_status(host, json!({"state": "unknown_host", "fingerprint": fingerprint}));
                Ok(json!({"status": "unknown_host", "fingerprint": fingerprint}))
            }
            Err(e) => {
                let msg = e.to_string();
                self.set_status(host, json!({"state": "error", "message": msg}));
                Ok(json!({"status": "error", "message": msg}))
            }
        }
    }

    async fn open_conn(&self, host: &str, accept: Option<&str>) -> std::result::Result<Arc<Conn>, ConnectError> {
        let other = ConnectError::Other;
        let settings = self.settings_for(host);
        if host == "local" {
            let sock = match &self.cfg.local_socket {
                Some(p) => transport::LocalSocket { path: p.clone(), kind: transport::SocketKind::Docker, source: "config", note: None },
                None => transport::detect_local_socket().ok_or_else(|| other(SquirrelError::Connect("no Docker or Podman socket found (looked at DOCKER_HOST, /var/run/docker.sock, rootless Docker, Docker Desktop and Podman sockets)".into())))?,
            };
            let engine = Engine::connect(transport::local_dialer(&sock)).await.map_err(other)?;
            return Ok(Arc::new(Conn { engine: Arc::new(engine), link: None, note: sock.note }));
        }
        let pid = host.trim_start_matches("ssh:");
        let target = self.profiles.resolve(pid).map_err(|e| other(SquirrelError::Connect(e)))?;
        let link = Arc::new(SshLink::connect(&target.profile, target.auth, &target.known_hosts, accept).await?);
        let socket = settings.socket_path.clone().unwrap_or_else(|| "/var/run/docker.sock".into());
        let mut note = None;
        if settings.transport != "dial-stdio" {
            let d: Arc<dyn Dialer> = Arc::new(StreamlocalDialer { link: link.clone(), socket: socket.clone() });
            match Engine::connect(d).await {
                Ok(e) => return Ok(Arc::new(Conn { engine: Arc::new(e), link: Some(link), note: None })),
                Err(e) if settings.transport == "streamlocal" => return Err(other(e)),
                Err(e) => note = Some(format!("stream-local to {socket} failed ({e}); using `{} system dial-stdio`", settings.remote_cli)),
            }
        }
        let d: Arc<dyn Dialer> = Arc::new(DialStdioDialer { link: link.clone(), program: settings.remote_cli.clone() });
        let e = Engine::connect(d).await.map_err(other)?;
        Ok(Arc::new(Conn { engine: Arc::new(e), link: Some(link), note }))
    }

    async fn conn(self: &Arc<Self>, host: &str) -> Result<Arc<Conn>> {
        self.known_host(host)?;
        if let Some(c) = self.conns.lock().await.get(host) {
            if c.link.as_ref().is_none_or(|l| !l.is_closed()) {
                return Ok(c.clone());
            }
        }
        let r = self.connect(host, None).await?;
        if r["status"] != "connected" {
            return Err(SquirrelError::Connect(r["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("{host}: {}", r["status"]))));
        }
        self.conns.lock().await.get(host).cloned().ok_or_else(|| SquirrelError::Connect(host.into()))
    }

    async fn engine(self: &Arc<Self>, host: &str) -> Result<Arc<Engine>> {
        Ok(self.conn(host).await?.engine.clone())
    }

    async fn cli(self: &Arc<Self>, host: &str) -> Result<Cli> {
        let c = self.conn(host).await?;
        match &c.link {
            Some(link) => Ok(Cli::Remote { link: link.clone(), program: self.settings_for(host).remote_cli }),
            None => {
                let program = match &self.cfg.docker_cli {
                    Some(p) => p.clone(),
                    None => mn_containers::detect_runtime().runtime().map(|r| r.program.clone()).ok_or_else(|| SquirrelError::Other("no docker or podman CLI on PATH (needed for compose and builds)".into()))?,
                };
                Ok(Cli::Local { program })
            }
        }
    }

    // ----------------------------------------------------------- safety

    /// Refuse changes on read-only hosts; record the refusal.
    fn guard(&self, host: &str, action: &str, target: &str) -> Result<()> {
        if self.settings_for(host).read_only {
            self.audit.record(host, action, target, "refused", "host is read-only");
            return Err(SquirrelError::refused(format!("{host} is in read-only mode; turn it off in the host settings to make changes")));
        }
        Ok(())
    }

    fn confirmed(&self, token: Option<&str>, host: &str, action: &str, target: &str) -> Result<()> {
        self.confirms.take(token, host, action, target).inspect_err(|e| self.audit.record(host, action, target, "refused", &e.to_string()))
    }

    fn record<T>(&self, host: &str, action: &str, target: &str, r: &Result<T>) {
        match r {
            Ok(_) => self.audit.record(host, action, target, "ok", ""),
            Err(e) => self.audit.record(host, action, target, "failed", &e.to_string()),
        }
    }

    // ---------------------------------------------------------- streams

    fn spawn_stream<F>(self: &Arc<Self>, fut: F) -> u64
    where
        F: FnOnce(u64) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    {
        let id = self.id();
        let me = self.clone();
        let f = fut(id);
        let h = tokio::spawn(async move {
            f.await;
            me.streams.lock().unwrap().remove(&id);
        });
        self.streams.lock().unwrap().insert(id, h.abort_handle());
        id
    }

    fn progress_done(&self, stream: u64, r: Result<Value>) {
        match r {
            Ok(v) => self.emit(EV_PROGRESS, json!({"stream": stream, "done": true, "ok": true, "result": v})),
            Err(e) => self.emit(EV_PROGRESS, json!({"stream": stream, "done": true, "ok": false, "message": e.to_string()})),
        }
    }

    // --------------------------------------------------------- watchers

    fn save_rules(&self) -> Result<()> {
        std::fs::create_dir_all(self.dir())?;
        std::fs::write(self.dir().join("watch.json"), serde_json::to_string_pretty(&*self.rules.lock().unwrap())?)?;
        Ok(())
    }

    fn ensure_watcher(self: &Arc<Self>, host: &str) {
        let wanted = self.rules.lock().unwrap().iter().any(|r| r.host == host);
        let mut w = self.watchers.lock().unwrap();
        if !wanted {
            if let Some(h) = w.remove(host) {
                h.abort();
            }
            return;
        }
        if w.contains_key(host) {
            return;
        }
        let me = self.clone();
        let host_s = host.to_string();
        let h = tokio::spawn(async move { me.watch_loop(host_s).await });
        w.insert(host.to_string(), h.abort_handle());
    }

    async fn watch_loop(self: Arc<Self>, host: String) {
        let mut cls = Classifier::default();
        let mut backoff = 2u64;
        loop {
            let res: Result<()> = async {
                let engine = self.conns.lock().await.get(&host).map(|c| c.engine.clone()).ok_or_else(|| SquirrelError::Connect("not connected".into()))?;
                let filters = json!({"type": ["container"]}).to_string();
                let mut resp = engine.call(Request::new(Method::Get, format!("/events?{}", query(&[("filters", &filters)])))).await?;
                let mut jl = JsonLines::default();
                while let Some(c) = resp.chunk().await? {
                    for ev in jl.push(&c) {
                        let rules = self.rules.lock().unwrap().clone();
                        let d = cls.on_event(&host, &ev, &rules);
                        for a in d.alerts {
                            self.emit(EV_ALERT, serde_json::to_value(&a).unwrap_or_default());
                        }
                        if let Some(id) = d.restart {
                            let action = "rule.restart_once_if_unhealthy";
                            if self.settings_for(&host).read_only {
                                self.audit.record(&host, action, &id, "refused", "host is read-only");
                                self.emit(EV_ALERT, json!({"host": host, "container_id": id, "kind": "rule", "severity": "warning", "message": "restart-once rule did not run: the host is read-only", "ts": crate::time::now_s()}));
                            } else {
                                let r = containers::action(&engine, &id, "restart", None, None).await;
                                self.record(&host, action, &id, &r);
                            }
                        }
                    }
                }
                Ok(())
            }
            .await;
            if res.is_ok() {
                backoff = 2;
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(30);
        }
    }

    // --------------------------------------------------------- dispatch

    async fn dispatch(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match Box::pin(self.d_hosts(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_containers(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_stacks(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_images(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_volumes_networks(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_system(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_alerts(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        match Box::pin(self.d_checks(cmd, a)).await {
            Err(SquirrelError::Other(m)) if m == NOT_MINE => {}
            r => return r,
        }
        Err(SquirrelError::invalid(format!("unknown squirrel command {cmd:?}")))
    }

    async fn d_hosts(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "hosts_list" => Ok(self.hosts_list()),
            "host_settings_set" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    read_only: Option<bool>,
                    allow_file_writes: Option<bool>,
                    socket_path: Option<String>,
                    transport: Option<String>,
                    remote_cli: Option<String>,
                }
                let x: A = arg(a)?;
                self.known_host(&x.host)?;
                let mut s = self.settings_for(&x.host);
                if let Some(v) = x.read_only {
                    s.read_only = v;
                }
                if let Some(v) = x.allow_file_writes {
                    s.allow_file_writes = v;
                }
                if let Some(p) = x.socket_path {
                    s.socket_path = if p.is_empty() { None } else { Some(validate::local_path(&p)?.to_string()) };
                }
                if let Some(t) = x.transport {
                    if !matches!(t.as_str(), "auto" | "streamlocal" | "dial-stdio") {
                        return Err(SquirrelError::invalid("transport is auto, streamlocal or dial-stdio"));
                    }
                    s.transport = t;
                }
                if let Some(c) = x.remote_cli {
                    if !matches!(c.as_str(), "docker" | "podman") {
                        return Err(SquirrelError::invalid("remote CLI is docker or podman"));
                    }
                    s.remote_cli = c;
                }
                self.settings.lock().unwrap().insert(x.host.clone(), s);
                self.save_settings()?;
                self.audit.record(&x.host, "host.settings", &x.host, "ok", "");
                Ok(self.hosts_list())
            }
            "host_connect" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    accept_fingerprint: Option<String>,
                }
                let x: A = arg(a)?;
                self.conns.lock().await.remove(&x.host);
                self.connect(&x.host, x.accept_fingerprint.as_deref()).await
            }
            "host_disconnect" => {
                let x: HostArg = arg(a)?;
                if let Some(c) = self.conns.lock().await.remove(&x.host) {
                    if let Some(l) = &c.link {
                        l.disconnect().await;
                    }
                }
                if let Some(h) = self.watchers.lock().unwrap().remove(&x.host) {
                    h.abort();
                }
                self.set_status(&x.host, json!({"state": "disconnected"}));
                Ok(Value::Null)
            }
            "audit_list" => {
                #[derive(Deserialize)]
                struct A {
                    host: Option<String>,
                    limit: Option<usize>,
                }
                let x: A = arg(a)?;
                Ok(serde_json::to_value(self.audit.list(x.host.as_deref(), x.limit.unwrap_or(500).min(5000)))?)
            }
            "confirm_request" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    action: String,
                    target: String,
                    typed: Option<String>,
                }
                let x: A = arg(a)?;
                let token = self.confirms.issue(&x.host, &x.action, &x.target, x.typed.as_deref())?;
                Ok(json!({"token": token, "expires_in_s": confirm::TTL.as_secs(), "summary": confirm::summary(&x.action, &x.target), "requires_typing": confirm::needs_typing(&x.action)}))
            }
            "stream_stop" => {
                #[derive(Deserialize)]
                struct A {
                    stream: u64,
                }
                let x: A = arg(a)?;
                if let Some(h) = self.streams.lock().unwrap().remove(&x.stream) {
                    h.abort();
                }
                Ok(Value::Null)
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_containers(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "containers_list" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    #[serde(default)]
                    all: bool,
                }
                let x: A = arg(a)?;
                Ok(serde_json::to_value(containers::list_rows(&self.engine(&x.host).await?, x.all).await?)?)
            }
            "container_inspect" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    #[serde(default)]
                    reveal_env: bool,
                }
                let x: A = arg(a)?;
                let mut v = containers::inspect(&*self.engine(&x.host).await?, &x.id).await?;
                if !x.reveal_env {
                    mask_inspect(&mut v);
                }
                Ok(v)
            }
            "container_env" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    #[serde(default)]
                    reveal: bool,
                }
                let x: A = arg(a)?;
                let v = containers::inspect(&*self.engine(&x.host).await?, &x.id).await?;
                let env: Vec<String> = v.pointer("/Config/Env").and_then(Value::as_array).map(|e| e.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                Ok(serde_json::to_value(env_vars(&env, x.reveal))?)
            }
            "container_top" => {
                let x: HostId = arg(a)?;
                containers::top(&*self.engine(&x.host).await?, &x.id).await
            }
            "container_action" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    action: String,
                    signal: Option<String>,
                    timeout: Option<u32>,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::container_ref(&x.id)?;
                let act = format!("container.{}", x.action);
                self.guard(&x.host, &act, &x.id)?;
                if x.action == "kill" {
                    self.confirmed(x.confirm.as_deref(), &x.host, &act, &x.id)?;
                }
                let e = self.engine(&x.host).await?;
                let r = containers::action(&e, &x.id, &x.action, x.signal.as_deref(), x.timeout).await;
                self.record(&x.host, &act, &x.id, &r);
                r.map(|_| Value::Null)
            }
            "container_remove" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    #[serde(default)]
                    volumes: bool,
                    #[serde(default)]
                    force: bool,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::container_ref(&x.id)?;
                self.guard(&x.host, "container.remove", &x.id)?;
                self.confirmed(x.confirm.as_deref(), &x.host, "container.remove", &x.id)?;
                let r = containers::remove(&*self.engine(&x.host).await?, &x.id, x.volumes, x.force).await;
                self.record(&x.host, "container.remove", &x.id, &r);
                r.map(|_| Value::Null)
            }
            "container_rename" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    name: String,
                }
                let x: A = arg(a)?;
                validate::container_ref(&x.id)?;
                validate::container_name(&x.name)?;
                self.guard(&x.host, "container.rename", &x.id)?;
                let r = containers::rename(&*self.engine(&x.host).await?, &x.id, &x.name).await;
                self.record(&x.host, "container.rename", &format!("{} -> {}", x.id, x.name), &r);
                r.map(|_| Value::Null)
            }
            "container_logs" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    #[serde(flatten)]
                    o: LogOpts,
                }
                let x: A = arg(a)?;
                Ok(serde_json::to_value(containers::logs(&*self.engine(&x.host).await?, &x.id, &x.o).await?)?)
            }
            "logs_follow" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    #[serde(flatten)]
                    o: LogOpts,
                }
                let x: A = arg(a)?;
                validate::container_ref(&x.id)?;
                let e = self.engine(&x.host).await?;
                let me = self.clone();
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        let m2 = me.clone();
                        let r = containers::follow_logs(&e, &x.id, &x.o, move |lines| m2.emit(EV_LOGS, json!({"stream": sid, "lines": lines}))).await;
                        me.emit(EV_LOGS, json!({"stream": sid, "done": true, "error": r.err().map(|e| e.to_string())}));
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "logs_download" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    path: String,
                    #[serde(default)]
                    overwrite: bool,
                    #[serde(flatten)]
                    o: LogOpts,
                }
                let x: A = arg(a)?;
                let p = PathBuf::from(validate::local_path(&x.path)?);
                if p.exists() && !x.overwrite {
                    return Err(SquirrelError::refused(format!("{} already exists", p.display())));
                }
                let lines = containers::logs_with_default(&*self.engine(&x.host).await?, &x.id, &x.o, None).await?;
                let mut text = String::new();
                for l in &lines {
                    if let Some(ts) = &l.ts {
                        text.push_str(ts);
                        text.push(' ');
                    }
                    text.push_str(&l.text);
                    text.push('\n');
                }
                std::fs::write(&p, text.as_bytes())?;
                Ok(json!({"path": p, "lines": lines.len(), "bytes": text.len()}))
            }
            "stats_snapshot" => {
                let x: HostArg = arg(a)?;
                Ok(serde_json::to_value(self.stats_round(&x.host).await?)?)
            }
            "stats_history" => {
                let x: HostId = arg(a)?;
                let m = self.stats.lock().unwrap();
                let items: Vec<&StatsSample> = m.get(&(x.host.clone(), x.id.clone())).map(|r| r.items.iter().collect()).unwrap_or_default();
                Ok(serde_json::to_value(items)?)
            }
            "stats_watch" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    interval_ms: Option<u64>,
                }
                let x: A = arg(a)?;
                self.known_host(&x.host)?;
                let every = Duration::from_millis(x.interval_ms.unwrap_or(3000).clamp(1000, 60_000));
                let me = self.clone();
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        loop {
                            match me.stats_round(&x.host).await {
                                Ok(s) => me.emit(EV_STATS, json!({"stream": sid, "host": x.host, "samples": s})),
                                Err(e) => me.emit(EV_STATS, json!({"stream": sid, "host": x.host, "error": e.to_string()})),
                            }
                            tokio::time::sleep(every).await;
                        }
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "exec_shells" => {
                let x: HostId = arg(a)?;
                Ok(json!(containers::shells(&*self.engine(&x.host).await?, &x.id).await?))
            }
            "path_stat" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    path: String,
                }
                let x: A = arg(a)?;
                Ok(containers::path_stat(&*self.engine(&x.host).await?, &x.id, &x.path).await?.unwrap_or(Value::Null))
            }
            "exec_open" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    shell: String,
                    cols: u16,
                    rows: u16,
                    user: Option<String>,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::container_ref(&x.id)?;
                validate::shell(&x.shell)?;
                self.guard(&x.host, "container.exec", &x.id)?;
                self.confirmed(x.confirm.as_deref(), &x.host, "container.exec", &x.id)?;
                let e = self.engine(&x.host).await?;
                let sid = self.id();
                let me = self.clone();
                let r = ExecSession::open(e, &x.id, &x.shell, x.cols, x.rows, x.user.as_deref(), move |o| match o {
                    Some(bytes) => me.emit(EV_EXEC, json!({"session": sid, "data": base64::engine::general_purpose::STANDARD.encode(bytes)})),
                    None => {
                        me.execs.lock().unwrap().remove(&sid);
                        me.emit(EV_EXEC, json!({"session": sid, "closed": true}));
                    }
                })
                .await;
                self.record(&x.host, "container.exec", &format!("{} {}", x.id, x.shell), &r);
                self.execs.lock().unwrap().insert(sid, Arc::new(r?));
                Ok(json!({"session": sid}))
            }
            "exec_write" => {
                #[derive(Deserialize)]
                struct A {
                    session: u64,
                    data: String,
                }
                let x: A = arg(a)?;
                let s = self.execs.lock().unwrap().get(&x.session).cloned().ok_or_else(|| SquirrelError::Other("the shell has ended".into()))?;
                s.write(x.data.as_bytes()).await?;
                Ok(Value::Null)
            }
            "exec_resize" => {
                #[derive(Deserialize)]
                struct A {
                    session: u64,
                    cols: u16,
                    rows: u16,
                }
                let x: A = arg(a)?;
                let s = self.execs.lock().unwrap().get(&x.session).cloned().ok_or_else(|| SquirrelError::Other("the shell has ended".into()))?;
                s.resize(x.cols, x.rows).await?;
                Ok(Value::Null)
            }
            "exec_close" => {
                #[derive(Deserialize)]
                struct A {
                    session: u64,
                }
                let x: A = arg(a)?;
                if let Some(s) = self.execs.lock().unwrap().remove(&x.session) {
                    s.close();
                }
                Ok(Value::Null)
            }
            "copy_out" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    container_path: String,
                    dest_path: String,
                    #[serde(default)]
                    overwrite: bool,
                }
                let x: A = arg(a)?;
                containers::copy_out(&*self.engine(&x.host).await?, &x.id, &x.container_path, Path::new(&x.dest_path), x.overwrite).await
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_stacks(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "stacks_list" => {
                let x: HostArg = arg(a)?;
                let rows = containers::list_rows(&self.engine(&x.host).await?, true).await?;
                Ok(serde_json::to_value(compose::stacks(&rows))?)
            }
            "stack_action" => self.stack_action(a).await,
            "stack_logs" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    project: String,
                    tail: Option<u64>,
                    #[serde(default)]
                    timestamps: bool,
                }
                let x: A = arg(a)?;
                validate::project_name(&x.project)?;
                let e = self.engine(&x.host).await?;
                let rows = containers::list_rows(&e, true).await?;
                let mut all = Vec::new();
                for r in rows.iter().filter(|r| r.compose_project.as_deref() == Some(&x.project)) {
                    let o = LogOpts { tail: Some(x.tail.unwrap_or(200)), timestamps: true, ..Default::default() };
                    for l in containers::logs(&e, &r.id, &o).await.unwrap_or_default() {
                        all.push(json!({"container": r.name, "stream": l.stream, "ts": if x.timestamps { l.ts.clone() } else { None }, "ts_ms": l.ts_ms, "text": l.text}));
                    }
                }
                all.sort_by_key(|v| v["ts_ms"].as_i64().unwrap_or(0));
                Ok(Value::Array(all))
            }
            "compose_read" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    path: String,
                }
                let x: A = arg(a)?;
                validate::compose_path(&x.path)?;
                let s = self.settings_for(&x.host);
                let c = self.conn(&x.host).await?;
                let (text, writable) = match &c.link {
                    None => (compose::read_local(&x.path)?, !s.read_only),
                    Some(l) => (compose::read_remote(l, &x.path).await?, !s.read_only && s.allow_file_writes),
                };
                Ok(json!({"path": x.path, "text": text, "writable": writable, "local": c.link.is_none()}))
            }
            "compose_write" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    path: String,
                    text: String,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::compose_path(&x.path)?;
                self.guard(&x.host, "compose.write", &x.path)?;
                let c = self.conn(&x.host).await?;
                if c.link.is_some() && !self.settings_for(&x.host).allow_file_writes {
                    self.audit.record(&x.host, "compose.write", &x.path, "refused", "file writes are off for this host");
                    return Err(SquirrelError::refused("file writes are off for this host; allow them in the host settings first"));
                }
                self.confirmed(x.confirm.as_deref(), &x.host, "compose.write", &x.path)?;
                let r = match &c.link {
                    None => compose::write_local(&self.cfg.data_dir, &x.path, &x.text),
                    Some(l) => compose::write_remote(l, &self.cfg.data_dir, &x.path, &x.text).await,
                };
                self.record(&x.host, "compose.write", &x.path, &r);
                Ok(json!({"path": x.path, "backup": r?}))
            }
            "compose_validate" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    path: String,
                }
                let x: A = arg(a)?;
                validate::compose_path(&x.path)?;
                let cli = self.cli(&x.host).await?;
                if cli.is_local() && !Path::new(&x.path).is_file() {
                    return Err(SquirrelError::invalid(format!("{} does not exist", x.path)));
                }
                let r = cli.run(&["compose".into(), "-f".into(), x.path.clone(), "config".into(), "--quiet".into()], Duration::from_secs(60), |_, _| {}).await?;
                Ok(json!({"ok": r.ok, "message": if r.ok { "valid".to_string() } else { r.stderr_tail }}))
            }
            "templates_list" => Ok(Value::Array(compose::templates_list())),
            "stack_create" => {
                #[derive(Deserialize)]
                struct A {
                    dir: String,
                    project: String,
                    template: String,
                    port: Option<u16>,
                }
                let x: A = arg(a)?;
                let r = compose::create_stack(&x.dir, &x.project, &x.template, x.port);
                self.record("local", "stack.create", &x.dir, &r);
                r
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_images(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "images_list" => {
                let x: HostArg = arg(a)?;
                Ok(serde_json::to_value(images::list_rows(&*self.engine(&x.host).await?).await?)?)
            }
            "image_inspect" => {
                let x: HostId = arg(a)?;
                images::inspect(&*self.engine(&x.host).await?, &x.id).await
            }
            "image_history" => {
                let x: HostId = arg(a)?;
                Ok(Value::Array(images::history(&*self.engine(&x.host).await?, &x.id).await?))
            }
            "image_remove" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::image_ref(&x.id)?;
                self.guard(&x.host, "image.remove", &x.id)?;
                self.confirmed(x.confirm.as_deref(), &x.host, "image.remove", &x.id)?;
                let r = images::remove(&*self.engine(&x.host).await?, &x.id).await;
                self.record(&x.host, "image.remove", &x.id, &r);
                r
            }
            "image_lint" => {
                #[derive(Deserialize)]
                struct A {
                    path: String,
                }
                let x: A = arg(a)?;
                images::lint_path(&x.path)
            }
            "image_pull" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    reference: String,
                }
                let x: A = arg(a)?;
                images::pull_query(&x.reference)?;
                self.guard(&x.host, "image.pull", &x.reference)?;
                let e = self.engine(&x.host).await?;
                let me = self.clone();
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        let m2 = me.clone();
                        let r = images::pull(&e, &x.reference, move |p| m2.emit(EV_PROGRESS, json!({"stream": sid, "progress": p}))).await;
                        me.record(&x.host, "image.pull", &x.reference, &r);
                        me.progress_done(sid, r.map(|_| json!({"reference": x.reference})));
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "image_build" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    context: String,
                    dockerfile: Option<String>,
                    tag: String,
                }
                let x: A = arg(a)?;
                let argv = images::build_argv(&x.context, x.dockerfile.as_deref(), &x.tag)?;
                self.guard(&x.host, "image.build", &x.tag)?;
                let cli = self.cli(&x.host).await?;
                if !cli.is_local() {
                    return Err(SquirrelError::refused("builds run on the local engine only (the build context is a local folder)"));
                }
                Ok(json!({"stream": self.run_cli_stream(cli, argv, x.host, "image.build".into(), x.tag, Duration::from_secs(3600))}))
            }
            "image_updates" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    ids: Option<Vec<String>>,
                    #[serde(default)]
                    allow_network: bool,
                }
                let x: A = arg(a)?;
                if !x.allow_network {
                    return Err(SquirrelError::refused("update checks contact image registries over the network; turn on 'check for updates' first"));
                }
                let rows = images::list_rows(&*self.engine(&x.host).await?).await?;
                let todo: Vec<(String, String, Vec<String>)> = rows.into_iter().filter(|r| x.ids.as_ref().is_none_or(|ids| ids.contains(&r.id))).filter_map(|r| r.tags.first().cloned().map(|t| (r.id, t, r.digests))).collect();
                let out = tokio::task::spawn_blocking(move || todo.iter().map(|(id, tag, d)| registry::check(id, tag, d)).collect::<Vec<_>>()).await.map_err(|e| SquirrelError::Other(e.to_string()))?;
                Ok(serde_json::to_value(out)?)
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_volumes_networks(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "volumes_list" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    #[serde(default)]
                    sizes: bool,
                }
                let x: A = arg(a)?;
                Ok(serde_json::to_value(storage::volumes(&*self.engine(&x.host).await?, x.sizes).await?)?)
            }
            "volume_create" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    name: String,
                    driver: Option<String>,
                    #[serde(default)]
                    labels: BTreeMap<String, String>,
                }
                let x: A = arg(a)?;
                validate::volume_name(&x.name)?;
                self.guard(&x.host, "volume.create", &x.name)?;
                let r = storage::volume_create(&*self.engine(&x.host).await?, &x.name, x.driver.as_deref(), &x.labels).await;
                self.record(&x.host, "volume.create", &x.name, &r);
                r
            }
            "volume_remove" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    name: String,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::volume_name(&x.name)?;
                self.guard(&x.host, "volume.remove", &x.name)?;
                self.confirmed(x.confirm.as_deref(), &x.host, "volume.remove", &x.name)?;
                let r = storage::volume_remove(&*self.engine(&x.host).await?, &x.name).await;
                self.record(&x.host, "volume.remove", &x.name, &r);
                r.map(|_| Value::Null)
            }
            "volume_backup" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    name: String,
                    dest_dir: String,
                    helper_image: Option<String>,
                }
                let x: A = arg(a)?;
                validate::volume_name(&x.name)?;
                validate::local_path(&x.dest_dir)?;
                let e = self.engine(&x.host).await?;
                let me = self.clone();
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        let m2 = me.clone();
                        let r = storage::backup(&e, &x.host, &x.name, Path::new(&x.dest_dir), x.helper_image.as_deref(), move |n| m2.emit(EV_PROGRESS, json!({"stream": sid, "bytes": n}))).await;
                        me.record(&x.host, "volume.backup", &x.name, &r);
                        me.progress_done(sid, r);
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "volume_restore" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    archive: String,
                    name: String,
                    helper_image: Option<String>,
                    overwrite_confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::volume_name(&x.name)?;
                validate::local_path(&x.archive)?;
                self.guard(&x.host, "volume.restore", &x.name)?;
                let e = self.engine(&x.host).await?;
                let exists = storage::volume_exists(&e, &x.name).await?;
                if exists {
                    if x.overwrite_confirm.is_none() {
                        return Err(SquirrelError::refused(format!("volume {} already exists; restore into a new name, or confirm overwriting it", x.name)));
                    }
                    self.confirmed(x.overwrite_confirm.as_deref(), &x.host, "volume.restore_overwrite", &x.name)?;
                }
                let me = self.clone();
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        let m2 = me.clone();
                        let r = storage::restore(&e, Path::new(&x.archive), &x.name, !exists, x.helper_image.as_deref(), move |n| m2.emit(EV_PROGRESS, json!({"stream": sid, "bytes": n}))).await;
                        me.record(&x.host, "volume.restore", &x.name, &r);
                        me.progress_done(sid, r);
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "networks_list" => {
                let x: HostArg = arg(a)?;
                Ok(serde_json::to_value(storage::networks(&*self.engine(&x.host).await?).await?)?)
            }
            "network_create" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    name: String,
                    driver: Option<String>,
                    #[serde(default)]
                    internal: bool,
                    #[serde(default)]
                    labels: BTreeMap<String, String>,
                }
                let x: A = arg(a)?;
                validate::network_ref(&x.name)?;
                self.guard(&x.host, "network.create", &x.name)?;
                let r = storage::network_create(&*self.engine(&x.host).await?, &x.name, x.driver.as_deref(), x.internal, &x.labels).await;
                self.record(&x.host, "network.create", &x.name, &r);
                r
            }
            "network_remove" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    id: String,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                validate::network_ref(&x.id)?;
                self.guard(&x.host, "network.remove", &x.id)?;
                self.confirmed(x.confirm.as_deref(), &x.host, "network.remove", &x.id)?;
                let r = storage::network_remove(&*self.engine(&x.host).await?, &x.id).await;
                self.record(&x.host, "network.remove", &x.id, &r);
                r.map(|_| Value::Null)
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_system(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "system_info" => {
                let x: HostArg = arg(a)?;
                let e = self.engine(&x.host).await?;
                let i: Value = e.get_json("/info", JSON_CAP).await?;
                let g = |k: &str| i.get(k).cloned().unwrap_or(Value::Null);
                Ok(json!({
                    "name": g("Name"), "server_version": g("ServerVersion"), "os": g("OperatingSystem"), "kernel": g("KernelVersion"), "arch": g("Architecture"),
                    "cpus": g("NCPU"), "mem_total": g("MemTotal"), "containers": g("Containers"), "containers_running": g("ContainersRunning"),
                    "containers_paused": g("ContainersPaused"), "containers_stopped": g("ContainersStopped"), "images": g("Images"),
                    "storage_driver": g("Driver"), "cgroup_version": g("CgroupVersion"), "root_dir": g("DockerRootDir"),
                    "security_options": g("SecurityOptions"), "warnings": g("Warnings"),
                    "engine": e.kind(), "api_version": e.api_version(), "transport": e.transport(), "endpoint": e.describe(),
                }))
            }
            "system_df" => {
                let x: HostArg = arg(a)?;
                let d = storage::df(&*self.engine(&x.host).await?).await?;
                let sum = |k: &str, f: &dyn Fn(&Value) -> i64| -> i64 { d.get(k).and_then(Value::as_array).map(|a| a.iter().map(f).filter(|v| *v > 0).sum()).unwrap_or(0) };
                let images_bytes = d.get("LayersSize").and_then(Value::as_i64).unwrap_or_else(|| sum("Images", &|i| i.get("Size").and_then(Value::as_i64).unwrap_or(0)));
                Ok(json!({
                    "images_bytes": images_bytes,
                    "images": d.get("Images").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                    "containers_bytes": sum("Containers", &|c| c.get("SizeRw").and_then(Value::as_i64).unwrap_or(0)),
                    "containers": d.get("Containers").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                    "volumes_bytes": sum("Volumes", &|v| v.pointer("/UsageData/Size").and_then(Value::as_i64).unwrap_or(0)),
                    "volumes": d.get("Volumes").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                    "build_cache_bytes": sum("BuildCache", &|b| b.get("Size").and_then(Value::as_i64).unwrap_or(0)),
                    "build_cache": d.get("BuildCache").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                }))
            }
            "events_watch" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    since: Option<String>,
                }
                let x: A = arg(a)?;
                let mut q: Vec<(&str, String)> = vec![];
                if let Some(s) = x.since.as_deref().filter(|s| !s.is_empty()) {
                    q.push(("since", validate::since(s)?.to_string()));
                }
                let e = self.engine(&x.host).await?;
                let me = self.clone();
                let path = if q.is_empty() { "/events".to_string() } else { format!("/events?{}", query(&q.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>())) };
                let sid = self.spawn_stream(move |sid| {
                    Box::pin(async move {
                        let r: Result<()> = async {
                            let mut resp = e.call(Request::new(Method::Get, path)).await?;
                            let mut jl = JsonLines::default();
                            while let Some(c) = resp.chunk().await? {
                                for ev in jl.push(&c) {
                                    me.emit(EV_EVENTS, json!({"stream": sid, "host": x.host, "event": event_view(&ev)}));
                                }
                            }
                            Ok(())
                        }
                        .await;
                        me.emit(EV_EVENTS, json!({"stream": sid, "host": x.host, "done": true, "error": r.err().map(|e| e.to_string())}));
                    })
                });
                Ok(json!({"stream": sid}))
            }
            "cleanup_plan" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    older_than_days: Option<u32>,
                    #[serde(default)]
                    include: Option<Include>,
                }
                let x: A = arg(a)?;
                let days = x.older_than_days.unwrap_or(7).min(3650);
                let items = cleanup::plan(&self.engine(&x.host).await?, days, &x.include.unwrap_or_default()).await?;
                let total: u64 = items.iter().filter_map(|i| i.size).sum();
                let pid = uuid::Uuid::new_v4().to_string();
                self.plans.lock().unwrap().insert(pid.clone(), StoredPlan { host: x.host.clone(), days, items: items.clone() });
                Ok(json!({"plan_id": pid, "older_than_days": days, "items": items, "total_bytes": total}))
            }
            "cleanup_execute" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    plan_id: String,
                    item_ids: Vec<String>,
                    confirm: Option<String>,
                }
                let x: A = arg(a)?;
                self.guard(&x.host, "cleanup.execute", &x.plan_id)?;
                if !self.plans.lock().unwrap().get(&x.plan_id).is_some_and(|p| p.host == x.host) {
                    return Err(SquirrelError::refused("unknown or used cleanup plan; make a new plan"));
                }
                self.confirmed(x.confirm.as_deref(), &x.host, "cleanup.execute", &x.plan_id)?;
                let plan = self.plans.lock().unwrap().remove(&x.plan_id).ok_or_else(|| SquirrelError::refused("unknown or used cleanup plan"))?;
                let e = self.engine(&x.host).await?;
                let out = cleanup::execute(&e, &plan.items, &x.item_ids, plan.days).await?;
                for r in &out.removed {
                    self.audit.record(&x.host, "cleanup.remove", &format!("{} {}", r["kind"].as_str().unwrap_or(""), r["name"].as_str().unwrap_or("")), "ok", r["id"].as_str().unwrap_or(""));
                }
                for f in &out.failed {
                    self.audit.record(&x.host, "cleanup.remove", f["id"].as_str().unwrap_or(""), "failed", f["error"].as_str().unwrap_or(""));
                }
                Ok(serde_json::to_value(out)?)
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_alerts(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "watch_list" => Ok(serde_json::to_value(&*self.rules.lock().unwrap())?),
            "watch_set" => {
                #[derive(Deserialize)]
                struct A {
                    rule: WatchRule,
                }
                let mut x: A = arg(a)?;
                self.known_host(&x.rule.host)?;
                if x.rule.target.is_empty() || x.rule.target.len() > 255 || x.rule.target.contains(char::is_control) {
                    return Err(SquirrelError::invalid("watch target is a container name or stack:<project>"));
                }
                if x.rule.id.is_empty() {
                    x.rule.id = uuid::Uuid::new_v4().to_string();
                }
                {
                    let mut r = self.rules.lock().unwrap();
                    r.retain(|o| o.id != x.rule.id);
                    r.push(x.rule.clone());
                }
                self.save_rules()?;
                self.audit.record(&x.rule.host, "watch.set", &x.rule.target, "ok", if x.rule.restart_once_if_unhealthy { "restart once if unhealthy" } else { "" });
                if self.conns.lock().await.contains_key(&x.rule.host) {
                    self.ensure_watcher(&x.rule.host);
                }
                Ok(serde_json::to_value(&*self.rules.lock().unwrap())?)
            }
            "watch_remove" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                }
                let x: A = arg(a)?;
                let host = {
                    let mut r = self.rules.lock().unwrap();
                    let h = r.iter().find(|o| o.id == x.id).map(|o| o.host.clone());
                    r.retain(|o| o.id != x.id);
                    h
                };
                self.save_rules()?;
                if let Some(h) = host {
                    self.ensure_watcher(&h);
                }
                Ok(serde_json::to_value(&*self.rules.lock().unwrap())?)
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }

    async fn d_checks(self: &Arc<Self>, cmd: &str, a: &Value) -> Result<Value> {
        match cmd {
            "checks_run" => {
                #[derive(Deserialize)]
                struct A {
                    host: String,
                    image_age_days: Option<u32>,
                }
                let x: A = arg(a)?;
                let e = self.engine(&x.host).await?;
                let raw = containers::list_raw(&e, true).await?;
                let imgs: Vec<Value> = e.get_json("/images/json", JSON_CAP).await?;
                let ages = security::image_ages(&imgs);
                let e2 = e.clone();
                let inspected = containers::bounded(raw, move |c: Value| {
                    let e = e2.clone();
                    async move { containers::inspect(&e, c.get("Id").and_then(Value::as_str).unwrap_or("")).await.ok() }
                })
                .await;
                let days = x.image_age_days.unwrap_or(180);
                let mut findings: Vec<security::Finding> = inspected.iter().flatten().flat_map(|i| security::check_container(i, i.get("Image").and_then(Value::as_str).and_then(|id| ages.get(id).copied()), days)).collect();
                findings.sort_by(|a, b| (security::severity_rank(&a.severity), &a.container, &a.check).cmp(&(security::severity_rank(&b.severity), &b.container, &b.check)));
                let sc = if x.host == "local" { security::scanners() } else { vec![] };
                Ok(json!({"findings": findings, "scanner": {"available": sc, "hint": security::scanner_hint(&sc)}}))
            }
            "cve_scan" => {
                #[derive(Deserialize)]
                struct A {
                    image: String,
                    scanner: Option<String>,
                }
                let x: A = arg(a)?;
                let sc = security::scanners();
                let s = sc.iter().find(|s| x.scanner.as_deref().is_none_or(|n| n == s.name)).ok_or_else(|| SquirrelError::Other(security::scanner_hint(&sc)))?;
                let argv = security::scan_argv(&s.name, &x.image).ok_or_else(|| SquirrelError::invalid("bad image reference"))?;
                let out = tokio::process::Command::new(&s.path).args(&argv).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
                let out = tokio::time::timeout(Duration::from_secs(900), out).await.map_err(|_| SquirrelError::Timeout("CVE scan".into()))??;
                let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| SquirrelError::Other(format!("{} failed: {}", s.name, String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""))))?;
                Ok(json!({"scanner": s.name, "image": x.image, "counts": security::summarize_scan(&s.name, &v)}))
            }
            _ => Err(SquirrelError::Other(NOT_MINE.into())),
        }
    }


    async fn stats_round(self: &Arc<Self>, host: &str) -> Result<Vec<StatsSample>> {
        let e = self.engine(host).await?;
        let raw = containers::list_raw(&e, false).await?;
        let items: Vec<(String, String)> = raw.iter().map(|c| (model::s(c, "/Id"), model::first_name(c.get("Names")))).collect();
        let e2 = e.clone();
        let samples: Vec<StatsSample> = containers::bounded(items, move |(id, name): (String, String)| {
            let e = e2.clone();
            async move { containers::stats_one(&e, &id, &name).await.ok() }
        })
        .await
        .into_iter()
        .flatten()
        .collect();
        let mut m = self.stats.lock().unwrap();
        for s in &samples {
            m.entry((host.to_string(), s.id.clone())).or_default().push(s.clone());
        }
        Ok(samples)
    }

    fn run_cli_stream(self: &Arc<Self>, cli: Cli, argv: Vec<String>, host: String, action: String, target: String, timeout: Duration) -> u64 {
        let me = self.clone();
        self.spawn_stream(move |sid| {
            Box::pin(async move {
                let m2 = me.clone();
                let r = cli.run(&argv, timeout, move |err, line| m2.emit(EV_PROGRESS, json!({"stream": sid, "line": line, "stderr": err}))).await;
                let r = r.and_then(|x| if x.ok { Ok(json!({"code": x.code})) } else { Err(SquirrelError::Other(format!("exit code {:?}: {}", x.code, x.stderr_tail.lines().last().unwrap_or("")))) });
                me.record(&host, &action, &target, &r);
                me.progress_done(sid, r);
            })
        })
    }

    async fn stack_action(self: &Arc<Self>, a: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct A {
            host: String,
            project: String,
            action: String,
            #[serde(default)]
            remove_volumes: bool,
            config_file: Option<String>,
            working_dir: Option<String>,
            confirm: Option<String>,
        }
        let x: A = arg(a)?;
        validate::project_name(&x.project)?;
        let act = format!("stack.{}", x.action);
        let verb = compose::verb_for(&x.action, x.remove_volumes)?;
        self.guard(&x.host, &act, &x.project)?;
        if x.action == "down" {
            self.confirmed(x.confirm.as_deref(), &x.host, "stack.down", &x.project)?;
        }
        let e = self.engine(&x.host).await?;
        let rows = containers::list_rows(&e, true).await?;
        let st = compose::stacks(&rows).into_iter().find(|s| s.project == x.project);
        let (files, wd) = match (&x.config_file, st) {
            (Some(f), _) => (vec![f.clone()], x.working_dir.clone()),
            (None, Some(s)) => (s.config_files, s.working_dir),
            (None, None) => return Err(SquirrelError::invalid(format!("no stack named {} on {}", x.project, x.host))),
        };
        let argv = compose::compose_argv(&x.project, &files, wd.as_deref(), &verb)?;
        let cli = self.cli(&x.host).await?;
        if cli.is_local() {
            if let Some(f) = files.iter().find(|f| !Path::new(f).is_file()) {
                return Err(SquirrelError::invalid(format!("compose file {f} is not on this computer")));
            }
        }
        Ok(json!({"stream": self.run_cli_stream(cli, argv, x.host, act, x.project, Duration::from_secs(1800))}))
    }
}

/// A compact view of an engine event for the UI.
pub fn event_view(ev: &Value) -> Value {
    let attrs = ev.pointer("/Actor/Attributes").cloned().unwrap_or(Value::Null);
    let keep: serde_json::Map<String, Value> = attrs.as_object().map(|m| m.iter().filter(|(k, _)| matches!(k.as_str(), "name" | "image" | "exitCode" | "signal" | "container" | "type" | "driver" | "com.docker.compose.project" | "com.docker.compose.service")).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    json!({
        "time": ev.get("time").and_then(Value::as_i64),
        "type": ev.get("Type").and_then(Value::as_str).unwrap_or(""),
        "action": ev.get("Action").and_then(Value::as_str).unwrap_or(""),
        "id": ev.pointer("/Actor/ID").and_then(Value::as_str).unwrap_or(""),
        "name": attrs.get("name").and_then(Value::as_str).unwrap_or(""),
        "attributes": keep,
    })
}
