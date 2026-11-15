//! User-configured external MCP servers (`.maker/config.json` ->
//! `ai.mcp_servers`), exposed through the gateway as `server__tool`.
//!
//! Servers are only started on an explicit user action: opening a project
//! must never execute commands named in that project's config.
//! Streamable-HTTP servers are not supported yet (stdio only).

use crate::client::McpClient;
use crate::tool::*;
use crate::Gateway;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Remote tool names (un-namespaced) the user marks read-only.
    pub read_only_tools: Vec<String>,
}

/// Parse `ai.mcp_servers` (array of objects). Invalid entries are reported,
/// not silently dropped.
pub fn parse_configs(ai: Option<&Value>) -> (Vec<ServerConfig>, Vec<String>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for (i, e) in ai.and_then(|a| a.get("mcp_servers")).and_then(Value::as_array).into_iter().flatten().enumerate() {
        let name = e.get("name").and_then(Value::as_str).unwrap_or("");
        let command = e.get("command").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || name.contains("__") {
            bad.push(format!("mcp_servers[{i}]: name must be [A-Za-z0-9_-] without \"__\""));
            continue;
        }
        if command.is_empty() {
            bad.push(format!("mcp_servers[{i}] ({name}): only stdio servers (\"command\") are supported"));
            continue;
        }
        let strs = |k: &str| -> Vec<String> { e.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
        let env = e
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
            .collect();
        ok.push(ServerConfig { name: name.into(), command: command.into(), args: strs("args"), env, read_only_tools: strs("read_only_tools") });
    }
    (ok, bad)
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerStatus {
    pub name: String,
    pub command: String,
    /// configured | connected | error | exited
    pub state: String,
    pub tools: usize,
    pub error: Option<String>,
}

struct Entry {
    cfg: ServerConfig,
    client: Option<Arc<McpClient>>,
    tools: usize,
    error: Option<String>,
}

#[derive(Default)]
pub struct ExternalServers {
    entries: Mutex<BTreeMap<String, Entry>>,
}

impl ExternalServers {
    /// Replace the configured set (stops servers that are no longer configured
    /// or whose definition changed). Nothing is started.
    pub fn configure(&self, gw: &Gateway, configs: Vec<ServerConfig>) {
        let mut e = self.entries.lock().unwrap();
        let keep: Vec<_> = e.iter().filter(|(k, v)| configs.iter().any(|c| &c.name == *k && c == &v.cfg)).map(|(k, _)| k.clone()).collect();
        for k in e.keys().filter(|k| !keep.contains(k)).cloned().collect::<Vec<_>>() {
            gw.unregister_prefix(&format!("{k}__"));
            e.remove(&k);
        }
        for c in configs {
            e.entry(c.name.clone()).or_insert(Entry { cfg: c, client: None, tools: 0, error: None });
        }
    }

    /// Start one configured server and register its tools. Returns the tool count.
    pub fn connect(&self, gw: &Gateway, name: &str) -> Result<usize, String> {
        let cfg = self.entries.lock().unwrap().get(name).map(|e| e.cfg.clone()).ok_or_else(|| format!("no configured MCP server \"{name}\""))?;
        gw.unregister_prefix(&format!("{name}__"));
        let result = McpClient::spawn_stdio(&cfg.command, &cfg.args, &cfg.env, Duration::from_secs(20)).and_then(|c| {
            let tools = c.list_tools()?;
            Ok((c, tools))
        });
        let mut entries = self.entries.lock().unwrap();
        let entry = entries.get_mut(name).ok_or("server removed while connecting")?;
        match result {
            Err(e) => {
                entry.client = None;
                entry.tools = 0;
                entry.error = Some(e.clone());
                Err(e)
            }
            Ok((client, tools)) => {
                let n = tools.len();
                for t in tools {
                    let safety = if cfg.read_only_tools.contains(&t.name) { Safety::ReadOnly } else { Safety::StateChanging };
                    let remote = t.name.clone();
                    let c = client.clone();
                    let mut spec = ToolSpec::new(
                        format!("{name}__{}", t.name),
                        format!("[external MCP server \"{name}\"] {}", t.description),
                        t.input_schema,
                        safety,
                        move |args| c.call_tool(&remote, args).map_err(ToolError::Failed),
                    );
                    spec.device = DeviceRef::Fixed(name.to_string());
                    spec.source = Source::External(name.to_string());
                    gw.register(spec);
                }
                entry.client = Some(client);
                entry.tools = n;
                entry.error = None;
                Ok(n)
            }
        }
    }

    pub fn disconnect(&self, gw: &Gateway, name: &str) {
        gw.unregister_prefix(&format!("{name}__"));
        if let Some(e) = self.entries.lock().unwrap().get_mut(name) {
            e.client = None;
            e.tools = 0;
        }
    }

    pub fn status(&self) -> Vec<ServerStatus> {
        self.entries
            .lock()
            .unwrap()
            .values()
            .map(|e| {
                let state = match (&e.client, &e.error) {
                    (Some(c), _) if c.is_alive() => "connected",
                    (Some(_), _) => "exited",
                    (None, Some(_)) => "error",
                    _ => "configured",
                };
                ServerStatus { name: e.cfg.name.clone(), command: e.cfg.command.clone(), state: state.into(), tools: e.tools, error: e.error.clone() }
            })
            .collect()
    }
}
