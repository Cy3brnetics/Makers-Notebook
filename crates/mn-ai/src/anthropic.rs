//! Anthropic Messages API provider (SSE streaming).

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::provider::*;
use crate::sse::{drive, Decoder, SseEvent};
use crate::types::*;

pub const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4096;

pub struct Anthropic {
    cfg: ProviderConfig,
    base: String,
    class: DestinationClass,
    http: reqwest::Client,
}

impl Anthropic {
    pub fn new(cfg: ProviderConfig) -> Self {
        Self { base: cfg.resolved_base_url(), class: cfg.class(), http: reqwest::Client::new(), cfg }
    }

    fn headers(&self, rb: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
        let rb = rb.header("anthropic-version", ANTHROPIC_VERSION);
        match key {
            Some(k) => rb.header("x-api-key", k),
            None => rb,
        }
    }
}

pub fn build_body(req: &ChatRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    for m in &req.messages {
        let role = match m.role {
            Role::System => continue,
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let content: Vec<Value> = m
            .content
            .iter()
            .map(|p| match p {
                ContentPart::Text { text } => json!({"type": "text", "text": text}),
                ContentPart::ToolUse { id, name, input } => {
                    json!({"type": "tool_use", "id": id, "name": name, "input": input})
                }
                ContentPart::ToolResult { tool_use_id, content, is_error } => json!({
                    "type": "tool_result", "tool_use_id": tool_use_id,
                    "content": content, "is_error": is_error}),
            })
            .collect();
        // Anthropic wants alternating roles; merge consecutive same-role turns.
        if let Some(last) = messages.last_mut().filter(|l| l["role"] == role) {
            last["content"].as_array_mut().unwrap().extend(content);
        } else {
            messages.push(json!({"role": role, "content": content}));
        }
    }
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": messages,
        "stream": true,
    });
    if let Some(s) = req.effective_system() {
        body["system"] = json!(s);
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters}))
                .collect(),
        );
    }
    body
}

#[async_trait]
impl Provider for Anthropic {
    fn id(&self) -> &str {
        &self.cfg.id
    }
    fn class(&self) -> DestinationClass {
        self.class
    }

    async fn chat(
        &self,
        api_key: Option<&str>,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatResponse, AiError> {
        let rb = self.headers(self.http.post(format!("{}/messages", self.base)), api_key).json(&build_body(&req));
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(AiError::Cancelled),
            r = rb.send() => r.map_err(|e| AiError::Transport(e.to_string()))?,
        };
        if !resp.status().is_success() {
            return Err(error_from_response(resp).await);
        }
        let rate_limit = crate::ratelimit::parse_headers(resp.headers(), crate::clock::now_ms());
        Ok(ChatResponse { rate_limit, events: drive(resp, cancel, Box::new(AnthropicDecoder::default())) })
    }

    async fn list_models(&self, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, AiError> {
        let rb = self.headers(self.http.get(format!("{}/models?limit=1000", self.base)), api_key);
        let resp = rb.send().await.map_err(|e| AiError::Transport(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(error_from_response(resp).await);
        }
        let v: Value = resp.json().await.map_err(|e| AiError::Parse(e.to_string()))?;
        Ok(v["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| {
                        Some(DiscoveredModel {
                            id: m["id"].as_str()?.to_string(),
                            display_name: m["display_name"].as_str().map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[derive(Default)]
pub struct AnthropicDecoder {
    usage: Usage,
    stop: Option<StopReason>,
    /// Anthropic content-block index -> normalized tool-call index.
    tool_index: std::collections::HashMap<u64, u32>,
    done: bool,
}

impl Decoder for AnthropicDecoder {
    fn is_done(&self) -> bool {
        self.done
    }

    fn feed(&mut self, ev: SseEvent) -> Vec<StreamEvent> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else { return vec![] };
        let ty = ev.event.as_deref().or(v["type"].as_str()).unwrap_or("");
        match ty {
            "message_start" => {
                let u = &v["message"]["usage"];
                self.usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0);
                self.usage.output_tokens = u["output_tokens"].as_u64().unwrap_or(0);
                vec![]
            }
            "content_block_start" => {
                let block = &v["content_block"];
                if block["type"] == "tool_use" {
                    let idx = v["index"].as_u64().unwrap_or(0);
                    let n = self.tool_index.len() as u32;
                    self.tool_index.insert(idx, n);
                    vec![StreamEvent::ToolCallDelta {
                        index: n,
                        id: block["id"].as_str().map(str::to_string),
                        name: block["name"].as_str().map(str::to_string),
                        arguments_delta: String::new(),
                    }]
                } else {
                    vec![]
                }
            }
            "content_block_delta" => {
                let d = &v["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => d["text"]
                        .as_str()
                        .filter(|t| !t.is_empty())
                        .map(|t| vec![StreamEvent::TextDelta { text: t.to_string() }])
                        .unwrap_or_default(),
                    Some("input_json_delta") => {
                        let idx = v["index"].as_u64().unwrap_or(0);
                        let n = self.tool_index.get(&idx).copied().unwrap_or(0);
                        vec![StreamEvent::ToolCallDelta {
                            index: n,
                            id: None,
                            name: None,
                            arguments_delta: d["partial_json"].as_str().unwrap_or("").to_string(),
                        }]
                    }
                    _ => vec![],
                }
            }
            "message_delta" => {
                if let Some(sr) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(match sr {
                        "end_turn" | "stop_sequence" => StopReason::EndTurn,
                        "max_tokens" => StopReason::MaxTokens,
                        "tool_use" => StopReason::ToolUse,
                        _ => StopReason::Other,
                    });
                }
                if let Some(o) = v["usage"]["output_tokens"].as_u64() {
                    self.usage.output_tokens = o;
                }
                if let Some(i) = v["usage"]["input_tokens"].as_u64() {
                    self.usage.input_tokens = i;
                }
                vec![]
            }
            "message_stop" => {
                self.done = true;
                vec![
                    StreamEvent::Usage {
                        input_tokens: self.usage.input_tokens,
                        output_tokens: self.usage.output_tokens,
                    },
                    StreamEvent::Done { stop_reason: self.stop.unwrap_or(StopReason::EndTurn) },
                ]
            }
            "error" => {
                self.done = true;
                let e = &v["error"];
                let kind = match e["type"].as_str() {
                    Some("overloaded_error") => FailureKind::Overloaded,
                    Some("rate_limit_error") => FailureKind::RateLimited,
                    Some("authentication_error") | Some("permission_error") => FailureKind::Auth,
                    Some("invalid_request_error") | Some("not_found_error") => FailureKind::BadRequest,
                    _ => FailureKind::ServerError,
                };
                vec![StreamEvent::Error {
                    error: StreamError { kind, message: e["message"].as_str().unwrap_or("provider error").into() },
                }]
            }
            _ => vec![],
        }
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        self.done = true;
        vec![StreamEvent::Error {
            error: StreamError { kind: FailureKind::Transport, message: "stream ended before completion".into() },
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_top_level_system_and_input_schema() {
        let mut r = ChatRequest::new("m", DestinationClass::Cloud);
        r.system = Some("be brief".into());
        r.messages.push(Message { role: Role::System, content: vec![ContentPart::Text { text: "extra".into() }] });
        r.messages.push(Message::user("a"));
        r.messages.push(Message::user("b"));
        r.tools.push(ToolDef { name: "t".into(), description: "d".into(), parameters: json!({"type":"object"}) });
        let b = build_body(&r);
        assert_eq!(b["system"], "be brief\n\nextra");
        assert_eq!(b["messages"].as_array().unwrap().len(), 1);
        assert_eq!(b["messages"][0]["content"].as_array().unwrap().len(), 2);
        assert_eq!(b["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(b["max_tokens"], DEFAULT_MAX_TOKENS);
    }
}
