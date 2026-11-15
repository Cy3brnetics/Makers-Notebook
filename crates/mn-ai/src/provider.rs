//! Provider trait, endpoint config and local/cloud classification.

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::ratelimit::RateLimitInfo;
use crate::types::{AiError, ChatRequest, DestinationClass, StreamEvent};

/// Result of starting a chat: response-header telemetry plus the event stream.
/// Failures after the HTTP response started arrive as `StreamEvent::Error`.
pub struct ChatResponse {
    pub rate_limit: RateLimitInfo,
    pub events: BoxStream<'static, StreamEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// A streaming chat backend. `api_key` is the resolved secret (None for local
/// endpoints that need none). Only API keys / local endpoints are supported;
/// consumer-subscription OAuth tokens must never be passed here.
#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;
    fn class(&self) -> DestinationClass;
    async fn chat(
        &self,
        api_key: Option<&str>,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatResponse, AiError>;
    async fn list_models(&self, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, AiError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI Chat Completions wire format (OpenAI, OpenRouter, DeepSeek,
    /// Ollama `/v1`, LM Studio, llama.cpp server, vLLM, ...).
    OpenaiCompat,
    Anthropic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub kind: ProviderKind,
    /// e.g. `https://api.openai.com/v1`, `http://localhost:11434/v1`.
    /// Defaults to `https://api.anthropic.com/v1` for `anthropic`.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Treat as Cloud even if the URL looks local (e.g. a tunnel to a hosted box).
    /// There is deliberately no way to force Local.
    #[serde(default)]
    pub force_cloud: bool,
}

impl ProviderConfig {
    pub fn resolved_base_url(&self) -> String {
        let b = self.base_url.clone().unwrap_or_else(|| match self.kind {
            ProviderKind::Anthropic => "https://api.anthropic.com/v1".into(),
            ProviderKind::OpenaiCompat => "https://api.openai.com/v1".into(),
        });
        b.trim_end_matches('/').to_string()
    }

    pub fn class(&self) -> DestinationClass {
        if self.force_cloud {
            DestinationClass::Cloud
        } else {
            classify_url(&self.resolved_base_url())
        }
    }
}

/// Loopback / private LAN / link-local / `.local` => Local, everything else Cloud.
pub fn classify_url(url: &str) -> DestinationClass {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("").to_string()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".lan") {
        return DestinationClass::Local;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let local = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00 // unique local
                    || (v6.segments()[0] & 0xffc0) == 0xfe80 // link local
            }
        };
        if local {
            return DestinationClass::Local;
        }
    }
    DestinationClass::Cloud
}

pub fn build_provider(cfg: &ProviderConfig) -> std::sync::Arc<dyn Provider> {
    match cfg.kind {
        ProviderKind::OpenaiCompat => std::sync::Arc::new(crate::openai::OpenAiCompat::new(cfg.clone())),
        ProviderKind::Anthropic => std::sync::Arc::new(crate::anthropic::Anthropic::new(cfg.clone())),
    }
}

pub(crate) async fn error_from_response(resp: reqwest::Response) -> AiError {
    let status = resp.status().as_u16();
    let rate_limit = crate::ratelimit::parse_headers(resp.headers(), crate::clock::now_ms());
    let body = resp.text().await.unwrap_or_default();
    let message: String = body.chars().take(500).collect();
    AiError::Api {
        status,
        kind: crate::types::classify_status(status, &body),
        message,
        rate_limit: Box::new(rate_limit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        use DestinationClass::*;
        for (u, c) in [
            ("http://localhost:11434/v1", Local),
            ("http://127.0.0.1:8080/v1", Local),
            ("http://[::1]:8080", Local),
            ("http://192.168.1.20:1234/v1", Local),
            ("http://10.0.0.5/v1", Local),
            ("http://box.local:8000/v1", Local),
            ("https://api.openai.com/v1", Cloud),
            ("https://openrouter.ai/api/v1", Cloud),
            ("http://8.8.8.8/v1", Cloud),
            ("http://localhost.evil.com/v1", Cloud),
            ("http://user@evil.com:80@127.0.0.1/", Local),
        ] {
            assert_eq!(classify_url(u), c, "{u}");
        }
    }
}
