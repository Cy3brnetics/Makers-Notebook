//! The Engine API client: version negotiation via `/version`, then every
//! call goes out with the negotiated `/v1.NN` prefix over a fresh
//! connection from the [`Dialer`].

use crate::error::{Result, SquirrelError};
use crate::http::{self, Method, Request, Response};
use crate::transport::Dialer;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// The newest API version Squirrel speaks; newer engines are asked for this one.
pub const CLIENT_MAX_API: &str = "1.47";
/// The oldest engine API Squirrel accepts (Docker 19.03; Podman reports 1.41).
pub const CLIENT_MIN_API: &str = "1.40";

pub const JSON_CAP: usize = 64 << 20;
pub const SMALL_CAP: usize = 4 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Docker,
    Podman,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VersionInfo {
    pub version: String,
    pub api_version: String,
    pub min_api_version: String,
    pub os: String,
    pub arch: String,
    pub kernel: String,
    pub platform: String,
}

pub fn parse_api(v: &str) -> Option<(u32, u32)> {
    let (a, b) = v.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// Pick the API version: the engine's own, capped at ours, never below the
/// engine's minimum; refuse engines older than ours.
pub fn negotiate(server_api: &str, server_min: &str) -> Result<String> {
    let server = parse_api(server_api).ok_or_else(|| SquirrelError::Protocol(format!("engine reported API version {server_api:?}")))?;
    let max = parse_api(CLIENT_MAX_API).expect("const");
    let min = parse_api(CLIENT_MIN_API).expect("const");
    let mut v = server.min(max);
    if let Some(smin) = parse_api(server_min) {
        if v < smin && smin <= server {
            v = smin;
        }
    }
    if v < min {
        return Err(SquirrelError::Refused(format!("engine API {}.{} is older than {CLIENT_MIN_API}, the oldest Squirrel supports; upgrade Docker/Podman", v.0, v.1)));
    }
    Ok(format!("{}.{}", v.0, v.1))
}

pub struct Engine {
    dialer: Arc<dyn Dialer>,
    api: String,
    prefix: String,
    kind: EngineKind,
    version: VersionInfo,
    pub timeout: Duration,
}

impl Engine {
    pub async fn connect(dialer: Arc<dyn Dialer>) -> Result<Engine> {
        let timeout = Duration::from_secs(20);
        let io = dialer.dial().await?;
        let v: Value = http::send(io, Request::new(Method::Get, "/version"), timeout).await?.error_for_status().await?.json(SMALL_CAP).await?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let api = negotiate(&s("ApiVersion"), &s("MinAPIVersion"))?;
        let podman = v.get("Components").and_then(Value::as_array).is_some_and(|c| c.iter().any(|x| x.get("Name").and_then(Value::as_str).is_some_and(|n| n.to_ascii_lowercase().contains("podman"))));
        let version = VersionInfo {
            version: s("Version"),
            api_version: s("ApiVersion"),
            min_api_version: s("MinAPIVersion"),
            os: s("Os"),
            arch: s("Arch"),
            kernel: s("KernelVersion"),
            platform: v.pointer("/Platform/Name").and_then(Value::as_str).unwrap_or("").to_string(),
        };
        Ok(Engine { prefix: format!("/v{api}"), api, kind: if podman { EngineKind::Podman } else { EngineKind::Docker }, version, dialer, timeout })
    }

    pub fn api_version(&self) -> &str {
        &self.api
    }
    pub fn api_at_least(&self, v: &str) -> bool {
        match (parse_api(&self.api), parse_api(v)) {
            (Some(a), Some(b)) => a >= b,
            _ => false,
        }
    }
    pub fn kind(&self) -> EngineKind {
        self.kind
    }
    pub fn server_version(&self) -> &str {
        &self.version.version
    }
    pub fn version_info(&self) -> &VersionInfo {
        &self.version
    }
    pub fn describe(&self) -> String {
        self.dialer.describe()
    }
    pub fn transport(&self) -> &'static str {
        self.dialer.transport()
    }

    /// Send with the version prefix; the response is not status-checked.
    pub async fn request(&self, req: Request) -> Result<Response> {
        let io = self.dialer.dial().await?;
        http::send(io, req.prefixed(&self.prefix), self.timeout).await
    }

    /// Send and turn error statuses into [`SquirrelError::Engine`].
    pub async fn call(&self, req: Request) -> Result<Response> {
        self.request(req).await?.error_for_status().await
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str, cap: usize) -> Result<T> {
        let resp = self.call(Request::new(Method::Get, path)).await?;
        tokio::time::timeout(self.timeout, resp.json(cap)).await.map_err(|_| SquirrelError::Timeout(format!("reading {path}")))?
    }

    pub async fn post_json<T: DeserializeOwned>(&self, path: &str, body: &Value, cap: usize) -> Result<T> {
        let resp = self.call(Request::new(Method::Post, path).json(body)).await?;
        tokio::time::timeout(self.timeout, resp.json(cap)).await.map_err(|_| SquirrelError::Timeout(format!("reading {path}")))?
    }

    /// POST with no body; any 2xx/304 is success, the body is ignored.
    pub async fn post_empty(&self, path: &str) -> Result<()> {
        let resp = self.call(Request::new(Method::Post, path)).await?;
        let _ = tokio::time::timeout(self.timeout, resp.bytes(SMALL_CAP)).await;
        Ok(())
    }

    pub async fn delete(&self, path: &str) -> Result<Value> {
        let resp = self.call(Request::new(Method::Delete, path)).await?;
        let b = tokio::time::timeout(self.timeout, resp.bytes(SMALL_CAP)).await.map_err(|_| SquirrelError::Timeout(format!("reading {path}")))??;
        Ok(if b.is_empty() { Value::Null } else { serde_json::from_slice(&b).unwrap_or(Value::Null) })
    }
}
