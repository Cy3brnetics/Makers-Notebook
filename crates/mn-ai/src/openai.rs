//! OpenAI-compatible Chat Completions provider (SSE streaming).

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::provider::*;
use crate::sse::{drive, Decoder, SseEvent};
use crate::types::*;

pub struct OpenAiCompat {
    cfg: ProviderConfig,
    base: String,
    class: DestinationClass,
    http: reqwest::Client,
}

impl OpenAiCompat {
    pub fn new(cfg: ProviderConfig) -> Self {
        Self {
            base: cfg.resolved_base_url(),
            class: cfg.class(),
            http: reqwest::Client::new(),
            cfg,
        }
    }
}

/// Build the request body (exposed for tests).
pub fn build_body(req: &ChatRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(sys) = req.effective_system() {
        messages.push(json!({"role": "system", "content": sys}));
    }
    for m in &req.messages {
        match m.role {
            Role::System => {}
            Role::User => {
                let mut text = String::new();
                for p in &m.content {
                    match p {
                        ContentPart::Text { text: t } => {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(t);
                        }
                        ContentPart::ToolResult { tool_use_id, content, .. } => {
                            messages.push(json!({"role": "tool", "tool_call_id": tool_use_id, "content": content}));
                        }
                        ContentPart::ToolUse { .. } => {}
                    }
                }
                if !text.is_empty() {
                    messages.push(json!({"role": "user", "content": text}));
                }
            }
            Role::Assistant => {
                let mut text = String::new();
                let mut calls: Vec<Value> = Vec::new();
                for p in &m.content {
                    match p {
                        ContentPart::Text { text: t } => text.push_str(t),
                        ContentPart::ToolUse { id, name, input } => calls.push(json!({
                            "id": id, "type": "function",
                            "function": {"name": name, "arguments": input.to_string()}
                        })),
                        ContentPart::ToolResult { .. } => {}
                    }
                }
                let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { Value::String(text) }});
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                messages.push(msg);
            }
        }
    }
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if let Some(n) = req.max_tokens {
        body["max_tokens"] = json!(n);
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| json!({"type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters}}))
                .collect(),
        );
    }
    // Extra fields (llama-server extensions); they never replace the model,
    // messages, stream flags or tools.
    if let Some(Value::Object(extra)) = &req.extra {
        for (k, v) in extra {
            if !matches!(k.as_str(), "model" | "messages" | "stream" | "stream_options" | "tools") {
                body[k.as_str()] = v.clone();
            }
        }
    }
    body
}

#[async_trait]
impl Provider for OpenAiCompat {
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
        let mut rb = self.http.post(format!("{}/chat/completions", self.base)).json(&build_body(&req));
        if let Some(k) = api_key {
            rb = rb.bearer_auth(k);
        }
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(AiError::Cancelled),
            r = rb.send() => r.map_err(|e| AiError::Transport(e.to_string()))?,
        };
        if !resp.status().is_success() {
            return Err(error_from_response(resp).await);
        }
        let rate_limit = crate::ratelimit::parse_headers(resp.headers(), crate::clock::now_ms());
        Ok(ChatResponse { rate_limit, events: drive(resp, cancel, Box::new(OpenAiDecoder::default())) })
    }

    async fn list_models(&self, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, AiError> {
        let mut rb = self.http.get(format!("{}/models", self.base));
        if let Some(k) = api_key {
            rb = rb.bearer_auth(k);
        }
        let resp = rb.send().await.map_err(|e| AiError::Transport(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(error_from_response(resp).await);
        }
        let v: Value = resp.json().await.map_err(|e| AiError::Parse(e.to_string()))?;
        Ok(v["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["id"].as_str())
                    .map(|id| DiscoveredModel { id: id.to_string(), display_name: None })
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[derive(Default)]
pub struct OpenAiDecoder {
    stop: Option<StopReason>,
    usage: Option<Usage>,
    done: bool,
}

impl OpenAiDecoder {
    fn complete(&mut self) -> Vec<StreamEvent> {
        self.done = true;
        let mut out = Vec::new();
        if let Some(u) = self.usage {
            out.push(StreamEvent::Usage { input_tokens: u.input_tokens, output_tokens: u.output_tokens });
        }
        out.push(StreamEvent::Done { stop_reason: self.stop.unwrap_or(StopReason::EndTurn) });
        out
    }
}

impl Decoder for OpenAiDecoder {
    fn is_done(&self) -> bool {
        self.done
    }

    fn feed(&mut self, ev: SseEvent) -> Vec<StreamEvent> {
        let data = ev.data.trim();
        if data == "[DONE]" {
            return self.complete();
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return vec![] };
        let mut out = Vec::new();
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            let msg = err["message"].as_str().unwrap_or("provider error").to_string();
            let ty = format!("{} {}", err["type"].as_str().unwrap_or(""), err["code"].as_str().unwrap_or(""));
            self.done = true;
            out.push(StreamEvent::Error {
                error: StreamError {
                    kind: classify_status(
                        err["code"].as_u64().unwrap_or(500) as u16,
                        &format!("{ty} {msg}"),
                    ),
                    message: msg,
                },
            });
            return out;
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(Usage {
                input_tokens: u["prompt_tokens"].as_u64().unwrap_or(0),
                output_tokens: u["completion_tokens"].as_u64().unwrap_or(0),
            });
        }
        if let Some(choice) = v["choices"].get(0) {
            let delta = &choice["delta"];
            if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                out.push(StreamEvent::TextDelta { text: t.to_string() });
            }
            if let Some(calls) = delta["tool_calls"].as_array() {
                for c in calls {
                    out.push(StreamEvent::ToolCallDelta {
                        index: c["index"].as_u64().unwrap_or(0) as u32,
                        id: c["id"].as_str().map(str::to_string),
                        name: c["function"]["name"].as_str().map(str::to_string),
                        arguments_delta: c["function"]["arguments"].as_str().unwrap_or("").to_string(),
                    });
                }
            }
            if let Some(fr) = choice["finish_reason"].as_str() {
                self.stop = Some(match fr {
                    "stop" => StopReason::EndTurn,
                    "length" => StopReason::MaxTokens,
                    "tool_calls" | "function_call" => StopReason::ToolUse,
                    _ => StopReason::Other,
                });
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        if self.stop.is_some() {
            return self.complete();
        }
        self.done = true;
        vec![StreamEvent::Error {
            error: StreamError {
                kind: FailureKind::Transport,
                message: "stream ended before completion".into(),
            },
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_fields_merge_but_never_replace_core_fields() {
        let mut r = ChatRequest::new("m", DestinationClass::Local);
        r.extra = Some(json!({"cache_prompt": true, "grammar": "root ::= \"x\"", "model": "evil", "temperature": 0.2}));
        let b = build_body(&r);
        assert_eq!(b["cache_prompt"], json!(true));
        assert_eq!(b["model"], json!("m"));
        assert!(b["grammar"].is_string());
        assert!((b["temperature"].as_f64().unwrap() - 0.2).abs() < 1e-6);
    }

    #[test]
    fn body_normalizes_roles_and_tools() {
        let mut r = ChatRequest::new("m", DestinationClass::Local);
        r.system = Some("sys".into());
        r.tools.push(ToolDef { name: "t".into(), description: "d".into(), parameters: json!({"type":"object"}) });
        r.messages.push(Message::user("hi"));
        r.messages.push(Message {
            role: Role::Assistant,
            content: vec![ContentPart::ToolUse { id: "c1".into(), name: "t".into(), input: json!({"a":1}) }],
        });
        r.messages.push(Message {
            role: Role::User,
            content: vec![ContentPart::ToolResult { tool_use_id: "c1".into(), content: "ok".into(), is_error: false }],
        });
        let b = build_body(&r);
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[0]["role"], "system");
        assert_eq!(m[2]["tool_calls"][0]["function"]["arguments"], "{\"a\":1}");
        assert_eq!(m[3]["role"], "tool");
        assert_eq!(b["tools"][0]["function"]["parameters"]["type"], "object");
    }
}
