//! Multi-credential account pool with cooldowns and automatic failover (§3.13.5).
//!
//! Only API keys and local endpoints are pooled. Consumer subscriptions (and
//! their OAuth tokens) are never supported credentials.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::budget::{Budget, BudgetLimits, LedgerEntry};
use crate::clock::Clock;
use crate::provider::{build_provider, Provider, ProviderConfig};
use crate::ratelimit::RateLimitInfo;
use crate::registry::{ModelEntry, Registry};
use crate::secrets::SecretResolver;
use crate::types::*;

/// One credential. `secret_ref` is a handle resolved by [`SecretResolver`];
/// the key itself never appears in config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CredentialConfig {
    pub id: String,
    pub provider: String,
    /// Absent for local endpoints that need no key.
    #[serde(default)]
    pub secret_ref: Option<String>,
    /// Lower = tried first.
    #[serde(default)]
    pub priority: i32,
    /// Daily/monthly ceilings for this credential.
    #[serde(default)]
    pub limits: BudgetLimits,
}

/// Extra candidate appended after the primary ones, e.g. a local offline model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FallbackStep {
    pub credential: String,
    /// Registry reference (`provider/model-id`, `T2`, `registry:fast`).
    pub model: String,
}

/// `.maker/ai/pool.json`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PoolConfig {
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    #[serde(default)]
    pub credentials: Vec<CredentialConfig>,
    /// Tiered fallback matrix: `primary creds -> backup creds -> ... -> local`.
    #[serde(default)]
    pub fallback: Vec<FallbackStep>,
}

impl PoolConfig {
    pub fn from_json(s: &str) -> Result<Self, AiError> {
        serde_json::from_str(s).map_err(|e| AiError::Config(format!("pool.json: {e}")))
    }
    /// Load `<project>/.maker/ai/pool.json`; missing file => empty pool.
    pub fn load(project_root: &Path) -> Result<Self, AiError> {
        match std::fs::read_to_string(project_root.join(".maker/ai/pool.json")) {
            Ok(s) => Self::from_json(&s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(AiError::Config(e.to_string())),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CredentialStatus {
    pub id: String,
    pub provider: String,
    pub cooling_down_until_ms: Option<u64>,
    pub last_failure: Option<String>,
    pub rate_limit: Option<RateLimitInfo>,
}

#[derive(Default)]
struct CredState {
    cooldown_until_ms: u64,
    last_failure: Option<String>,
    rate_limit: Option<RateLimitInfo>,
}

#[derive(Clone)]
struct Candidate {
    cred: CredentialConfig,
    entry: ModelEntry,
}

impl Candidate {
    fn label(&self) -> String {
        format!("{} ({})", self.cred.id, self.entry.id)
    }
}

const MAX_COOLDOWN_MS: u64 = 24 * 3_600_000;

pub struct Pool {
    cfg: PoolConfig,
    providers: HashMap<String, Arc<dyn Provider>>,
    registry: Arc<Registry>,
    secrets: Arc<dyn SecretResolver>,
    budget: Arc<Budget>,
    clock: Arc<dyn Clock>,
    state: Mutex<HashMap<String, CredState>>,
}

impl Pool {
    pub fn new(
        cfg: PoolConfig,
        registry: Arc<Registry>,
        secrets: Arc<dyn SecretResolver>,
        budget: Arc<Budget>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let providers = cfg.providers.iter().map(|p| (p.id.clone(), build_provider(p))).collect();
        Self { cfg, providers, registry, secrets, budget, clock, state: Mutex::new(HashMap::new()) }
    }

    /// Replace/add a provider implementation (tests, custom backends).
    pub fn with_provider(mut self, id: &str, p: Arc<dyn Provider>) -> Self {
        self.providers.insert(id.to_string(), p);
        self
    }

    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// Live per-credential telemetry for the UI.
    pub fn status(&self) -> Vec<CredentialStatus> {
        let now = self.clock.now_ms();
        let st = self.state.lock().unwrap();
        self.cfg
            .credentials
            .iter()
            .map(|c| {
                let s = st.get(&c.id);
                CredentialStatus {
                    id: c.id.clone(),
                    provider: c.provider.clone(),
                    cooling_down_until_ms: s.map(|s| s.cooldown_until_ms).filter(|&t| t > now),
                    last_failure: s.and_then(|s| s.last_failure.clone()),
                    rate_limit: s.and_then(|s| s.rate_limit.clone()),
                }
            })
            .collect()
    }

    /// Discover models on every configured provider (using the first credential
    /// of each) and merge them into a copy of the registry.
    pub async fn discover_models(&self) -> Vec<(String, Result<Vec<crate::provider::DiscoveredModel>, AiError>)> {
        let mut out = Vec::new();
        for (pid, prov) in &self.providers {
            let cred = self.cfg.credentials.iter().filter(|c| &c.provider == pid).min_by_key(|c| c.priority);
            let key = cred.and_then(|c| c.secret_ref.as_ref()).and_then(|r| self.secrets.resolve(r).ok());
            out.push((pid.clone(), prov.list_models(key.as_deref()).await));
        }
        out
    }

    fn cooldown_remaining(&self, cred: &str) -> Option<u64> {
        let now = self.clock.now_ms();
        self.state.lock().unwrap().get(cred).map(|s| s.cooldown_until_ms).filter(|&t| t > now).map(|t| t - now)
    }

    fn mark_failure(&self, cred: &str, kind: FailureKind, hint: Option<&RateLimitInfo>, msg: &str) {
        let ms = hint
            .and_then(|h| h.cooldown_hint_ms())
            .filter(|&m| m > 0)
            .unwrap_or_else(|| kind.default_cooldown_ms())
            .min(MAX_COOLDOWN_MS);
        let mut st = self.state.lock().unwrap();
        let s = st.entry(cred.to_string()).or_default();
        s.cooldown_until_ms = self.clock.now_ms() + ms;
        s.last_failure = Some(format!("{kind:?}: {msg}"));
        if let Some(h) = hint {
            s.rate_limit = Some(h.clone());
        }
    }

    fn note_rate_limit(&self, cred: &str, info: RateLimitInfo) {
        self.state.lock().unwrap().entry(cred.to_string()).or_default().rate_limit = Some(info);
    }

    /// Ordered candidate list, already filtered by destination class.
    fn candidates(&self, req: &ChatRequest) -> Result<Vec<Candidate>, AiError> {
        let mut all: Vec<Candidate> = Vec::new();
        let push_for = |all: &mut Vec<Candidate>, entry: &ModelEntry, only: Option<&str>| {
            let mut creds: Vec<&CredentialConfig> = self
                .cfg
                .credentials
                .iter()
                .filter(|c| c.provider == entry.provider() && only.is_none_or(|o| o == c.id))
                .collect();
            creds.sort_by_key(|c| c.priority);
            for c in creds {
                if !all.iter().any(|a| a.cred.id == c.id && a.entry.id == entry.id) {
                    all.push(Candidate { cred: c.clone(), entry: entry.clone() });
                }
            }
        };
        let primary = self.registry.resolve(&req.model);
        if primary.is_empty() {
            return Err(AiError::Config(format!("unknown model reference '{}'", req.model)));
        }
        for e in &primary {
            push_for(&mut all, e, None);
        }
        for step in &self.cfg.fallback {
            for e in self.registry.resolve(&step.model) {
                push_for(&mut all, &e, Some(&step.credential));
            }
        }
        // Privacy hook: a Local-only request never sees a Cloud candidate.
        let total = all.len();
        if req.destination_class == DestinationClass::Local {
            all.retain(|c| {
                self.providers.get(&c.cred.provider).is_some_and(|p| p.class() == DestinationClass::Local)
            });
        }
        if all.is_empty() {
            return Err(AiError::NoEligibleCandidate(if total > 0 {
                "request is restricted to local endpoints and no local candidate is configured".into()
            } else {
                format!("no credential configured for '{}'", req.model)
            }));
        }
        Ok(all)
    }

    /// Start a chat. Returns `Err` for refusals before dispatch (budget, no
    /// eligible candidate, bad config). Everything else arrives as events,
    /// including `Failover` notices. Failover only happens before the first
    /// content token; later errors are reported, never replayed.
    pub async fn chat(
        self: &Arc<Self>,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, StreamEvent>, AiError> {
        let candidates = self.candidates(&req)?;
        self.budget.check(req.estimate_input_tokens())?;
        let (tx, rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let pool = self.clone();
        tokio::spawn(async move { pool.run(req, candidates, cancel, tx).await });
        Ok(futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) }).boxed())
    }

    async fn run(
        &self,
        req: ChatRequest,
        candidates: Vec<Candidate>,
        cancel: CancellationToken,
        tx: tokio::sync::mpsc::Sender<StreamEvent>,
    ) {
        let est_in = req.estimate_input_tokens();
        let mut last_label = candidates[0].label();
        let mut pending_reason: Option<String> = None;
        let mut last_failure = String::from("no candidate available");
        let mut earliest_ready: Option<u64> = None;

        for cand in &candidates {
            if cancel.is_cancelled() {
                let _ = tx.send(err_event(FailureKind::Cancelled, "cancelled")).await;
                return;
            }
            let label = cand.label();
            // Skip: cooling down / over ceiling / secret problems.
            if let Some(rem) = self.cooldown_remaining(&cand.cred.id) {
                earliest_ready = Some(earliest_ready.map_or(rem, |e| e.min(rem)));
                pending_reason.get_or_insert(format!("{} is cooling down ({}s left)", cand.cred.id, rem.div_ceil(1000)));
                last_failure = format!("{} cooling down", cand.cred.id);
                continue;
            }
            if let Err(m) = self.budget.check_credential(&cand.cred.id, &cand.cred.limits, est_in) {
                pending_reason.get_or_insert(format!("{}: {m}", cand.cred.id));
                last_failure = m;
                continue;
            }
            let Some(provider) = self.providers.get(&cand.cred.provider).cloned() else {
                last_failure = format!("provider '{}' not configured", cand.cred.provider);
                continue;
            };
            // Defense in depth for the Local-only guarantee.
            if req.destination_class == DestinationClass::Local && provider.class() == DestinationClass::Cloud {
                continue;
            }
            let key = match &cand.cred.secret_ref {
                Some(r) => match self.secrets.resolve(r) {
                    Ok(k) => Some(k),
                    Err(e) => {
                        pending_reason.get_or_insert(format!("{}: secret unavailable", cand.cred.id));
                        last_failure = format!("{}: {e}", cand.cred.id);
                        continue;
                    }
                },
                None if provider.class() == DestinationClass::Cloud => {
                    last_failure = format!("{}: cloud credential has no secret_ref", cand.cred.id);
                    continue;
                }
                None => None,
            };

            if label != last_label {
                let reason = pending_reason.take().unwrap_or_else(|| last_failure.clone());
                if tx
                    .send(StreamEvent::Failover { from: last_label.clone(), to: label.clone(), reason })
                    .await
                    .is_err()
                {
                    return;
                }
                last_label = label.clone();
            }
            pending_reason = None;

            let mut wire = req.clone();
            wire.model = cand.entry.model().to_string();
            let resp = match provider.chat(key.as_deref(), wire, cancel.clone()).await {
                Ok(r) => r,
                Err(AiError::Cancelled) => {
                    let _ = tx.send(err_event(FailureKind::Cancelled, "cancelled")).await;
                    return;
                }
                Err(e) => {
                    let kind = e.kind();
                    let hint = if let AiError::Api { rate_limit, .. } = &e { Some((**rate_limit).clone()) } else { None };
                    last_failure = e.to_string();
                    if kind.failover_eligible() {
                        self.mark_failure(&cand.cred.id, kind, hint.as_ref(), &last_failure);
                        pending_reason = Some(format!("{kind:?}: {}", short(&last_failure)));
                        continue;
                    }
                    let _ = tx.send(err_event(kind, &last_failure)).await;
                    return;
                }
            };
            self.note_rate_limit(&cand.cred.id, resp.rate_limit.clone());

            if tx
                .send(StreamEvent::Started {
                    provider: cand.cred.provider.clone(),
                    credential: cand.cred.id.clone(),
                    model: cand.entry.id.clone(),
                })
                .await
                .is_err()
            {
                return;
            }

            let mut events = resp.events;
            let mut content = false;
            let mut out_chars = 0u64;
            let mut usage_recorded = false;
            while let Some(ev) = events.next().await {
                match &ev {
                    StreamEvent::Error { error } if !content && error.kind.failover_eligible() => {
                        self.mark_failure(&cand.cred.id, error.kind, None, &error.message);
                        last_failure = error.message.clone();
                        pending_reason = Some(format!("{:?}: {}", error.kind, short(&error.message)));
                        break;
                    }
                    StreamEvent::Error { .. } => {
                        // Mid-stream (or non-retryable) error: report, do not replay.
                        if content && !usage_recorded {
                            self.record(cand, est_in, out_chars.div_ceil(4));
                        }
                        let _ = tx.send(ev).await;
                        return;
                    }
                    StreamEvent::TextDelta { text } => {
                        content = true;
                        out_chars += text.chars().count() as u64;
                    }
                    StreamEvent::ToolCallDelta { arguments_delta, .. } => {
                        content = true;
                        out_chars += arguments_delta.len() as u64;
                    }
                    StreamEvent::Usage { input_tokens, output_tokens } => {
                        usage_recorded = true;
                        self.record(cand, *input_tokens, *output_tokens);
                    }
                    _ => {}
                }
                let done = matches!(ev, StreamEvent::Done { .. });
                if done && !usage_recorded {
                    self.record(cand, est_in, out_chars.div_ceil(4));
                }
                if tx.send(ev).await.is_err() {
                    return;
                }
                if done {
                    return;
                }
            }
            if content {
                // Stream ended without Done/Error after text: surface it.
                let _ = tx.send(err_event(FailureKind::Transport, "stream closed unexpectedly")).await;
                return;
            }
            // else: errored before first token -> next candidate
        }

        let msg = match earliest_ready {
            Some(ms) if last_failure.contains("cooling") => {
                format!("all candidates unavailable; next credential ready in {}s", ms.div_ceil(1000))
            }
            _ => format!("all candidates failed; last error: {last_failure}"),
        };
        let _ = tx.send(err_event(FailureKind::Exhausted, &msg)).await;
    }

    fn record(&self, cand: &Candidate, input: u64, output: u64) {
        self.budget.record(LedgerEntry {
            ts_ms: 0,
            credential: cand.cred.id.clone(),
            provider: cand.cred.provider.clone(),
            model: cand.entry.id.clone(),
            input_tokens: input,
            output_tokens: output,
            usd: cand.entry.cost_usd(input, output),
        });
    }
}

fn err_event(kind: FailureKind, msg: &str) -> StreamEvent {
    StreamEvent::Error { error: StreamError { kind, message: msg.to_string() } }
}

fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

/// Everything collected from a finished stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Collected {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    pub stop_reason: Option<StopReason>,
    pub provider: Option<String>,
    pub credential: Option<String>,
    pub model: Option<String>,
    /// `(from, to, reason)` for each failover that occurred.
    pub failovers: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON text accumulated from the argument deltas.
    pub arguments: String,
}

/// Drain a stream into a [`Collected`]; stream errors become `Err`.
pub async fn collect(mut s: BoxStream<'static, StreamEvent>) -> Result<Collected, StreamError> {
    let mut c = Collected::default();
    let mut calls: std::collections::BTreeMap<u32, ToolCall> = Default::default();
    while let Some(ev) = s.next().await {
        match ev {
            StreamEvent::Started { provider, credential, model } => {
                c.provider = Some(provider);
                c.credential = Some(credential);
                c.model = Some(model);
            }
            StreamEvent::TextDelta { text } => c.text.push_str(&text),
            StreamEvent::ToolCallDelta { index, id, name, arguments_delta } => {
                let e = calls.entry(index).or_insert_with(|| ToolCall { id: String::new(), name: String::new(), arguments: String::new() });
                if let Some(i) = id {
                    e.id = i;
                }
                if let Some(n) = name {
                    e.name = n;
                }
                e.arguments.push_str(&arguments_delta);
            }
            StreamEvent::Usage { input_tokens, output_tokens } => {
                c.usage = Some(Usage { input_tokens, output_tokens })
            }
            StreamEvent::Failover { from, to, reason } => c.failovers.push((from, to, reason)),
            StreamEvent::Done { stop_reason } => c.stop_reason = Some(stop_reason),
            StreamEvent::Error { error } => return Err(error),
        }
    }
    c.tool_calls = calls.into_values().collect();
    Ok(c)
}
