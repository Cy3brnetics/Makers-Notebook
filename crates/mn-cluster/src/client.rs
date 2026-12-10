//! Typed blocking HTTP client for the remote `mn-engine agent` API over a base URL
//! and bearer token using `ureq` (ADR 0025 §§ 3, 9).

use crate::probe::GpuVendor;
use crate::{ClusterError, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::time::Duration;

/// GPU reported by the running node agent (`GET /node`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentGpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vram_total_bytes: u64,
    pub vram_free_bytes: u64,
}

/// Hardware snapshot reported by the running node agent (`GET /node`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHardwareInfo {
    #[serde(default)]
    pub gpus: Vec<AgentGpuInfo>,
    pub ram_total_bytes: u64,
    pub ram_available_bytes: u64,
    pub cpu_logical_cores: u32,
    pub cpu_physical_cores: u32,
    pub vulkan_loader: bool,
}

/// Located `llama-server` runtime reported by `GET /node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLocatedRuntime {
    pub binary: String,
    #[serde(default)]
    pub lib_dir: Option<String>,
    pub source: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
}

/// Installed GGUF model entry reported by `GET /node` and `POST /node/import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentModelEntry {
    pub id: String,
    pub path: String,
    pub bytes: u64,
    #[serde(default)]
    pub sha256: String,
    pub source: String,
    pub repo: String,
    pub file: String,
    #[serde(default)]
    pub mmproj: Option<String>,
    pub added_ms: u64,
}

/// Supervised `llama-server` status on the node.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentServerStatus {
    #[default]
    Stopped,
    Starting {
        model: String,
    },
    Running {
        model: String,
        port: u16,
        base_url: String,
    },
    Failed {
        message: String,
    },
}

/// Supervised `ggml-rpc-server` status on the node.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentRpcStatus {
    #[default]
    Stopped,
    Running {
        host: String,
        port: u16,
        cache: bool,
    },
    Failed {
        message: String,
    },
}

/// Full status payload returned by `GET /node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNodeInfo {
    pub version: String,
    pub hardware: AgentHardwareInfo,
    #[serde(default)]
    pub runtime: Option<AgentLocatedRuntime>,
    #[serde(default)]
    pub models: Vec<AgentModelEntry>,
    pub server: AgentServerStatus,
    #[serde(default)]
    pub status: Option<AgentServerStatus>,
    pub rpc: AgentRpcStatus,
}

/// Lifecycle state of a background model pull on the node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPullState {
    #[default]
    Idle,
    Running,
    Completed,
    Failed,
}

/// Progress snapshot returned by `POST /node/pull` and `GET /node/progress`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentPullProgress {
    pub state: AgentPullState,
    #[serde(default)]
    pub spec: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub done_bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
struct PullBody<'a> {
    spec: &'a str,
    vision: bool,
}

#[derive(Debug, Serialize)]
struct ImportBody<'a> {
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct StartBody<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

#[derive(Debug, Serialize)]
struct RpcStartBody<'a> {
    port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<&'a str>,
    cache: bool,
}

#[derive(Debug, Deserialize)]
struct LogBody {
    #[serde(default)]
    lines: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: String,
}

/// Typed HTTP client for the remote `mn-engine agent` API (ADR 0025 §3).
#[derive(Clone)]
pub struct AgentClient {
    base_url: String,
    token: String,
    timeout: Duration,
}

impl std::fmt::Debug for AgentClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentClient")
            .field("base_url", &self.base_url)
            .field("token", &"[REDACTED]")
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl AgentClient {
    /// Construct a client for `base_url` (e.g. `"http://127.0.0.1:42100"`) and `token`.
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        let base = base_url.into().trim().trim_end_matches('/').to_string();
        let tok = token.into().trim().to_string();
        if base.is_empty() {
            return Err(ClusterError::Invalid("agent base_url must not be empty".into()));
        }
        if tok.is_empty() {
            return Err(ClusterError::Invalid("agent bearer token must not be empty".into()));
        }
        Ok(Self {
            base_url: base,
            token: tok,
            timeout: Duration::from_secs(30),
        })
    }

    /// Override the per-request timeout (e.g. longer timeout for `POST /node/start`).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Base URL without trailing slash.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// OpenAI-compatible `/v1` base URL on this agent.
    pub fn v1_base_url(&self) -> String {
        format!("{}/v1", self.base_url)
    }

    fn agent(&self) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .http_status_as_error(false)
            .proxy(None)
            .user_agent("makers-notebook-cluster")
            .build()
            .into()
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.token)
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        let mut resp = self
            .agent()
            .get(&url)
            .header("Authorization", &self.auth_header())
            .call()
            .map_err(|e| ClusterError::Http(format!("GET {url}: {e}")))?;
        Self::parse_response(&url, &mut resp)
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: Option<&B>) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        let payload = match body {
            Some(b) => serde_json::to_vec(b)?,
            None => Vec::new(),
        };
        let mut resp = self
            .agent()
            .post(&url)
            .header("Authorization", &self.auth_header())
            .header("Content-Type", "application/json")
            .send(&payload)
            .map_err(|e| ClusterError::Http(format!("POST {url}: {e}")))?;
        Self::parse_response(&url, &mut resp)
    }

    fn parse_response<T: DeserializeOwned>(
        url: &str,
        resp: &mut ureq::http::Response<ureq::Body>,
    ) -> Result<T> {
        let status = resp.status().as_u16();
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| ClusterError::Http(format!("{url}: {e}")))?;
        if status == 401 {
            return Err(ClusterError::Unauthorized);
        }
        if !(200..300).contains(&status) {
            let message = serde_json::from_slice::<ErrorBody>(&bytes)
                .map(|e| e.error)
                .unwrap_or_else(|_| {
                    let s = String::from_utf8_lossy(&bytes).trim().to_string();
                    if s.is_empty() {
                        format!("HTTP {status}")
                    } else {
                        s
                    }
                });
            return Err(ClusterError::Agent { status, message });
        }
        serde_json::from_slice(&bytes).map_err(ClusterError::Json)
    }

    /// `GET /node`: hardware, runtime, installed models, server status, and RPC status.
    pub fn get_node(&self) -> Result<AgentNodeInfo> {
        self.get_json("/node")
    }

    /// `POST /node/pull`: start pulling a model from Hugging Face on the node.
    pub fn pull(&self, spec: &str, vision: bool) -> Result<AgentPullProgress> {
        self.post_json("/node/pull", Some(&PullBody { spec, vision }))
    }

    /// `GET /node/progress`: poll the active pull progress on the node.
    pub fn progress(&self) -> Result<AgentPullProgress> {
        self.get_json("/node/progress")
    }

    /// `POST /node/import`: register an uploaded GGUF in the node's model store.
    pub fn import(
        &self,
        path: &str,
        id: Option<&str>,
        repo: Option<&str>,
    ) -> Result<AgentModelEntry> {
        self.post_json("/node/import", Some(&ImportBody { path, id, repo }))
    }

    /// `POST /node/start`: start `llama-server` on the node for `model`.
    pub fn start(
        &self,
        model: &str,
        ctx: Option<u32>,
        port: Option<u16>,
    ) -> Result<AgentServerStatus> {
        self.clone()
            .with_timeout(Duration::from_secs(190))
            .post_json("/node/start", Some(&StartBody { model, ctx, port }))
    }

    /// `POST /node/stop`: stop `llama-server` on the node.
    pub fn stop(&self) -> Result<AgentServerStatus> {
        self.post_json::<(), AgentServerStatus>("/node/stop", None)
    }

    /// `GET /node/log`: fetch the last 200 log lines from the node's `llama-server`.
    pub fn log(&self) -> Result<Vec<String>> {
        let resp: LogBody = self.get_json("/node/log")?;
        Ok(resp.lines)
    }

    /// `POST /node/rpc/start`: start `ggml-rpc-server` on the node.
    pub fn rpc_start(
        &self,
        port: u16,
        host: Option<&str>,
        cache: bool,
    ) -> Result<AgentRpcStatus> {
        self.post_json("/node/rpc/start", Some(&RpcStartBody { port, host, cache }))
    }

    /// `POST /node/rpc/stop`: stop `ggml-rpc-server` on the node.
    pub fn rpc_stop(&self) -> Result<AgentRpcStatus> {
        self.post_json::<(), AgentRpcStatus>("/node/rpc/stop", None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn client_validates_url_and_token_and_calls_endpoints_against_mock_server() {
        assert!(AgentClient::new("", "tok").is_err());
        assert!(AgentClient::new("http://127.0.0.1:1234", "").is_err());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut auth_hdr = String::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = t.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("authorization") {
                            auth_hdr = v.trim().to_string();
                        } else if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    reader.read_exact(&mut body).unwrap();
                }

                if auth_hdr != "Bearer secret-tok" {
                    stream
                        .write_all(
                            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .unwrap();
                    continue;
                }

                if req_line.starts_with("GET /node ") {
                    let body = serde_json::json!({
                        "version": "0.1.0-alpha.0",
                        "hardware": {
                            "gpus": [{
                                "name": "AMD Radeon RX 580",
                                "vendor": "amd",
                                "vram_total_bytes": 8589934592u64,
                                "vram_free_bytes": 8000000000u64
                            }],
                            "ram_total_bytes": 17179869184u64,
                            "ram_available_bytes": 15000000000u64,
                            "cpu_logical_cores": 8,
                            "cpu_physical_cores": 4,
                            "vulkan_loader": true
                        },
                        "runtime": null,
                        "models": [],
                        "server": { "state": "stopped" },
                        "status": { "state": "stopped" },
                        "rpc": { "state": "stopped" }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if req_line.starts_with("POST /node/start ") {
                    let body = r#"{"error":"model not found"}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let bad_client = AgentClient::new(format!("http://{addr}"), "wrong-tok").unwrap();
        assert!(matches!(
            bad_client.get_node(),
            Err(ClusterError::Unauthorized)
        ));

        let client = AgentClient::new(format!("http://{addr}/"), "secret-tok").unwrap();
        assert_eq!(client.v1_base_url(), format!("http://{addr}/v1"));
        let info = client.get_node().unwrap();
        assert_eq!(info.hardware.gpus.len(), 1);
        assert_eq!(info.hardware.gpus[0].name, "AMD Radeon RX 580");
        assert_eq!(info.server, AgentServerStatus::Stopped);

        let err = client.start("missing:Q4", None, None).unwrap_err();
        assert!(matches!(err, ClusterError::Agent { status: 400, .. }));
        assert!(err.to_string().contains("model not found"));

        handle.join().unwrap();
    }
}
