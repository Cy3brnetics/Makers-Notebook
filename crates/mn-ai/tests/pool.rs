mod common;
use std::sync::Arc;

use common::*;
use mn_ai::*;
use tokio_util::sync::CancellationToken;

const T0: u64 = 1_800_000_000_000;

fn prov(id: &str, kind: ProviderKind, m: &Mock, cloud: bool) -> ProviderConfig {
    ProviderConfig { id: id.into(), kind, base_url: Some(m.base.clone()), force_cloud: cloud }
}
fn cred(id: &str, provider: &str, secret: Option<&str>, priority: i32) -> CredentialConfig {
    CredentialConfig {
        id: id.into(),
        provider: provider.into(),
        secret_ref: secret.map(Into::into),
        priority,
        limits: BudgetLimits::default(),
    }
}
fn secrets() -> Arc<dyn SecretResolver> {
    let mut m = MapSecretResolver::default();
    m.0.insert("ka".into(), "sk-a".into());
    m.0.insert("kb".into(), "sk-b".into());
    Arc::new(m)
}
fn pool(cfg: PoolConfig, clock: Arc<ManualClock>, limits: BudgetLimits) -> Arc<Pool> {
    let budget = Arc::new(Budget::in_memory(limits, clock.clone()));
    Arc::new(Pool::new(cfg, Arc::new(Registry::builtin()), secrets(), budget, clock))
}
fn req(model: &str, class: DestinationClass) -> ChatRequest {
    let mut r = ChatRequest::new(model, class);
    r.messages.push(Message::user("hello"));
    r
}
async fn go(p: &Arc<Pool>, r: ChatRequest) -> Result<Collected, StreamError> {
    collect(p.chat(r, CancellationToken::new()).await.unwrap()).await
}

/// a (cloud, primary) -> b (cloud, fallback)
fn two_cloud(a: &Mock, b: &Mock) -> PoolConfig {
    PoolConfig {
        providers: vec![prov("a", ProviderKind::OpenaiCompat, a, true), prov("b", ProviderKind::Anthropic, b, true)],
        credentials: vec![cred("ca", "a", Some("ka"), 0), cred("cb", "b", Some("kb"), 0)],
        fallback: vec![FallbackStep { credential: "cb".into(), model: "b/fallback-model".into() }],
    }
}

#[tokio::test]
async fn failover_on_429_then_cooldown_then_expiry() {
    let a = start(vec![
        Script::json(429, "{\"error\":{\"message\":\"rate limit\"}}").header("retry-after", "30"),
        Script::sse(&openai_ok("from-a")),
    ])
    .await;
    let b = start(vec![
        Script::sse(&anthropic_ok("from-b")),
        Script::sse(&anthropic_ok("from-b2")),
    ])
    .await;
    let clock = Arc::new(ManualClock::new(T0));
    let p = pool(two_cloud(&a, &b), clock.clone(), BudgetLimits::default());

    let c = go(&p, req("a/m", DestinationClass::Cloud)).await.unwrap();
    assert_eq!(c.text, "from-b");
    assert_eq!(c.failovers.len(), 1);
    let (from, to, reason) = &c.failovers[0];
    assert!(from.contains("ca") && to.contains("cb") && reason.contains("RateLimited"), "{reason}");
    assert!(b.requests.lock().unwrap()[0].headers.contains("x-api-key: sk-b"));
    let st = p.status();
    assert_eq!(st[0].cooling_down_until_ms, Some(T0 + 30_000));

    // Still cooling: A is not contacted, but the switch is still announced.
    let c = go(&p, req("a/m", DestinationClass::Cloud)).await.unwrap();
    assert_eq!(c.text, "from-b2");
    assert_eq!(c.failovers.len(), 1);
    assert!(c.failovers[0].2.contains("cooling"));
    assert_eq!(a.count(), 1);

    // Cooldown expires -> A is used again, no failover.
    clock.advance_ms(30_001);
    let c = go(&p, req("a/m", DestinationClass::Cloud)).await.unwrap();
    assert_eq!(c.text, "from-a");
    assert!(c.failovers.is_empty());
    assert!(p.status()[0].cooling_down_until_ms.is_none());
}

#[tokio::test]
async fn failover_on_sse_error_before_first_token() {
    let a = start(vec![Script::sse(
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
    )])
    .await;
    let b = start(vec![Script::sse(&anthropic_ok("ok"))]).await;
    let mut cfg = two_cloud(&a, &b);
    cfg.providers[0].kind = ProviderKind::Anthropic;
    let p = pool(cfg, Arc::new(ManualClock::new(T0)), BudgetLimits::default());
    let c = go(&p, req("a/m", DestinationClass::Cloud)).await.unwrap();
    assert_eq!(c.text, "ok");
    assert!(c.failovers[0].2.contains("Overloaded"));
}

#[tokio::test]
async fn no_failover_after_first_token() {
    let a = start(vec![Script::sse(
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n\
         event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
    )])
    .await;
    let b = start(vec![Script::sse(&anthropic_ok("should-not-happen"))]).await;
    let mut cfg = two_cloud(&a, &b);
    cfg.providers[0].kind = ProviderKind::Anthropic;
    let p = pool(cfg, Arc::new(ManualClock::new(T0)), BudgetLimits::default());
    let mut s = p.chat(req("a/m", DestinationClass::Cloud), CancellationToken::new()).await.unwrap();
    use futures_util::StreamExt;
    let mut evs = vec![];
    while let Some(e) = s.next().await {
        evs.push(e);
    }
    assert!(evs.iter().any(|e| matches!(e, StreamEvent::TextDelta { text } if text == "partial")));
    assert!(matches!(evs.last(), Some(StreamEvent::Error { error }) if error.kind == FailureKind::Overloaded));
    assert!(!evs.iter().any(|e| matches!(e, StreamEvent::Failover { .. })));
    assert_eq!(b.count(), 0);
}

#[tokio::test]
async fn local_only_never_routed_to_cloud() {
    let local = start(vec![Script::json(500, "boom"), Script::sse(&openai_ok("local-ok"))]).await;
    let cloud = start(vec![Script::sse(&openai_ok("cloud"))]).await;
    // Local primary, cloud fallback listed *before* a second local fallback.
    let cfg = PoolConfig {
        providers: vec![
            prov("loc", ProviderKind::OpenaiCompat, &local, false),
            prov("cld", ProviderKind::OpenaiCompat, &cloud, true),
        ],
        credentials: vec![cred("l1", "loc", None, 0), cred("c1", "cld", Some("ka"), 0)],
        fallback: vec![FallbackStep { credential: "c1".into(), model: "cld/m".into() }],
    };
    let p = pool(cfg, Arc::new(ManualClock::new(T0)), BudgetLimits::default());
    // Local fails (500) with only cloud left: must exhaust, never touch cloud.
    let e = go(&p, req("loc/m", DestinationClass::Local)).await.unwrap_err();
    assert_eq!(e.kind, FailureKind::Exhausted);
    assert_eq!(cloud.count(), 0);

    // A Cloud-allowed request may fail over to cloud.
    let c = go(&p, req("cld/m", DestinationClass::Cloud)).await.unwrap();
    assert_eq!(c.text, "cloud");

    // No local candidate at all => typed refusal.
    let cfg = PoolConfig {
        providers: vec![prov("cld", ProviderKind::OpenaiCompat, &cloud, true)],
        credentials: vec![cred("c1", "cld", Some("ka"), 0)],
        fallback: vec![],
    };
    let p = pool(cfg, Arc::new(ManualClock::new(T0)), BudgetLimits::default());
    let before = cloud.count();
    match p.chat(req("cld/m", DestinationClass::Local), CancellationToken::new()).await {
        Err(AiError::NoEligibleCandidate(_)) => {}
        _ => panic!("expected NoEligibleCandidate"),
    }
    assert_eq!(cloud.count(), before);
}

#[tokio::test]
async fn budget_cap_refuses_before_dispatch_and_ledger_updates() {
    let a = start(vec![Script::sse(&openai_ok("x")), Script::sse(&openai_ok("y"))]).await;
    let cfg = PoolConfig {
        providers: vec![prov("a", ProviderKind::OpenaiCompat, &a, false)],
        credentials: vec![cred("ca", "a", None, 0)],
        fallback: vec![],
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".maker")).unwrap();
    std::fs::write(dir.path().join(".maker/ai_budget.json"), r#"{"daily_tokens":15}"#).unwrap();
    let clock = Arc::new(ManualClock::new(T0));
    let budget = Arc::new(Budget::open(dir.path(), clock.clone()).unwrap());
    let p = Arc::new(Pool::new(cfg, Arc::new(Registry::builtin()), secrets(), budget, clock));

    // Estimated input of a huge prompt alone would cross the cap.
    let mut big = req("a/m", DestinationClass::Local);
    big.messages.push(Message::user("z".repeat(400)));
    assert!(matches!(p.chat(big, CancellationToken::new()).await, Err(AiError::BudgetExceeded(_))));
    assert_eq!(a.count(), 0);

    // First small request runs (usage 7+3 = 10 recorded); second is under est but cap 15.
    go(&p, req("a/m", DestinationClass::Local)).await.unwrap();
    let ledger = std::fs::read_to_string(dir.path().join(".maker/ai/usage.jsonl")).unwrap();
    assert_eq!(ledger.lines().count(), 1);
    assert!(ledger.contains("\"input_tokens\":7"));
    // 10 used + estimate (2 tokens) is fine; push to the cap with a second one.
    go(&p, req("a/m", DestinationClass::Local)).await.unwrap();
    // 20 used >= 15: refused.
    assert!(matches!(
        p.chat(req("a/m", DestinationClass::Local), CancellationToken::new()).await,
        Err(AiError::BudgetExceeded(_))
    ));
    assert_eq!(a.count(), 2);
}

#[tokio::test]
async fn credential_ceiling_skips_to_next_credential() {
    let a = start(vec![Script::sse(&openai_ok("a"))]).await;
    let cfg = PoolConfig {
        providers: vec![prov("a", ProviderKind::OpenaiCompat, &a, false)],
        credentials: vec![
            CredentialConfig { limits: BudgetLimits { daily_tokens: Some(5), ..Default::default() }, ..cred("first", "a", None, 0) },
            cred("second", "a", None, 1),
        ],
        fallback: vec![],
    };
    let clock = Arc::new(ManualClock::new(T0));
    let p = pool(cfg, clock, BudgetLimits::default());
    p.budget().record(LedgerEntry {
        ts_ms: 0, credential: "first".into(), provider: "a".into(), model: "m".into(),
        input_tokens: 10, output_tokens: 0, usd: 0.0,
    });
    let c = go(&p, req("a/m", DestinationClass::Local)).await.unwrap();
    assert_eq!(c.credential.as_deref(), Some("second"));
    assert!(c.failovers[0].2.contains("first"));
}

#[tokio::test]
async fn template_adapter_blocks_and_completes() {
    use mn_template::{AiProvider, AiRequest};
    let a = start(vec![Script::sse(&openai_ok("templated"))]).await;
    let cfg = PoolConfig {
        providers: vec![prov("a", ProviderKind::OpenaiCompat, &a, false)],
        credentials: vec![cred("ca", "a", None, 0)],
        fallback: vec![],
    };
    let p = pool(cfg, Arc::new(ManualClock::new(T0)), BudgetLimits::default());
    let adapter = PoolAiProvider::new(p, tokio::runtime::Handle::current(), "a/m");
    let resp = tokio::task::spawn_blocking(move || {
        adapter.complete(&AiRequest { prompt: "p".into(), model: None, max_tokens: Some(10) })
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resp.text, "templated");
    assert_eq!(resp.provider, "ca");
}

#[test]
fn pool_config_json_roundtrip() {
    let cfg = PoolConfig::from_json(
        r#"{"providers":[{"id":"a","kind":"openai_compat","base_url":"http://localhost:11434/v1"}],
            "credentials":[{"id":"c","provider":"a","priority":1,"limits":{"daily_usd":2.5}}],
            "fallback":[{"credential":"c","model":"registry:fast"}]}"#,
    )
    .unwrap();
    assert_eq!(cfg.credentials[0].limits.daily_usd, Some(2.5));
    assert_eq!(cfg.providers[0].class(), DestinationClass::Local);
}
