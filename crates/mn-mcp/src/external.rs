//! User-configured external MCP servers (`.maker/config.json` ->
//! `ai.mcp_servers`), exposed through the gateway as `server__tool`.
//!
//! An entry is either local (`command`, `args`, `env`: a stdio child
//! process) or remote (`url`, optional `headers` and `transport`:
//! `"http"` for Streamable HTTP, `"sse"` for the older HTTP+SSE transport,
//! default: try Streamable HTTP, then fall back). A remote server's bearer
//! token is never read from the config: it comes from the app's credential
//! store (OS keychain) under `mcp:<url>`, so a token is bound to the URL it
//! was saved for.
//!
//! Servers are only started on an explicit user action: opening a project
//! must never execute commands named in that project's config.

use crate::client::{ClientOptions, McpClient, Root, RootsFn};
use crate::http::{check_url, HttpOptions, HttpTransport};
use crate::tool::*;
use crate::Gateway;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Endpoint {
    Stdio { command: String, args: Vec<String>, env: Vec<(String, String)> },
    Remote { url: String, headers: Vec<(String, String)>, transport: HttpTransport },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub name: String,
    pub endpoint: Endpoint,
    /// Remote tool names (un-namespaced) the user marks read-only.
    pub read_only_tools: Vec<String>,
}

impl ServerConfig {
    /// Credential-store name of a remote server's bearer token.
    pub fn token_key(&self) -> Option<String> {
        match &self.endpoint {
            Endpoint::Remote { url, .. } => Some(format!("mcp:{url}")),
            Endpoint::Stdio { .. } => None,
        }
    }
}

/// Parse `ai.mcp_servers` (array of objects). Invalid entries are reported,
/// not silently dropped.
pub fn parse_configs(ai: Option<&Value>) -> (Vec<ServerConfig>, Vec<String>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for (i, e) in ai.and_then(|a| a.get("mcp_servers")).and_then(Value::as_array).into_iter().flatten().enumerate() {
        let name = e.get("name").and_then(Value::as_str).unwrap_or("");
        let command = e.get("command").and_then(Value::as_str).unwrap_or("");
        let url = e.get("url").and_then(Value::as_str).unwrap_or("").trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || name.contains("__") {
            bad.push(format!("mcp_servers[{i}]: name must be [A-Za-z0-9_-] without \"__\""));
            continue;
        }
        let strs = |k: &str| -> Vec<String> { e.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
        let map = |k: &str| -> Vec<(String, String)> { e.get(k).and_then(Value::as_object).into_iter().flatten().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect() };
        let endpoint = match (command.is_empty(), url.is_empty()) {
            (false, true) => Endpoint::Stdio { command: command.into(), args: strs("args"), env: map("env") },
            (true, false) => {
                if let Err(why) = check_url(url) {
                    bad.push(format!("mcp_servers[{i}] ({name}): {why}"));
                    continue;
                }
                let headers = map("headers");
                if let Some((h, _)) = headers.iter().find(|(h, _)| h.eq_ignore_ascii_case("authorization") || h.eq_ignore_ascii_case("cookie")) {
                    bad.push(format!("mcp_servers[{i}] ({name}): don't put the \"{h}\" header in the config; save the token in the app's credential store instead"));
                    continue;
                }
                let transport = match e.get("transport").and_then(Value::as_str).unwrap_or("") {
                    "" | "auto" => HttpTransport::Auto,
                    "http" | "streamable-http" => HttpTransport::Streamable,
                    "sse" => HttpTransport::Sse,
                    t => {
                        bad.push(format!("mcp_servers[{i}] ({name}): unknown transport \"{t}\" (http, sse or auto)"));
                        continue;
                    }
                };
                Endpoint::Remote { url: url.into(), headers, transport }
            }
            (false, false) => {
                bad.push(format!("mcp_servers[{i}] ({name}): give either \"command\" (local) or \"url\" (remote), not both"));
                continue;
            }
            (true, true) => {
                bad.push(format!("mcp_servers[{i}] ({name}): needs \"command\" (local server) or \"url\" (remote server)"));
                continue;
            }
        };
        ok.push(ServerConfig { name: name.into(), endpoint, read_only_tools: strs("read_only_tools") });
    }
    (ok, bad)
}

/// A local path as a `file://` URI.
fn file_uri(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = if s.starts_with('/') { s } else { format!("/{s}") };
    let mut out = String::from("file://");
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What a server may be told about (`roots/list`), following the project's
/// privacy firewall (`ai.context_boundary`): with a whitelist, only the
/// whitelisted directories (`dir/**` entries) whose files it permits; with only a blacklist, the top-level
/// directories it doesn't deny; otherwise the project root. Roots are
/// advisory: a local server runs with the user's own file access.
pub fn roots_for(root: &Path, ai: Option<&Value>) -> Vec<Root> {
    let Ok(policy) = mn_privacy::Policy::from_ai_config(ai) else { return Vec::new() };
    let cb = ai.and_then(|a| a.get("context_boundary"));
    let list = |k: &str| -> Vec<String> { cb.and_then(|c| c.get(k)).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
    let (white, black) = (list("whitelist"), list("blacklist"));
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir_root = |rel: &str| -> Option<Root> {
        let p = root.join(rel);
        (p.is_dir() && policy.permits(&format!("{rel}/x"))).then(|| Root { uri: file_uri(&p), name: name(&p) })
    };
    if !white.is_empty() {
        let mut out: Vec<Root> = white
            .iter()
            .map(|w| w.trim_start_matches("./").trim_end_matches("/**").trim_end_matches('/').to_string())
            .filter(|w| !w.is_empty() && !w.contains(['*', '?', '[', '{']))
            .filter_map(|w| dir_root(&w))
            .collect();
        out.dedup();
        return out;
    }
    if !black.is_empty() {
        let mut out: Vec<Root> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| !n.starts_with('.'))
            .filter_map(|n| dir_root(&n))
            .collect();
        out.sort_by(|a, b| a.uri.cmp(&b.uri));
        return out;
    }
    vec![Root { uri: file_uri(root), name: name(root) }]
}

/// Looks up a secret by credential-store name (`mcp:<url>`).
pub type TokenSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct ServerStatus {
    pub name: String,
    /// The command (local) or URL (remote), for display.
    pub command: String,
    /// stdio | http | sse (remote servers say "http" until connected).
    pub transport: String,
    pub url: Option<String>,
    /// Remote servers: the credential-store name of the bearer token, and whether one is saved.
    pub token_key: Option<String>,
    pub has_token: bool,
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
    tokens: Mutex<Option<TokenSource>>,
    /// The project's `ai` config section, for the privacy firewall.
    privacy: Arc<Mutex<Option<Value>>>,
}

impl ExternalServers {
    /// Where remote servers' bearer tokens come from (the app's credential store).
    pub fn set_token_source(&self, f: TokenSource) {
        *self.tokens.lock().unwrap() = Some(f);
    }

    /// The open project's `ai` config (privacy firewall for `roots/list`).
    pub fn set_privacy(&self, ai: Option<Value>) {
        *self.privacy.lock().unwrap() = ai;
    }

    fn roots_fn(&self, gw: &Gateway) -> RootsFn {
        let privacy = self.privacy.clone();
        let root = gw.project_root();
        Arc::new(move || root.as_deref().map(|r| roots_for(r, privacy.lock().unwrap().as_ref())).unwrap_or_default())
    }

    /// What `roots/list` answers right now.
    pub fn roots_now(&self, gw: &Gateway) -> Vec<Root> {
        self.roots_fn(gw)()
    }

    fn token(&self, cfg: &ServerConfig) -> Option<String> {
        let key = cfg.token_key()?;
        self.tokens.lock().unwrap().as_ref().and_then(|f| f(&key))
    }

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
        let opts = ClientOptions { roots: Some(self.roots_fn(gw)) };
        let client = match &cfg.endpoint {
            Endpoint::Stdio { command, args, env } => McpClient::spawn_stdio_with(command, args, env, Duration::from_secs(20), opts),
            Endpoint::Remote { url, headers, transport } => {
                let http = HttpOptions { headers: headers.clone(), bearer: self.token(&cfg), transport: *transport };
                McpClient::connect_http(url, http, Duration::from_secs(20), opts)
            }
        };
        let result = client.and_then(|c| {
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
                    spec.group = "external".to_string();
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
                let (command, transport, url) = match &e.cfg.endpoint {
                    Endpoint::Stdio { command, .. } => (command.clone(), "stdio".to_string(), None),
                    Endpoint::Remote { url, transport, .. } => {
                        let t = e.client.as_ref().map(|c| c.transport()).unwrap_or(if *transport == HttpTransport::Sse { "sse" } else { "http" });
                        (url.clone(), t.to_string(), Some(url.clone()))
                    }
                };
                let token_key = e.cfg.token_key();
                let has_token = token_key.is_some() && self.token(&e.cfg).is_some();
                ServerStatus { name: e.cfg.name.clone(), command, transport, url, token_key, has_token, state: state.into(), tools: e.tools, error: e.error.clone() }
            })
            .collect()
    }
}
