mod common;
use common::*;
use futures_util::StreamExt;
use mn_ai::*;
use tokio_util::sync::CancellationToken;

fn cfg(kind: ProviderKind, base: &str) -> ProviderConfig {
    ProviderConfig { id: "p".into(), kind, base_url: Some(base.into()), force_cloud: false }
}

async fn run(p: &dyn Provider, key: Option<&str>, req: ChatRequest) -> Vec<StreamEvent> {
    let resp = p.chat(key, req, CancellationToken::new()).await.unwrap();
    resp.events.collect().await
}

#[tokio::test]
async fn openai_stream_text_tools_usage() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
        data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
        data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"get\",\"arguments\":\"{\\\"a\\\"\"}}]}}]}\n\n\
        data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\":1}\"}}]}}]}\n\n\
        data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
        data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":4}}\n\n\
        data: [DONE]\n\n";
    let m = start(vec![Script::sse(body).header("x-ratelimit-remaining-requests", "41")]).await;
    let p = build_provider(&cfg(ProviderKind::OpenaiCompat, &m.base));
    assert_eq!(p.class(), DestinationClass::Local);
    let mut req = ChatRequest::new("some-model", DestinationClass::Local);
    req.system = Some("sys".into());
    req.messages.push(Message::user("hi"));
    req.tools.push(ToolDef { name: "get".into(), description: "d".into(), parameters: serde_json::json!({"type":"object"}) });
    let resp = p.chat(Some("sk-test"), req, CancellationToken::new()).await.unwrap();
    assert_eq!(resp.rate_limit.remaining_requests, Some(41));
    let evs: Vec<_> = resp.events.collect().await;
    let c = collect(futures_util::stream::iter(evs).boxed()).await.unwrap();
    assert_eq!(c.text, "Hello");
    assert_eq!(c.tool_calls, vec![ToolCall { id: "c1".into(), name: "get".into(), arguments: "{\"a\":1}".into() }]);
    assert_eq!(c.usage, Some(Usage { input_tokens: 9, output_tokens: 4 }));
    assert_eq!(c.stop_reason, Some(StopReason::ToolUse));
    let r = m.requests.lock().unwrap()[0].clone();
    assert_eq!(r.path, "/v1/chat/completions");
    assert!(r.headers.contains("authorization: bearer sk-test"));
    assert!(r.body.contains("\"stream\":true"));
}

#[tokio::test]
async fn anthropic_stream_text_tool_use() {
    let body = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":1}}}\n\n\
        event: ping\ndata: {\"type\":\"ping\"}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi \"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"there\"}}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu1\",\"name\":\"get\",\"input\":{}}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"a\\\":\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"1}\"}}\n\n\
        event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}\n\n\
        event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let m = start(vec![Script::sse(body)
        .header("anthropic-ratelimit-requests-remaining", "7")
        .header("anthropic-ratelimit-tokens-reset", "2099-01-01T00:00:00Z")]).await;
    let p = build_provider(&cfg(ProviderKind::Anthropic, &m.base));
    let mut req = ChatRequest::new("some-model", DestinationClass::Local);
    req.system = Some("sys".into());
    req.messages.push(Message::user("hi"));
    req.tools.push(ToolDef { name: "get".into(), description: "d".into(), parameters: serde_json::json!({"type":"object"}) });
    let resp = p.chat(Some("ak-test"), req, CancellationToken::new()).await.unwrap();
    assert_eq!(resp.rate_limit.remaining_requests, Some(7));
    assert!(resp.rate_limit.reset_ms.unwrap() > 1_000_000);
    let c = collect(resp.events).await.unwrap();
    assert_eq!(c.text, "Hi there");
    assert_eq!(c.tool_calls, vec![ToolCall { id: "tu1".into(), name: "get".into(), arguments: "{\"a\":1}".into() }]);
    assert_eq!(c.usage, Some(Usage { input_tokens: 20, output_tokens: 12 }));
    assert_eq!(c.stop_reason, Some(StopReason::ToolUse));
    let r = m.requests.lock().unwrap()[0].clone();
    assert_eq!(r.path, "/v1/messages");
    assert!(r.headers.contains("x-api-key: ak-test"));
    assert!(r.headers.contains("anthropic-version: 2023-06-01"));
    let body: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(body["system"], "sys");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
}

#[tokio::test]
async fn http_errors_are_classified_with_headers() {
    let m = start(vec![
        Script::json(429, "{\"error\":{\"message\":\"slow down\"}}").header("retry-after", "12"),
        Script::json(402, "{}"),
        Script::json(503, "x"),
    ])
    .await;
    let p = build_provider(&cfg(ProviderKind::OpenaiCompat, &m.base));
    let mk = || ChatRequest::new("m", DestinationClass::Local);
    for (want, ra) in [(FailureKind::RateLimited, Some(12_000)), (FailureKind::QuotaExhausted, None), (FailureKind::ServerError, None)] {
        match p.chat(None, mk(), CancellationToken::new()).await {
            Err(AiError::Api { kind, rate_limit, .. }) => {
                assert_eq!(kind, want);
                assert_eq!(rate_limit.retry_after_ms, ra);
            }
            _ => panic!("expected api error"),
        }
    }
}

#[tokio::test]
async fn list_models_both_apis() {
    let m = start(vec![Script::json(200, "{\"data\":[{\"id\":\"a\"},{\"id\":\"b\"}]}")]).await;
    let p = build_provider(&cfg(ProviderKind::OpenaiCompat, &m.base));
    let ms = p.list_models(None).await.unwrap();
    assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(m.requests.lock().unwrap()[0].path, "/v1/models");

    let m = start(vec![Script::json(200, "{\"data\":[{\"id\":\"x\",\"display_name\":\"X\"}]}")]).await;
    let p = build_provider(&cfg(ProviderKind::Anthropic, &m.base));
    let ms = p.list_models(Some("k")).await.unwrap();
    assert_eq!(ms[0].display_name.as_deref(), Some("X"));
    assert!(m.requests.lock().unwrap()[0].headers.contains("anthropic-version"));
}

#[tokio::test]
async fn truncated_openai_stream_reports_error() {
    let m = start(vec![Script::sse("data: {\"choices\":[{\"delta\":{\"content\":\"par\"}}]}\n\n")]).await;
    let p = build_provider(&cfg(ProviderKind::OpenaiCompat, &m.base));
    let evs = run(p.as_ref(), None, ChatRequest::new("m", DestinationClass::Local)).await;
    assert!(matches!(evs.last(), Some(StreamEvent::Error { error }) if error.kind == FailureKind::Transport));
}
