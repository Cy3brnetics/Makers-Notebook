//! Spawn-only SSH mode: the app side of `mn-engine gate` (see `SPAWN.md`).
//!
//! A dedicated SSH key is installed on the node with a forced command, so the
//! only thing that key can do is send one of four requests to the gate. This
//! module produces everything the app needs and nothing it could misuse:
//!
//! - [`GateRequest`] and its validated ids come from `mn-gate-proto`, the one
//!   crate that writes ([`GateRequest::wire`]) and parses ([`parse_wire`]) the
//!   request text. No function here takes a command string.
//! - [`authorized_keys_line`], [`add_authorized_key`], [`remove_line`]: the
//!   restricted `authorized_keys` entry, with every interpolated value checked.
//! - [`plan_install_gate`], [`plan_remove_gate`]: plans shown for approval.
//! - [`parse_reply`], [`parse_status`], [`parse_gate_output`]: strict parsers;
//!   the node is not trusted either.
//! - [`SpawnPolicy`]: the same limits checked on this machine before a request is sent.

use crate::node::{AuditEntry, Node, Transport};
use crate::plan::{expand_install_dir, EditPhase, FileEdit, FileOp, Plan};
use crate::probe::NodeProbe;
use crate::{now_ms, ClusterError, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::ops::RangeInclusive;

pub use mn_gate_proto::{
    parse_wire, parse_wire_bytes, GateRefusal, GateRequest, ModelId, WorkerId, CTX_MAX, CTX_MIN,
    LEASE_MAX_S, MAX_WIRE_LEN, WIRE_VERSION,
};

/// Default first port of a gate's worker range.
pub const DEFAULT_GATE_PORT_MIN: u16 = 18100;
/// Default last port of a gate's worker range (64 ports).
pub const DEFAULT_GATE_PORT_MAX: u16 = 18163;
/// Largest port range a gate accepts (same limit as `mn-engine gate`).
pub const MAX_GATE_PORTS: u32 = 128;
/// Default longest lease, in seconds (4 hours).
pub const DEFAULT_MAX_LEASE_S: u32 = 4 * 3600;
/// Default most workers per node.
pub const DEFAULT_MAX_WORKERS: u32 = 2;
/// Largest reply accepted for `spawn`, `stop` and `ping`.
pub const MAX_REPLY_BYTES: usize = 1024;
/// Largest reply accepted for `status`.
pub const MAX_STATUS_BYTES: usize = 64 * 1024;
/// Only remote-forward listen address allowed to a spawn key (see [`authorized_keys_line_opts`]).
pub const PERMITLISTEN_BLOCK: &str = "127.0.0.1:1";
/// Comment written on generated spawn keys.
pub const SPAWN_KEY_COMMENT: &str = "mn-spawn";

/// Gate exit codes (same values as `mn_engine::gate`).
pub const GATE_EXIT_OK: u32 = 0;
pub const GATE_EXIT_ERROR: u32 = 1;
pub const GATE_EXIT_REFUSED: u32 = 2;
pub const GATE_EXIT_DENIED: u32 = 3;

const KEY_ALGS: [&str; 7] = [
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];

// ------------------------------------------------------------ public keys

/// A checked OpenSSH public key: one known algorithm, a base64 blob whose
/// embedded algorithm matches, and an optional plain comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKeyLine {
    pub alg: String,
    pub blob: String,
    pub comment: Option<String>,
}

impl PublicKeyLine {
    /// `<alg> <blob>[ <comment>]`.
    pub fn render(&self) -> String {
        match &self.comment {
            Some(c) => format!("{} {} {}", self.alg, self.blob, c),
            None => format!("{} {}", self.alg, self.blob),
        }
    }
}

/// Parse a single OpenSSH public key line. Options, quotes, control
/// characters, extra lines and unknown algorithms are refused; the comment may
/// use only `A-Z a-z 0-9 @ . _ -`.
pub fn parse_public_key(input: &str) -> Result<PublicKeyLine> {
    let bad = |why: &str| ClusterError::Invalid(format!("public key: {why}"));
    let line = input.strip_suffix('\n').unwrap_or(input);
    if line.len() > 16 * 1024 {
        return Err(bad("too long"));
    }
    if line.bytes().any(|c| c.is_ascii_control() || !c.is_ascii()) {
        return Err(bad("must be one line of plain ASCII"));
    }
    let parts: Vec<&str> = line.split(' ').collect();
    let (alg, blob, comment) = match parts.as_slice() {
        [alg, blob] => (*alg, *blob, None),
        [alg, blob, comment] => (*alg, *blob, Some(*comment)),
        _ => {
            return Err(bad(
                "expected '<algorithm> <base64> [comment]' separated by single spaces",
            ))
        }
    };
    if !KEY_ALGS.contains(&alg) {
        return Err(bad("unknown algorithm, or the line starts with options"));
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(blob)
        .map_err(|_| bad("key data is not base64"))?;
    if raw.len() < 4 {
        return Err(bad("key data is too short"));
    }
    let n = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    if raw.get(4..4 + n) != Some(alg.as_bytes()) {
        return Err(bad("key data does not match its algorithm"));
    }
    if let Some(c) = comment {
        let ok = !c.is_empty()
            && c.len() <= 64
            && c.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'_' | b'-'));
        if !ok {
            return Err(bad("comment may use only A-Z a-z 0-9 @ . _ -"));
        }
    }
    Ok(PublicKeyLine {
        alg: alg.to_string(),
        blob: blob.to_string(),
        comment: comment.map(str::to_string),
    })
}

/// Check an absolute install directory that is safe to place inside a
/// double-quoted `command="…"` option and in shell commands without quoting.
pub fn validate_install_dir(dir: &str) -> Result<()> {
    let bad = |why: &str| ClusterError::Invalid(format!("install directory: {why}"));
    if !dir.starts_with('/') || dir.len() < 2 || dir.len() > 200 {
        return Err(bad("must be an absolute path of at most 200 characters"));
    }
    if !dir
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
    {
        return Err(bad("may use only A-Z a-z 0-9 / . _ -"));
    }
    if dir.ends_with('/')
        || dir[1..]
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(bad("must be a clean path without empty, '.' or '..' parts"));
    }
    Ok(())
}

fn validate_from(from: &str) -> Result<()> {
    let bad = || ClusterError::Invalid("from: must be one IP address or CIDR block".into());
    let (addr, prefix) = match from.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (from, None),
    };
    let ip: IpAddr = addr.parse().map_err(|_| bad())?;
    if let Some(p) = prefix {
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let ok = !p.is_empty()
            && p.len() <= 3
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| n <= max);
        if !ok {
            return Err(bad());
        }
    }
    Ok(())
}

fn validate_ports(ports: &RangeInclusive<u16>) -> Result<()> {
    let (lo, hi) = (*ports.start(), *ports.end());
    if lo < mn_gate_proto::PORT_MIN || lo > hi || u32::from(hi - lo) + 1 > MAX_GATE_PORTS {
        return Err(ClusterError::Invalid(format!(
            "gate ports: need a range of 1 to {MAX_GATE_PORTS} ports at or above {}",
            mn_gate_proto::PORT_MIN
        )));
    }
    Ok(())
}

/// The `authorized_keys` line for a spawn key whose workers are reached through
/// SSH port forwarding of exactly `ports` on the node's loopback:
///
/// ```text
/// restrict,port-forwarding,permitlisten="127.0.0.1:1",permitopen="127.0.0.1:18100",…,permitopen="127.0.0.1:18163",[from="<ip>",]command="<dir>/bin/mn-engine gate" ssh-ed25519 AAAA… [comment]
/// ```
///
/// `restrict` turns off pty, agent, X11 and port forwarding and `~/.ssh/rc`.
/// `port-forwarding` turns forwarding back on; the `permitopen` entries limit
/// local (-L) forwarding to the gate's ports on 127.0.0.1, and `permitlisten`
/// limits remote (-R) forwarding to loopback port 1, which a non-root user
/// cannot bind, so in effect none. `command` makes sshd run the gate whatever
/// the client asks for, including `sftp`, `scp` and a shell.
pub fn authorized_keys_line(
    pubkey: &str,
    install_dir_abs: &str,
    ports: RangeInclusive<u16>,
    from: Option<&str>,
) -> Result<String> {
    authorized_keys_line_opts(pubkey, install_dir_abs, Some(ports), from)
}

/// Like [`authorized_keys_line`]; with `forward_ports = None` no forwarding at
/// all is allowed (WireGuard nodes, where workers are reached over the VPN).
pub fn authorized_keys_line_opts(
    pubkey: &str,
    install_dir_abs: &str,
    forward_ports: Option<RangeInclusive<u16>>,
    from: Option<&str>,
) -> Result<String> {
    let key = parse_public_key(pubkey)?;
    validate_install_dir(install_dir_abs)?;
    let mut opts = vec!["restrict".to_string()];
    if let Some(ports) = forward_ports {
        validate_ports(&ports)?;
        opts.push("port-forwarding".to_string());
        // `port-forwarding` turns remote (-R) forwarding back on too, for any
        // port. sshd has no "none" here (it rejects the key), so remote
        // listening is limited to loopback port 1, which a non-root user
        // cannot bind. Checked against OpenSSH 10.
        opts.push(format!("permitlisten=\"{PERMITLISTEN_BLOCK}\""));
        for p in ports {
            opts.push(format!("permitopen=\"127.0.0.1:{p}\""));
        }
    }
    if let Some(f) = from {
        validate_from(f)?;
        opts.push(format!("from=\"{f}\""));
    }
    opts.push(format!("command=\"{install_dir_abs}/bin/mn-engine gate\""));
    Ok(format!("{} {}", opts.join(","), key.render()))
}

/// True when the `authorized_keys` line authorizes the key with this blob.
///
/// Options may contain quoted spaces, so the blob is matched as any
/// space-separated token; a base64 key blob cannot be mistaken for an option.
fn line_has_blob(line: &str, blob: &str) -> bool {
    let t = line.trim_start();
    !t.starts_with('#') && t.split([' ', '\t']).any(|tok| tok == blob)
}

fn is_gate_line(line: &str) -> bool {
    line.starts_with("restrict,") && line.contains("/bin/mn-engine gate\"")
}

/// Add `gate_line` (from [`authorized_keys_line`]) to an `authorized_keys` text.
///
/// - The same line already there: the text is returned unchanged.
/// - An older gate line for the same key: it is replaced.
/// - The key authorized in any other way: refused. sshd uses the first line
///   that matches a key, so a spawn key must not also be a normal login key.
pub fn add_authorized_key(existing: &str, gate_line: &str) -> Result<String> {
    if gate_line.contains(['\n', '\r']) || !is_gate_line(gate_line) {
        return Err(ClusterError::Invalid(
            "not a gate line from authorized_keys_line".into(),
        ));
    }
    let toks: Vec<&str> = gate_line.split(' ').collect();
    let blob = toks
        .iter()
        .position(|t| KEY_ALGS.contains(t))
        .and_then(|i| toks.get(i + 1))
        .ok_or_else(|| ClusterError::Invalid("gate line has no key".into()))?
        .to_string();
    let mut out: Vec<&str> = Vec::new();
    let mut present = false;
    for line in existing.lines() {
        if line_has_blob(line, &blob) {
            if line == gate_line {
                present = true;
                out.push(line);
            } else if is_gate_line(line) {
                // An older gate line for this key; dropped and replaced below.
            } else {
                return Err(ClusterError::Invalid(
                    "this key is already in authorized_keys without the gate restriction; use a dedicated spawn key".into(),
                ));
            }
        } else {
            out.push(line);
        }
    }
    if !present {
        out.push(gate_line);
    }
    let mut text = out.join("\n");
    text.push('\n');
    Ok(text)
}

/// Remove every line that authorizes `pubkey` from an `authorized_keys` text.
/// Other lines, comments and blank lines are kept as they are.
pub fn remove_line(authorized_keys_text: &str, pubkey: &str) -> String {
    let Ok(key) = parse_public_key(pubkey) else {
        return authorized_keys_text.to_string();
    };
    let kept: Vec<&str> = authorized_keys_text
        .lines()
        .filter(|l| !line_has_blob(l, &key.blob))
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        let mut text = kept.join("\n");
        text.push('\n');
        text
    }
}

// ---------------------------------------------------------- gate.json + plans

/// Limits written to `<install_dir>/gate.json`. `mn-engine gate` reads this
/// exact format and refuses unknown fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateInstallConfig {
    pub v: u32,
    pub bind: String,
    pub port_min: u16,
    pub port_max: u16,
    pub max_lease_s: u32,
    pub max_workers: u32,
    #[serde(default)]
    pub allow_root: bool,
    #[serde(default)]
    pub selftest: bool,
    #[serde(default)]
    pub worker_env: BTreeMap<String, String>,
}

impl GateInstallConfig {
    /// Pretty JSON for `gate.json`.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

/// Choices for [`plan_install_gate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateInstallOptions {
    pub ports: RangeInclusive<u16>,
    pub max_lease_s: u32,
    pub max_workers: u32,
    /// Pin the key to this client address (`from="…"`).
    pub from: Option<String>,
    /// Allow the gate to run as root on the node.
    pub allow_root: bool,
}

impl Default for GateInstallOptions {
    fn default() -> Self {
        Self {
            ports: DEFAULT_GATE_PORT_MIN..=DEFAULT_GATE_PORT_MAX,
            max_lease_s: DEFAULT_MAX_LEASE_S,
            max_workers: DEFAULT_MAX_WORKERS,
            from: None,
            allow_root: false,
        }
    }
}

fn gate_paths(node: &Node, probe: &NodeProbe) -> Result<(String, String)> {
    let home = probe
        .home_dir
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| ClusterError::Invalid("the node's home directory is unknown; probe it first".into()))?;
    validate_install_dir(home.trim_end_matches('/'))?;
    let dir = expand_install_dir(&node.install_dir, Some(home));
    validate_install_dir(&dir)?;
    let ak = format!("{}/.ssh/authorized_keys", home.trim_end_matches('/'));
    Ok((dir, ak))
}

/// Same environment the agent start uses for user-space Vulkan or `libgomp`.
fn worker_env(dir: &str, probe: &NodeProbe) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let start = crate::plan::plan_start_agent(dir, "127.0.0.1", 1, probe);
    let cmd = start.commands.first().cloned().unwrap_or_default();
    for tok in cmd.split(' ') {
        let tok = tok.trim_start_matches("--setenv=");
        for key in ["LD_LIBRARY_PATH", "VK_ICD_FILENAMES"] {
            if let Some(v) = tok.strip_prefix(&format!("{key}=")) {
                env.insert(key.to_string(), v.to_string());
            }
        }
    }
    env
}

/// Plan to turn on spawn-only mode on an installed node.
///
/// The plan writes `gate.json` (0600), checks it with `mn-engine gate-admin
/// check` using the user's normal key, and only then adds the restricted line
/// for the dedicated spawn key to `~/.ssh/authorized_keys`. Running it again
/// leaves the same result.
pub fn plan_install_gate(
    node: &Node,
    probe: &NodeProbe,
    pubkey: &str,
    opts: &GateInstallOptions,
) -> Result<Plan> {
    if !node.installed {
        return Err(ClusterError::Invalid(
            "install the node agent first; the gate is part of mn-engine".into(),
        ));
    }
    validate_ports(&opts.ports)?;
    if opts.max_lease_s == 0 || opts.max_lease_s > LEASE_MAX_S {
        return Err(ClusterError::Invalid("max lease out of range".into()));
    }
    if opts.max_workers == 0 || opts.max_workers > 32 {
        return Err(ClusterError::Invalid("max workers must be 1 to 32".into()));
    }
    let (dir, ak) = gate_paths(node, probe)?;
    let wireguard = node.transport == Transport::Wireguard;
    let bind = node.agent_listen_host().to_string();
    let forward = (!wireguard).then(|| opts.ports.clone());
    let line = authorized_keys_line_opts(pubkey, &dir, forward, opts.from.as_deref())?;

    let config = GateInstallConfig {
        v: 1,
        bind,
        port_min: *opts.ports.start(),
        port_max: *opts.ports.end(),
        max_lease_s: opts.max_lease_s,
        max_workers: opts.max_workers,
        allow_root: opts.allow_root,
        selftest: false,
        worker_env: worker_env(&dir, probe),
    };
    let ssh_dir = ak.trim_end_matches("/authorized_keys").to_string();

    Ok(Plan {
        commands: vec![
            format!("chmod go-w {dir} {dir}/bin {dir}/bin/mn-engine"),
            format!("install -d -m 0700 {dir}/workers"),
            format!("chmod 0600 {dir}/gate.json"),
            format!("{dir}/bin/mn-engine gate-admin check"),
            format!("install -d -m 0700 {ssh_dir}"),
        ],
        uploads: Vec::new(),
        edits: vec![
            FileEdit {
                phase: EditPhase::BeforeCommands,
                path: format!("{dir}/gate.json"),
                mode: 0o600,
                op: FileOp::Write {
                    content: config.to_json(),
                },
            },
            FileEdit {
                phase: EditPhase::AfterCommands,
                path: ak,
                mode: 0o600,
                op: FileOp::AddAuthorizedKey { line },
            },
        ],
    })
}

/// Plan to turn spawn-only mode off: remove the key line first, so no new
/// spawn can start, then stop every worker and delete the gate's files.
pub fn plan_remove_gate(node: &Node, probe: &NodeProbe, pubkey: &str) -> Result<Plan> {
    parse_public_key(pubkey)?;
    let (dir, ak) = gate_paths(node, probe)?;
    Ok(Plan {
        commands: vec![
            format!("if [ -x {dir}/bin/mn-engine ] && [ -f {dir}/gate.json ]; then {dir}/bin/mn-engine gate-admin stop-all; fi"),
            format!("rm -rf {dir}/workers"),
            format!("rm -f {dir}/gate.json {dir}/gate.lock"),
        ],
        uploads: Vec::new(),
        edits: vec![FileEdit {
            phase: EditPhase::BeforeCommands,
            path: ak,
            mode: 0o600,
            op: FileOp::RemoveAuthorizedKey {
                pubkey: pubkey.trim().to_string(),
            },
        }],
    })
}

// ------------------------------------------------------------------ replies

/// Reply to a successful `spawn`. The token is the worker's bearer token for
/// its HTTP API; keep it out of logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnReply {
    pub worker: WorkerId,
    pub port: u16,
    pub token: String,
    /// Lease end, milliseconds since the Unix epoch.
    pub expires_ms: u64,
}

impl SpawnReply {
    /// Check the reply answers `req`: same worker, same port, and an expiry no
    /// later than the lease asked for (plus `slack_ms` for clock skew).
    pub fn check_against(&self, req: &GateRequest, now_ms: u64, slack_ms: u64) -> Result<()> {
        let GateRequest::Spawn {
            worker,
            port,
            lease_s,
            ..
        } = req
        else {
            return Err(ClusterError::Invalid("not a spawn request".into()));
        };
        if &self.worker != worker || self.port != *port {
            return Err(ClusterError::Invalid(
                "gate reply does not match the request".into(),
            ));
        }
        let latest = now_ms + u64::from(*lease_s) * 1000 + slack_ms;
        if self.expires_ms > latest {
            return Err(ClusterError::Invalid(
                "gate reply has a longer lease than asked for".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSpawnReply {
    v: u32,
    worker: String,
    port: u16,
    token: String,
    expires: u64,
}

/// Exactly one line of at most `cap` bytes, with an optional final newline.
fn one_line(stdout: &str, cap: usize) -> Result<&str> {
    if stdout.len() > cap {
        return Err(ClusterError::Invalid("gate reply is too large".into()));
    }
    let line = stdout.strip_suffix('\n').unwrap_or(stdout);
    if line.is_empty() || line.contains(['\n', '\r']) {
        return Err(ClusterError::Invalid(
            "gate reply must be exactly one line".into(),
        ));
    }
    Ok(line)
}

fn worker_from(s: &str) -> Result<WorkerId> {
    WorkerId::new(s).map_err(|e| ClusterError::Invalid(format!("gate reply: {e}")))
}

/// Parse the stdout of a successful `spawn`.
pub fn parse_reply(stdout: &str) -> Result<SpawnReply> {
    let line = one_line(stdout, MAX_REPLY_BYTES)?;
    let raw: RawSpawnReply = serde_json::from_str(line)
        .map_err(|e| ClusterError::Invalid(format!("gate reply: {e}")))?;
    if raw.v != 1 {
        return Err(ClusterError::Invalid("gate reply: unsupported version".into()));
    }
    if raw.token.len() != 64 || !raw.token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(ClusterError::Invalid(
            "gate reply: token must be 64 lowercase hex characters".into(),
        ));
    }
    if raw.port < mn_gate_proto::PORT_MIN {
        return Err(ClusterError::Invalid("gate reply: port out of range".into()));
    }
    Ok(SpawnReply {
        worker: worker_from(&raw.worker)?,
        port: raw.port,
        token: raw.token,
        expires_ms: raw.expires,
    })
}

/// One worker in a `status` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateWorker {
    pub worker: WorkerId,
    pub model: ModelId,
    pub ctx: u32,
    pub port: u16,
    pub started_ms: u64,
    pub expires_ms: u64,
}

/// Reply to `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateStatus {
    pub workers: Vec<GateWorker>,
    pub max_workers: u32,
    pub port_min: u16,
    pub port_max: u16,
    pub max_lease_s: u32,
    /// The node's clock, for skew checks.
    pub now_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGateWorker {
    worker: String,
    model: String,
    ctx: u32,
    port: u16,
    started: u64,
    expires: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGateStatus {
    v: u32,
    workers: Vec<RawGateWorker>,
    max_workers: u32,
    port_min: u16,
    port_max: u16,
    max_lease_s: u32,
    now: u64,
}

/// Parse the stdout of `status`.
pub fn parse_status(stdout: &str) -> Result<GateStatus> {
    let line = one_line(stdout, MAX_STATUS_BYTES)?;
    let raw: RawGateStatus = serde_json::from_str(line)
        .map_err(|e| ClusterError::Invalid(format!("gate status: {e}")))?;
    if raw.v != 1 {
        return Err(ClusterError::Invalid("gate status: unsupported version".into()));
    }
    if raw.workers.len() > 32 || raw.port_min > raw.port_max {
        return Err(ClusterError::Invalid("gate status: implausible values".into()));
    }
    let mut workers = Vec::with_capacity(raw.workers.len());
    for w in raw.workers {
        if !(CTX_MIN..=CTX_MAX).contains(&w.ctx) || w.port < raw.port_min || w.port > raw.port_max
        {
            return Err(ClusterError::Invalid("gate status: worker out of range".into()));
        }
        workers.push(GateWorker {
            worker: worker_from(&w.worker)?,
            model: ModelId::new(&w.model)
                .map_err(|e| ClusterError::Invalid(format!("gate status: {e}")))?,
            ctx: w.ctx,
            port: w.port,
            started_ms: w.started,
            expires_ms: w.expires,
        });
    }
    Ok(GateStatus {
        workers,
        max_workers: raw.max_workers,
        port_min: raw.port_min,
        port_max: raw.port_max,
        max_lease_s: raw.max_lease_s,
        now_ms: raw.now,
    })
}

/// A parsed gate answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateReply {
    Spawned(SpawnReply),
    Stopped { worker: WorkerId, stopped: bool },
    Status(GateStatus),
    Pong { engine: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStop {
    v: u32,
    worker: String,
    stopped: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPong {
    v: u32,
    pong: bool,
    engine: String,
}

/// Turn the exit code and output of one gate call into a reply or an error.
/// The node's stderr is cut to one short printable line before it is shown.
pub fn parse_gate_output(
    req: &GateRequest,
    exit_code: Option<u32>,
    stdout: &str,
    stderr: &str,
) -> Result<GateReply> {
    let msg: String = stderr
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    match exit_code {
        Some(GATE_EXIT_OK) => {}
        Some(GATE_EXIT_REFUSED) => {
            return Err(ClusterError::Invalid(format!("gate refused the request: {msg}")))
        }
        Some(GATE_EXIT_DENIED) => {
            return Err(ClusterError::Invalid(format!("gate denied the request: {msg}")))
        }
        Some(code) => {
            return Err(ClusterError::Invalid(format!("gate failed (exit {code}): {msg}")))
        }
        None => return Err(ClusterError::Invalid("gate call ended without an exit code".into())),
    }
    let bad = |e: serde_json::Error| ClusterError::Invalid(format!("gate reply: {e}"));
    match req {
        GateRequest::Spawn { .. } => {
            let reply = parse_reply(stdout)?;
            reply.check_against(req, now_ms(), 120_000)?;
            Ok(GateReply::Spawned(reply))
        }
        GateRequest::Stop { worker } => {
            let raw: RawStop = serde_json::from_str(one_line(stdout, MAX_REPLY_BYTES)?).map_err(bad)?;
            if raw.v != 1 || raw.worker != worker.as_str() {
                return Err(ClusterError::Invalid("gate reply does not match the request".into()));
            }
            Ok(GateReply::Stopped {
                worker: worker.clone(),
                stopped: raw.stopped,
            })
        }
        GateRequest::Status { worker } => {
            let status = parse_status(stdout)?;
            if let Some(w) = worker {
                if status.workers.iter().any(|s| &s.worker != w) {
                    return Err(ClusterError::Invalid("gate reply does not match the request".into()));
                }
            }
            Ok(GateReply::Status(status))
        }
        GateRequest::Ping => {
            let raw: RawPong = serde_json::from_str(one_line(stdout, MAX_REPLY_BYTES)?).map_err(bad)?;
            let engine_ok = !raw.engine.is_empty()
                && raw.engine.len() <= 32
                && raw.engine.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
            if raw.v != 1 || !raw.pong || !engine_ok {
                return Err(ClusterError::Invalid("gate reply: bad ping answer".into()));
            }
            Ok(GateReply::Pong { engine: raw.engine })
        }
    }
}

// ------------------------------------------------------------------- policy

/// A worker the app believes is running, for [`SpawnPolicy::check`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveWorker {
    pub node_id: String,
    pub worker: String,
    pub model: String,
    pub port: u16,
}

/// Limits checked on this machine before any request goes to a node. The node
/// enforces its own `gate.json` limits as well.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnPolicy {
    pub max_workers_per_host: u32,
    pub max_total: u32,
    pub max_lease_s: u32,
    /// Empty means no model may be spawned.
    pub allowed_models: Vec<String>,
    /// Ask the user before each spawn (the app shows the request text).
    pub require_user_approval: bool,
}

impl Default for SpawnPolicy {
    fn default() -> Self {
        Self {
            max_workers_per_host: DEFAULT_MAX_WORKERS,
            max_total: 4,
            max_lease_s: DEFAULT_MAX_LEASE_S,
            allowed_models: Vec::new(),
            require_user_approval: true,
        }
    }
}

impl SpawnPolicy {
    /// Check a request for `node_id` against the policy and the workers already running.
    pub fn check(
        &self,
        node_id: &str,
        req: &GateRequest,
        current: &[ActiveWorker],
    ) -> std::result::Result<(), String> {
        let GateRequest::Spawn {
            worker,
            model,
            port,
            lease_s,
            ..
        } = req
        else {
            // stop, status and ping change nothing that needs a limit.
            return Ok(());
        };
        if !self.allowed_models.iter().any(|m| m == model.as_str()) {
            return Err(format!("model {model} is not allowed by the spawn policy"));
        }
        if *lease_s > self.max_lease_s {
            return Err(format!(
                "lease of {lease_s} s is longer than the policy's {} s",
                self.max_lease_s
            ));
        }
        let on_host: Vec<&ActiveWorker> =
            current.iter().filter(|w| w.node_id == node_id).collect();
        if on_host.iter().any(|w| w.worker == worker.as_str()) {
            return Err(format!("worker {worker} already runs on this node"));
        }
        if on_host.iter().any(|w| w.port == *port) {
            return Err(format!("port {port} is already used by a worker on this node"));
        }
        if on_host.len() as u64 >= u64::from(self.max_workers_per_host) {
            return Err(format!(
                "this node already runs {} workers (policy limit {})",
                on_host.len(),
                self.max_workers_per_host
            ));
        }
        if current.len() as u64 >= u64::from(self.max_total) {
            return Err(format!(
                "{} workers run across the cluster (policy limit {})",
                current.len(),
                self.max_total
            ));
        }
        Ok(())
    }
}

/// Lowest port in `ports` not used by a worker on `node_id`.
pub fn free_port(node_id: &str, ports: RangeInclusive<u16>, current: &[ActiveWorker]) -> Option<u16> {
    ports.into_iter().find(|p| {
        !current
            .iter()
            .any(|w| w.node_id == node_id && w.port == *p)
    })
}

/// Audit entry for a gate call. Only the request text is recorded; replies
/// (which carry tokens) never are.
pub fn audit_entry(node_id: &str, req: &GateRequest, outcome: &str) -> AuditEntry {
    AuditEntry {
        ts_ms: now_ms(),
        node_id: node_id.to_string(),
        action: format!("gate_{}", req.verb()),
        commands: vec![req.wire()],
        outcome: outcome.to_string(),
    }
}

/// Short outcome text for [`audit_entry`], without the token.
pub fn outcome_text(result: &Result<GateReply>) -> String {
    match result {
        Ok(GateReply::Spawned(r)) => format!("ok: worker {} on port {} until {}", r.worker, r.port, r.expires_ms),
        Ok(GateReply::Stopped { worker, stopped }) => format!("ok: worker {worker} stopped={stopped}"),
        Ok(GateReply::Status(s)) => format!("ok: {} workers", s.workers.len()),
        Ok(GateReply::Pong { engine }) => format!("ok: pong {engine}"),
        Err(e) => format!("error: {e}"),
    }
}

#[cfg(test)]
mod tests;
