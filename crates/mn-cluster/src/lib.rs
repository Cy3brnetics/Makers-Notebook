//! AI cluster crate (`mn-cluster`, ADR 0025): borrow GPUs over SSH tunnels or a
//! WireGuard VPN using `mn-engine` as the remote node agent.
//!
//! - [`node`]: node records, `<app data>/cluster/nodes.json` store, and JSONL audit log.
//! - [`probe`]: pure parsers for remote probe outputs (`uname`, `ldd`, `nproc`,
//!   `/proc/meminfo`, `df`, `nvidia-smi`, DRM sysfs, Vulkan loader, `libgomp.so.1`,
//!   `sudo`, `systemctl --user`, `wg`) and support checks.
//! - [`plan`]: pure functions building `Plan { commands, uploads }` for agent
//!   install (including rootless user-space Vulkan and `libgomp` extraction),
//!   start, stop, uninstall, and WireGuard setup/teardown.
//! - [`wg`]: `x25519-dalek` keypair generation, `10.77.0.0/24` IP allocation, and
//!   hub/peer WireGuard configuration rendering.
//! - [`lease`]: lease presets and expiry checks.
//! - [`spawn`]: spawn-only SSH mode: gate requests, restricted `authorized_keys`
//!   line, gate install/remove plans, strict reply parsers and the spawn policy
//!   (`SPAWN.md`).
//! - [`fleet`]: pure scheduler over hosts and workers: dispatch, queueing,
//!   health, placement, rebalance hints, presets and user controls.
//! - [`client`]: blocking HTTP client for the remote `mn-engine agent` API over
//!   a forwarded port or VPN address using `ureq`.

pub mod client;
pub mod fleet;
pub mod lease;
pub mod node;
pub mod plan;
pub mod probe;
pub mod spawn;
pub mod wg;

pub use client::{
    AgentClient, AgentGpuInfo, AgentHardwareInfo, AgentLocatedRuntime, AgentModelEntry,
    AgentNodeInfo, AgentPullProgress, AgentPullState, AgentRpcStatus, AgentServerStatus,
};
pub use lease::Lease;
pub use node::{
    append_audit, scrub_secrets, AuditEntry, Node, NodeStore, Transport, DEFAULT_AGENT_PORT,
    DEFAULT_INSTALL_DIR,
};
pub use plan::{
    expand_install_dir, plan_install, plan_install_for_arch, plan_install_for_node,
    plan_start_agent, plan_stop, plan_uninstall, plan_wg_down, plan_wg_up, EditPhase, FileEdit,
    FileOp, Plan, Upload,
};
pub use spawn::{
    add_authorized_key, audit_entry, authorized_keys_line, authorized_keys_line_opts, free_port,
    outcome_text, parse_gate_output, parse_public_key, parse_reply, parse_status, parse_wire,
    plan_install_gate, plan_remove_gate, remove_line, ActiveWorker, GateInstallConfig,
    GateInstallOptions, GateRefusal, GateReply, GateRequest, GateStatus, GateWorker, ModelId,
    SpawnPolicy, SpawnReply, WorkerId,
};
pub use probe::{
    build_probe_script, parse_df_pk, parse_drm_gpus, parse_glibc_version, parse_meminfo,
    parse_nproc, parse_nvidia_smi, parse_uname, GpuVendor, NodeProbe, PackageManager,
    ProbeRawOutputs, ProbedGpu, MIN_GLIBC, PROBE_COMMANDS,
};
pub use wg::{
    allocate_peer_ip, generate_keypair, keypair_from_secret_bytes, public_key_from_private,
    render_hub_config, render_peer_config, validate_hub_endpoint, WgKeyPair, WgPeerSpec,
    DEFAULT_WG_PORT, HUB_CIDR, HUB_IP, WG_INTERFACE,
};

use std::time::{SystemTime, UNIX_EPOCH};

/// Errors returned by `mn-cluster` operations.
#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported node: {0}")]
    Unsupported(String),
    #[error("unauthorized (HTTP 401 from node agent)")]
    Unauthorized,
    #[error("node agent error (HTTP {status}): {message}")]
    Agent { status: u16, message: String },
    #[error("http: {0}")]
    Http(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, ClusterError>;

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
