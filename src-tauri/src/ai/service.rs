//! The AI service: pool + registry + budget + threads for one project.
//!
//! Tauri-free so it can be tested against a mock HTTP server. Offline and
//! zero-AI completeness: nothing outside `ai*` depends on this; an
//! unconfigured service simply reports "no provider configured".

use super::creds::{self, CredStore, SecretVault};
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
    Done { attribution: Attribution },
    Cancelled,
    Error { message: String },
}

/// Hook for the MCP tool gateway (L2). Approvals for state-changing tools
/// happen inside the router; this service only forwards calls.
// The app installs `GatewayRouter` (ai.rs) over `mn_mcp::Gateway`.
#[async_trait::async_trait]
pub trait ToolRouter: Send + Sync {
    fn tools(&self) -> Vec<ToolDef>;
    async fn call(&self, name: &str, input: Value) -> Result<String, String>;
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

    pub fn set_tool_router(&self, r: Option<Arc<dyn ToolRouter>>) {
        *self.tools.lock().unwrap() = r;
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
        if !p.needs_key && pc.class() == DestinationClass::Local {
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
            Some(k) => {
                creds::validate_api_key(k)?;
                self.creds.set(id, k)?;
                Some(format!("vault:{id}"))
            }
            None => None,
        };
        cfg.credentials.push(CredentialConfig { id: id.into(), provider: provider.into(), secret_ref, priority, limits: BudgetLimits::default() });
        self.write_pool(&cfg)
    }

    /// Returns whether a stored key was also deleted (not possible while the vault is locked).
    pub fn credential_remove(&self, id: &str) -> Result<bool, String> {
        let mut cfg = self.config();
        let had_ref = cfg.credentials.iter().any(|c| c.id == id && c.secret_ref.is_some());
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

    /// Run one chat turn. `Err` = refused before any provider was contacted.
    /// Stream failures arrive as [`ChatEvent::Error`] and return `Ok`.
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

        // 2. Wire text: masked context + masked prompt.
        let mut ctx = payload.clone();
        let prompt_item = ctx.items.split_off(n_ctx);
        let rendered = ctx.render_for(dest).map_err(|e| e.to_string())?;
        let masked_prompt = prompt_item.first().map(|i| i.content.clone()).unwrap_or_default();
        let wire = if rendered.trim().is_empty() { masked_prompt.clone() } else { format!("{rendered}\n{masked_prompt}") };
        let labels: Vec<ContextLabel> = payload.items[..n_ctx]
            .iter()
            .filter(|i| i.blocked.is_none())
            .map(|i| ContextLabel { id: i.id.clone(), kind: format!("{:?}", i.kind).to_lowercase(), source: i.source.clone(), tokens: i.tokens_estimate, redactions: i.findings.len() })
            .collect();
        let local_items: Vec<String> = payload.items[..n_ctx]
            .iter()
            .filter(|i| i.blocked.is_none() && i.local_only)
            .map(|i| i.source.clone().unwrap_or_else(|| i.id.clone()))
            .collect();

        // 3. Thread bookkeeping (user message is stored before streaming so a cancel keeps it).
        let cancel = CancellationToken::new();
        {
            let mut a = self.active.lock().unwrap();
            if a.contains_key(&input.thread_id) {
                return Err("this thread is already generating a reply".into());
            }
            a.insert(input.thread_id.clone(), cancel.clone());
        }
        let result = self.run_turn(&pool, input, policy_title(&prompt), wire, prompt, labels, local_items, notices, dest_class, cancel, emit).await;
        self.active.lock().unwrap().remove(&result.0);
        result.1
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_turn(
        self: &Arc<Self>,
        pool: &Arc<Pool>,
        input: ChatInput,
        title: String,
        wire: String,
        prompt: String,
        labels: Vec<ContextLabel>,
        local_items: Vec<String>,
        notices: Vec<String>,
        dest_class: DestinationClass,
        cancel: CancellationToken,
        emit: &(dyn Fn(ChatEvent) + Send + Sync),
    ) -> (String, Result<(), String>) {
        let tid = input.thread_id.clone();
        let user_id = new_id("m");
        let history: Vec<Message> = {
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
                .map(|m| if m.role == "user" { Message::user(m.wire.clone().unwrap_or_else(|| m.text.clone())) } else { Message::assistant(m.text.clone()) })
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

        let mut messages = history;
        messages.push(Message::user(wire));
        let router = self.tools.lock().unwrap().clone();
        let tool_defs = router.as_ref().map(|r| r.tools()).unwrap_or_default();

        let started = Instant::now();
        let mut first_token: Option<Instant> = None;
        let mut text = String::new();
        let mut notes: Vec<String> = notices;
        let mut info: Option<(String, String, String)> = None;
        let (mut tin, mut tout) = (0u64, 0u64);
        let mut outcome: Result<(), String> = Ok(());
        let mut cancelled = false;

        'rounds: for _ in 0..MAX_TOOL_ROUNDS {
            let mut req = ChatRequest::new(input.model_ref.clone(), dest_class);
            req.system = Some(SYSTEM_PROMPT.into());
            req.messages = messages.clone();
            req.tools = tool_defs.clone();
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
            text.push_str(&round_text);
            tin += r_in;
            tout += if r_out > 0 { r_out } else { round_text.chars().count() as u64 / 4 };
            if calls.is_empty() || router.is_none() {
                break;
            }
            // Tool round trip through the gateway (approvals happen there).
            let router = router.as_ref().expect("checked");
            let mut parts = Vec::new();
            let mut results = Vec::new();
            if !round_text.is_empty() {
                parts.push(ContentPart::Text { text: round_text });
            }
            for (_, (id, name, args)) in calls {
                let input_json: Value = serde_json::from_str(if args.trim().is_empty() { "{}" } else { &args }).unwrap_or(Value::Null);
                parts.push(ContentPart::ToolUse { id: id.clone(), name: name.clone(), input: input_json.clone() });
                emit(ChatEvent::Tool { name: name.clone(), status: "calling".into(), detail: String::new() });
                let (content, is_error) = match router.call(&name, input_json).await {
                    Ok(s) => (s, false),
                    Err(e) => (e, true),
                };
                emit(ChatEvent::Tool { name: name.clone(), status: if is_error { "error" } else { "ok" }.into(), detail: content.chars().take(200).collect() });
                results.push(ContentPart::ToolResult { tool_use_id: id, content, is_error });
            }
            messages.push(Message { role: Role::Assistant, content: parts });
            messages.push(Message { role: Role::User, content: results });
            if stop != StopReason::ToolUse && stop != StopReason::EndTurn {
                break;
            }
        }

        // Attribution + persistence.
        let total_ms = started.elapsed().as_millis() as u64;
        let ttft = first_token.map(|t| t.duration_since(started).as_millis() as u64);
        let tps = first_token.and_then(|t| {
            let secs = t.elapsed().as_secs_f64();
            (tout > 0 && secs > 0.0).then(|| tout as f64 / secs)
        });
        let (provider, credential, model) = info.unwrap_or_default();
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
        if !text.is_empty() || cancelled || outcome.is_err() {
            let mut t = self.threads.lock().unwrap();
            if let Some(th) = t.map.get_mut(&tid) {
                th.messages.push(StoredMessage {
                    id: new_id("m"),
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

    /// Adapter for `{{ ai.prompt(...) }}` in templates. Local-only by default
    /// because templates embed project files. `None` when nothing is configured.
    pub fn template_provider(&self, handle: tokio::runtime::Handle, default_model: &str) -> Option<Arc<dyn mn_template::AiProvider>> {
        let pool = self.pool()?;
        Some(Arc::new(mn_ai::PoolAiProvider::new(pool, handle, default_model)))
    }
}

fn policy_title(prompt: &str) -> String {
    let t: String = prompt.lines().next().unwrap_or("").chars().take(60).collect();
    if t.trim().is_empty() { "New chat".into() } else { t }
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
