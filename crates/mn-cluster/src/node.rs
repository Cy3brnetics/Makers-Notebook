//! Node records, `<app data>/cluster/nodes.json` persistence, and JSONL audit log (ADR 0025 §§ 1, 8).

use crate::lease::Lease;
use crate::probe::NodeProbe;
use crate::{ClusterError, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Default loopback/WireGuard TCP port for the remote node agent.
pub const DEFAULT_AGENT_PORT: u16 = 39290;

/// Default installation root on the remote node.
pub const DEFAULT_INSTALL_DIR: &str = "~/.local/share/makers-notebook-node";

fn default_agent_port() -> u16 {
    DEFAULT_AGENT_PORT
}

fn default_install_dir() -> String {
    DEFAULT_INSTALL_DIR.to_string()
}

/// Encrypted transport linking this machine to the remote node agent (ADR 0025 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    #[default]
    Ssh,
    Wireguard,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Wireguard => "wireguard",
        }
    }
}

/// Persisted node record in `<app data>/cluster/nodes.json` (ADR 0025 §1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub host_profile_id: String,
    #[serde(default)]
    pub transport: Transport,
    #[serde(default = "default_agent_port")]
    pub agent_port: u16,
    #[serde(default = "default_install_dir")]
    pub install_dir: String,
    #[serde(default)]
    pub lease: Lease,
    #[serde(default)]
    pub probe: Option<NodeProbe>,
    #[serde(default)]
    pub models_wanted: Vec<String>,
    #[serde(default)]
    pub rpc: bool,
    /// Optional local private key path (e.g. `~/.ssh/id_ed25519`) when the user
    /// selects "Use my SSH key file" instead of a vault key. Passphrases are never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// Allocated WireGuard IPv4 address (`10.77.0.x`), when VPN is configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_ip: Option<String>,
    /// Node's WireGuard public key (base64), when VPN is configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_public_key: Option<String>,
    /// True once `cluster_install` has installed the agent on this node.
    #[serde(default)]
    pub installed: bool,
    /// True once the spawn gate (its restricted SSH key) is installed; without
    /// it the gate's key is not authorized and every gate call fails to log in.
    #[serde(default)]
    pub gate_installed: bool,
}

impl Node {
    /// Construct a new node record with default transport (`ssh`), port (`39290`),
    /// install directory (`~/.local/share/makers-notebook-node`), and exit lease.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        host_profile_id: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            host_profile_id: host_profile_id.into(),
            transport: Transport::Ssh,
            agent_port: DEFAULT_AGENT_PORT,
            install_dir: DEFAULT_INSTALL_DIR.to_string(),
            lease: Lease::default(),
            probe: None,
            models_wanted: Vec::new(),
            rpc: false,
            key_path: None,
            wg_ip: None,
            wg_public_key: None,
            installed: false,
            gate_installed: false,
        }
    }

    /// Address the node agent binds to on the remote host (`127.0.0.1` for SSH
    /// tunnel, or the node's `10.77.0.x` address for WireGuard).
    pub fn agent_listen_host(&self) -> &str {
        match (self.transport, self.wg_ip.as_deref()) {
            (Transport::Wireguard, Some(ip)) if !ip.trim().is_empty() => ip.trim(),
            _ => "127.0.0.1",
        }
    }
}

/// Persistent JSON store over `<app data>/cluster/nodes.json`.
#[derive(Debug, Clone)]
pub struct NodeStore {
    path: PathBuf,
}

impl NodeStore {
    /// Wrap an explicit `nodes.json` file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Create a store rooted at `<app data>/cluster/nodes.json`.
    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("cluster").join("nodes.json"))
    }

    /// Path to `nodes.json`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Directory containing `nodes.json` (`<app data>/cluster`).
    pub fn cluster_dir(&self) -> PathBuf {
        self.path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Path to `<app data>/cluster/<node_id>.token`.
    pub fn token_path(&self, node_id: &str) -> PathBuf {
        self.cluster_dir().join(format!("{node_id}.token"))
    }

    /// Path to `<app data>/cluster/audit.jsonl`.
    pub fn audit_path(&self) -> PathBuf {
        self.cluster_dir().join("audit.jsonl")
    }

    /// Load all saved node records (returns an empty vector when the file does not exist).
    pub fn load(&self) -> Result<Vec<Node>> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&self.path)?;
        let nodes: Vec<Node> = serde_json::from_slice(&bytes)?;
        Ok(nodes)
    }

    /// Atomically save the node list to `nodes.json`.
    pub fn save(&self, nodes: &[Node]) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(nodes)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, &json)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// Look up a single node by id.
    pub fn get(&self, id: &str) -> Result<Option<Node>> {
        Ok(self.load()?.into_iter().find(|n| n.id == id))
    }

    /// Insert or update a node record and persist `nodes.json`.
    pub fn upsert(&self, node: Node) -> Result<Node> {
        if node.id.trim().is_empty() {
            return Err(ClusterError::Invalid("node id must not be empty".into()));
        }
        let mut nodes = self.load()?;
        match nodes.iter_mut().find(|n| n.id == node.id) {
            Some(existing) => *existing = node.clone(),
            None => nodes.push(node.clone()),
        }
        self.save(&nodes)?;
        Ok(node)
    }

    /// Remove a node record by id; returns `true` if a record was removed.
    pub fn remove(&self, id: &str) -> Result<bool> {
        let mut nodes = self.load()?;
        let before = nodes.len();
        nodes.retain(|n| n.id != id);
        let removed = nodes.len() != before;
        if removed {
            self.save(&nodes)?;
        }
        Ok(removed)
    }
}

/// One line in `<app data>/cluster/audit.jsonl` (ADR 0025 §8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts_ms: u64,
    pub node_id: String,
    pub action: String,
    pub commands: Vec<String>,
    pub outcome: String,
}

/// Redact any bearer tokens or WireGuard private keys that might appear in text
/// before writing to `audit.jsonl`.
pub fn scrub_secrets(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("PrivateKey") && trimmed.contains('=') {
            out.push("PrivateKey = [REDACTED]".to_string());
            continue;
        }
        let mut s = line.to_string();
        for prefix in ["Bearer ", "bearer "] {
            if let Some(idx) = s.find(prefix) {
                let start = idx + prefix.len();
                let end = s[start..]
                    .find(|c: char| c.is_whitespace() || c == '\'' || c == '"')
                    .map(|rel| start + rel)
                    .unwrap_or(s.len());
                s.replace_range(start..end, "[REDACTED]");
            }
        }
        out.push(s);
    }
    out.join("\n")
}

/// Append an [`AuditEntry`] to `<cluster_dir>/audit.jsonl`, scrubbing any secret material.
pub fn append_audit(cluster_dir: &Path, entry: &AuditEntry) -> Result<()> {
    fs::create_dir_all(cluster_dir)?;
    let scrubbed = AuditEntry {
        ts_ms: entry.ts_ms,
        node_id: entry.node_id.clone(),
        action: entry.action.clone(),
        commands: entry.commands.iter().map(|c| scrub_secrets(c)).collect(),
        outcome: scrub_secrets(&entry.outcome),
    };
    let mut line = serde_json::to_string(&scrubbed)?;
    line.push('\n');
    let path = cluster_dir.join("audit.jsonl");
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_store_crud_and_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let store = NodeStore::in_data_dir(tmp.path());
        assert!(store.load().unwrap().is_empty());

        let mut n1 = Node::new("node-1", "Rocky RX580", "h-rocky");
        assert_eq!(n1.transport, Transport::Ssh);
        assert_eq!(n1.agent_port, DEFAULT_AGENT_PORT);
        assert_eq!(n1.install_dir, DEFAULT_INSTALL_DIR);
        assert_eq!(n1.agent_listen_host(), "127.0.0.1");

        store.upsert(n1.clone()).unwrap();
        assert_eq!(store.load().unwrap().len(), 1);
        assert_eq!(store.get("node-1").unwrap(), Some(n1.clone()));

        n1.transport = Transport::Wireguard;
        n1.wg_ip = Some("10.77.0.2".into());
        n1.models_wanted = vec!["Qwen3.5-9B:UD-Q4_K_XL".into()];
        store.upsert(n1.clone()).unwrap();
        assert_eq!(n1.agent_listen_host(), "10.77.0.2");

        let loaded = store.get("node-1").unwrap().unwrap();
        assert_eq!(loaded.transport, Transport::Wireguard);
        assert_eq!(loaded.models_wanted, vec!["Qwen3.5-9B:UD-Q4_K_XL"]);

        assert!(store.remove("node-1").unwrap());
        assert!(!store.remove("node-1").unwrap());
        assert!(store.load().unwrap().is_empty());
    }

    #[test]
    fn audit_log_appends_jsonl_and_scrubs_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = AuditEntry {
            ts_ms: 123456,
            node_id: "node-1".into(),
            action: "install".into(),
            commands: vec![
                "curl -H 'Authorization: Bearer supersecrettoken123' http://127.0.0.1:39290/node"
                    .into(),
                "PrivateKey = aabbccddeeff==".into(),
            ],
            outcome: "ok (Bearer tok999)".into(),
        };
        append_audit(tmp.path(), &entry).unwrap();

        let text = fs::read_to_string(tmp.path().join("audit.jsonl")).unwrap();
        assert!(!text.contains("supersecrettoken123"));
        assert!(!text.contains("aabbccddeeff=="));
        assert!(!text.contains("tok999"));
        let parsed: AuditEntry = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(parsed.node_id, "node-1");
        assert!(parsed.commands[0].contains("Bearer [REDACTED]"));
        assert_eq!(parsed.commands[1], "PrivateKey = [REDACTED]");
    }
}
