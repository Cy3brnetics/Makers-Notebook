//! Provider-neutral request / event / error types.

use serde::{Deserialize, Serialize};

use crate::ratelimit::RateLimitInfo;

/// Where a request is allowed to go.
///
/// `Local` means the request MUST stay on a local/LAN endpoint (e.g. the privacy
/// firewall marked it "not eligible for cloud"). The pool never selects a Cloud
/// candidate for a `Local` request, including during failover. `Cloud` means
/// the request may use cloud or local candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DestinationClass {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    /// Assistant requested a tool call. `input` is the parsed JSON arguments.
    ToolUse { id: String, name: String, input: serde_json::Value },
    /// Result of a tool call; goes in a `User` message.
    ToolResult { tool_use_id: String, content: String, #[serde(default)] is_error: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentPart>,
}

impl Message {
    pub fn text(role: Role, text: impl Into<String>) -> Self {
        Self { role, content: vec![ContentPart::Text { text: text.into() }] }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self::text(Role::User, text)
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::text(Role::Assistant, text)
    }
}

/// Tool definition; `parameters` is a JSON Schema object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// At the pool level: a registry reference (`provider/model-id`, `T2`,
    /// `registry:fast`). At the provider level: the concrete wire model id.
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub destination_class: DestinationClass,
    /// Extra top-level request-body fields merged into OpenAI-compatible
    /// requests (llama-server sampling, `grammar`, `cache_prompt`, ...).
    /// Ignored by other providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, destination_class: DestinationClass) -> Self {
        Self {
            model: model.into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_tokens: None,
            temperature: None,
            destination_class,
            extra: None,
        }
    }

    /// System prompt = `system` field plus any `Role::System` messages.
    pub(crate) fn effective_system(&self) -> Option<String> {
        let mut parts: Vec<String> = self.system.iter().cloned().collect();
        for m in self.messages.iter().filter(|m| m.role == Role::System) {
            for p in &m.content {
                if let ContentPart::Text { text } = p {
                    parts.push(text.clone());
                }
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n\n"))
        }
    }

    /// Rough input-token estimate (chars / 4) used for pre-dispatch budget checks.
    pub fn estimate_input_tokens(&self) -> u64 {
        let mut chars = self.system.as_ref().map_or(0, |s| s.chars().count());
        for m in &self.messages {
            for p in &m.content {
                chars += match p {
                    ContentPart::Text { text } => text.chars().count(),
                    ContentPart::ToolUse { input, name, .. } => name.len() + input.to_string().len(),
                    ContentPart::ToolResult { content, .. } => content.chars().count(),
                };
            }
        }
        for t in &self.tools {
            chars += t.name.len() + t.description.len() + t.parameters.to_string().len();
        }
        (chars as u64).div_ceil(4)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    ToolUse,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Why a request failed; drives failover decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    RateLimited,
    QuotaExhausted,
    Overloaded,
    ServerError,
    Auth,
    Transport,
    BadRequest,
    Cancelled,
    /// Every candidate was exhausted, cooling down, or over its ceiling.
    Exhausted,
    Other,
}

impl FailureKind {
    /// Safe to replay on another candidate if no content was emitted yet.
    pub fn failover_eligible(self) -> bool {
        matches!(
            self,
            Self::RateLimited
                | Self::QuotaExhausted
                | Self::Overloaded
                | Self::ServerError
                | Self::Auth
                | Self::Transport
        )
    }

    pub(crate) fn default_cooldown_ms(self) -> u64 {
        match self {
            Self::RateLimited => 60_000,
            Self::QuotaExhausted | Self::Auth => 3_600_000,
            Self::Overloaded | Self::ServerError | Self::Transport => 30_000,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamError {
    pub kind: FailureKind,
    pub message: String,
}

/// Normalized streaming event, identical for every provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    /// Emitted by the pool at the start of each attempt.
    Started { provider: String, credential: String, model: String },
    TextDelta { text: String },
    /// Incremental tool call; `id`/`name` appear on the first delta of an index.
    ToolCallDelta { index: u32, id: Option<String>, name: Option<String>, arguments_delta: String },
    Usage { input_tokens: u64, output_tokens: u64 },
    /// The pool is switching candidates (never silent). Only before first token.
    Failover { from: String, to: String, reason: String },
    Done { stop_reason: StopReason },
    Error { error: StreamError },
}

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error("API error {status}: {message}")]
    Api { status: u16, message: String, kind: FailureKind, rate_limit: Box<RateLimitInfo> },
    #[error("transport error: {0}")]
    Transport(String),
    #[error("cancelled")]
    Cancelled,
    #[error("budget exceeded: {0}")]
    BudgetExceeded(String),
    /// No candidate satisfies the request's destination class (e.g. a Local-only
    /// request with no local endpoint configured). The privacy firewall's
    /// "not eligible for cloud" error should map onto this when no local
    /// fallback exists.
    #[error("no eligible candidate: {0}")]
    NoEligibleCandidate(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("parse error: {0}")]
    Parse(String),
}

impl AiError {
    pub fn kind(&self) -> FailureKind {
        match self {
            Self::Api { kind, .. } => *kind,
            Self::Transport(_) => FailureKind::Transport,
            Self::Cancelled => FailureKind::Cancelled,
            _ => FailureKind::Other,
        }
    }
}

/// Classify an HTTP error response.
pub(crate) fn classify_status(status: u16, body: &str) -> FailureKind {
    let lower = body.to_ascii_lowercase();
    let quota = lower.contains("insufficient_quota")
        || lower.contains("billing")
        || lower.contains("credit balance")
        || lower.contains("quota");
    match status {
        402 => FailureKind::QuotaExhausted,
        429 if quota && !lower.contains("rate limit") => FailureKind::QuotaExhausted,
        429 => FailureKind::RateLimited,
        529 => FailureKind::Overloaded,
        401 | 403 => FailureKind::Auth,
        400 | 404 | 413 | 422 => FailureKind::BadRequest,
        500..=599 => FailureKind::ServerError,
        _ => FailureKind::Other,
    }
}
