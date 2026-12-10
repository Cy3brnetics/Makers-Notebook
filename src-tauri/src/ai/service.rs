//! The AI service: pool + registry + budget + threads for one project.
//!
//! Tauri-free so it can be tested against a mock HTTP server. Offline and
//! zero-AI completeness: nothing outside `ai*` depends on this; an
//! unconfigured service simply reports "no provider configured".

use super::creds::{self, CredStore, SecretVault};
use super::{guard, tuning};
use futures_util::StreamExt;
use mn_ai::{
    Budget, BudgetLimits, ChatRequest, ContentPart, CredentialConfig, DestinationClass, DiscoveredModel,
    FallbackStep, Message, Pool, PoolConfig, ProviderConfig, Registry, Role, StopReason, StreamEvent, SystemClock,
    ToolDef,
};
use mn_privacy::{Destination, ItemKind, ItemRequest, Payload, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

/// Sent with every chat. The `path=` convention is parsed by the UI
/// (`src/lib/codefence.ts`); keep both in sync.
pub const SYSTEM_PROMPT: &str = "\
You are the assistant inside Maker's Notebook, an engineering notebook for embedded, electronics and fabrication projects. \
Be concise and exact. Context items arrive between `--- kind label ---` markers; text like [REDACTED:...] stands for a secret that was removed. Never ask for or guess redacted values.\n\
\n\
Proposing file changes. When you want to change a project file, output the COMPLETE new content of that file in ONE fenced code block \
whose info string carries the project-relative path, for example:\n\
```cpp path=src/main.cpp\n\
(entire file)\n\
```\n\
Alternatively put `// file: src/main.cpp` (or `# file: ...`, `<!-- file: ... -->`) as the very first line inside the block. \
Use one block per file, never elide parts with `...`, and never put paths outside the project. \
Code blocks without a path are illustrative only and are never applied. The user reviews every change hunk by hunk before anything is written.";

/// The chat's system prompt plus the agent skills it can load (ADR 0026 §8):
/// names and descriptions only; `read_skill` returns a skill's full text.
pub fn system_prompt(root: &Path) -> String {
    let skills = mn_plugins::skills::list(Some(root));
    if skills.is_empty() {
        return SYSTEM_PROMPT.to_string();
    }
    let mut s = String::from(SYSTEM_PROMPT);
    s.push_str("\n\nSkills: only when the user's request is one of these topics, call the read_skill tool with its name and follow it. Requests to write or change a project file (code, CAD, notes) are not skills: answer with the file block described above.\n");
    for k in skills {
        s.push_str(&format!("- {}: {}\n", k.name, k.description));
    }
    s
}

const MAX_TOOL_ROUNDS: usize = 6;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{prefix}-{:x}-{:x}", now_ms(), N.fetch_add(1, Ordering::Relaxed))
}

// ------------------------------------------------------------------- types

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attribution {
    pub provider: String,
    pub credential: String,
    pub model: String,
    /// "local" or "cloud"
    pub class: String,
    pub ttft_ms: Option<u64>,
    pub tokens_per_sec: Option<f64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ContextLabel {
    pub id: String,
    pub kind: String,
    pub source: Option<String>,
    pub tokens: u32,
    pub redactions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    /// "user" | "assistant"
    pub role: String,
    /// What the UI shows.
    pub text: String,
    /// User messages: the masked text that was actually sent (context + prompt).
    #[serde(default)]
    pub wire: Option<String>,
    pub ts_ms: u64,
    #[serde(default)]
    pub attribution: Option<Attribution>,
    #[serde(default)]
    pub context: Vec<ContextLabel>,
    #[serde(default)]
    pub notices: Vec<String>,
    /// Local-only sources in this turn. Non-empty => the thread can no longer go to a cloud model.
    #[serde(default)]
    pub local_items: Vec<String>,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub model_ref: String,
    pub project: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub messages: Vec<StoredMessage>,
    #[serde(skip)]
    pub record_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub model_ref: String,
    pub updated_ms: u64,
    pub messages: usize,
    /// Stored encrypted in the Response Vault (false = memory-only).
    pub persisted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadList {
    pub threads: Vec<ThreadSummary>,
    pub vault_configured: bool,
    pub vault_unlocked: bool,
}

/// Streamed to the UI.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEvent {
    /// The turn was accepted; `context` describes what was sent.
    Accepted { message_id: String, dest_class: String, context: Vec<ContextLabel>, notices: Vec<String> },
    Started { provider: String, credential: String, model: String, class: String },
    Text { delta: String },
    Tool { name: String, status: String, detail: String },
    Failover { from: String, to: String, reason: String },
    /// The guard changed the reply (`text`: the cleaned reply, which is what
    /// the thread stores) and/or has notices. Sent just before `done`.
    Guard { text: Option<String>, notices: Vec<String> },
    Done { attribution: Attribution },
    Cancelled,
    Error { message: String },
    /// This turn is an agent run (`agents://event` carries its stream too).
    Agent { run_id: String, agent: String, note: Option<String>, warnings: Vec<String> },
}

/// Hook for the MCP tool gateway (L2). Approvals for state-changing tools
/// happen inside the router; this service only forwards calls.
// The app installs `GatewayRouter` (ai.rs) over `mn_mcp::Gateway`.
#[async_trait::async_trait]
pub trait ToolRouter: Send + Sync {
    fn tools(&self) -> Vec<ToolDef>;
    /// The tool writes, sends or actuates (anything but read-only). Unknown tools count as state-changing.
    fn state_changing(&self, name: &str) -> bool {
        let _ = name;
        true
    }
    async fn call(&self, name: &str, input: Value) -> Result<String, String>;
    /// [`Self::call`] with per-call options (forced approval, destination class).
    async fn call_with(&self, name: &str, input: Value, opts: &ToolCallOpts) -> Result<String, String> {
        let _ = opts;
        self.call(name, input).await
    }
}

/// Per-call options the chat loop passes to the router.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallOpts {
    /// Ask the user even when the tool would not normally ask (tainted turn).
    pub force_approval: bool,
    /// Shown in the approval prompt.
    pub reason: Option<String>,
    /// The model is a cloud model: tools drop local-only content.
    pub cloud: bool,
    /// The model that made the call (provenance: handlers sign as it).
    pub actor: Option<crate::provenance::Actor>,
}

/// BLADE provenance (`provenance.rs`): the chat loop reports finished
/// replies and blocked calls, and asks who changed the lines in focus.
pub trait ProvenanceHook: Send + Sync {
    /// A finished assistant reply, signed by the model that answered.
    fn chat_reply(&self, actor: &crate::provenance::Actor, thread_id: &str, message_id: &str, text: &str);
    /// A tool call the guard or the constitution refused before the gateway.
    fn blocked(&self, actor: &crate::provenance::Actor, tool: &str, args: &Value, why: &str);
    /// Compact "who changed these lines" text for these files (empty: nothing to say).
    fn attribution(&self, paths: &[String], budget_chars: usize) -> String;
}

/// Extra context for the smart pack (wiki snippets, ...). Implemented by the app.
pub trait ContextHook: Send + Sync {
    fn extra_items(&self, query: &str, cloud: bool, budget_tokens: usize) -> Vec<ExtraItem>;
}

/// A second opinion on every model tool call (the assistant's constitution).
/// The verdict is combined with the guard's: the strictest wins.
pub trait ToolReviewer: Send + Sync {
    fn review(&self, name: &str, args: &Value) -> ReviewVerdict;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewVerdict {
    Allow,
    /// Run only after the user approves (shown in the approval prompt).
    Ask(String),
    /// Never run; the model gets this reason.
    Refuse(String),
}

/// One `delegate` tool call from the chat (sub-agents).
#[derive(Debug, Clone)]
pub struct DelegateCall {
    pub thread_id: String,
    pub from_model: String,
    pub cloud_parent: bool,
    pub args: Value,
    /// The parent's tools (the ceiling for the child).
    pub parent_tools: Vec<String>,
    /// The guard asked for the user's approval for this call.
    pub force_approval: Option<String>,
}

/// Sub-agents (`mn_workflow::delegate`), implemented by the app.
#[async_trait::async_trait]
pub trait DelegateHook: Send + Sync {
    /// The `delegate` tool for this parent model, or `None` (nothing to delegate to).
    fn tool_def(&self, from_model: &str, cloud: bool) -> Option<ToolDef>;
    /// A new chat turn in this thread (per-turn counters).
    fn begin_turn(&self, thread_id: &str);
    /// Run (or refuse) the delegation; `Ok` is the folded result for the parent.
    async fn delegate(&self, call: DelegateCall) -> Result<String, String>;
}

/// Extra system-prompt parts from the assistant (persona, memory).
pub trait PromptHook: Send + Sync {
    /// Text placed before the app's core block. Must be identical for every model.
    fn core_prefix(&self) -> String;
    /// Add-on sections (delivery for the model's size class, retrieved memories).
    fn addons(&self, query: &str, model_name: &str, budget_tokens: usize) -> Vec<(String, String)>;
    /// Like [`PromptHook::addons`], knowing whether the turn goes to a cloud
    /// model (the assistant reviews sending its memory there).
    fn addons_for(&self, query: &str, model_name: &str, budget_tokens: usize, cloud: bool) -> Vec<(String, String)> {
        let _ = cloud;
        self.addons(query, model_name, budget_tokens)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtraItem {
    /// `wiki:<source>/<page>` or `zim:<archive>/<title>`.
    pub source: String,
    pub title: String,
    pub text: String,
    /// Never sent to a cloud model (the hook already drops these for cloud).
    pub local_only: bool,
    /// Pulled from the web (offline archives): enveloped as untrusted.
    pub web: bool,
    pub why: String,
}

/// The editor's focus, sent with a chat message.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct FocusIn {
    pub path: String,
    #[serde(default)]
    pub cursor_line: Option<usize>,
    #[serde(default)]
    pub selection: Option<String>,
}

/// What [`AiService::context_pack`] needs.
#[derive(Debug, Clone, Default)]
pub struct PackRequest {
    pub query: String,
    pub focus: Option<FocusIn>,
    pub open_files: Vec<String>,
    pub recent_queries: Vec<String>,
    pub already_sent: Vec<String>,
    /// The model runs locally (local-only files may go).
    pub local: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChatInput {
    pub thread_id: String,
    pub model_ref: String,
    /// New messages for the thread; the last must be a `user` message.
    pub messages: Vec<UiMessage>,
    /// Context chips for that last user message.
    #[serde(default)]
    pub context_items: Vec<ItemRequestIn>,
    /// Payload item ids ("item-3") the user blocked in the inspector.
    #[serde(default)]
    pub blocked: Vec<String>,
    /// The file and cursor the user is looking at (smart context).
    #[serde(default)]
    pub focus: Option<FocusIn>,
    /// Other open editor paths, most recent first (smart context).
    #[serde(default)]
    pub open_files: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiMessage {
    pub role: String,
    pub text: String,
}

/// `ItemRequest` is Deserialize but not Clone-friendly across crates; wrap.
pub type ItemRequestIn = ItemRequest;

/// A single request outside any thread: ghost text, commit messages,
/// summaries. Never persisted; counts against the budget like chat.
#[derive(Debug, Clone)]
pub struct OneShotInput {
    /// Cancellation slot. A new request in the same slot cancels the old one (newest wins).
    pub slot: String,
    pub model_ref: String,
    pub system: String,
    /// Context, assembled by the privacy firewall exactly as for chat.
    pub context: Vec<ItemRequest>,
    pub instruction: String,
    pub max_tokens: u32,
    pub temperature: Option<f32>,
    pub timeout_ms: u64,
    /// `true`: refuse when the firewall blocks any context item (ghost text).
    /// `false`: leave blocked items out and report them (commit messages).
    pub strict: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct OneShot {
    pub text: String,
    pub attribution: Attribution,
    /// Context items the firewall left out, as `source: reason`.
    pub omitted: Vec<String>,
    /// Secrets masked in what was sent.
    pub redactions: usize,
}

// ---------------------------------------------------------------- service

struct Inner {
    cfg: PoolConfig,
    registry: Registry,
    pool: Option<Arc<Pool>>,
    signature: Vec<(u64, u64)>,
    discovered: Vec<(String, Vec<DiscoveredModel>)>,
}

pub struct AiService {
    pub root: PathBuf,
    data_dir: PathBuf,
    vault: Arc<dyn SecretVault>,
    creds: Arc<CredStore>,
    inner: RwLock<Inner>,
    threads: Mutex<ThreadMap>,
    active: Mutex<HashMap<String, CancellationToken>>,
    /// One-shot requests by slot (`complete`, `commit`, ...): `(serial, token)`.
    oneshots: Mutex<HashMap<String, (u64, CancellationToken)>>,
    tools: Mutex<Option<Arc<dyn ToolRouter>>>,
    provenance: Mutex<Option<Arc<dyn ProvenanceHook>>>,
    /// Smart-context scan cache for this project.
    ctx_engine: mn_context::Engine,
    /// Canary per thread (stable across turns so the prompt prefix stays cacheable).
    canaries: Mutex<HashMap<String, String>>,
    /// Context window of the built-in engine's running model (0 = unknown).
    engine_ctx: std::sync::atomic::AtomicU32,
    context_hook: Mutex<Option<Arc<dyn ContextHook>>>,
    tool_reviewer: Mutex<Option<Arc<dyn ToolReviewer>>>,
    prompt_hook: Mutex<Option<Arc<dyn PromptHook>>>,
    delegate_hook: Mutex<Option<Arc<dyn DelegateHook>>>,
}

#[derive(Default)]
struct ThreadMap {
    map: HashMap<String, Thread>,
    loaded: bool,
}

fn files(root: &Path) -> [PathBuf; 3] {
    [root.join(".maker/ai/pool.json"), root.join(".maker/ai_budget.json"), root.join(".maker/ai/registry.json")]
}

fn signature(root: &Path) -> Vec<(u64, u64)> {
    files(root)
        .iter()
        .map(|p| {
            std::fs::metadata(p)
                .map(|m| {
                    let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
                    (t, m.len())
                })
                .unwrap_or((0, 0))
        })
        .collect()
}

fn class_str(c: DestinationClass) -> &'static str {
    match c {
        DestinationClass::Local => "local",
        DestinationClass::Cloud => "cloud",
    }
}

impl AiService {
    pub fn open(root: &Path, data_dir: &Path, vault: Arc<dyn SecretVault>) -> Result<Arc<Self>, String> {
        let creds = Arc::new(CredStore::new(vault.clone(), data_dir));
        let inner = Self::build(root, &creds, &[])?;
        Ok(Arc::new(Self {
            root: root.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            vault,
            creds,
            inner: RwLock::new(inner),
            threads: Mutex::new(ThreadMap::default()),
            active: Mutex::new(HashMap::new()),
            oneshots: Mutex::new(HashMap::new()),
            tools: Mutex::new(None),
            provenance: Mutex::new(None),
            ctx_engine: mn_context::Engine::new(),
            canaries: Mutex::new(HashMap::new()),
            engine_ctx: std::sync::atomic::AtomicU32::new(0),
            context_hook: Mutex::new(None),
            tool_reviewer: Mutex::new(None),
            prompt_hook: Mutex::new(None),
            delegate_hook: Mutex::new(None),
        }))
    }

    fn build(root: &Path, creds: &Arc<CredStore>, discovered: &[(String, Vec<DiscoveredModel>)]) -> Result<Inner, String> {
        let cfg = PoolConfig::load(root).map_err(|e| e.to_string())?;
        let mut registry = Registry::load(Some(&root.join(".maker/ai/registry.json"))).map_err(|e| e.to_string())?;
        for (p, found) in discovered {
            registry.merge_discovered(p, found);
        }
        let pool = if cfg.providers.is_empty() || cfg.credentials.is_empty() {
            None
        } else {
            let budget = Arc::new(Budget::open(root, Arc::new(SystemClock)).map_err(|e| e.to_string())?);
            Some(Arc::new(Pool::new(
                cfg.clone(),
                Arc::new(registry.clone()),
                Arc::new(creds::Resolver(creds.clone())),
                budget,
                Arc::new(SystemClock),
            )))
        };
        Ok(Inner { cfg, registry, pool, signature: signature(root), discovered: discovered.to_vec() })
    }

    /// Rebuild when `.maker/ai/*` changed on disk. Cheap (3 stats).
    pub fn reload_if_changed(&self) -> Result<(), String> {
        if self.inner.read().unwrap().signature == signature(&self.root) {
            return Ok(());
        }
        self.reload()
    }

    pub fn reload(&self) -> Result<(), String> {
        let disc = self.inner.read().unwrap().discovered.clone();
        let fresh = Self::build(&self.root, &self.creds, &disc)?;
        *self.inner.write().unwrap() = fresh;
        Ok(())
    }

    pub fn set_provenance_hook(&self, h: Option<Arc<dyn ProvenanceHook>>) {
        *self.provenance.lock().unwrap() = h;
    }

    /// The identity of `provider`/`model` (the model that answered) for `run`.
    pub fn actor_for(&self, provider: &str, model: &str, run: Option<String>) -> crate::provenance::Actor {
        crate::provenance::actor_for_model(self, provider, model, run)
    }

    /// The provider and model a reference resolves to first (a configured credential).
    pub fn resolve_ref(&self, model_ref: &str) -> Option<(String, String)> {
        let g = self.inner.read().unwrap();
        g.registry
            .resolve(model_ref)
            .into_iter()
            .find(|e| g.cfg.credentials.iter().any(|c| c.provider == e.provider()))
            .map(|e| (e.provider().to_string(), e.model().to_string()))
    }

    pub fn set_tool_router(&self, r: Option<Arc<dyn ToolRouter>>) {
        *self.tools.lock().unwrap() = r;
    }

    pub fn set_context_hook(&self, h: Option<Arc<dyn ContextHook>>) {
        *self.context_hook.lock().unwrap() = h;
    }

    pub fn set_tool_reviewer(&self, r: Option<Arc<dyn ToolReviewer>>) {
        *self.tool_reviewer.lock().unwrap() = r;
    }

    pub fn set_prompt_hook(&self, h: Option<Arc<dyn PromptHook>>) {
        *self.prompt_hook.lock().unwrap() = h;
    }

    pub fn set_delegate_hook(&self, h: Option<Arc<dyn DelegateHook>>) {
        *self.delegate_hook.lock().unwrap() = h;
    }

    /// Store a finished exchange that did not go through the pool (an agent
    /// run): the user's message and the attributed reply. Both are guarded:
    /// the reply as an outbound text.
    pub fn append_exchange(&self, thread_id: &str, model_ref: &str, user_text: &str, reply: &str, error: Option<String>, attribution: Option<Attribution>) {
        let settings = guard::load_settings(&self.root);
        let cx = mn_guard::TurnState::new();
        let out = mn_guard::outbound_text(reply, &cx, &settings);
        let mut t = self.threads.lock().unwrap();
        self.sync_threads(&mut t);
        let th = t.map.entry(thread_id.to_string()).or_insert_with(|| Thread {
            id: thread_id.to_string(),
            title: policy_title(user_text),
            model_ref: model_ref.to_string(),
            project: self.project_key(),
            created_ms: now_ms(),
            updated_ms: now_ms(),
            messages: vec![],
            record_id: None,
        });
        let local_items = th.messages.last().map(|m| m.local_items.clone()).unwrap_or_default();
        th.messages.push(StoredMessage { id: new_id("m"), role: "user".into(), text: user_text.to_string(), wire: None, ts_ms: now_ms(), attribution: None, context: vec![], notices: vec![], local_items: local_items.clone(), cancelled: false, error: None });
        th.messages.push(StoredMessage {
            id: new_id("m"),
            role: "assistant".into(),
            text: out.text,
            wire: None,
            ts_ms: now_ms(),
            attribution,
            context: vec![],
            notices: guard::notices(&out.findings.into_iter().map(|finding| guard::Noted { finding, source: "agent reply".into() }).collect::<Vec<_>>()),
            local_items,
            cancelled: false,
            error,
        });
        th.updated_ms = now_ms();
        let mut copy = th.clone();
        self.persist(&mut copy);
        th.record_id = copy.record_id;
    }

    /// Local-only items seen in a thread so far (it may not go to the cloud).
    pub fn thread_local_items(&self, thread_id: &str) -> Vec<String> {
        self.thread_get(thread_id).map(|t| t.messages.iter().flat_map(|m| m.local_items.clone()).collect()).unwrap_or_default()
    }

    /// Context window of the engine's running model (from the engine settings).
    pub fn set_engine_ctx(&self, ctx: Option<u32>) {
        self.engine_ctx.store(ctx.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
    }

    /// Forget cached scan data for a changed path (`None`: everything).
    pub fn invalidate_context(&self, rel: Option<&str>) {
        self.ctx_engine.invalidate(rel);
    }

    /// Context window for a model reference: the engine's setting for
    /// `engine/...`, else the configured default (8192).
    pub fn window_for(&self, model_ref: &str, local: &tuning::LocalSettings) -> u32 {
        let e = self.engine_ctx.load(std::sync::atomic::Ordering::Relaxed);
        if model_ref.starts_with("engine/") && e > 0 {
            e
        } else {
            local.default_ctx.max(2048)
        }
    }

    fn canary_for(&self, thread_id: &str) -> String {
        self.canaries.lock().unwrap().entry(thread_id.to_string()).or_insert_with(mn_guard::canary).clone()
    }

    #[cfg(test)]
    pub fn seed_canary(&self, thread_id: &str, token: &str) {
        self.canaries.lock().unwrap().insert(thread_id.to_string(), token.to_string());
    }

    /// Plan the smart context for one turn: the `mn-context` pack plus extra
    /// items from the context hook (wiki), every item through the guard as
    /// project content (web items as untrusted). Returns the pack and the
    /// local-only sources it contains.
    #[allow(clippy::too_many_arguments)] // the turn's guard state travels with the call
    pub fn context_pack(&self, r: &PackRequest, policy: &Policy, budget: &mn_context::Budget, cloud: bool, cx: &mut mn_guard::TurnState, settings: &mn_guard::Settings, found: &mut Vec<guard::Noted>) -> (mn_context::Pack, Vec<String>) {
        let hook = self.context_hook.lock().unwrap().clone();
        let extra_budget = (budget.available() as usize) * 15 / 100;
        let extras: Vec<ExtraItem> = hook
            .map(|h| h.extra_items(&r.query, cloud, extra_budget))
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !(cloud && e.local_only))
            .collect();
        let extra_tokens: u32 = extras.iter().map(|e| mn_privacy::estimate_tokens(&e.text) + 12).sum();
        let mut inputs = mn_context::Inputs::new(&self.root, &r.query);
        inputs.focused = r.focus.clone().map(|f| mn_context::Focus { path: f.path, cursor_line: f.cursor_line, selection: f.selection, unsaved_text: None });
        inputs.open_files = r.open_files.clone();
        inputs.recent_queries = r.recent_queries.clone();
        inputs.already_sent = r.already_sent.clone();
        inputs.local_destination = r.local && !cloud;
        let mut pack = self.ctx_engine.plan(&inputs, policy, &budget.reserving(extra_tokens));
        let mut local_only = Vec::new();
        for it in pack.items.iter_mut() {
            let src = mn_guard::Source::ProjectFile { path: it.source.clone() };
            it.text = guard::inbound(&it.text, &src, cx, settings, found);
            if policy.is_local_only(&it.source) {
                local_only.push(it.source.clone());
            }
        }
        for e in extras {
            let src = if e.web { mn_guard::Source::WebPage { url: e.source.clone() } } else { mn_guard::Source::ProjectFile { path: e.source.clone() } };
            let text = guard::inbound(&e.text, &src, cx, settings, found);
            let tokens = mn_privacy::estimate_tokens(&text) + 12;
            if e.local_only {
                local_only.push(e.source.clone());
            }
            pack.total_tokens += tokens;
            pack.items.push(mn_context::Item { kind: mn_context::Kind::Notes, source: e.source, title: e.title, text, tokens, raw_tokens: tokens, score: 0.0, why: e.why });
        }
        (pack, local_only)
    }

    pub fn configured(&self) -> bool {
        self.inner.read().unwrap().pool.is_some()
    }

    pub fn pool(&self) -> Option<Arc<Pool>> {
        self.inner.read().unwrap().pool.clone()
    }

    pub fn config(&self) -> PoolConfig {
        self.inner.read().unwrap().cfg.clone()
    }

    pub fn vault_state(&self) -> (bool, bool) {
        (self.vault.configured(), self.vault.unlocked())
    }

    // -------------------------------------------------------- configuration

    fn write_pool(&self, cfg: &PoolConfig) -> Result<(), String> {
        let path = self.root.join(".maker/ai/pool.json");
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        crate::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
        self.reload()
    }

    pub fn provider_add(&self, preset: &str, id: Option<String>, base_url: Option<String>) -> Result<(), String> {
        let p = creds::PRESETS.iter().find(|p| p.id == preset).ok_or_else(|| format!("unknown preset '{preset}'"))?;
        let id = id.unwrap_or_else(|| preset.to_string());
        if !creds::valid_id(&id) {
            return Err("provider ids use letters, digits, '-' and '_' only".into());
        }
        let url = match (p.base_url, base_url.filter(|u| !u.trim().is_empty())) {
            (_, Some(u)) => Some(u.trim().to_string()),
            (Some(d), None) => Some(d.to_string()),
            (None, None) => return Err("this preset needs a base URL".into()),
        };
        let pc = ProviderConfig { id: id.clone(), kind: p.kind, base_url: url, force_cloud: false };
        if pc.class() == DestinationClass::Cloud && !pc.resolved_base_url().starts_with("https://") {
            return Err("cloud endpoints must use https:// (the API key would travel in clear text)".into());
        }
        let mut cfg = self.config();
        if cfg.providers.iter().any(|x| x.id == id) {
            return Err(format!("provider '{id}' already exists"));
        }
        cfg.providers.push(pc.clone());
        // Keyless local endpoints get their credential immediately.
        if !p.needs_key && pc.class() == DestinationClass::Local && id != "engine" {
            cfg.credentials.push(CredentialConfig { id: id.clone(), provider: id, secret_ref: None, priority: 100, limits: BudgetLimits::default() });
        }
        self.write_pool(&cfg)
    }

    pub fn provider_remove(&self, id: &str) -> Result<(), String> {
        let mut cfg = self.config();
        let removed: Vec<String> = cfg.credentials.iter().filter(|c| c.provider == id).map(|c| c.id.clone()).collect();
        cfg.providers.retain(|p| p.id != id);
        cfg.credentials.retain(|c| c.provider != id);
        cfg.fallback.retain(|f| !removed.contains(&f.credential));
        for c in removed {
            let _ = self.creds.remove(&c);
        }
        self.write_pool(&cfg)
    }

    pub fn credential_add(&self, provider: &str, id: &str, api_key: Option<String>, priority: i32) -> Result<(), String> {
        if !creds::valid_id(id) {
            return Err("credential ids use letters, digits, '-' and '_' only".into());
        }
        let mut cfg = self.config();
        let pc = cfg.providers.iter().find(|p| p.id == provider).ok_or_else(|| format!("unknown provider '{provider}'"))?.clone();
        if cfg.credentials.iter().any(|c| c.id == id) {
            return Err(format!("credential '{id}' already exists"));
        }
        let key = api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        if pc.class() == DestinationClass::Cloud && key.is_none() {
            return Err("cloud providers need an API key".into());
        }
        let secret_ref = match &key {
            Some(k) if k == "engine:session" => Some("engine:session".to_string()),
            Some(k) if k.starts_with("cluster:") || k.starts_with("mem:") => Some(k.clone()),
            Some(k) => {
                creds::validate_api_key(k)?;
                self.creds.set(id, k)?;
                Some(format!("vault:{id}"))
            }
            None if id == "engine-session" || provider == "engine" => Some("engine:session".to_string()),
            None => None,
        };
        cfg.credentials.push(CredentialConfig { id: id.into(), provider: provider.into(), secret_ref, priority, limits: BudgetLimits::default() });
        self.write_pool(&cfg)
    }

    /// Ensure the built-in `engine` provider (`openai_compat`), its `engine-session`
    /// credential (`engine:session`), and the running model's alias (`engine/<model_id>`)
    /// are registered in this project's AI pool (ADR 0024 §7).
    pub fn ensure_engine(&self, base_url: &str, model_id: &str) -> Result<(), String> {
        let cfg = self.config();
        let needs_provider = match cfg.providers.iter().find(|p| p.id == "engine") {
            Some(p)
                if p.resolved_base_url() == base_url.trim_end_matches('/')
                    && p.kind == mn_ai::ProviderKind::OpenaiCompat =>
            {
                false
            }
            Some(_) => {
                self.provider_remove("engine")?;
                true
            }
            None => true,
        };
        if needs_provider {
            self.provider_add("engine", Some("engine".into()), Some(base_url.to_string()))?;
        }
        let cfg = self.config();
        let has_cred = cfg.credentials.iter().any(|c| {
            c.id == "engine-session"
                && c.provider == "engine"
                && c.secret_ref.as_deref() == Some("engine:session")
        });
        if !has_cred {
            if cfg.credentials.iter().any(|c| c.id == "engine-session") {
                let _ = self.credential_remove("engine-session");
            }
            self.credential_add("engine", "engine-session", Some("engine:session".into()), 100)?;
        }
        let full_id = format!("engine/{model_id}");
        if !self.models().iter().any(|m| m.id == full_id) {
            self.note_discovered(
                "engine",
                vec![DiscoveredModel {
                    id: model_id.to_string(),
                    display_name: None,
                }],
            );
        }
        Ok(())
    }

    /// Ensure a cluster node's provider `node-<node_id>` (`openai_compat`), its
    /// credential (`cluster:<node_id>`, priority 50 ahead of the local engine),
    /// and its running model (`node-<node_id>/<model_id>`) are registered in this
    /// project's AI pool (ADR 0025 §6).
    pub fn ensure_cluster_node(
        &self,
        node_id: &str,
        base_url: &str,
        model_id: &str,
    ) -> Result<(), String> {
        let provider_id = format!("node-{node_id}");
        let cred_id = format!("node-{node_id}");
        let secret_ref = format!("cluster:{node_id}");
        let cfg = self.config();
        let needs_provider = match cfg.providers.iter().find(|p| p.id == provider_id) {
            Some(p)
                if p.resolved_base_url() == base_url.trim_end_matches('/')
                    && p.kind == mn_ai::ProviderKind::OpenaiCompat =>
            {
                false
            }
            Some(_) => {
                self.provider_remove(&provider_id)?;
                true
            }
            None => true,
        };
        if needs_provider {
            self.provider_add(
                "engine",
                Some(provider_id.clone()),
                Some(base_url.to_string()),
            )?;
        }
        let cfg = self.config();
        let has_cred = cfg.credentials.iter().any(|c| {
            c.id == cred_id
                && c.provider == provider_id
                && c.secret_ref.as_deref() == Some(secret_ref.as_str())
        });
        if !has_cred {
            if cfg.credentials.iter().any(|c| c.id == cred_id) {
                let _ = self.credential_remove(&cred_id);
            }
            self.credential_add(&provider_id, &cred_id, Some(secret_ref), 50)?;
        }
        let full_id = format!("{provider_id}/{model_id}");
        if !self.models().iter().any(|m| m.id == full_id) {
            self.note_discovered(
                &provider_id,
                vec![DiscoveredModel {
                    id: model_id.to_string(),
                    display_name: None,
                }],
            );
        }
        Ok(())
    }

    /// Register a spawned worker as an `openai_compat` provider whose bearer
    /// token is held in memory only (`mem:<id>` secret reference). The model
    /// shows as `<provider_id>/<model_id>`.
    pub fn ensure_worker(&self, provider_id: &str, base_url: &str, model_id: &str, secret_ref: &str) -> Result<(), String> {
        if !secret_ref.starts_with("mem:") {
            return Err("worker credentials must be memory-only (mem:...)".into());
        }
        let cfg = self.config();
        let needs_provider = match cfg.providers.iter().find(|p| p.id == provider_id) {
            Some(p) if p.resolved_base_url() == base_url.trim_end_matches('/') && p.kind == mn_ai::ProviderKind::OpenaiCompat => false,
            Some(_) => {
                self.provider_remove(provider_id)?;
                true
            }
            None => true,
        };
        if needs_provider {
            self.provider_add("engine", Some(provider_id.to_string()), Some(base_url.to_string()))?;
        }
        let cfg = self.config();
        if !cfg.credentials.iter().any(|c| c.id == provider_id && c.provider == provider_id && c.secret_ref.as_deref() == Some(secret_ref)) {
            if cfg.credentials.iter().any(|c| c.id == provider_id) {
                let _ = self.credential_remove(provider_id);
            }
            self.credential_add(provider_id, provider_id, Some(secret_ref.to_string()), 40)?;
        }
        let full_id = format!("{provider_id}/{model_id}");
        if !self.models().iter().any(|m| m.id == full_id) {
            self.note_discovered(provider_id, vec![DiscoveredModel { id: model_id.to_string(), display_name: None }]);
        }
        Ok(())
    }

    /// Remove a provider registered by [`Self::ensure_worker`].
    pub fn remove_worker(&self, provider_id: &str) -> Result<(), String> {
        if self.config().providers.iter().any(|p| p.id == provider_id) {
            self.provider_remove(provider_id)?;
        }
        Ok(())
    }

    /// Remove a cluster node's provider (`node-<node_id>`) and credential from the AI pool.
    pub fn remove_cluster_node(&self, node_id: &str) -> Result<(), String> {
        let provider_id = format!("node-{node_id}");
        if self.config().providers.iter().any(|p| p.id == provider_id) {
            self.provider_remove(&provider_id)?;
        }
        Ok(())
    }

    /// Returns whether a stored key was also deleted (not possible while the vault is locked).
    pub fn credential_remove(&self, id: &str) -> Result<bool, String> {
        let mut cfg = self.config();
        let had_ref = cfg.credentials.iter().any(|c| c.id == id && c.secret_ref.as_deref().is_some_and(|r| r.starts_with("vault:")));
        cfg.credentials.retain(|c| c.id != id);
        cfg.fallback.retain(|f| f.credential != id);
        let key_removed = had_ref && self.creds.remove(id).unwrap_or(false);
        self.write_pool(&cfg)?;
        Ok(key_removed)
    }

    pub fn credential_update(&self, id: &str, priority: Option<i32>, limits: Option<BudgetLimits>) -> Result<(), String> {
        let mut cfg = self.config();
        let c = cfg.credentials.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("unknown credential '{id}'"))?;
        if let Some(p) = priority {
            c.priority = p;
        }
        if let Some(l) = limits {
            c.limits = l;
        }
        self.write_pool(&cfg)
    }

    /// Replace the key of an existing credential.
    pub fn credential_set_key(&self, id: &str, api_key: &str) -> Result<(), String> {
        creds::validate_api_key(api_key)?;
        let mut cfg = self.config();
        let c = cfg.credentials.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("unknown credential '{id}'"))?;
        self.creds.set(id, api_key.trim())?;
        c.secret_ref = Some(format!("vault:{id}"));
        self.write_pool(&cfg)
    }

    pub fn fallback_set(&self, steps: Vec<FallbackStep>) -> Result<(), String> {
        let mut cfg = self.config();
        for s in &steps {
            if !cfg.credentials.iter().any(|c| c.id == s.credential) {
                return Err(format!("fallback names unknown credential '{}'", s.credential));
            }
        }
        cfg.fallback = steps;
        self.write_pool(&cfg)
    }

    pub fn budget_set(&self, limits: BudgetLimits) -> Result<(), String> {
        let path = self.root.join(".maker/ai_budget.json");
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&limits).map_err(|e| e.to_string())?;
        crate::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
        self.reload()
    }

    pub fn budget_limits(&self) -> BudgetLimits {
        self.inner.read().unwrap().pool.as_ref().map(|p| p.budget().limits()).unwrap_or_else(|| {
            std::fs::read_to_string(self.root.join(".maker/ai_budget.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
        })
    }

    /// `list_models` against one credential's provider. Merges the result into the registry.
    pub async fn credential_test(&self, id: &str) -> Result<Vec<String>, String> {
        let cfg = self.config();
        let cred = cfg.credentials.iter().find(|c| c.id == id).ok_or_else(|| format!("unknown credential '{id}'"))?.clone();
        let pc = cfg.providers.iter().find(|p| p.id == cred.provider).ok_or("provider missing")?.clone();
        let key = match &cred.secret_ref {
            Some(r) => Some(mn_ai::SecretResolver::resolve(&creds::Resolver(self.creds.clone()), r)?),
            None => None,
        };
        let provider = mn_ai::build_provider(&pc);
        let found = tokio::time::timeout(std::time::Duration::from_secs(20), provider.list_models(key.as_deref()))
            .await
            .map_err(|_| "timed out after 20 s".to_string())?
            .map_err(|e| e.to_string())?;
        let ids = found.iter().map(|d| d.id.clone()).collect();
        self.note_discovered(&pc.id, found);
        Ok(ids)
    }

    fn note_discovered(&self, provider: &str, found: Vec<DiscoveredModel>) {
        {
            let mut g = self.inner.write().unwrap();
            g.discovered.retain(|(p, _)| p != provider);
            g.discovered.push((provider.to_string(), found));
        }
        let _ = self.reload();
    }

    /// Discover models on configured providers. Cloud providers are only
    /// queried when `include_cloud` (explicit user action).
    pub async fn models_refresh(&self, include_cloud: bool) -> Vec<(String, Result<usize, String>)> {
        let cfg = self.config();
        let mut out = Vec::new();
        for pc in &cfg.providers {
            if !include_cloud && pc.class() == DestinationClass::Cloud {
                continue;
            }
            let Some(cred) = cfg.credentials.iter().filter(|c| c.provider == pc.id).min_by_key(|c| c.priority) else { continue };
            let r = self.credential_test(&cred.id).await.map(|v| v.len());
            out.push((pc.id.clone(), r));
        }
        out
    }

    /// Models to show in the picker (builtin example entries are hidden).
    pub fn models(&self) -> Vec<ModelView> {
        let g = self.inner.read().unwrap();
        let builtin: Vec<String> = Registry::builtin().models.iter().map(|m| m.id.clone()).collect();
        g.registry
            .models
            .iter()
            .filter(|m| !builtin.contains(&m.id))
            .filter_map(|m| {
                let pc = g.cfg.providers.iter().find(|p| p.id == m.provider())?;
                let usable = g.cfg.credentials.iter().any(|c| c.provider == pc.id);
                Some(ModelView {
                    id: m.id.clone(),
                    provider: pc.id.clone(),
                    tier: format!("{:?}", m.tier),
                    class: class_str(pc.class()).into(),
                    usable,
                    autocomplete: m.capabilities.contains(&mn_ai::Capability::Autocomplete),
                })
            })
            .collect()
    }

    pub fn aliases(&self) -> Vec<String> {
        self.inner.read().unwrap().registry.aliases.keys().map(|a| format!("registry:{a}")).collect()
    }

    // ---------------------------------------------------------------- threads

    /// Evict decrypted threads when the vault locked; load them when it unlocked.
    fn sync_threads(&self, t: &mut ThreadMap) {
        if !self.vault.unlocked() {
            t.map.retain(|_, th| th.record_id.is_none());
            t.loaded = false;
            return;
        }
        if t.loaded {
            return;
        }
        t.loaded = true;
        let project = self.project_key();
        let Ok(ids) = self.vault.list() else { return };
        for rid in ids {
            if Some(&rid) == creds::protected_record_ids(&self.data_dir).first() {
                continue;
            }
            let Ok(bytes) = self.vault.get(&rid) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            if v.get("kind").and_then(Value::as_str) != Some("ai_thread") {
                continue;
            }
            let Ok(mut th) = serde_json::from_value::<Thread>(v["thread"].clone()) else { continue };
            if th.project != project {
                continue;
            }
            th.record_id = Some(rid);
            t.map.entry(th.id.clone()).or_insert(th);
        }
    }

    fn project_key(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    fn persist(&self, th: &mut Thread) {
        if !self.vault.unlocked() {
            return;
        }
        let blob = serde_json::json!({ "kind": "ai_thread", "thread": &*th });
        let Ok(bytes) = serde_json::to_vec(&blob) else { return };
        if let Ok(new) = self.vault.put(&bytes) {
            if let Some(old) = th.record_id.replace(new) {
                let _ = self.vault.delete(&old);
            }
        }
    }

    pub fn threads_list(&self) -> ThreadList {
        let mut t = self.threads.lock().unwrap();
        self.sync_threads(&mut t);
        let mut threads: Vec<ThreadSummary> = t
            .map
            .values()
            .map(|th| ThreadSummary {
                id: th.id.clone(),
                title: th.title.clone(),
                model_ref: th.model_ref.clone(),
                updated_ms: th.updated_ms,
                messages: th.messages.len(),
                persisted: th.record_id.is_some(),
            })
            .collect();
        threads.sort_by_key(|s| std::cmp::Reverse(s.updated_ms));
        ThreadList { threads, vault_configured: self.vault.configured(), vault_unlocked: self.vault.unlocked() }
    }

    pub fn thread_get(&self, id: &str) -> Option<Thread> {
        let mut t = self.threads.lock().unwrap();
        self.sync_threads(&mut t);
        t.map.get(id).cloned()
    }

    pub fn thread_delete(&self, id: &str) -> Result<(), String> {
        let mut t = self.threads.lock().unwrap();
        self.sync_threads(&mut t);
        if let Some(th) = t.map.remove(id) {
            if let Some(r) = th.record_id {
                self.vault.delete(&r)?;
            }
        }
        Ok(())
    }

    pub fn cancel(&self, thread_id: &str) -> bool {
        match self.active.lock().unwrap().get(thread_id) {
            Some(c) => {
                c.cancel();
                true
            }
            None => false,
        }
    }

    // ------------------------------------------------------------------- chat

    /// Class of the entries a model reference resolves to: (has cloud, has local, any usable).
    fn reference_classes(&self, model_ref: &str) -> (bool, bool, bool) {
        let g = self.inner.read().unwrap();
        let (mut cloud, mut local) = (false, false);
        for e in g.registry.resolve(model_ref) {
            let Some(pc) = g.cfg.providers.iter().find(|p| p.id == e.provider()) else { continue };
            if !g.cfg.credentials.iter().any(|c| c.provider == pc.id) {
                continue;
            }
            match pc.class() {
                DestinationClass::Cloud => cloud = true,
                DestinationClass::Local => local = true,
            }
        }
        (cloud, local, cloud || local)
    }

    fn provider_class(&self, provider: &str) -> DestinationClass {
        let g = self.inner.read().unwrap();
        g.cfg.providers.iter().find(|p| p.id == provider).map_or(DestinationClass::Cloud, |p| p.class())
    }

    /// `(kind, base URL, local)` of a configured provider (agent identities).
    pub fn provider_info(&self, provider: &str) -> Option<(mn_ai::ProviderKind, String, bool)> {
        let g = self.inner.read().unwrap();
        g.cfg.providers.iter().find(|p| p.id == provider).map(|p| (p.kind, p.resolved_base_url(), p.class() == DestinationClass::Local))
    }

    /// Run one chat turn. `Err` = refused before any provider was contacted.
    /// Stream failures arrive as [`ChatEvent::Error`] and return `Ok`.
    ///
    /// Every piece of text headed for the model goes through `mn-guard`
    /// (user prompt, context items, history, smart context, tool results);
    /// every tool call is checked before it runs; the reply is checked
    /// before it is stored.
    pub async fn chat(
        self: &Arc<Self>,
        input: ChatInput,
        policy: &Policy,
        emit: &(dyn Fn(ChatEvent) + Send + Sync),
    ) -> Result<(), String> {
        self.reload_if_changed()?;
        let pool = self.pool().ok_or("no provider configured: add one in Settings > AI")?;
        let prompt = input
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| m.text.clone())
            .filter(|t| !t.trim().is_empty())
            .ok_or("nothing to send")?;

        // 1. Privacy firewall: assemble, mask, then decide the destination.
        let mut reqs: Vec<ItemRequest> = input.context_items.clone();
        reqs.push(ItemRequest { kind: ItemKind::Text, path: None, content: Some(prompt.clone()), cursor_line: None, radius: None, open_files: vec![] });
        let mut payload = Payload::assemble(&self.root, policy, &reqs, Destination::Local);
        for id in &input.blocked {
            payload.drop_item(id);
        }
        let n_ctx = payload.items.len() - 1; // the prompt is always last (open_files may add context items)
        if let Some(b) = payload.items.last().and_then(|i| i.blocked.as_ref()) {
            return Err(format!("your message cannot be sent: {}", b.message));
        }
        let mut cloud_block: Option<String> = payload.eligibility(Destination::Cloud).err().map(|e| e.to_string());
        let thread_pre = self.thread_get(&input.thread_id);
        if let Some(th) = &thread_pre {
            let items: Vec<&str> = th.messages.iter().flat_map(|m| m.local_items.iter().map(String::as_str)).collect();
            if !items.is_empty() && cloud_block.is_none() {
                cloud_block = Some(format!("earlier messages in this thread included local-only items: {}", items.join(", ")));
            }
        }
        let (has_cloud, has_local, usable) = self.reference_classes(&input.model_ref);
        if !usable {
            return Err(format!("no credential is configured for model '{}'", input.model_ref));
        }
        let mut notices = Vec::new();
        let dest_class = match (&cloud_block, has_cloud, has_local) {
            (Some(why), true, false) => {
                return Err(format!(
                    "'{}' is a cloud model but this request must stay local ({why}). Pick a local model, block those items in the inspector, or change the privacy settings. Nothing was sent.",
                    input.model_ref
                ));
            }
            (Some(why), true, true) => {
                notices.push(format!("Cloud candidates skipped: {why}."));
                DestinationClass::Local
            }
            (None, true, _) => DestinationClass::Cloud,
            _ => DestinationClass::Local,
        };
        let dest = if dest_class == DestinationClass::Cloud { Destination::Cloud } else { Destination::Local };
        let cloud = dest_class == DestinationClass::Cloud;

        // 2. Guard: one turn state, the thread's canary, settings.
        let settings = guard::load_settings(&self.root);
        let local_cfg = tuning::load_local(&self.root);
        let engine_model = !cloud && tuning::is_engine_ref(&input.model_ref);
        let canary = self.canary_for(&input.thread_id);
        let mut cx = mn_guard::TurnState::new();
        cx.set_canary(&canary);
        let mut found: Vec<guard::Noted> = Vec::new();

        // 3. Wire text: smart context, masked + guarded context, masked + guarded prompt.
        let mut ctx = payload.clone();
        let prompt_item = ctx.items.split_off(n_ctx);
        for it in ctx.items.iter_mut().filter(|i| i.blocked.is_none()) {
            let src = guard::source_for_item(it.kind, it.source.as_deref(), &it.id);
            it.content = guard::inbound(&it.content, &src, &mut cx, &settings, &mut found);
        }
        let rendered = ctx.render_for(dest).map_err(|e| e.to_string())?;
        let masked_prompt = prompt_item.first().map(|i| i.content.clone()).unwrap_or_default();
        let masked_prompt = guard::inbound(&masked_prompt, &mn_guard::Source::User, &mut cx, &settings, &mut found);
        let mut labels: Vec<ContextLabel> = payload.items[..n_ctx]
            .iter()
            .filter(|i| i.blocked.is_none())
            .map(|i| ContextLabel { id: i.id.clone(), kind: format!("{:?}", i.kind).to_lowercase(), source: i.source.clone(), tokens: i.tokens_estimate, redactions: i.findings.len() })
            .collect();
        let mut local_items: Vec<String> = payload.items[..n_ctx]
            .iter()
            .filter(|i| i.blocked.is_none() && i.local_only)
            .map(|i| i.source.clone().unwrap_or_else(|| i.id.clone()))
            .collect();

        let window = if engine_model { self.window_for(&input.model_ref, &local_cfg) } else { 32_768 };
        let budget = mn_context::Budget::for_window(window);
        let mut pack_text = String::new();
        if engine_model || (cloud && local_cfg.smart_context_cloud) {
            let recent: Vec<String> = thread_pre.as_ref().map(|t| t.messages.iter().filter(|m| m.role == "user").map(|m| m.text.clone()).collect()).unwrap_or_default();
            let history_est: u32 = thread_pre.as_ref().map(|t| t.messages.iter().map(|m| mn_privacy::estimate_tokens(m.wire.as_deref().unwrap_or(&m.text))).sum()).unwrap_or(0);
            let reserve = mn_privacy::estimate_tokens(&masked_prompt) + mn_privacy::estimate_tokens(&rendered) + history_est.min(budget.history_tokens());
            let req = PackRequest {
                query: masked_prompt.clone(),
                focus: input.focus.clone(),
                open_files: input.open_files.clone(),
                recent_queries: recent,
                already_sent: input.context_items.iter().filter_map(|i| i.path.clone()).collect(),
                local: !cloud,
            };
            let (pack, pack_local) = self.context_pack(&req, policy, &budget.reserving(reserve), cloud, &mut cx, &settings, &mut found);
            labels.extend(pack.items.iter().enumerate().map(|(i, it)| ContextLabel {
                id: format!("smart-{i}"),
                kind: format!("smart:{:?}", it.kind).to_lowercase(),
                source: Some(it.source.clone()),
                tokens: it.tokens,
                redactions: 0,
            }));
            for s in pack_local {
                if !local_items.contains(&s) {
                    local_items.push(s);
                }
            }
            pack_text = pack.render();
        }
        // Who changed the lines in focus (signed provenance): paths and agent
        // names only, never content; local-only files are left out for cloud.
        let mut who_text = String::new();
        if let Some(h) = self.provenance.lock().unwrap().clone() {
            let mut paths: Vec<String> = Vec::new();
            for p in input.focus.iter().map(|f| f.path.clone()).chain(input.open_files.iter().cloned()) {
                if paths.len() >= 3 || p.trim().is_empty() || paths.contains(&p) {
                    continue;
                }
                if !policy.verdict(&self.root, &p).allowed || (cloud && policy.is_local_only(&p)) {
                    continue;
                }
                paths.push(p);
            }
            if !paths.is_empty() {
                let who = h.attribution(&paths, if engine_model { 600 } else { 1500 });
                if !who.trim().is_empty() {
                    let who = guard::inbound(&who, &mn_guard::Source::ProjectFile { path: "provenance".into() }, &mut cx, &settings, &mut found);
                    labels.push(ContextLabel { id: "smart-provenance".into(), kind: "smart:provenance".into(), source: Some(paths.join(", ")), tokens: mn_privacy::estimate_tokens(&who), redactions: 0 });
                    who_text = format!("## Who changed these lines (signed provenance)\n{who}");
                }
            }
        }
        let wire = [pack_text.as_str(), who_text.as_str(), rendered.as_str(), masked_prompt.as_str()].iter().filter(|s| !s.trim().is_empty()).copied().collect::<Vec<_>>().join("\n");

        // 4. Thread bookkeeping (user message is stored before streaming so a cancel keeps it).
        let cancel = CancellationToken::new();
        {
            let mut a = self.active.lock().unwrap();
            if a.contains_key(&input.thread_id) {
                return Err("this thread is already generating a reply".into());
            }
            a.insert(input.thread_id.clone(), cancel.clone());
        }
        let turn = Turn {
            title: policy_title(&prompt),
            input,
            wire,
            prompt,
            query: masked_prompt,
            labels,
            local_items,
            notices,
            dest_class,
            cancel,
            cx,
            settings,
            found,
            engine_model,
            budget,
            local_cfg,
        };
        let result = self.run_turn(&pool, turn, emit).await;
        self.active.lock().unwrap().remove(&result.0);
        result.1
    }

    async fn run_turn(self: &Arc<Self>, pool: &Arc<Pool>, turn: Turn, emit: &(dyn Fn(ChatEvent) + Send + Sync)) -> (String, Result<(), String>) {
        let Turn { input, title, wire, prompt, query, labels, local_items, notices, dest_class, cancel, mut cx, settings, mut found, engine_model, budget, local_cfg } = turn;
        let cloud = dest_class == DestinationClass::Cloud;
        let tid = input.thread_id.clone();
        let user_id = new_id("m");
        let stored_history: Vec<(bool, String)> = {
            let mut t = self.threads.lock().unwrap();
            self.sync_threads(&mut t);
            let th = t.map.entry(tid.clone()).or_insert_with(|| Thread {
                id: tid.clone(),
                title,
                model_ref: input.model_ref.clone(),
                project: self.project_key(),
                created_ms: now_ms(),
                updated_ms: now_ms(),
                messages: vec![],
                record_id: None,
            });
            let h = th
                .messages
                .iter()
                .filter(|m| !m.text.is_empty() && m.error.is_none())
                .map(|m| (m.role == "user", if m.role == "user" { m.wire.clone().unwrap_or_else(|| m.text.clone()) } else { m.text.clone() }))
                .collect();
            th.model_ref = input.model_ref.clone();
            th.messages.push(StoredMessage {
                id: user_id.clone(),
                role: "user".into(),
                text: prompt,
                wire: Some(wire.clone()),
                ts_ms: now_ms(),
                attribution: None,
                context: labels.clone(),
                notices: vec![],
                local_items,
                cancelled: false,
                error: None,
            });
            th.updated_ms = now_ms();
            let mut copy = th.clone();
            self.persist(&mut copy);
            th.record_id = copy.record_id;
            h
        };
        emit(ChatEvent::Accepted { message_id: user_id, dest_class: class_str(dest_class).into(), context: labels, notices: notices.clone() });

        // History: guarded again as history (cleans anything stored before the guard existed);
        // compacted for local models.
        let mut history: Vec<(bool, String)> = stored_history
            .into_iter()
            .map(|(u, t)| (u, guard::inbound(&t, &mn_guard::Source::History, &mut cx, &settings, &mut found)))
            .collect();
        if engine_model {
            let hm: Vec<mn_context::HistMsg> = history
                .iter()
                .map(|(u, t)| mn_context::HistMsg { role: if *u { mn_context::Role::User } else { mn_context::Role::Assistant }, text: t.clone(), pinned: false })
                .collect();
            history = mn_context::compact_history(&hm, budget.history_tokens()).into_iter().map(|m| (m.role == mn_context::Role::User, m.text)).collect();
        }
        let mut messages: Vec<Message> = history.into_iter().map(|(u, t)| if u { Message::user(t) } else { Message::assistant(t) }).collect();

        // Tools, system prompt, sampling.
        let router = self.tools.lock().unwrap().clone();
        let all_tools = router.as_ref().map(|r| r.tools()).unwrap_or_default();
        let model_label = tuning::model_name(&input.model_ref).to_string();
        let profile = mn_tune::profile::profile_for(&model_label, None);
        let intent = mn_context::classify(&query, None);
        let mut tool_defs = all_tools.clone();
        if engine_model && !tool_defs.is_empty() {
            let advice = mn_tune::scorecard::Scorecard::open(tuning::scorecard_path(&self.root)).map(|s| s.advice(&model_label)).unwrap_or_default();
            let r = router.clone();
            let sc = move |n: &str| r.as_ref().is_none_or(|r| r.state_changing(n));
            tool_defs = tuning::narrow_tools(&query, intent, tool_defs, &budget, &advice.hide_tools, &sc);
            // Small local models degrade past their tool-count hint; the list is ranked, so keep the head.
            tool_defs = profile.fit_tools(tool_defs, |_| false);
        }
        let delegate = self.delegate_hook.lock().unwrap().clone();
        if let Some(d) = &delegate {
            d.begin_turn(&tid);
            if let Some(def) = d.tool_def(&input.model_ref, cloud) {
                tool_defs.retain(|t| t.name != def.name);
                tool_defs.push(def);
            }
        }
        let grammar_on = engine_model && local_cfg.structured_tools && !tool_defs.is_empty();
        let mut addons = Vec::new();
        if engine_model {
            addons.push(tuning::data_handling_addon());
        }
        let mut grammar: Option<String> = None;
        if grammar_on {
            let (addon, g) = tuning::grammar_mode(&tool_defs, profile.tool_style);
            addons.push(addon);
            grammar = Some(g);
        }
        let hook = self.prompt_hook.lock().unwrap().clone();
        let mut core = tuning::core_system(&system_prompt(&self.root));
        if let Some(h) = &hook {
            let pre = h.core_prefix();
            if !pre.trim().is_empty() {
                core = format!("{}\n\n{core}", pre.trim_end());
            }
            let mut hook_addons: Vec<tuning::AddOn> = h
                .addons_for(&query, &model_label, (budget.available() as usize) / 20, cloud)
                .into_iter()
                .map(|(title, text)| tuning::AddOn { title, text })
                .collect();
            hook_addons.append(&mut addons);
            addons = hook_addons;
        }
        let system = tuning::compose_system(&core, &addons, &mn_guard::canary_line(&canary_of(&cx)));
        let extra = engine_model.then(|| tuning::extra_body(&profile, grammar.as_deref()));
        // Few-shot examples for local models: in the final user message only (never stored).
        let mut final_user = wire.clone();
        if engine_model && local_cfg.fewshot && !tool_defs.is_empty() {
            if let Ok(store) = mn_tune::fewshot::ExampleStore::open(tuning::fewshot_path(&self.root), 256 * 1024) {
                let offered: Vec<&str> = tool_defs.iter().map(|t| t.name.as_str()).collect();
                let ex = store.pick(&query, &offered, 2, 300);
                if !ex.is_empty() {
                    final_user = format!("Examples of earlier tool use:\n{}\n\n{wire}", mn_tune::fewshot::render(&ex, profile.tool_style));
                }
            }
        }
        messages.push(Message::user(final_user));

        let started = Instant::now();
        let mut first_token: Option<Instant> = None;
        let mut text = String::new();
        let mut streamed = String::new();
        let mut notes: Vec<String> = notices;
        let mut info: Option<(String, String, String)> = None;
        let (mut tin, mut tout) = (0u64, 0u64);
        let mut outcome: Result<(), String> = Ok(());
        let mut cancelled = false;
        let mut scores: Vec<(String, mn_tune::scorecard::Outcome)> = Vec::new();
        let mut good_calls: Vec<(String, Value)> = Vec::new();

        'rounds: for _ in 0..MAX_TOOL_ROUNDS {
            let mut req = ChatRequest::new(input.model_ref.clone(), dest_class);
            req.system = Some(system.clone());
            req.messages = messages.clone();
            req.tools = if grammar_on { Vec::new() } else { tool_defs.clone() };
            req.extra = extra.clone();
            let mut stream = match pool.chat(req, cancel.clone()).await {
                Ok(s) => s,
                Err(e) => {
                    outcome = Err(e.to_string());
                    break;
                }
            };
            let mut round_text = String::new();
            let mut calls: std::collections::BTreeMap<u32, (String, String, String)> = Default::default();
            let mut stop = StopReason::EndTurn;
            let (mut r_in, mut r_out) = (0u64, 0u64);
            while let Some(ev) = stream.next().await {
                match ev {
                    StreamEvent::Started { provider, credential, model } => {
                        let class = class_str(self.provider_class(&provider)).to_string();
                        emit(ChatEvent::Started { provider: provider.clone(), credential: credential.clone(), model: model.clone(), class });
                        info = Some((provider, credential, model));
                    }
                    StreamEvent::TextDelta { text: d } => {
                        first_token.get_or_insert_with(Instant::now);
                        round_text.push_str(&d);
                        streamed.push_str(&d);
                        emit(ChatEvent::Text { delta: d });
                    }
                    StreamEvent::ToolCallDelta { index, id, name, arguments_delta } => {
                        first_token.get_or_insert_with(Instant::now);
                        let e = calls.entry(index).or_default();
                        if let Some(i) = id {
                            e.0 = i;
                        }
                        if let Some(n) = name {
                            e.1 = n;
                        }
                        e.2.push_str(&arguments_delta);
                    }
                    StreamEvent::Usage { input_tokens, output_tokens } => {
                        r_in = input_tokens;
                        r_out = output_tokens;
                    }
                    StreamEvent::Failover { from, to, reason } => {
                        notes.push(format!("Failover: {from} -> {to} ({reason})"));
                        emit(ChatEvent::Failover { from, to, reason });
                    }
                    StreamEvent::Done { stop_reason } => stop = stop_reason,
                    StreamEvent::Error { error } => {
                        if error.kind == mn_ai::FailureKind::Cancelled {
                            cancelled = true;
                        } else {
                            outcome = Err(error.message);
                        }
                        text.push_str(&round_text);
                        tin += r_in;
                        tout += r_out.max(round_text.chars().count() as u64 / 4);
                        break 'rounds;
                    }
                }
            }
            tin += r_in;
            tout += if r_out > 0 { r_out } else { round_text.chars().count() as u64 / 4 };
            // Grammar mode: the calls come back as text.
            let raw_round = round_text.clone();
            let mut repaired: HashMap<u32, bool> = HashMap::new();
            if grammar_on {
                let (visible, parsed) = tuning::parse_text_calls(&round_text, profile.tool_style, &tool_defs);
                for (i, c) in parsed.into_iter().enumerate() {
                    repaired.insert(i as u32, c.repaired);
                    calls.insert(i as u32, (format!("call-{i}"), c.name, c.args.to_string()));
                }
                round_text = visible;
            }
            text.push_str(&round_text);
            if calls.is_empty() || router.is_none() {
                break;
            }
            // Tool round trip: guard check, then the gateway (approvals happen there).
            let router = router.as_ref().expect("checked");
            let mut parts = Vec::new();
            let mut results = Vec::new();
            let mut text_results = Vec::new();
            if !round_text.is_empty() {
                parts.push(ContentPart::Text { text: round_text });
            }
            for (idx, (id, name, args)) in calls {
                let input_json: Value = serde_json::from_str(if args.trim().is_empty() { "{}" } else { &args }).unwrap_or(Value::Null);
                parts.push(ContentPart::ToolUse { id: id.clone(), name: name.clone(), input: input_json.clone() });
                emit(ChatEvent::Tool { name: name.clone(), status: "calling".into(), detail: String::new() });
                let offered = tool_defs.iter().any(|t| t.name == name);
                let is_delegate = name == "delegate" && delegate.is_some();
                let call = mn_guard::ToolCall { name: &name, args: &input_json, state_changing: is_delegate || router.state_changing(&name) };
                let (mut verdict, vf) = mn_guard::check_tool_call(&call, &mut cx, &settings);
                found.extend(vf.into_iter().map(|finding| guard::Noted { finding, source: format!("tool call {name}") }));
                // The assistant's constitution reviews the call too; the strictest verdict wins.
                // (A delegation is reviewed as an agent spawn by the delegate hook.)
                let reviewer = self.tool_reviewer.lock().unwrap().clone().filter(|_| !is_delegate);
                if let (Some(r), false) = (reviewer, matches!(verdict, mn_guard::Verdict::Deny { .. })) {
                    verdict = combine_verdicts(verdict, r.review(&name, &input_json));
                }
                // Who made this call (the model that answered this round).
                let actor = {
                    let (p, m) = match &info {
                        Some((p, _, m)) => (p.clone(), m.clone()),
                        None => input.model_ref.split_once('/').map(|(p, m)| (p.to_string(), m.to_string())).unwrap_or_default(),
                    };
                    self.actor_for(&p, &m, Some(format!("chat:{tid}")))
                };
                let prov = self.provenance.lock().unwrap().clone();
                if let (Some(h), mn_guard::Verdict::Deny { reason }) = (&prov, &verdict) {
                    if !is_delegate {
                        h.blocked(&actor, &name, &input_json, reason);
                    }
                }
                let res = if let (true, Some(d)) = (is_delegate, &delegate) {
                    match verdict {
                        mn_guard::Verdict::Deny { reason } => Err(format!("Blocked by the guard: {reason}. The call was not run; tell the user what you wanted to do and why.")),
                        v => {
                            let force_approval = match v {
                                mn_guard::Verdict::RequireApproval { reason } => Some(reason),
                                _ => None,
                            };
                            let parent_tools = tool_defs.iter().map(|t| t.name.clone()).filter(|n| n != "delegate").collect();
                            d.delegate(DelegateCall { thread_id: tid.clone(), from_model: input.model_ref.clone(), cloud_parent: cloud, args: input_json.clone(), parent_tools, force_approval }).await
                        }
                    }
                } else {
                    match verdict {
                    mn_guard::Verdict::Deny { reason } => Err(format!("Blocked by the guard: {reason}. The call was not run; tell the user what you wanted to do and why.")),
                    mn_guard::Verdict::RequireApproval { reason } => {
                        router.call_with(&name, input_json.clone(), &ToolCallOpts { force_approval: true, reason: Some(reason), cloud, actor: Some(actor.clone()) }).await
                    }
                    mn_guard::Verdict::Allow => router.call_with(&name, input_json.clone(), &ToolCallOpts { force_approval: false, reason: None, cloud, actor: Some(actor.clone()) }).await,
                    }
                };
                scores.push((name.clone(), tuning::outcome_of(&res, offered, repaired.get(&idx).copied().unwrap_or(false))));
                let (content, is_error) = match &res {
                    Ok(s) => {
                        good_calls.push((name.clone(), input_json.clone()));
                        (s.clone(), false)
                    }
                    Err(e) => (e.clone(), true),
                };
                let g = guard::guard_tool_result(&name, &input_json, &content, &mut cx, &settings);
                found.extend(g.findings);
                let content = g.text;
                emit(ChatEvent::Tool { name: name.clone(), status: if is_error { "error" } else { "ok" }.into(), detail: content.chars().take(200).collect() });
                text_results.push(format!("[{name}{}]\n{content}", if is_error { " error" } else { "" }));
                results.push(ContentPart::ToolResult { tool_use_id: id, content, is_error });
            }
            if grammar_on {
                messages.push(Message::assistant(raw_round));
                messages.push(Message::user(format!("Tool results:\n{}", text_results.join("\n\n"))));
            } else {
                messages.push(Message { role: Role::Assistant, content: parts });
                messages.push(Message { role: Role::User, content: results });
            }
            if stop != StopReason::ToolUse && stop != StopReason::EndTurn {
                break;
            }
        }

        // Outbound guard on the whole reply.
        let out = mn_guard::outbound_text(&text, &cx, &settings);
        found.extend(out.findings.into_iter().map(|finding| guard::Noted { finding, source: "reply".into() }));
        let text = out.text;
        let guard_notes = guard::notices(&found);
        guard::append_log(&self.root, &tid, &found, now_ms());
        if text != streamed || !guard_notes.is_empty() {
            emit(ChatEvent::Guard { text: (text != streamed).then(|| text.clone()), notices: guard_notes.clone() });
        }
        notes.extend(guard_notes);

        // Attribution + persistence.
        let total_ms = started.elapsed().as_millis() as u64;
        let ttft = first_token.map(|t| t.duration_since(started).as_millis() as u64);
        let tps = first_token.and_then(|t| {
            let secs = t.elapsed().as_secs_f64();
            (tout > 0 && secs > 0.0).then(|| tout as f64 / secs)
        });
        let (provider, credential, model) = info.unwrap_or_default();
        // Scorecard and few-shot memory (queries are guard-redacted).
        let score_model = if model.is_empty() { model_label.clone() } else { model.clone() };
        if !scores.is_empty() {
            if let Ok(mut sc) = mn_tune::scorecard::Scorecard::open(tuning::scorecard_path(&self.root)) {
                for (tool, o) in &scores {
                    sc.record(&score_model, tool, *o);
                }
                let _ = sc.save();
            }
        }
        if outcome.is_ok() && !cancelled && !good_calls.is_empty() {
            if let Ok(mut store) = mn_tune::fewshot::ExampleStore::open(tuning::fewshot_path(&self.root), 256 * 1024) {
                let _ = store.record(mn_tune::fewshot::Example {
                    query: query.chars().take(400).collect(),
                    intent: format!("{intent:?}").to_lowercase(),
                    tool_calls: good_calls,
                    ok: true,
                    model: score_model,
                    ts: 0,
                });
            }
        }
        let attribution = Attribution {
            class: class_str(if provider.is_empty() { dest_class } else { self.provider_class(&provider) }).into(),
            provider,
            credential,
            model,
            ttft_ms: ttft,
            tokens_per_sec: tps,
            input_tokens: tin,
            output_tokens: tout,
            total_ms,
        };
        // A run that ends with no text and no error would leave nothing to show:
        // the reply bubble vanishes when the thread reloads. Say what happened.
        if text.is_empty() && !cancelled && outcome.is_ok() {
            outcome = Err(format!(
                "The model finished without any reply text ({tout} output tokens). A thinking model may have spent its whole token limit on hidden reasoning: turn thinking off (Models column settings) or pick a non-thinking model."
            ));
        }
        let reply_id = new_id("m");
        if !text.is_empty() && !cancelled && outcome.is_ok() {
            if let Some(h) = self.provenance.lock().unwrap().clone() {
                let actor = self.actor_for(&attribution.provider, &attribution.model, Some(format!("chat:{tid}")));
                h.chat_reply(&actor, &tid, &reply_id, &text);
            }
        }
        if !text.is_empty() || cancelled || outcome.is_err() {
            let mut t = self.threads.lock().unwrap();
            if let Some(th) = t.map.get_mut(&tid) {
                th.messages.push(StoredMessage {
                    id: reply_id,
                    role: "assistant".into(),
                    text: text.clone(),
                    wire: None,
                    ts_ms: now_ms(),
                    attribution: Some(attribution.clone()),
                    context: vec![],
                    notices: notes,
                    local_items: th.messages.last().map(|m| m.local_items.clone()).unwrap_or_default(),
                    cancelled,
                    error: outcome.as_ref().err().cloned(),
                });
                th.updated_ms = now_ms();
                let mut copy = th.clone();
                self.persist(&mut copy);
                th.record_id = copy.record_id;
            }
        }
        match &outcome {
            _ if cancelled => emit(ChatEvent::Cancelled),
            Ok(()) => emit(ChatEvent::Done { attribution }),
            Err(m) => emit(ChatEvent::Error { message: m.clone() }),
        }
        (tid, Ok(()))
    }

    /// Cancel the request running in a one-shot slot, if any.
    pub fn cancel_oneshot(&self, slot: &str) -> bool {
        match self.oneshots.lock().unwrap().remove(slot) {
            Some((_, c)) => {
                c.cancel();
                true
            }
            None => false,
        }
    }

    /// Cancel every one-shot request (the co-creation switch going to standby).
    pub fn cancel_all_oneshots(&self) -> usize {
        let mut g = self.oneshots.lock().unwrap();
        let n = g.len();
        for (_, (_, c)) in g.drain() {
            c.cancel();
        }
        n
    }

    /// Run one request outside any thread. The same firewall and destination
    /// rules as [`Self::chat`] apply. `Ok(None)` = cancelled or superseded.
    pub async fn oneshot(self: &Arc<Self>, input: OneShotInput, policy: &Policy) -> Result<Option<OneShot>, String> {
        self.reload_if_changed()?;
        let pool = self.pool().ok_or("no provider configured: add one in Settings > AI")?;

        // 1. Privacy firewall.
        let mut reqs = input.context.clone();
        reqs.push(ItemRequest { kind: ItemKind::Text, path: None, content: Some(input.instruction.clone()), cursor_line: None, radius: None, open_files: vec![] });
        let mut payload = Payload::assemble(&self.root, policy, &reqs, Destination::Local);
        let n_ctx = payload.items.len() - 1;
        let omitted: Vec<String> = payload.items[..n_ctx]
            .iter()
            .filter_map(|i| i.blocked.as_ref().map(|b| format!("{}: {}", i.source.clone().unwrap_or_else(|| i.id.clone()), b.message)))
            .collect();
        if input.strict && !omitted.is_empty() {
            return Err(omitted.join("; "));
        }
        if n_ctx > 0 && omitted.len() == n_ctx {
            return Err(format!("the privacy firewall left nothing to send ({})", omitted.join("; ")));
        }
        let (has_cloud, has_local, usable) = self.reference_classes(&input.model_ref);
        if !usable {
            return Err(format!("no credential is configured for model '{}'", input.model_ref));
        }
        let dest_class = match (payload.eligibility(Destination::Cloud).err(), has_cloud, has_local) {
            (Some(why), true, false) => {
                return Err(format!("'{}' is a cloud model but this content must stay local ({why}). Nothing was sent.", input.model_ref));
            }
            (None, true, _) => DestinationClass::Cloud,
            _ => DestinationClass::Local,
        };
        let dest = if dest_class == DestinationClass::Cloud { Destination::Cloud } else { Destination::Local };
        let redactions = payload.items.iter().filter(|i| i.blocked.is_none()).map(|i| i.findings.len()).sum();
        // Guard (cheap settings): the user's own files are cleaned and their
        // secrets masked, without the untrusted-data envelope.
        let gsettings = guard::load_settings(&self.root);
        let mut gcx = mn_guard::TurnState::new();
        let mut gfound: Vec<guard::Noted> = Vec::new();
        for it in payload.items[..n_ctx].iter_mut().filter(|i| i.blocked.is_none()) {
            let src = match it.source.as_deref() {
                Some(p) => mn_guard::Source::ProjectFile { path: p.to_string() },
                None => mn_guard::Source::User,
            };
            it.content = guard::inbound(&it.content, &src, &mut gcx, &gsettings, &mut gfound);
        }
        let prompt_item = payload.items.split_off(n_ctx);
        let rendered = payload.render_for(dest).map_err(|e| e.to_string())?;
        let instruction = prompt_item.first().map(|i| i.content.clone()).unwrap_or_default();
        let wire = if rendered.trim().is_empty() { instruction } else { format!("{rendered}\n{instruction}") };

        // 2. Take the slot (newest wins).
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cancel = CancellationToken::new();
        if let Some((_, old)) = self.oneshots.lock().unwrap().insert(input.slot.clone(), (serial, cancel.clone())) {
            old.cancel();
        }

        // 3. Dispatch.
        let mut req = ChatRequest::new(input.model_ref.clone(), dest_class);
        req.system = Some(input.system.clone());
        req.messages = vec![Message::user(wire)];
        req.max_tokens = Some(input.max_tokens);
        req.temperature = input.temperature;
        let started = Instant::now();
        let mut first_token: Option<Instant> = None;
        let run = async {
            let mut stream = pool.chat(req, cancel.clone()).await.map_err(|e| e.to_string())?;
            let mut text = String::new();
            let mut info: Option<(String, String, String)> = None;
            let (mut tin, mut tout) = (0u64, 0u64);
            while let Some(ev) = stream.next().await {
                match ev {
                    StreamEvent::Started { provider, credential, model } => info = Some((provider, credential, model)),
                    StreamEvent::TextDelta { text: d } => {
                        first_token.get_or_insert_with(Instant::now);
                        text.push_str(&d);
                    }
                    StreamEvent::Usage { input_tokens, output_tokens } => {
                        tin = input_tokens;
                        tout = output_tokens;
                    }
                    StreamEvent::Error { error } => {
                        if error.kind == mn_ai::FailureKind::Cancelled {
                            return Ok(None);
                        }
                        return Err(error.message);
                    }
                    _ => {}
                }
            }
            Ok(Some((text, info, tin, tout)))
        };
        let outcome = match tokio::time::timeout(std::time::Duration::from_millis(input.timeout_ms.max(1)), run).await {
            Ok(r) => r,
            Err(_) => {
                cancel.cancel();
                Err(format!("no reply within {} ms", input.timeout_ms))
            }
        };
        {
            let mut g = self.oneshots.lock().unwrap();
            if g.get(&input.slot).is_some_and(|(s, _)| *s == serial) {
                g.remove(&input.slot);
            }
        }
        let Some((text, info, tin, tout)) = outcome? else { return Ok(None) };
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let out = mn_guard::outbound_text(&text, &gcx, &gsettings);
        gfound.extend(out.findings.into_iter().map(|finding| guard::Noted { finding, source: format!("{} reply", input.slot) }));
        guard::append_log(&self.root, &format!("oneshot:{}", input.slot), &gfound, now_ms());
        let text = out.text;
        let tout = if tout > 0 { tout } else { text.chars().count() as u64 / 4 };
        let (provider, credential, model) = info.unwrap_or_default();
        let attribution = Attribution {
            class: class_str(if provider.is_empty() { dest_class } else { self.provider_class(&provider) }).into(),
            provider,
            credential,
            model,
            ttft_ms: first_token.map(|t| t.duration_since(started).as_millis() as u64),
            tokens_per_sec: first_token.and_then(|t| {
                let secs = t.elapsed().as_secs_f64();
                (tout > 0 && secs > 0.0).then(|| tout as f64 / secs)
            }),
            input_tokens: tin,
            output_tokens: tout,
            total_ms: started.elapsed().as_millis() as u64,
        };
        Ok(Some(OneShot { text, attribution, omitted, redactions }))
    }

    /// One plain completion for a step of an orchestrated run (`mn-loop`):
    /// no tools, no thread, no history. `allow_cloud: false` refuses a
    /// reference that resolves only to cloud models.
    #[allow(clippy::too_many_arguments)] // one request's fields
    pub async fn complete_raw(
        &self,
        model_ref: &str,
        system: Option<String>,
        messages: Vec<Message>,
        max_tokens: u32,
        temperature: Option<f32>,
        extra: Option<Value>,
        allow_cloud: bool,
        cancel: CancellationToken,
    ) -> Result<RawReply, String> {
        self.reload_if_changed()?;
        let pool = self.pool().ok_or("no provider configured: add one in Settings > AI")?;
        let (has_cloud, has_local, usable) = self.reference_classes(model_ref);
        if !usable {
            return Err(format!("no credential is configured for model '{model_ref}'"));
        }
        let dest_class = match (allow_cloud, has_cloud, has_local) {
            (false, true, false) => return Err(format!("'{model_ref}' is a cloud model but this run must stay local. Nothing was sent.")),
            (true, true, _) => DestinationClass::Cloud,
            _ => DestinationClass::Local,
        };
        let mut req = ChatRequest::new(model_ref.to_string(), dest_class);
        req.system = system;
        req.messages = messages;
        req.max_tokens = Some(max_tokens);
        req.temperature = temperature;
        req.extra = extra;
        let mut stream = pool.chat(req, cancel).await.map_err(|e| e.to_string())?;
        let mut out = RawReply { class: class_str(dest_class).into(), ..Default::default() };
        while let Some(ev) = stream.next().await {
            match ev {
                StreamEvent::Started { provider, model, .. } => {
                    out.class = class_str(self.provider_class(&provider)).into();
                    out.provider = provider;
                    out.model = model;
                }
                StreamEvent::TextDelta { text } => out.text.push_str(&text),
                StreamEvent::Usage { input_tokens, output_tokens } => {
                    out.input_tokens = Some(input_tokens as u32);
                    out.output_tokens = Some(output_tokens as u32);
                }
                StreamEvent::Error { error } => return Err(error.message),
                _ => {}
            }
        }
        Ok(out)
    }

    /// Whether a model reference resolves only to cloud models (`Some(true)`),
    /// to something local (`Some(false)`), or to nothing usable (`None`).
    pub fn is_cloud_ref(&self, model_ref: &str) -> Option<bool> {
        let (cloud, local, usable) = self.reference_classes(model_ref);
        usable.then_some(cloud && !local)
    }

    /// Adapter for `{{ ai.prompt(...) }}` in templates. Local-only by default
    /// because templates embed project files. `None` when nothing is configured.
    pub fn template_provider(&self, handle: tokio::runtime::Handle, default_model: &str) -> Option<Arc<dyn mn_template::AiProvider>> {
        let pool = self.pool()?;
        Some(Arc::new(mn_ai::PoolAiProvider::new(pool, handle, default_model)))
    }
}

/// Everything one turn carries from [`AiService::chat`] into the stream loop.
struct Turn {
    input: ChatInput,
    title: String,
    wire: String,
    prompt: String,
    /// The guard-cleaned, masked prompt (tool selection, few-shot, scorecard).
    query: String,
    labels: Vec<ContextLabel>,
    local_items: Vec<String>,
    notices: Vec<String>,
    dest_class: DestinationClass,
    cancel: CancellationToken,
    cx: mn_guard::TurnState,
    settings: mn_guard::Settings,
    found: Vec<guard::Noted>,
    engine_model: bool,
    budget: mn_context::Budget,
    local_cfg: tuning::LocalSettings,
}

/// The guard's verdict and the constitution's review: the strictest wins.
pub fn combine_verdicts(guard: mn_guard::Verdict, review: ReviewVerdict) -> mn_guard::Verdict {
    use mn_guard::Verdict as V;
    match (guard, review) {
        (d @ V::Deny { .. }, _) => d,
        (_, ReviewVerdict::Refuse(why)) => V::Deny { reason: format!("refused by the assistant's constitution: {why}") },
        (V::RequireApproval { reason }, ReviewVerdict::Ask(why)) => V::RequireApproval { reason: format!("{reason}; {why}") },
        (V::RequireApproval { reason }, ReviewVerdict::Allow) => V::RequireApproval { reason },
        (V::Allow, ReviewVerdict::Ask(why)) => V::RequireApproval { reason: why },
        (V::Allow, ReviewVerdict::Allow) => V::Allow,
    }
}

fn canary_of(cx: &mn_guard::TurnState) -> String {
    cx.canary().unwrap_or_default().to_string()
}

fn policy_title(prompt: &str) -> String {
    let t: String = prompt.lines().next().unwrap_or("").chars().take(60).collect();
    if t.trim().is_empty() { "New chat".into() } else { t }
}

/// What [`AiService::complete_raw`] returns.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RawReply {
    pub text: String,
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
    pub provider: String,
    pub model: String,
    pub class: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelView {
    pub id: String,
    pub provider: String,
    pub tier: String,
    pub class: String,
    pub usable: bool,
    /// Tagged `autocomplete` in the registry (preferred for ghost text).
    pub autocomplete: bool,
}
