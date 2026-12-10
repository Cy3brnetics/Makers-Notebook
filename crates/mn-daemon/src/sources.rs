//! Heartbeat inputs, gathered without a model:
//!
//! - checks and builds: last results the app reported (`POST /report/check`);
//! - cluster nodes: `<data>/cluster/nodes.json`, probed with a TCP connect
//!   to the agent port (2 s), plus what the app reported;
//! - devices: ports the app reported, looked up in `/sys/class/tty` (a
//!   stat, never an open);
//! - plan steps in progress: `<project>/.maker/plans.db`;
//! - items waiting for approval: the daemon's pending list.

use crate::heartbeat::{CheckStatus, DeviceStatus, Inputs, NodeStatus, WaitingItem};
use crate::{now_ms, plans, Inner};
use serde::Deserialize;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

#[derive(Deserialize)]
struct NodeRec {
    name: String,
    host_profile_id: String,
    #[serde(default = "default_port")]
    agent_port: u16,
    #[serde(default)]
    wg_ip: Option<String>,
    #[serde(default)]
    installed: bool,
}

fn default_port() -> u16 {
    7878
}

#[derive(Deserialize)]
struct HostRec {
    id: String,
    host: String,
}

fn probe(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else { return false };
    let addrs: Vec<SocketAddr> = addrs.collect();
    addrs.iter().any(|a| TcpStream::connect_timeout(a, Duration::from_secs(2)).is_ok())
}

/// Installed cluster nodes and whether their agent port answers.
pub fn cluster_nodes(data: &Path) -> Vec<NodeStatus> {
    let Ok(b) = std::fs::read(data.join("cluster").join("nodes.json")) else { return vec![] };
    let nodes: Vec<NodeRec> = serde_json::from_slice::<serde_json::Value>(&b)
        .ok()
        .and_then(|v| serde_json::from_value(if v.is_array() { v } else { v["nodes"].clone() }).ok())
        .unwrap_or_default();
    let hosts: Vec<HostRec> = std::fs::read(data.join("remote_hosts.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    nodes
        .into_iter()
        .filter(|n| n.installed)
        .map(|n| {
            let host = n.wg_ip.clone().or_else(|| hosts.iter().find(|h| h.id == n.host_profile_id).map(|h| h.host.clone()));
            let online = host.as_deref().is_some_and(|h| probe(h, n.agent_port));
            NodeStatus { name: n.name, online, detail: if online { String::new() } else { format!("agent port {} does not answer", n.agent_port) } }
        })
        .collect()
}

fn device_present(port: &str) -> bool {
    let name = Path::new(port).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    !name.is_empty() && Path::new("/sys/class/tty").join(&name).exists()
}

pub fn inputs(inner: &Inner) -> Inputs {
    let r = inner.reports.lock().unwrap().clone();
    let probe_nodes = inner.file.lock().unwrap().probe_nodes;
    let mut nodes = if probe_nodes { cluster_nodes(inner.data()) } else { vec![] };
    for n in r.nodes {
        if !nodes.iter().any(|x| x.name == n.name) {
            nodes.push(n);
        }
    }
    Inputs {
        checks: r.checks.clone(),
        nodes,
        devices: r.devices.iter().map(|p| DeviceStatus { port: p.clone(), present: device_present(p) }).collect(),
        doing: plans::doing(&inner.projects()),
        waiting: inner.pending.lock().unwrap().waiting().into_iter().map(|i| WaitingItem { n: i.n, summary: i.summary, since_ms: i.created_ms }).collect(),
    }
}

/// One heartbeat: run the rules and record what is new.
pub fn beat(inner: &Inner) {
    let inp = inputs(inner);
    let stuck = inner.file.lock().unwrap().stuck_hours;
    let new = inner.heartbeat.lock().unwrap().beat(&inp, now_ms(), stuck);
    for f in new {
        inner.observe(f.kind, &f.subject);
    }
}

/// Record a check result the app reported.
pub fn report_check(inner: &Inner, c: CheckStatus) {
    let mut r = inner.reports.lock().unwrap();
    r.checks.retain(|x| !(x.project == c.project && x.id == c.id));
    r.checks.push(c);
}
