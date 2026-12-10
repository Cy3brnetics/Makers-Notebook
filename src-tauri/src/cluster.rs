//! AI cluster Tauri state, SSH session & port-forwarding tunnel manager,
//! 15 s health/keepalive loop, lease teardown, AI provider registration,
//! and `cluster_*` commands (ADR 0025 §§ 1–9).

use super::{err, AppState, CmdResult};
use mn_cluster::{
    allocate_peer_ip, append_audit, build_probe_script, expand_install_dir, generate_keypair,
    now_ms, plan_install_for_node, plan_start_agent, plan_stop, plan_uninstall, plan_wg_down,
    plan_wg_up, render_hub_config, render_peer_config, validate_hub_endpoint, AgentClient,
    AgentNodeInfo, AgentPullProgress, AgentPullState, AgentRpcStatus, AgentServerStatus,
    AuditEntry, Lease, Node, NodeProbe, NodeStore, Plan, ProbeRawOutputs, Transport, WgKeyPair,
    WgPeerSpec, DEFAULT_AGENT_PORT, DEFAULT_INSTALL_DIR, DEFAULT_WG_PORT,
};
use mn_engine::DEFAULT_RPC_PORT;
use mn_keyvault::{load_private_key_file, KeyKind, PrivateKey};
use mn_remote::{Auth, Client, Conflict, Forward, HostProfile, RemoteError, TransferEvent, TransferJob};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

#[path = "cluster_fleet.rs"]
pub mod fleet_glue;
pub use fleet_glue::{fleet_complete, fleet_route};

/// Health poll interval when the tunnel is up (15 s, ADR 0025 §4).
const HEALTH_INTERVAL: Duration = Duration::from_secs(15);
/// Minimum reconnect backoff (1 s, ADR 0025 §4).
const BACKOFF_MIN_SECS: u64 = 1;
/// Maximum reconnect backoff (60 s, ADR 0025 §4).
const BACKOFF_MAX_SECS: u64 = 60;

/// Active GGUF upload progress during `cluster_sync_model` (`mode = "copy"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyProgress {
    pub model: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// Live runtime status tracked in memory for each cluster node.
#[derive(Debug, Clone, Default, Serialize)]
pub struct NodeRuntimeStatus {
    pub online: bool,
    pub latency_ms: Option<u64>,
    pub local_port: Option<u16>,
    pub rpc_local_port: Option<u16>,
    pub info: Option<AgentNodeInfo>,
    pub pull_progress: Option<AgentPullProgress>,
    pub copy_progress: Option<CopyProgress>,
    pub last_error: Option<String>,
    pub unknown_host_fingerprint: Option<String>,
    pub needs_key_passphrase: bool,
}

/// Enriched node view returned by `cluster_nodes` and emitted on `cluster:status`.
#[derive(Debug, Clone, Serialize)]
pub struct ClusterNodeView {
    #[serde(flatten)]
    pub node: Node,
    pub host: Option<HostProfile>,
    pub online: bool,
    pub latency_ms: Option<u64>,
    pub local_port: Option<u16>,
    pub rpc_local_port: Option<u16>,
    pub info: Option<AgentNodeInfo>,
    pub pull_progress: Option<AgentPullProgress>,
    pub copy_progress: Option<CopyProgress>,
    pub last_error: Option<String>,
    pub unknown_host_fingerprint: Option<String>,
    pub needs_key_passphrase: bool,
    pub install_plan: Option<Plan>,
    pub vpn_up_plan: Option<Plan>,
    pub vpn_down_plan: Plan,
    pub stop_plan: Plan,
    pub uninstall_plan: Plan,
}

struct NodeSession {
    client: Option<Arc<Client>>,
    forward: Option<Forward>,
    rpc_forward: Option<Forward>,
    health_cancel: Option<Arc<AtomicBool>>,
}

/// Tauri state managing cluster nodes, SSH sessions, local port forwards, and health loops.
pub struct ClusterState {
    store: NodeStore,
    sessions: Arc<tokio::sync::Mutex<HashMap<String, NodeSession>>>,
    runtime: Arc<Mutex<HashMap<String, NodeRuntimeStatus>>>,
    /// Decrypted private keys for nodes configured with "Use my SSH key file" (memory-only).
    mem_keys: Arc<Mutex<HashMap<String, PrivateKey>>>,
    /// Fleet scheduler, spawned gate workers and spawn-key sessions.
    fleet: fleet_glue::FleetRt,
}

impl ClusterState {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            store: NodeStore::in_data_dir(data_dir),
            sessions: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            runtime: Arc::new(Mutex::new(HashMap::new())),
            mem_keys: Arc::new(Mutex::new(HashMap::new())),
            fleet: fleet_glue::FleetRt::new(data_dir),
        }
    }

    pub fn cluster_dir(&self) -> PathBuf {
        self.store.cluster_dir()
    }

    /// Return `(node_id, v1_base_url, running_model_id)` for every online node
    /// currently running a model, so [`super::ai::AiManager`] can register them
    /// when a project opens.
    pub fn active_models(&self) -> Vec<(String, String, String)> {
        let nodes = self.store.load().unwrap_or_default();
        let rt_map = self.runtime.lock().unwrap();
        let mut out = Vec::new();
        for node in nodes {
            let Some(rt) = rt_map.get(&node.id) else {
                continue;
            };
            if !rt.online {
                continue;
            }
            let Some(info) = &rt.info else {
                continue;
            };
            let AgentServerStatus::Running { ref model, .. } = info.server else {
                continue;
            };
            let Some(base_url) = agent_base_url(&node, rt.local_port) else {
                continue;
            };
            out.push((
                node.id.clone(),
                format!("{base_url}/v1"),
                model.clone(),
            ));
        }
        out
    }

    fn log_audit(&self, node_id: &str, action: &str, commands: Vec<String>, outcome: &str) {
        let entry = AuditEntry {
            ts_ms: now_ms(),
            node_id: node_id.to_string(),
            action: action.to_string(),
            commands,
            outcome: outcome.to_string(),
        };
        let _ = append_audit(&self.cluster_dir(), &entry);
    }

    fn build_views(&self, rs: &super::remote::RemoteState) -> CmdResult<Vec<ClusterNodeView>> {
        let nodes = self.store.load().map_err(err)?;
        let hosts = rs.hosts();
        let rt_map = self.runtime.lock().unwrap();
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            let host = hosts.iter().find(|h| h.id == node.host_profile_id).cloned();
            let rt = rt_map.get(&node.id).cloned().unwrap_or_default();
            out.push(make_node_view(node, host, rt));
        }
        Ok(out)
    }

    fn build_one_view(&self, node_id: &str, rs: &super::remote::RemoteState) -> CmdResult<ClusterNodeView> {
        let node = self
            .store
            .get(node_id)
            .map_err(err)?
            .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
        let host = rs.hosts().into_iter().find(|h| h.id == node.host_profile_id);
        let rt = self
            .runtime
            .lock()
            .unwrap()
            .get(node_id)
            .cloned()
            .unwrap_or_default();
        Ok(make_node_view(node, host, rt))
    }

    fn emit_status(&self, app: &AppHandle) {
        if let Some(rs) = app.try_state::<super::remote::RemoteState>() {
            if let Ok(views) = self.build_views(&rs) {
                let _ = app.emit("cluster:status", views);
            }
        }
    }

    /// Tear down all nodes whose lease ends on application exit or has expired (ADR 0025 §7).
    pub fn on_app_exit(&self, app: &AppHandle) {
        let nodes = self.store.load().unwrap_or_default();
        let now = now_ms();
        for node in nodes {
            if !node.lease.should_teardown_on_exit() && !node.lease.is_expired(now) {
                continue;
            }
            let local_port = self
                .runtime
                .lock()
                .unwrap()
                .get(&node.id)
                .and_then(|r| r.local_port);
            if let Some(client) = self.agent_client_for(&node, local_port) {
                let _ = client.stop();
                let _ = client.rpc_stop();
            }
            // Stop the agent itself too (ADR 0025 §7). The process is exiting, so
            // this runs synchronously, at most 8 s per node.
            let mut stopped_agent = false;
            if let Some(rs) = app.try_state::<super::remote::RemoteState>() {
                let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
                let dir = expand_install_dir(&node.install_dir, node.probe.as_ref().and_then(|p| p.home_dir.as_deref()));
                let cmds = plan_stop(&dir, systemd_user).commands;
                stopped_agent = tauri::async_runtime::block_on(async {
                    tokio::time::timeout(Duration::from_secs(8), async {
                        match ensure_ssh_client(&node, None, None, self, &rs).await {
                            Ok(ssh) => {
                                for c in &cmds {
                                    let _ = ssh.exec(c).await;
                                }
                                true
                            }
                            Err(_) => false,
                        }
                    })
                    .await
                    .unwrap_or(false)
                });
            }
            unregister_ai_provider(app, &node.id);
            self.log_audit(&node.id, "teardown_on_exit", Vec::new(), if stopped_agent { "ok" } else { "model stopped; agent stop over SSH failed or timed out" });
        }
        // Cancel all background health loops.
        if let Ok(mut map) = self.sessions.try_lock() {
            for (_, mut sess) in map.drain() {
                if let Some(cancel) = sess.health_cancel.take() {
                    cancel.store(true, Ordering::SeqCst);
                }
                if let Some(fwd) = sess.forward.take() {
                    fwd.stop();
                }
                if let Some(rfwd) = sess.rpc_forward.take() {
                    rfwd.stop();
                }
            }
        }
    }

    fn read_local_token(&self, node_id: &str) -> Result<String, String> {
        let path = self.store.token_path(node_id);
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("token file {}: {e}", path.display()))?;
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return Err(format!("token file {} is empty", path.display()));
        }
        Ok(trimmed)
    }

    fn write_local_token(&self, node_id: &str, token: &str) -> Result<PathBuf, String> {
        let dir = self.cluster_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = self.store.token_path(node_id);
        let _ = fs::remove_file(&path);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(token.trim().as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    fn agent_client_for(&self, node: &Node, local_port: Option<u16>) -> Option<AgentClient> {
        let base_url = agent_base_url(node, local_port)?;
        let token = self.read_local_token(&node.id).ok()?;
        AgentClient::new(base_url, token).ok()
    }
}


/// Tear down leases when the main window is destroyed.
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if !matches!(event, tauri::WindowEvent::Destroyed) || window.label() != "main" {
        return;
    }
    if let Some(cs) = window.try_state::<ClusterState>() {
        cs.on_app_exit(window.app_handle());
    }
}

fn agent_base_url(node: &Node, local_port: Option<u16>) -> Option<String> {
    match node.transport {
        Transport::Wireguard => {
            let ip = node.wg_ip.as_deref()?.trim();
            if ip.is_empty() {
                None
            } else {
                Some(format!("http://{ip}:{}", node.agent_port))
            }
        }
        Transport::Ssh => {
            let port = local_port?;
            Some(format!("http://127.0.0.1:{port}"))
        }
    }
}

fn make_node_view(
    node: Node,
    host: Option<HostProfile>,
    rt: NodeRuntimeStatus,
) -> ClusterNodeView {
    let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
    let expanded_dir = expand_install_dir(
        &node.install_dir,
        node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
    );
    let install_plan = node
        .probe
        .as_ref()
        .and_then(|p| plan_install_for_node(&node, p).ok());
    let vpn_up_plan = node
        .probe
        .as_ref()
        .and_then(|p| plan_wg_up(&node.install_dir, p).ok());
    let vpn_down_plan = plan_wg_down();
    let stop_plan = plan_stop(&expanded_dir, systemd_user);
    let uninstall_plan = plan_uninstall(
        &expanded_dir,
        systemd_user,
        node.transport == Transport::Wireguard,
    );

    ClusterNodeView {
        node,
        host,
        online: rt.online,
        latency_ms: rt.latency_ms,
        local_port: rt.local_port,
        rpc_local_port: rt.rpc_local_port,
        info: rt.info,
        pull_progress: rt.pull_progress,
        copy_progress: rt.copy_progress,
        last_error: rt.last_error,
        unknown_host_fingerprint: rt.unknown_host_fingerprint,
        needs_key_passphrase: rt.needs_key_passphrase,
        install_plan,
        vpn_up_plan,
        vpn_down_plan,
        stop_plan,
        uninstall_plan,
    }
}

fn register_ai_provider(app: &AppHandle, node_id: &str, base_url_v1: &str, model: &str) {
    if let (Some(st), Some(ai)) = (
        app.try_state::<AppState>(),
        app.try_state::<super::ai::AiManager>(),
    ) {
        let _ = ai.ensure_cluster_node(&st, node_id, base_url_v1, model);
    }
}

fn unregister_ai_provider(app: &AppHandle, node_id: &str) {
    if let (Some(st), Some(ai)) = (
        app.try_state::<AppState>(),
        app.try_state::<super::ai::AiManager>(),
    ) {
        let _ = ai.remove_cluster_node(&st, node_id);
    }
}

/// Expand a leading `~` or `~/` using the local `$HOME` environment variable.
pub fn expand_local_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if trimmed == "~" {
            return home;
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Parse `~/.ssh/config` for a matching `Host` block to fill in default
/// `HostName`, `User`, `Port`, or `IdentityFile` when present.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigEntry {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

pub fn lookup_ssh_config_entry(text: &str, target_host: &str) -> SshConfigEntry {
    let target = target_host.trim();
    let mut out = SshConfigEntry::default();
    if target.is_empty() {
        return out;
    }
    let mut active = false;
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(kw) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        if kw.eq_ignore_ascii_case("Host") {
            active = rest.iter().any(|&pat| pat == target || pat == "*");
            continue;
        }
        if !active {
            continue;
        }
        let Some(&val) = rest.first() else {
            continue;
        };
        if kw.eq_ignore_ascii_case("HostName") && out.host_name.is_none() {
            out.host_name = Some(val.to_string());
        } else if kw.eq_ignore_ascii_case("User") && out.user.is_none() {
            out.user = Some(val.to_string());
        } else if kw.eq_ignore_ascii_case("Port") && out.port.is_none() {
            out.port = val.parse::<u16>().ok();
        } else if kw.eq_ignore_ascii_case("IdentityFile") && out.identity_file.is_none() {
            out.identity_file = Some(val.trim_matches('"').to_string());
        }
    }
    out
}

/// Locate this machine's `mn-engine` binary next to the running executable
/// (or in `target/debug/mn-engine` / `target/release/mn-engine` during dev builds).
pub fn locate_local_mn_engine_binary() -> Result<PathBuf, String> {
    let bin_name = if cfg!(windows) {
        "mn-engine.exe"
    } else {
        "mn-engine"
    };
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(bin_name));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join(bin_name));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("target").join("debug").join(bin_name));
        candidates.push(cwd.join("target").join("release").join(bin_name));
        if let Some(parent) = cwd.parent() {
            candidates.push(parent.join("target").join("debug").join(bin_name));
            candidates.push(parent.join("target").join("release").join(bin_name));
        }
    }
    for cand in candidates {
        if cand.is_file() {
            return Ok(cand);
        }
    }
    Err(
        "local `mn-engine` binary was not found next to the running executable (target/debug/mn-engine); run `cargo build -p mn-engine` first"
            .to_string(),
    )
}

fn resolve_node_key(
    node: &Node,
    key_passphrase: Option<&str>,
    cs: &ClusterState,
    rs: &super::remote::RemoteState,
) -> CmdResult<PrivateKey> {
    if let Some(path_str) = node.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
        if key_passphrase.is_none() {
            if let Some(cached) = cs.mem_keys.lock().unwrap().get(&node.id).cloned() {
                return Ok(cached);
            }
        }
        let path = expand_local_tilde(path_str);
        match load_private_key_file(&path, key_passphrase) {
            Ok((key, _pub_line)) => {
                cs.mem_keys
                    .lock()
                    .unwrap()
                    .insert(node.id.clone(), key.clone());
                if let Some(rt) = cs.runtime.lock().unwrap().get_mut(&node.id) {
                    rt.needs_key_passphrase = false;
                }
                return Ok(key);
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("passphrase") {
                    cs.runtime
                        .lock()
                        .unwrap()
                        .entry(node.id.clone())
                        .or_default()
                        .needs_key_passphrase = true;
                }
                return Err(msg);
            }
        }
    }

    rs.with_vault(|v| {
        let k = v
            .key_for(&format!("host:{}", node.host_profile_id))?
            .ok_or_else(|| {
                mn_keyvault::VaultError::NoKey(
                    "no SSH key is associated with this host in the vault".into(),
                )
            })?;
        v.private_key(&k.id)
    })
}

async fn ensure_ssh_client(
    node: &Node,
    key_passphrase: Option<&str>,
    accept_fingerprint: Option<&str>,
    cs: &ClusterState,
    rs: &super::remote::RemoteState,
) -> CmdResult<Arc<Client>> {
    {
        let mut sessions = cs.sessions.lock().await;
        if let Some(sess) = sessions.get_mut(&node.id) {
            if let Some(c) = &sess.client {
                if !c.is_closed() {
                    return Ok(c.clone());
                }
            }
            sess.client = None;
            if let Some(f) = sess.forward.take() {
                f.stop();
            }
        }
    }

    let profile = rs
        .hosts()
        .into_iter()
        .find(|h| h.id == node.host_profile_id)
        .ok_or_else(|| format!("unknown host profile '{}'", node.host_profile_id))?;
    let key = resolve_node_key(node, key_passphrase, cs, rs)?;
    let known = rs.known();
    match Client::connect(&profile, Auth::Key(Box::new(key)), &known, accept_fingerprint).await {
        Ok(client) => {
            let arc = Arc::new(client);
            cs.sessions
                .lock()
                .await
                .entry(node.id.clone())
                .or_insert_with(|| NodeSession {
                    client: None,
                    forward: None,
                    rpc_forward: None,
                    health_cancel: None,
                })
                .client = Some(arc.clone());
            if let Some(rt) = cs.runtime.lock().unwrap().get_mut(&node.id) {
                rt.unknown_host_fingerprint = None;
                rt.last_error = None;
            }
            Ok(arc)
        }
        Err(RemoteError::UnknownHost { fingerprint, host }) => {
            cs.runtime
                .lock()
                .unwrap()
                .entry(node.id.clone())
                .or_default()
                .unknown_host_fingerprint = Some(fingerprint.clone());
            Err(format!(
                "First connection to {host}: host key fingerprint is {fingerprint}. Confirm the fingerprint to trust this host."
            ))
        }
        Err(e) => Err(e.to_string()),
    }
}

async fn ensure_forward_tunnel(
    node: &Node,
    client: &Arc<Client>,
    cs: &ClusterState,
) -> CmdResult<u16> {
    let mut sessions = cs.sessions.lock().await;
    let sess = sessions.entry(node.id.clone()).or_insert_with(|| NodeSession {
        client: Some(client.clone()),
        forward: None,
        rpc_forward: None,
        health_cancel: None,
    });
    if let Some(fwd) = &sess.forward {
        return Ok(fwd.local_port);
    }
    let fwd = client
        .forward_local(0, "127.0.0.1", node.agent_port)
        .await
        .map_err(err)?;
    let port = fwd.local_port;
    sess.forward = Some(fwd);
    cs.runtime
        .lock()
        .unwrap()
        .entry(node.id.clone())
        .or_default()
        .local_port = Some(port);
    Ok(port)
}

async fn poll_node_once(
    node: &Node,
    cs: &ClusterState,
    rs: &super::remote::RemoteState,
    app: &AppHandle,
) -> Result<AgentNodeInfo, String> {
    let local_port = if node.transport == Transport::Ssh {
        let client = ensure_ssh_client(node, None, None, cs, rs).await?;
        Some(ensure_forward_tunnel(node, &client, cs).await?)
    } else {
        None
    };

    let base_url = agent_base_url(node, local_port)
        .ok_or_else(|| "no tunnel or WireGuard address configured for node".to_string())?;
    let token = cs.read_local_token(&node.id)?;
    let agent_client = AgentClient::new(base_url.clone(), token)
        .map_err(|e| e.to_string())?
        .with_timeout(Duration::from_secs(10));

    let started = Instant::now();
    let info = tauri::async_runtime::spawn_blocking(move || agent_client.get_node())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let latency = started.elapsed().as_millis() as u64;

    {
        let mut rt_map = cs.runtime.lock().unwrap();
        let rt = rt_map.entry(node.id.clone()).or_default();
        rt.online = true;
        rt.latency_ms = Some(latency);
        rt.local_port = local_port;
        rt.info = Some(info.clone());
        rt.last_error = None;
    }

    if let AgentServerStatus::Running { ref model, .. } = info.server {
        register_ai_provider(app, &node.id, &format!("{base_url}/v1"), model);
    } else {
        unregister_ai_provider(app, &node.id);
    }
    fleet_glue::ingest_poll(cs, node, Ok((&info, latency)));
    super::assistant::observe_host(app, &node.name, true, &format!("{latency} ms"));

    Ok(info)
}

async fn teardown_expired_node(node: &Node, app: &AppHandle) {
    let Some(cs) = app.try_state::<ClusterState>() else {
        return;
    };
    let Some(rs) = app.try_state::<super::remote::RemoteState>() else {
        return;
    };
    let local_port = cs
        .runtime
        .lock()
        .unwrap()
        .get(&node.id)
        .and_then(|r| r.local_port);
    if let Some(agent_client) = cs.agent_client_for(node, local_port) {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = agent_client.stop();
            let _ = agent_client.rpc_stop();
        })
        .await;
    }
    unregister_ai_provider(app, &node.id);

    let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
    let expanded_dir = expand_install_dir(
        &node.install_dir,
        node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
    );
    let stop_cmds = plan_stop(&expanded_dir, systemd_user).commands;
    if let Ok(ssh) = ensure_ssh_client(node, None, None, &cs, &rs).await {
        for cmd in &stop_cmds {
            let _ = ssh.exec(cmd).await;
        }
        if node.transport == Transport::Wireguard {
            for cmd in plan_wg_down().commands {
                let _ = ssh.exec(&cmd).await;
            }
        }
    }

    {
        let mut sessions = cs.sessions.lock().await;
        if let Some(mut sess) = sessions.remove(&node.id) {
            if let Some(cancel) = sess.health_cancel.take() {
                cancel.store(true, Ordering::SeqCst);
            }
            if let Some(fwd) = sess.forward.take() {
                fwd.stop();
            }
            if let Some(rfwd) = sess.rpc_forward.take() {
                rfwd.stop();
            }
            if let Some(c) = sess.client.take() {
                c.disconnect().await;
            }
        }
    }

    {
        let mut rt_map = cs.runtime.lock().unwrap();
        if let Some(rt) = rt_map.get_mut(&node.id) {
            rt.online = false;
            rt.latency_ms = None;
            rt.local_port = None;
            rt.rpc_local_port = None;
            rt.last_error = Some("lease expired: node stopped".into());
        }
    }
    cs.log_audit(&node.id, "lease_expired", stop_cmds, "ok");
    cs.emit_status(app);
}

async fn ensure_health_loop(node_id: String, app: AppHandle) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let Some(cs) = app.try_state::<ClusterState>() else {
            return;
        };
        let mut sessions = cs.sessions.lock().await;
        let sess = sessions
            .entry(node_id.clone())
            .or_insert_with(|| NodeSession {
                client: None,
                forward: None,
                rpc_forward: None,
                health_cancel: None,
            });
        if let Some(prev) = &sess.health_cancel {
            if !prev.load(Ordering::SeqCst) {
                return;
            }
        }
        sess.health_cancel = Some(cancel.clone());
    }

    tauri::async_runtime::spawn(async move {
        let mut backoff_secs = BACKOFF_MIN_SECS;
        loop {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let Some(cs) = app.try_state::<ClusterState>() else {
                break;
            };
            let Some(rs) = app.try_state::<super::remote::RemoteState>() else {
                break;
            };
            let Ok(Some(node)) = cs.store.get(&node_id) else {
                break;
            };
            if !node.installed {
                break;
            }
            if node.lease.is_expired(now_ms()) {
                teardown_expired_node(&node, &app).await;
                break;
            }

            let wait_dur = match poll_node_once(&node, &cs, &rs, &app).await {
                Ok(_) => {
                    backoff_secs = BACKOFF_MIN_SECS;
                    cs.emit_status(&app);
                    HEALTH_INTERVAL
                }
                Err(e) => {
                    {
                        let mut sessions = cs.sessions.lock().await;
                        if let Some(sess) = sessions.get_mut(&node_id) {
                            sess.client = None;
                            if let Some(f) = sess.forward.take() {
                                f.stop();
                            }
                        }
                    }
                    {
                        let mut rt_map = cs.runtime.lock().unwrap();
                        let rt = rt_map.entry(node_id.clone()).or_default();
                        rt.online = false;
                        rt.latency_ms = None;
                        rt.local_port = None;
                        rt.last_error = Some(e);
                    }
                    unregister_ai_provider(&app, &node_id);
                    fleet_glue::ingest_poll(&cs, &node, Err(()));
                    super::assistant::observe_host(&app, &node.name, false, "offline");
                    cs.emit_status(&app);
                    let d = Duration::from_secs(backoff_secs);
                    backoff_secs = (backoff_secs * 2).min(BACKOFF_MAX_SECS);
                    d
                }
            };
            tokio::time::sleep(wait_dur).await;
        }
    });
}

fn load_or_create_hub_wg_keypair(cluster_dir: &Path) -> CmdResult<WgKeyPair> {
    let wg_dir = cluster_dir.join("wg");
    fs::create_dir_all(&wg_dir).map_err(err)?;
    let path = wg_dir.join("hub_key.json");
    if path.is_file() {
        let bytes = fs::read(&path).map_err(err)?;
        if let Ok(kp) = serde_json::from_slice::<WgKeyPair>(&bytes) {
            return Ok(kp);
        }
    }
    let kp = generate_keypair();
    let json = serde_json::to_vec_pretty(&kp).map_err(err)?;
    let _ = fs::remove_file(&path);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path).map_err(err)?;
    f.write_all(&json).map_err(err)?;
    Ok(kp)
}

// ------------------------------------------------------------------ commands

#[tauri::command]
pub async fn cluster_nodes(
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<Vec<ClusterNodeView>> {
    let views = cs.build_views(&rs)?;
    for v in &views {
        if v.node.installed {
            ensure_health_loop(v.node.id.clone(), app.clone()).await;
        }
    }
    Ok(views)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClusterAddInput {
    pub name: Option<String>,
    pub host_profile_id: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub key_id: Option<String>,
    pub key_path: Option<String>,
    pub key_passphrase: Option<String>,
    pub password: Option<String>,
    pub accept_fingerprint: Option<String>,
    pub agent_port: Option<u16>,
    pub install_dir: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn cluster_add(
    input: Option<ClusterAddInput>,
    name: Option<String>,
    host_profile_id: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_id: Option<String>,
    key_path: Option<String>,
    key_passphrase: Option<String>,
    password: Option<String>,
    accept_fingerprint: Option<String>,
    agent_port: Option<u16>,
    install_dir: Option<String>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let inp = input.unwrap_or(ClusterAddInput {
        name,
        host_profile_id,
        host,
        port,
        user,
        key_id,
        key_path,
        key_passphrase,
        password,
        accept_fingerprint,
        agent_port,
        install_dir,
    });

    // 1. Resolve existing host profile or create a new one (merging ~/.ssh/config defaults if present).
    let profile = if let Some(hid) = inp.host_profile_id.as_deref().filter(|s| !s.trim().is_empty()) {
        rs.hosts()
            .into_iter()
            .find(|h| h.id == hid)
            .ok_or_else(|| format!("unknown Remote Lab host profile '{hid}'"))?
    } else {
        let raw_host = inp
            .host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("host is required")?;
        let ssh_cfg = fs::read_to_string(expand_local_tilde("~/.ssh/config"))
            .ok()
            .map(|t| lookup_ssh_config_entry(&t, raw_host))
            .unwrap_or_default();
        let resolved_host = ssh_cfg.host_name.unwrap_or_else(|| raw_host.to_string());
        let resolved_user = inp
            .user
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(ssh_cfg.user)
            .or_else(|| std::env::var("USER").ok())
            .unwrap_or_else(|| "root".to_string());
        let resolved_port = inp.port.or(ssh_cfg.port).unwrap_or(22);
        let profile_name = inp
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{resolved_user}@{raw_host}"));
        rs.save_host_profile(HostProfile {
            id: String::new(),
            name: profile_name,
            host: resolved_host,
            port: resolved_port,
            user: resolved_user,
        })?
    };

    let node_id = format!("n{:x}", now_ms());
    let node_name = inp
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| profile.name.clone());

    let mut node = Node::new(&node_id, node_name, &profile.id);
    if let Some(p) = inp.agent_port.filter(|&p| p > 0) {
        node.agent_port = p;
    } else {
        node.agent_port = DEFAULT_AGENT_PORT;
    }
    if let Some(dir) = inp.install_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        node.install_dir = dir.to_string();
    } else {
        node.install_dir = DEFAULT_INSTALL_DIR.to_string();
    }

    // 2. Authentication setup: key file, vault key, or one-time password for copy_id.
    let chosen_key_path = inp
        .key_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut key_public_line: Option<String> = None;
    if let Some(ref kp_str) = chosen_key_path {
        let expanded = expand_local_tilde(kp_str);
        let (priv_key, pub_line) =
            load_private_key_file(&expanded, inp.key_passphrase.as_deref()).map_err(err)?;
        cs.mem_keys
            .lock()
            .unwrap()
            .insert(node.id.clone(), priv_key);
        node.key_path = Some(kp_str.clone());
        key_public_line = Some(pub_line);
    } else if let Some(kid) = inp.key_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let pub_line = rs.with_vault(|v| {
            v.associate(&format!("host:{}", profile.id), kid)?;
            let info = v
                .keys()?
                .into_iter()
                .find(|k| k.id == *kid)
                .ok_or_else(|| mn_keyvault::VaultError::NoKey((*kid).to_string()))?;
            Ok(info.public)
        })?;
        key_public_line = Some(pub_line);
    }

    // If a one-time password was given, connect with it once and install the SSH public key via SFTP copy_id.
    if let Some(pw) = inp.password.filter(|p| !p.is_empty()) {
        let pub_to_install = match key_public_line {
            Some(line) => line,
            None => {
                // Generate a dedicated Ed25519 key in the vault if no key was specified.
                let host_id = profile.id.clone();
                let key_label = format!("cluster-{}", profile.host);
                rs.with_vault(|v| {
                    if let Some(existing) = v.key_for(&format!("host:{host_id}"))? {
                        return Ok(existing.public);
                    }
                    let generated = v.generate(KeyKind::Ed25519, &key_label)?;
                    v.associate(&format!("host:{host_id}"), &generated.id)?;
                    Ok(generated.public)
                })?
            }
        };

        let known = rs.known();
        match Client::connect(
            &profile,
            Auth::Password(pw),
            &known,
            inp.accept_fingerprint.as_deref(),
        )
        .await
        {
            Ok(client) => {
                let sftp = client.sftp().await.map_err(err)?;
                sftp.copy_id(&pub_to_install, None).await.map_err(err)?;
                let arc = Arc::new(client);
                cs.sessions.lock().await.insert(
                    node.id.clone(),
                    NodeSession {
                        client: Some(arc),
                        forward: None,
                        rpc_forward: None,
                        health_cancel: None,
                    },
                );
            }
            Err(RemoteError::UnknownHost { fingerprint, host }) => {
                cs.store.upsert(node.clone()).map_err(err)?;
                cs.runtime
                    .lock()
                    .unwrap()
                    .entry(node.id.clone())
                    .or_default()
                    .unknown_host_fingerprint = Some(fingerprint.clone());
                cs.emit_status(&app);
                return Err(format!(
                    "First connection to {host}: host key fingerprint is {fingerprint}. Trust the fingerprint and retry."
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    }

    cs.store.upsert(node.clone()).map_err(err)?;
    cs.log_audit(
        &node.id,
        "add",
        vec![format!("add node {} ({}@{}:{})", node.name, profile.user, profile.host, profile.port)],
        "ok",
    );

    // Run initial probe right away if possible; if the host key is unknown, record its fingerprint for the UI.
    let _ = run_probe_inner(
        &node.id,
        inp.key_passphrase.as_deref(),
        inp.accept_fingerprint.as_deref(),
        &cs,
        &rs,
    )
    .await;

    cs.emit_status(&app);
    cs.build_one_view(&node.id, &rs)
}

async fn run_probe_inner(
    node_id: &str,
    key_passphrase: Option<&str>,
    accept_fingerprint: Option<&str>,
    cs: &ClusterState,
    rs: &super::remote::RemoteState,
) -> CmdResult<NodeProbe> {
    let mut node = cs
        .store
        .get(node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let client = ensure_ssh_client(&node, key_passphrase, accept_fingerprint, cs, rs).await?;
    let script = build_probe_script();
    let out = client.exec(&script).await.map_err(err)?;
    let raw = ProbeRawOutputs::from_combined_output(&out.stdout);
    let probe = NodeProbe::from_outputs(&raw);
    node.probe = Some(probe.clone());
    cs.store.upsert(node).map_err(err)?;
    cs.log_audit(
        node_id,
        "probe",
        mn_cluster::PROBE_COMMANDS
            .iter()
            .map(|(_, c)| (*c).to_string())
            .collect(),
        if probe.supported {
            "supported"
        } else {
            "unsupported"
        },
    );
    Ok(probe)
}

#[tauri::command]
pub async fn cluster_probe(
    node_id: String,
    key_passphrase: Option<String>,
    accept_fingerprint: Option<String>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let res = run_probe_inner(
        &node_id,
        key_passphrase.as_deref(),
        accept_fingerprint.as_deref(),
        &cs,
        &rs,
    )
    .await;
    if let Err(ref e) = res {
        cs.runtime
            .lock()
            .unwrap()
            .entry(node_id.clone())
            .or_default()
            .last_error = Some(e.clone());
        cs.emit_status(&app);
        return Err(e.clone());
    }
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub fn cluster_plan(
    node_id: String,
    action: Option<String>,
    cs: State<'_, ClusterState>,
) -> CmdResult<Plan> {
    let node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let act = action.as_deref().unwrap_or("install").trim();
    let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
    let expanded_dir = expand_install_dir(
        &node.install_dir,
        node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
    );
    match act {
        "install" => {
            let probe = node
                .probe
                .as_ref()
                .ok_or("probe the node before building the install plan")?;
            plan_install_for_node(&node, probe).map_err(err)
        }
        "start" => {
            let probe = node
                .probe
                .as_ref()
                .ok_or("probe the node before building the start plan")?;
            Ok(plan_start_agent(
                &node.install_dir,
                node.agent_listen_host(),
                node.agent_port,
                probe,
            ))
        }
        "stop" => Ok(plan_stop(&expanded_dir, systemd_user)),
        "uninstall" => Ok(plan_uninstall(
            &expanded_dir,
            systemd_user,
            node.transport == Transport::Wireguard,
        )),
        "vpn_enable" | "wg_up" => {
            let probe = node
                .probe
                .as_ref()
                .ok_or("probe the node before building the WireGuard plan")?;
            plan_wg_up(&node.install_dir, probe).map_err(err)
        }
        "vpn_disable" | "wg_down" => Ok(plan_wg_down()),
        other => Err(format!("unknown plan action '{other}'")),
    }
}

#[tauri::command]
pub async fn cluster_install(
    node_id: String,
    key_passphrase: Option<String>,
    accept_fingerprint: Option<String>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;

    let probe = match node.probe.clone() {
        Some(p) => p,
        None => {
            let p = run_probe_inner(
                &node_id,
                key_passphrase.as_deref(),
                accept_fingerprint.as_deref(),
                &cs,
                &rs,
            )
            .await?;
            node.probe = Some(p.clone());
            p
        }
    };

    let plan = plan_install_for_node(&node, &probe).map_err(err)?;
    let local_engine_bin = locate_local_mn_engine_binary()?;

    let client = ensure_ssh_client(
        &node,
        key_passphrase.as_deref(),
        accept_fingerprint.as_deref(),
        &cs,
        &rs,
    )
    .await?;

    let dir = expand_install_dir(&node.install_dir, probe.home_dir.as_deref());
    // Updating an installed node: stop the running agent first, or starting the
    // new one fails (the systemd unit name is taken / the port is in use).
    if node.installed {
        unregister_ai_provider(&app, &node_id);
        for cmd in plan_stop(&dir, probe.systemd_user).commands {
            let _ = client.exec(&cmd).await;
        }
        {
            let mut sessions = cs.sessions.lock().await;
            if let Some(f) = sessions.get_mut(&node_id).and_then(|s| s.forward.take()) {
                f.stop();
            }
        }
    }
    let engine_dir = format!("{dir}/engine");
    let bin_dest = format!("{dir}/bin/mn-engine");
    let bin_part = format!("{bin_dest}.part");

    // Stop any previous agent before overwriting the binary.
    for stop_cmd in plan_stop(&dir, probe.systemd_user).commands {
        let _ = client.exec(&stop_cmd).await;
    }

    // 1. Create remote directories and upload mn-engine atomically via .part -> rename.
    let mkdir_cmd = format!("mkdir -p {dir}/bin {engine_dir}");
    let mkdir_out = client.exec(&mkdir_cmd).await.map_err(err)?;
    if mkdir_out.code.unwrap_or(0) != 0 {
        let msg = format!(
            "mkdir failed on node ({:?}): {}",
            mkdir_out.code,
            mkdir_out.stderr.trim()
        );
        cs.log_audit(&node_id, "install", plan.commands.clone(), &msg);
        return Err(msg);
    }

    let sftp = client.sftp().await.map_err(err)?;
    let upload_err: Mutex<Option<String>> = Mutex::new(None);
    sftp.run_queue(
        &[TransferJob::Upload {
            local: local_engine_bin,
            remote: bin_part.clone(),
        }],
        Conflict::Overwrite,
        |ev| {
            if let TransferEvent::Failed { error, .. } = ev {
                *upload_err.lock().unwrap() = Some(error);
            }
        },
    )
    .await;
    if let Some(e) = upload_err.into_inner().unwrap() {
        let msg = format!("failed uploading mn-engine binary: {e}");
        cs.log_audit(&node_id, "install", plan.commands.clone(), &msg);
        return Err(msg);
    }

    let mv_out = client
        .exec(&format!("mv -f {bin_part} {bin_dest} && chmod 0755 {bin_dest}"))
        .await
        .map_err(err)?;
    if mv_out.code.unwrap_or(0) != 0 {
        let msg = format!(
            "failed installing {bin_dest}: {}",
            mv_out.stderr.trim()
        );
        cs.log_audit(&node_id, "install", plan.commands.clone(), &msg);
        return Err(msg);
    }

    // 2. Run all remaining commands in the install plan sequentially.
    for cmd in plan.commands.iter().skip(2) {
        let out = client.exec(cmd).await.map_err(err)?;
        if out.code.unwrap_or(0) != 0 {
            let detail = if !out.stderr.trim().is_empty() {
                out.stderr.trim().to_string()
            } else {
                out.stdout.trim().to_string()
            };
            let msg = format!("remote command `{cmd}` failed (exit {:?}): {detail}", out.code);
            cs.log_audit(&node_id, "install", plan.commands.clone(), &msg);
            return Err(msg);
        }
    }

    // 3. Read back the generated agent token over SSH and save it locally with mode 0600.
    let tok_out = client
        .exec(&format!("cat {dir}/agent-token"))
        .await
        .map_err(err)?;
    let token = tok_out.stdout.trim().to_string();
    if token.is_empty() {
        let msg = format!("failed reading {dir}/agent-token on the node");
        cs.log_audit(&node_id, "install", plan.commands.clone(), &msg);
        return Err(msg);
    }
    cs.write_local_token(&node_id, &token)?;

    node.installed = true;
    cs.store.upsert(node.clone()).map_err(err)?;
    cs.log_audit(&node_id, "install", plan.commands, "ok");

    // 4. Open tunnel, poll GET /node, and launch the 15 s health loop.
    let _ = poll_node_once(&node, &cs, &rs, &app).await;
    ensure_health_loop(node_id.clone(), app.clone()).await;
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

/// Start a model through the node agent (`POST /node/start`), register it
/// as an AI provider and refresh the node. Also used by the fleet queue.
pub(crate) async fn agent_start_model(app: &AppHandle, node_id: &str, model: &str, ctx: Option<u32>) -> CmdResult<()> {
    let cs = app.state::<ClusterState>();
    let rs = app.state::<super::remote::RemoteState>();
    let node = cs
        .store
        .get(node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let local_port = if node.transport == Transport::Ssh {
        let ssh = ensure_ssh_client(&node, None, None, &cs, &rs).await?;
        Some(ensure_forward_tunnel(&node, &ssh, &cs).await?)
    } else {
        None
    };
    let base_url = agent_base_url(&node, local_port)
        .ok_or_else(|| "node tunnel is not connected".to_string())?;
    let token = cs.read_local_token(node_id)?;
    let client = AgentClient::new(base_url.clone(), token).map_err(err)?;
    let model_trimmed = model.trim().to_string();
    let m_for_req = model_trimmed.clone();

    let status = tauri::async_runtime::spawn_blocking(move || client.start(&m_for_req, ctx, None))
        .await
        .map_err(err)?
        .map_err(err)?;

    if let AgentServerStatus::Running { ref model, .. } = status {
        register_ai_provider(app, node_id, &format!("{base_url}/v1"), model);
    }
    let _ = poll_node_once(&node, &cs, &rs, app).await;
    cs.log_audit(
        node_id,
        "start_model",
        vec![format!("POST /node/start model={model_trimmed}")],
        "ok",
    );
    cs.emit_status(app);
    Ok(())
}

#[tauri::command]
pub async fn cluster_start_model(
    node_id: String,
    model: String,
    ctx: Option<u32>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    agent_start_model(&app, &node_id, &model, ctx).await?;
    cs.build_one_view(&node_id, &rs)
}

/// Reconnect an installed node now, from the UI's Reconnect button.
///
/// Drops the old SSH session and the health loop (which may be sleeping in a
/// 60 s backoff), reconnects over SSH (a locked key vault or a key passphrase
/// fails here, with that message), and when the agent does not answer starts
/// it again: nodes leased "until app exit" have their agent stopped when the
/// app quits, so after a restart nothing else would bring it back.
#[tauri::command]
pub async fn cluster_reconnect(
    node_id: String,
    key_passphrase: Option<String>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    if !node.installed {
        return Err("the agent is not installed on this node yet: probe it, then install".into());
    }
    {
        let mut sessions = cs.sessions.lock().await;
        if let Some(sess) = sessions.get_mut(&node_id) {
            if let Some(c) = sess.health_cancel.take() {
                c.store(true, Ordering::SeqCst);
            }
            sess.client = None;
            if let Some(f) = sess.forward.take() {
                f.stop();
            }
        }
    }
    let set_error = |e: &str| {
        let mut rt_map = cs.runtime.lock().unwrap();
        let rt = rt_map.entry(node_id.clone()).or_default();
        rt.online = false;
        rt.last_error = Some(e.to_string());
    };

    let outcome = async {
        let ssh = ensure_ssh_client(&node, key_passphrase.as_deref(), None, &cs, &rs).await?;
        if poll_node_once(&node, &cs, &rs, &app).await.is_ok() {
            return Ok::<_, String>("ok (agent was running)".to_string());
        }
        let probe = node.probe.clone().ok_or("probe the node first")?;
        let mut cmds = Vec::new();
        if probe.systemd_user {
            // A failed transient unit keeps its name and blocks `systemd-run --unit`.
            cmds.push("systemctl --user reset-failed mn-node-agent 2>/dev/null; true".to_string());
        }
        cmds.extend(plan_start_agent(&node.install_dir, node.agent_listen_host(), node.agent_port, &probe).commands);
        for c in &cmds {
            let out = ssh.exec(c).await.map_err(err)?;
            if out.code.unwrap_or(0) != 0 {
                return Err(format!("starting the agent failed (exit {:?}): {}", out.code, out.stderr.trim()));
            }
        }
        cs.log_audit(&node_id, "reconnect_start_agent", cmds, "ok");
        // The agent needs a moment to bind its port.
        let mut last = String::new();
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            {
                let mut sessions = cs.sessions.lock().await;
                if let Some(f) = sessions.get_mut(&node_id).and_then(|s| s.forward.take()) {
                    f.stop();
                }
            }
            match poll_node_once(&node, &cs, &rs, &app).await {
                Ok(_) => return Ok("ok (agent restarted)".to_string()),
                Err(e) => last = e,
            }
        }
        Err(format!("the agent was started but does not answer: {last}"))
    }
    .await;

    match outcome {
        Ok(note) => cs.log_audit(&node_id, "reconnect", Vec::new(), &note),
        Err(e) => {
            set_error(&e);
            cs.log_audit(&node_id, "reconnect", Vec::new(), &e);
        }
    }
    ensure_health_loop(node_id.clone(), app.clone()).await;
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub async fn cluster_stop(
    node_id: String,
    stop_agent: Option<bool>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let local_port = cs
        .runtime
        .lock()
        .unwrap()
        .get(&node_id)
        .and_then(|r| r.local_port);

    if let Some(client) = cs.agent_client_for(&node, local_port) {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = client.stop();
            let _ = client.rpc_stop();
        })
        .await;
    }
    unregister_ai_provider(&app, &node_id);

    let mut executed_cmds = vec!["POST /node/stop".to_string()];
    if stop_agent.unwrap_or(false) {
        let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
        let dir = expand_install_dir(
            &node.install_dir,
            node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
        );
        let stop_plan = plan_stop(&dir, systemd_user);
        if let Ok(ssh) = ensure_ssh_client(&node, None, None, &cs, &rs).await {
            for cmd in &stop_plan.commands {
                let _ = ssh.exec(cmd).await;
            }
        }
        executed_cmds.extend(stop_plan.commands);
        if let Some(rt) = cs.runtime.lock().unwrap().get_mut(&node_id) {
            rt.online = false;
            rt.latency_ms = None;
        }
    } else {
        let _ = poll_node_once(&node, &cs, &rs, &app).await;
    }

    cs.log_audit(&node_id, "stop", executed_cmds, "ok");
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri injects state handles as arguments
pub async fn cluster_sync_model(
    node_id: String,
    model: String,
    mode: String,
    vision: Option<bool>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
    em: State<'_, super::engine::EngineManager>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let model_trimmed = model.trim().to_string();
    if model_trimmed.is_empty() {
        return Err("model id or spec is required".into());
    }
    if !node.models_wanted.contains(&model_trimmed) {
        node.models_wanted.push(model_trimmed.clone());
        cs.store.upsert(node.clone()).map_err(err)?;
    }

    let ssh = ensure_ssh_client(&node, None, None, &cs, &rs).await?;
    let local_port = if node.transport == Transport::Ssh {
        Some(ensure_forward_tunnel(&node, &ssh, &cs).await?)
    } else {
        None
    };
    let base_url = agent_base_url(&node, local_port)
        .ok_or_else(|| "node tunnel is not connected".to_string())?;
    let token = cs.read_local_token(&node_id)?;
    let agent_client = AgentClient::new(base_url, token).map_err(err)?;
    let include_vision = vision.unwrap_or(false);

    match mode.trim().to_ascii_lowercase().as_str() {
        "pull" => {
            let spec = model_trimmed.clone();
            let c_pull = agent_client.clone();
            let prog = tauri::async_runtime::spawn_blocking(move || {
                c_pull.pull(&spec, include_vision)
            })
            .await
            .map_err(err)?
            .map_err(err)?;

            cs.runtime
                .lock()
                .unwrap()
                .entry(node_id.clone())
                .or_default()
                .pull_progress = Some(prog);
            cs.log_audit(
                &node_id,
                "pull_model",
                vec![format!("POST /node/pull spec={model_trimmed}")],
                "started",
            );
            cs.emit_status(&app);

            // Poll GET /node/progress in background until completed or failed.
            let app_bg = app.clone();
            let nid_bg = node_id.clone();
            let client_bg = agent_client.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let c = client_bg.clone();
                    let Ok(Ok(p)) =
                        tauri::async_runtime::spawn_blocking(move || c.progress()).await
                    else {
                        break;
                    };
                    let done = matches!(
                        p.state,
                        AgentPullState::Completed | AgentPullState::Failed | AgentPullState::Idle
                    );
                    if let Some(cs_bg) = app_bg.try_state::<ClusterState>() {
                        cs_bg
                            .runtime
                            .lock()
                            .unwrap()
                            .entry(nid_bg.clone())
                            .or_default()
                            .pull_progress = if done && p.state == AgentPullState::Completed {
                            None
                        } else {
                            Some(p)
                        };
                        if done {
                            if let (Ok(Some(n)), Some(rs_bg)) = (
                                cs_bg.store.get(&nid_bg),
                                app_bg.try_state::<super::remote::RemoteState>(),
                            ) {
                                let _ = poll_node_once(&n, &cs_bg, &rs_bg, &app_bg).await;
                            }
                        }
                        cs_bg.emit_status(&app_bg);
                    }
                    if done {
                        break;
                    }
                }
            });
        }
        "copy" => {
            let local_models = em.models_snapshot()?;
            let entry = local_models
                .into_iter()
                .find(|m| m.id == model_trimmed)
                .ok_or_else(|| format!("model '{model_trimmed}' is not installed on this machine"))?;
            let local_gguf = em.model_file_path(&entry.path);
            if !local_gguf.is_file() {
                return Err(format!(
                    "local model file not found at {}",
                    local_gguf.display()
                ));
            }

            let dir = expand_install_dir(
                &node.install_dir,
                node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
            );
            let remote_rel = entry.path.trim_start_matches('/');
            let remote_final = format!("{dir}/engine/models/{remote_rel}");
            let remote_part = format!("{remote_final}.part");
            let remote_parent = RemotePath::parent(&remote_final);

            let mkdir_cmd = format!("mkdir -p {remote_parent}");
            let mkdir_out = ssh.exec(&mkdir_cmd).await.map_err(err)?;
            if mkdir_out.code.unwrap_or(0) != 0 {
                return Err(format!(
                    "failed creating remote model directory {remote_parent}: {}",
                    mkdir_out.stderr.trim()
                ));
            }

            let sftp = ssh.sftp().await.map_err(err)?;
            let xfer_err: Mutex<Option<String>> = Mutex::new(None);
            let last_emit = Mutex::new(Instant::now() - Duration::from_secs(1));
            let nid_cb = node_id.clone();
            let model_cb = entry.id.clone();

            sftp.run_queue(
                &[TransferJob::Upload {
                    local: local_gguf,
                    remote: remote_part.clone(),
                }],
                Conflict::Resume,
                |ev| match ev {
                    TransferEvent::Progress { done, total, .. } => {
                        let mut g = last_emit.lock().unwrap();
                        if done >= total || g.elapsed() >= Duration::from_millis(80) {
                            *g = Instant::now();
                            drop(g);
                            cs.runtime
                                .lock()
                                .unwrap()
                                .entry(nid_cb.clone())
                                .or_default()
                                .copy_progress = Some(CopyProgress {
                                model: model_cb.clone(),
                                done_bytes: done,
                                total_bytes: total,
                            });
                            cs.emit_status(&app);
                        }
                    }
                    TransferEvent::Failed { error, .. } => {
                        *xfer_err.lock().unwrap() = Some(error);
                    }
                    _ => {}
                },
            )
            .await;

            if let Some(rt) = cs.runtime.lock().unwrap().get_mut(&node_id) {
                rt.copy_progress = None;
            }
            if let Some(e) = xfer_err.into_inner().unwrap() {
                cs.log_audit(
                    &node_id,
                    "copy_model",
                    vec![format!("upload {remote_part}")],
                    &e,
                );
                return Err(format!("upload failed: {e}"));
            }

            let mv_cmd = format!("mv -f {remote_part} {remote_final}");
            let mv_out = ssh.exec(&mv_cmd).await.map_err(err)?;
            if mv_out.code.unwrap_or(0) != 0 {
                return Err(format!(
                    "failed renaming {remote_part} -> {remote_final}: {}",
                    mv_out.stderr.trim()
                ));
            }

            // Copy optional mmproj file if present locally and requested.
            if vision.unwrap_or(true) {
                if let Some(ref mm_rel) = entry.mmproj {
                    let local_mm = em.model_file_path(mm_rel);
                    if local_mm.is_file() {
                        let remote_mm = format!("{dir}/engine/models/{}", mm_rel.trim_start_matches('/'));
                        let remote_mm_part = format!("{remote_mm}.part");
                        sftp.run_queue(
                            &[TransferJob::Upload {
                                local: local_mm,
                                remote: remote_mm_part.clone(),
                            }],
                            Conflict::Resume,
                            |_| {},
                        )
                        .await;
                        let _ = ssh
                            .exec(&format!("mv -f {remote_mm_part} {remote_mm}"))
                            .await;
                    }
                }
            }

            let rel_for_import = remote_rel.to_string();
            let id_for_import = entry.id.clone();
            let repo_for_import = entry.repo.clone();
            let c_imp = agent_client.clone();
            tauri::async_runtime::spawn_blocking(move || {
                c_imp.import(
                    &rel_for_import,
                    Some(&id_for_import),
                    Some(&repo_for_import),
                )
            })
            .await
            .map_err(err)?
            .map_err(err)?;

            let _ = poll_node_once(&node, &cs, &rs, &app).await;
            cs.log_audit(
                &node_id,
                "copy_model",
                vec![mkdir_cmd, mv_cmd, format!("POST /node/import path={remote_rel}")],
                "ok",
            );
        }
        other => {
            return Err(format!(
                "unknown sync mode '{other}' (expected \"pull\" or \"copy\")"
            ));
        }
    }

    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

struct RemotePath;
impl RemotePath {
    fn parent(path: &str) -> String {
        match path.rsplit_once('/') {
            Some((p, _)) if !p.is_empty() => p.to_string(),
            _ => ".".to_string(),
        }
    }
}

#[tauri::command]
pub async fn cluster_vpn_enable(
    node_id: String,
    enable: bool,
    hub_endpoint: Option<String>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let probe = node
        .probe
        .clone()
        .ok_or("probe the node before configuring WireGuard")?;
    let ssh = ensure_ssh_client(&node, None, None, &cs, &rs).await?;

    if enable {
        let raw_endpoint = hub_endpoint
            .as_deref()
            .unwrap_or("")
            .trim();
        let validated_endpoint = validate_hub_endpoint(raw_endpoint).map_err(err)?;
        let wg_plan = plan_wg_up(&node.install_dir, &probe).map_err(err)?;

        let hub_kp = load_or_create_hub_wg_keypair(&cs.cluster_dir())?;
        let all_nodes = cs.store.load().map_err(err)?;
        let used_ips: Vec<String> = all_nodes
            .iter()
            .filter(|n| n.id != node.id)
            .filter_map(|n| n.wg_ip.clone())
            .collect();
        let peer_ip = match &node.wg_ip {
            Some(ip) if !ip.trim().is_empty() => ip.clone(),
            _ => allocate_peer_ip(&used_ips).map_err(err)?,
        };
        let peer_kp = generate_keypair();
        let peer_conf = render_peer_config(
            &peer_kp.private_key,
            &peer_ip,
            &hub_kp.public_key,
            &validated_endpoint,
        )
        .map_err(err)?;

        // Write hub mnwg0.conf under <app data>/cluster/wg/mnwg0.conf (mode 0600).
        let mut peers: Vec<WgPeerSpec> = all_nodes
            .iter()
            .filter(|n| n.id != node.id && n.transport == Transport::Wireguard)
            .filter_map(|n| {
                Some(WgPeerSpec {
                    public_key: n.wg_public_key.clone()?,
                    ip: n.wg_ip.clone()?,
                    endpoint: None,
                })
            })
            .collect();
        peers.push(WgPeerSpec {
            public_key: peer_kp.public_key.clone(),
            ip: peer_ip.clone(),
            endpoint: None,
        });
        let hub_conf =
            render_hub_config(&hub_kp.private_key, DEFAULT_WG_PORT, &peers).map_err(err)?;
        let hub_conf_path = cs.cluster_dir().join("wg").join("mnwg0.conf");
        let _ = fs::remove_file(&hub_conf_path);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut hf = opts.open(&hub_conf_path).map_err(err)?;
        hf.write_all(hub_conf.as_bytes()).map_err(err)?;

        // Upload peer config to <install_dir>/mnwg0.conf and execute wg_plan commands on node.
        let sftp = ssh.sftp().await.map_err(err)?;
        let staged_dest = &wg_plan.uploads[0].dest;
        sftp.write_atomic(staged_dest, peer_conf.as_bytes())
            .await
            .map_err(err)?;
        let _ = ssh.exec(&format!("chmod 0600 {staged_dest}")).await;

        for cmd in &wg_plan.commands {
            let out = ssh.exec(cmd).await.map_err(err)?;
            if out.code.unwrap_or(0) != 0 {
                let msg = format!("WireGuard command `{cmd}` failed: {}", out.stderr.trim());
                cs.log_audit(&node_id, "vpn_enable", wg_plan.commands.clone(), &msg);
                return Err(msg);
            }
        }

        node.transport = Transport::Wireguard;
        node.wg_ip = Some(peer_ip.clone());
        node.wg_public_key = Some(peer_kp.public_key);
        cs.store.upsert(node.clone()).map_err(err)?;

        if node.installed {
            let dir = expand_install_dir(&node.install_dir, probe.home_dir.as_deref());
            for cmd in plan_stop(&dir, probe.systemd_user).commands {
                let _ = ssh.exec(&cmd).await;
            }
            for cmd in plan_start_agent(&node.install_dir, &peer_ip, node.agent_port, &probe).commands {
                let _ = ssh.exec(&cmd).await;
            }
        }

        cs.log_audit(&node_id, "vpn_enable", wg_plan.commands, "ok");
    } else {
        let down_plan = plan_wg_down();
        for cmd in &down_plan.commands {
            let _ = ssh.exec(cmd).await;
        }
        node.transport = Transport::Ssh;
        cs.store.upsert(node.clone()).map_err(err)?;

        if node.installed {
            let dir = expand_install_dir(&node.install_dir, probe.home_dir.as_deref());
            for cmd in plan_stop(&dir, probe.systemd_user).commands {
                let _ = ssh.exec(&cmd).await;
            }
            for cmd in plan_start_agent(&node.install_dir, "127.0.0.1", node.agent_port, &probe).commands {
                let _ = ssh.exec(&cmd).await;
            }
            let _ = poll_node_once(&node, &cs, &rs, &app).await;
        }
        cs.log_audit(&node_id, "vpn_disable", down_plan.commands, "ok");
    }

    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub fn cluster_lease_set(
    node_id: String,
    hours: Option<u64>,
    on_app_exit: Option<bool>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let exit_flag = on_app_exit.unwrap_or(true);
    node.lease = match hours.filter(|&h| h > 0) {
        Some(h) => Lease::for_hours(now_ms(), h, exit_flag),
        None => Lease {
            until_ms: None,
            on_app_exit: exit_flag,
        },
    };
    cs.store.upsert(node).map_err(err)?;
    cs.log_audit(
        &node_id,
        "lease_set",
        vec![format!("hours={hours:?} on_app_exit={exit_flag}")],
        "ok",
    );
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub async fn cluster_rpc_set(
    node_id: String,
    enabled: bool,
    cache: Option<bool>,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
    em: State<'_, super::engine::EngineManager>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;
    let ssh = ensure_ssh_client(&node, None, None, &cs, &rs).await?;
    let local_port = if node.transport == Transport::Ssh {
        Some(ensure_forward_tunnel(&node, &ssh, &cs).await?)
    } else {
        None
    };
    let base_url = agent_base_url(&node, local_port)
        .ok_or_else(|| "node tunnel is not connected".to_string())?;
    let token = cs.read_local_token(&node_id)?;
    let client = AgentClient::new(base_url, token).map_err(err)?;

    if enabled {
        let listen_host = node.agent_listen_host().to_string();
        let use_cache = cache.unwrap_or(true);
        let c_start = client.clone();
        let status = tauri::async_runtime::spawn_blocking(move || {
            c_start.rpc_start(DEFAULT_RPC_PORT, Some(&listen_host), use_cache)
        })
        .await
        .map_err(err)?
        .map_err(err)?;

        let rpc_endpoint = if node.transport == Transport::Wireguard {
            let ip = node.wg_ip.clone().unwrap_or_else(|| "127.0.0.1".into());
            format!("{ip}:{DEFAULT_RPC_PORT}")
        } else {
            let mut sessions = cs.sessions.lock().await;
            let sess = sessions.entry(node_id.clone()).or_insert_with(|| NodeSession {
                client: Some(ssh.clone()),
                forward: None,
                rpc_forward: None,
                health_cancel: None,
            });
            let port = if let Some(rfwd) = &sess.rpc_forward {
                rfwd.local_port
            } else {
                let rfwd = ssh
                    .forward_local(0, "127.0.0.1", DEFAULT_RPC_PORT)
                    .await
                    .map_err(err)?;
                let p = rfwd.local_port;
                sess.rpc_forward = Some(rfwd);
                p
            };
            cs.runtime
                .lock()
                .unwrap()
                .entry(node_id.clone())
                .or_default()
                .rpc_local_port = Some(port);
            format!("127.0.0.1:{port}")
        };

        if matches!(status, AgentRpcStatus::Running { .. }) {
            let _ = em.set_rpc_endpoint(&rpc_endpoint, true);
        }
        node.rpc = true;
    } else {
        let c_stop = client.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || c_stop.rpc_stop()).await;
        if let Some(sess) = cs.sessions.lock().await.get_mut(&node_id) {
            if let Some(rfwd) = sess.rpc_forward.take() {
                let _ = em.set_rpc_endpoint(&format!("127.0.0.1:{}", rfwd.local_port), false);
                rfwd.stop();
            }
        }
        if let Some(ip) = &node.wg_ip {
            let _ = em.set_rpc_endpoint(&format!("{ip}:{DEFAULT_RPC_PORT}"), false);
        }
        if let Some(rt) = cs.runtime.lock().unwrap().get_mut(&node_id) {
            rt.rpc_local_port = None;
        }
        node.rpc = false;
    }

    cs.store.upsert(node.clone()).map_err(err)?;
    let _ = poll_node_once(&node, &cs, &rs, &app).await;
    cs.log_audit(
        &node_id,
        "rpc_set",
        vec![format!("enabled={enabled}")],
        "ok",
    );
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub async fn cluster_uninstall(
    node_id: String,
    app: AppHandle,
    cs: State<'_, ClusterState>,
    rs: State<'_, super::remote::RemoteState>,
) -> CmdResult<ClusterNodeView> {
    let mut node = cs
        .store
        .get(&node_id)
        .map_err(err)?
        .ok_or_else(|| format!("unknown cluster node '{node_id}'"))?;

    let local_port = cs
        .runtime
        .lock()
        .unwrap()
        .get(&node_id)
        .and_then(|r| r.local_port);
    if let Some(client) = cs.agent_client_for(&node, local_port) {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = client.stop();
            let _ = client.rpc_stop();
        })
        .await;
    }
    unregister_ai_provider(&app, &node_id);

    let systemd_user = node.probe.as_ref().is_some_and(|p| p.systemd_user);
    let dir = expand_install_dir(
        &node.install_dir,
        node.probe.as_ref().and_then(|p| p.home_dir.as_deref()),
    );
    let uninst_plan = plan_uninstall(
        &dir,
        systemd_user,
        node.transport == Transport::Wireguard,
    );

    let ssh = ensure_ssh_client(&node, None, None, &cs, &rs).await?;
    for cmd in &uninst_plan.commands {
        let _ = ssh.exec(cmd).await;
    }

    {
        let mut sessions = cs.sessions.lock().await;
        if let Some(mut sess) = sessions.remove(&node_id) {
            if let Some(cancel) = sess.health_cancel.take() {
                cancel.store(true, Ordering::SeqCst);
            }
            if let Some(fwd) = sess.forward.take() {
                fwd.stop();
            }
            if let Some(rfwd) = sess.rpc_forward.take() {
                rfwd.stop();
            }
        }
    }

    let _ = fs::remove_file(cs.store.token_path(&node_id));
    node.installed = false;
    node.transport = Transport::Ssh;
    node.rpc = false;
    cs.store.upsert(node).map_err(err)?;

    {
        let mut rt_map = cs.runtime.lock().unwrap();
        if let Some(rt) = rt_map.get_mut(&node_id) {
            rt.online = false;
            rt.latency_ms = None;
            rt.local_port = None;
            rt.rpc_local_port = None;
            rt.info = None;
        }
    }

    cs.log_audit(&node_id, "uninstall", uninst_plan.commands, "ok");
    cs.emit_status(&app);
    cs.build_one_view(&node_id, &rs)
}

#[tauri::command]
pub async fn cluster_remove(
    node_id: String,
    app: AppHandle,
    cs: State<'_, ClusterState>,
) -> CmdResult<bool> {
    unregister_ai_provider(&app, &node_id);
    {
        let mut sessions = cs.sessions.lock().await;
        if let Some(mut sess) = sessions.remove(&node_id) {
            if let Some(cancel) = sess.health_cancel.take() {
                cancel.store(true, Ordering::SeqCst);
            }
            if let Some(fwd) = sess.forward.take() {
                fwd.stop();
            }
            if let Some(rfwd) = sess.rpc_forward.take() {
                rfwd.stop();
            }
            if let Some(c) = sess.client.take() {
                c.disconnect().await;
            }
        }
    }
    cs.runtime.lock().unwrap().remove(&node_id);
    cs.mem_keys.lock().unwrap().remove(&node_id);
    // The fleet forgets it too, so it leaves the view and gets no more jobs.
    fleet_glue::forget_node(&app, &cs, &node_id).await;
    let _ = fs::remove_file(cs.store.token_path(&node_id));
    let removed = cs.store.remove(&node_id).map_err(err)?;
    cs.log_audit(&node_id, "remove", vec![format!("remove {node_id}")], "ok");
    cs.emit_status(&app);
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_config_host_block_and_writes_0600_token() {
        let cfg = "\
# Personal SSH config
Host rocky-gpu
    HostName 192.168.1.50
    User builder
    Port 2222
    IdentityFile ~/.ssh/id_ed25519_rocky

Host *
    User defaultuser
";
        let entry = lookup_ssh_config_entry(cfg, "rocky-gpu");
        assert_eq!(entry.host_name.as_deref(), Some("192.168.1.50"));
        assert_eq!(entry.user.as_deref(), Some("builder"));
        assert_eq!(entry.port, Some(2222));
        assert_eq!(
            entry.identity_file.as_deref(),
            Some("~/.ssh/id_ed25519_rocky")
        );

        let tmp = tempfile::tempdir().unwrap();
        let cs = ClusterState::new(tmp.path());
        let tok_path = cs.write_local_token("n1", "abcdef0123456789\n").unwrap();
        assert_eq!(cs.read_local_token("n1").unwrap(), "abcdef0123456789");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(tok_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
