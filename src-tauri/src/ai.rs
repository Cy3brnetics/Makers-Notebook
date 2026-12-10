//! Phase 8a/8c: Privacy Firewall commands and the AI chat service glue.
//!
//! Every AI request is assembled by `mn-privacy` before any provider is
//! called. The service itself (`ai/service.rs`) is Tauri-free; this file
//! holds the commands, the vault adapter and the tool-gateway bridge. Nothing
//! outside the `ai*` / `mcp` modules depends on it: with no provider
//! configured the app behaves exactly as before.

mod assist;
mod creds;
pub(crate) mod guard;
mod meta;
pub(crate) mod sandbox;
pub(crate) mod service;
pub(crate) mod tuning;
#[cfg(test)]
pub(crate) mod testmock;
#[cfg(test)]
mod tests;

pub use creds::{mem_secret_remove, mem_secret_set, protected_record_ids};
pub(crate) use creds::SecretVault;
use service::{AiService, ChatEvent, ChatInput, ToolRouter};

use super::{AppState, CmdResult};
use mn_privacy::{Destination, ItemRequest, Payload, PathVerdict, Policy};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tauri::{ipc::Channel, AppHandle, Manager, State};


pub(crate) fn policy_for(state: &AppState) -> CmdResult<(std::path::PathBuf, Policy)> {
    let guard = state.project.lock().unwrap();
    let p = guard.as_ref().ok_or("no project is open")?;
    let policy = Policy::from_ai_config(p.config.extra.get("ai")).map_err(|e| e.to_string())?;
    Ok((p.root.clone(), policy))
}

// ------------------------------------------------------------ app info

/// One line for `app_info`: the running engine model and the open project's
/// providers and default model. Cheap: reads state already in memory.
pub(crate) fn summary_line(engine_model: Option<&str>, providers: Option<&[String]>, default_model: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(m) = engine_model {
        parts.push(format!("local engine running {m}"));
    }
    match providers {
        None => parts.push("no project open".into()),
        Some([]) => parts.push("no provider configured".into()),
        Some(ps) => parts.push(format!("{} provider{}: {}", ps.len(), if ps.len() == 1 { "" } else { "s" }, ps.join(", "))),
    }
    if let Some(d) = default_model.filter(|d| !d.is_empty()) {
        parts.push(format!("default model {d}"));
    }
    parts.join("; ")
}

/// [`summary_line`] for the app now. Never opens the AI service: the open
/// project's provider list comes from the service already in memory, else
/// straight from its pool config file.
pub(crate) fn info_line(app: &AppHandle) -> String {
    let engine = app.try_state::<super::engine::EngineManager>().and_then(|em| match em.status() {
        mn_engine::ServerStatus::Running { model, .. } => Some(model),
        _ => None,
    });
    let st = app.state::<AppState>();
    let root = st.root().ok();
    let default_model = st.project.lock().unwrap().as_ref().and_then(|p| p.config.extra.get("ai")).and_then(|a| a.get("default_model")).and_then(|v| v.as_str()).map(str::to_string);
    let providers: Option<Vec<String>> = root.as_ref().map(|r| {
        app.try_state::<AiManager>()
            .and_then(|ai| ai.svc.lock().unwrap().as_ref().filter(|s| &s.root == r).cloned())
            .map(|s| s.config())
            .or_else(|| mn_ai::PoolConfig::load(r).ok())
            .map(|c| c.providers.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default()
    });
    summary_line(engine.as_deref(), providers.as_deref(), default_model.as_deref())
}

#[cfg(test)]
mod info_tests {
    use super::summary_line;

    #[test]
    fn the_app_info_line_says_what_is_configured() {
        assert_eq!(summary_line(None, None, None), "no project open");
        assert_eq!(summary_line(None, Some(&[]), None), "no provider configured");
        let ps = vec!["engine".to_string(), "work-account".to_string()];
        assert_eq!(summary_line(Some("Qwen3.5-4B"), Some(&ps), Some("engine/Qwen3.5-4B")), "local engine running Qwen3.5-4B; 2 providers: engine, work-account; default model engine/Qwen3.5-4B");
    }
}

/// Would the firewall let this project path into a model context? (Context
/// tab path check; the payload itself is previewed with `ai_preview`.)
#[tauri::command]
pub fn privacy_check_path(path: String, state: State<'_, AppState>) -> CmdResult<PathVerdict> {
    let (root, policy) = policy_for(&state)?;
    Ok(policy.verdict(&root, &path))
}

// ------------------------------------------------------------ vault adapter

/// Response Vault access for the AI layer (credentials and encrypted threads).
struct AppVault {
    app: AppHandle,
}

impl AppVault {
    fn with<R>(&self, f: impl FnOnce(&mn_vault::Vault) -> R) -> Result<R, String> {
        let st = self.app.state::<AppState>();
        st.secure.touch(); // AI use counts as activity for the idle lock
        st.secure.with_response_vault(f).ok_or_else(|| creds::LOCKED_MSG.to_string())
    }
}

impl SecretVault for AppVault {
    fn configured(&self) -> bool {
        mn_vault::Vault::exists(&self.app.state::<AppState>().data_dir.join("response-vault"))
    }
    fn unlocked(&self) -> bool {
        self.app.state::<AppState>().secure.with_response_vault(|_| ()).is_some()
    }
    fn put(&self, bytes: &[u8]) -> Result<String, String> {
        self.with(|v| v.put(bytes))?.map_err(|e| e.to_string())
    }
    fn get(&self, id: &str) -> Result<Vec<u8>, String> {
        self.with(|v| v.get(id).map(|s| s.as_bytes().to_vec()))?.map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.with(|v| v.delete(id))?.map_err(|e| e.to_string())
    }
    fn list(&self) -> Result<Vec<String>, String> {
        self.with(|v| v.list().map(|l| l.into_iter().map(|m| m.id).collect()))?.map_err(|e| e.to_string())
    }
}

// ------------------------------------------------------------- tool gateway

/// Routes model tool calls through the L2 gateway (`mn-mcp`). Schema
/// validation, safety profiles and the approval prompt all happen there.
pub(crate) struct GatewayRouter {
    pub(crate) gw: Arc<mn_mcp::Gateway>,
    pub(crate) app: AppHandle,
}

impl GatewayRouter {
    fn run(&self, name: &str, input: serde_json::Value, opts: mn_mcp::CallOpts, cloud: bool, actor: Option<crate::provenance::Actor>) -> impl std::future::Future<Output = Result<String, String>> {
        let gw = self.gw.clone();
        let app = self.app.clone();
        let name = name.to_string();
        async move {
            // The gateway blocks (approvals, some tools use block_on): never on an async worker.
            tauri::async_runtime::spawn_blocking(move || {
                crate::tooldest::with_cloud(cloud, || crate::provenance::call_signed(&app, &gw, &mn_mcp::Session::attended("chat"), &name, input, &opts, actor)).map(|v| match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                })
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
        }
    }
}

#[async_trait::async_trait]
impl ToolRouter for GatewayRouter {
    fn tools(&self) -> Vec<mn_ai::ToolDef> {
        // The permission tool is for Claude Code runs, not for the chat model.
        self.gw.tool_defs().into_iter().filter(|t| t.name != mn_claude::args::PROMPT_TOOL).collect()
    }
    fn state_changing(&self, name: &str) -> bool {
        self.gw.tools().iter().find(|t| t.name == name).is_none_or(|t| t.safety != mn_mcp::Safety::ReadOnly)
    }
    async fn call(&self, name: &str, input: serde_json::Value) -> Result<String, String> {
        self.run(name, input, mn_mcp::CallOpts::default(), true, None).await
    }
    async fn call_with(&self, name: &str, input: serde_json::Value, opts: &service::ToolCallOpts) -> Result<String, String> {
        self.run(name, input, mn_mcp::CallOpts { force_approval: opts.force_approval, reason: opts.reason.clone() }, opts.cloud, opts.actor.clone()).await
    }
}

// ------------------------------------------------------------------ manager

/// Holds the per-project service; rebuilt on project switch, refreshed when
/// `.maker/ai/*` changes.
pub struct AiManager {
    app: AppHandle,
    svc: Mutex<Option<Arc<AiService>>>,
    /// Co-creation switch (per user). `None` until first read from disk.
    cocreation: Mutex<Option<bool>>,
}

impl AiManager {
    pub fn new(app: AppHandle) -> Self {
        Self { app, svc: Mutex::new(None), cocreation: Mutex::new(None) }
    }

    /// Whether background AI work (ghost text) may run. Defaults to on; with
    /// no autocomplete model chosen nothing runs either way.
    fn cocreation(&self, state: &AppState) -> bool {
        *self.cocreation.lock().unwrap().get_or_insert_with(|| read_cocreation(&state.data_dir))
    }

    pub(crate) fn service(&self, state: &AppState) -> CmdResult<Arc<AiService>> {
        let root = state.root()?;
        let mut g = self.svc.lock().unwrap();
        let s = if let Some(s) = g.as_ref().filter(|s| s.root == root) {
            s.reload_if_changed()?;
            s.clone()
        } else {
            let vault: Arc<dyn SecretVault> = Arc::new(AppVault { app: self.app.clone() });
            let s = AiService::open(&root, &state.data_dir, vault)?;
            *g = Some(s.clone());
            s
        };
        drop(g);
        if let Some(em) = self.app.try_state::<super::engine::EngineManager>() {
            if let mn_engine::ServerStatus::Running { model, base_url, .. } = em.status() {
                let _ = s.ensure_engine(&base_url, &model);
            }
        }
        let engine_dir = mn_engine::EngineDir::new(state.data_dir.join("engine"));
        s.set_engine_ctx(mn_engine::EngineSettings::load(&engine_dir).ok().and_then(|e| e.ctx));
        if let Some(cs) = self.app.try_state::<super::cluster::ClusterState>() {
            for (node_id, base_url, model) in cs.active_models() {
                let _ = s.ensure_cluster_node(&node_id, &base_url, &model);
            }
            for w in cs.active_workers() {
                let _ = s.ensure_worker(&w.provider_id, &w.base_url, &w.model, &w.secret_ref);
            }
        }
        if let Some(wiki) = self.app.try_state::<Arc<mn_wiki::service::WikiService>>() {
            s.set_context_hook(Some(Arc::new(WikiContext { svc: wiki.inner().clone(), project: root_str(&s.root) })));
        }
        // The assistant: persona + memory in the prompt, the constitution on every tool call.
        s.set_prompt_hook(super::assistant::prompt_hook(&self.app));
        s.set_tool_reviewer(super::assistant::reviewer(&self.app));
        s.set_delegate_hook(super::delegate::hook(&self.app));
        s.set_provenance_hook(Some(Arc::new(super::provenance::ChatHook { app: self.app.clone() })));
        Ok(s)
    }

    /// Ensure the built-in `engine` provider (`openai_compat`), `engine-session`
    /// credential (`engine:session`), and running `model` alias are registered in
    /// the open project's AI service (ADR 0024 §7).
    pub fn ensure_engine(&self, state: &AppState, base_url: &str, model: &str) -> CmdResult<()> {
        let svc = self.service(state)?;
        svc.ensure_engine(base_url, model)
    }

    /// Ensure a cluster node's provider `node-<node_id>` and credential `cluster:<node_id>`
    /// are registered in the open project's AI service (ADR 0025 §6).
    pub fn ensure_cluster_node(
        &self,
        state: &AppState,
        node_id: &str,
        base_url: &str,
        model: &str,
    ) -> CmdResult<()> {
        let svc = self.service(state)?;
        svc.ensure_cluster_node(node_id, base_url, model)
    }

    /// Register a spawned worker (memory-only token) in the open project's AI service.
    pub fn ensure_worker(&self, state: &AppState, provider_id: &str, base_url: &str, model: &str, secret_ref: &str) -> CmdResult<()> {
        self.service(state)?.ensure_worker(provider_id, base_url, model, secret_ref)
    }

    pub fn remove_worker(&self, state: &AppState, provider_id: &str) -> CmdResult<()> {
        self.service(state)?.remove_worker(provider_id)
    }

    /// Remove a cluster node's provider `node-<node_id>` from the open project's AI service.
    pub fn remove_cluster_node(&self, state: &AppState, node_id: &str) -> CmdResult<()> {
        let svc = self.service(state)?;
        svc.remove_cluster_node(node_id)
    }

    /// Template `ai.prompt` provider; `None` when AI is not configured or no project is open.
    pub fn template_provider(&self, state: &AppState, handle: tokio::runtime::Handle) -> Option<Arc<dyn mn_template::AiProvider>> {
        let svc = self.service(state).ok()?;
        let model = state.config().ok()?.extra.get("ai").and_then(|a| a.get("default_model")).and_then(|m| m.as_str().map(str::to_string)).unwrap_or_else(|| "registry:fast".into());
        svc.template_provider(handle, &model)
    }
}

fn root_str(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Wiki snippets for the smart context pack (`cross_context`): pages this
/// project may use, ranked for the question; local-only pages are dropped
/// for cloud models by the wiki service itself.
struct WikiContext {
    svc: Arc<mn_wiki::service::WikiService>,
    project: String,
}

impl service::ContextHook for WikiContext {
    fn extra_items(&self, query: &str, cloud: bool, budget_tokens: usize) -> Vec<service::ExtraItem> {
        if budget_tokens < 64 {
            return Vec::new();
        }
        self.svc
            .cross_context(query, Some(&self.project), budget_tokens, &[], cloud)
            .into_iter()
            .map(|s| service::ExtraItem {
                source: if s.kind == "zim" { format!("zim:{}/{}", s.source, s.page) } else { format!("wiki:{}/{}", s.source, s.page) },
                title: match &s.heading {
                    Some(h) => format!("{} > {h} ({})", s.title, s.source_name),
                    None => format!("{} ({})", s.title, s.source_name),
                },
                text: s.text,
                local_only: s.local_only,
                web: s.kind == "zim",
                why: s.why,
            })
            .collect()
    }
}

// ------------------------------------------------------------- serial tail

static SERIAL_TAIL: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
const SERIAL_TAIL_MAX: usize = 2000;

/// Called by the serial sink so `@serial-log` works whether or not the panel is mounted.
pub fn serial_tail_push(line: &str) {
    let mut g = SERIAL_TAIL.lock().unwrap();
    if g.len() >= SERIAL_TAIL_MAX {
        g.pop_front();
    }
    g.push_back(line.to_string());
}

#[tauri::command]
pub fn ai_serial_tail(lines: usize) -> String {
    let g = SERIAL_TAIL.lock().unwrap();
    let skip = g.len().saturating_sub(lines.clamp(1, SERIAL_TAIL_MAX));
    g.iter().skip(skip).cloned().collect::<Vec<_>>().join("\n")
}

// ----------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct PrivacyView {
    cloud_allowed: bool,
    local_only: Vec<String>,
    whitelist: Vec<String>,
    blacklist: Vec<String>,
    context_radius: String,
    default_model: Option<String>,
    /// Kill switch for `.maker/ai/meta/` sidecars (default true).
    ai_metadata: bool,
}

#[derive(Serialize)]
pub struct VaultView {
    configured: bool,
    unlocked: bool,
}

#[derive(Serialize)]
pub struct ProviderView {
    id: String,
    kind: mn_ai::ProviderKind,
    base_url: String,
    class: &'static str,
}

#[derive(Serialize)]
pub struct CredView {
    id: String,
    provider: String,
    /// "vault", "env", or none (local endpoint without a key)
    secret: Option<&'static str>,
    priority: i32,
    limits: mn_ai::BudgetLimits,
    cooling_down_until_ms: Option<u64>,
    last_failure: Option<String>,
}

#[derive(Serialize)]
pub struct AiStatus {
    configured: bool,
    /// Human-readable state when not configured.
    message: Option<String>,
    providers: Vec<ProviderView>,
    credentials: Vec<CredView>,
    fallback: Vec<mn_ai::FallbackStep>,
    budget: Option<mn_ai::BudgetStatus>,
    limits: mn_ai::BudgetLimits,
    models: Vec<service::ModelView>,
    aliases: Vec<String>,
    vault: VaultView,
    privacy: PrivacyView,
}

fn privacy_view(state: &AppState) -> PrivacyView {
    let ai = state.config().ok().and_then(|c| c.extra.get("ai").cloned());
    let list = |v: Option<&serde_json::Value>| -> Vec<String> {
        v.and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    let cb = ai.as_ref().and_then(|a| a.get("context_boundary"));
    PrivacyView {
        cloud_allowed: ai.as_ref().and_then(|a| a.get("cloud_allowed")).and_then(|b| b.as_bool()).unwrap_or(true),
        local_only: list(cb.and_then(|c| c.get("local_only"))),
        whitelist: list(cb.and_then(|c| c.get("whitelist"))),
        blacklist: list(cb.and_then(|c| c.get("blacklist"))),
        context_radius: ai.as_ref().and_then(|a| a.get("context_radius")).and_then(|s| s.as_str()).unwrap_or("file").to_string(),
        default_model: ai.as_ref().and_then(|a| a.get("default_model")).and_then(|s| s.as_str()).map(str::to_string),
        ai_metadata: meta::enabled(ai.as_ref()),
    }
}

#[tauri::command]
pub fn ai_status(state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<AiStatus> {
    let svc = ai.service(&state)?;
    let cfg = svc.config();
    let (vc, vu) = svc.vault_state();
    let pool = svc.pool();
    let status = pool.as_ref().map(|p| p.status()).unwrap_or_default();
    let configured = svc.configured();
    Ok(AiStatus {
        configured,
        message: (!configured).then(|| "no provider configured".to_string()),
        providers: cfg
            .providers
            .iter()
            .map(|p| ProviderView {
                id: p.id.clone(),
                kind: p.kind,
                base_url: p.resolved_base_url(),
                class: if p.class() == mn_ai::DestinationClass::Local { "local" } else { "cloud" },
            })
            .collect(),
        credentials: cfg
            .credentials
            .iter()
            .map(|c| {
                let st = status.iter().find(|s| s.id == c.id);
                CredView {
                    id: c.id.clone(),
                    provider: c.provider.clone(),
                    secret: c.secret_ref.as_deref().and_then(|r| {
                        if r.starts_with("env:") {
                            Some("env")
                        } else if r.starts_with("vault:") {
                            Some("vault")
                        } else if r.starts_with("cluster:") {
                            Some("cluster")
                        } else {
                            None
                        }
                    }),
                    priority: c.priority,
                    limits: c.limits.clone(),
                    cooling_down_until_ms: st.and_then(|s| s.cooling_down_until_ms),
                    last_failure: st.and_then(|s| s.last_failure.clone()),
                }
            })
            .collect(),
        fallback: cfg.fallback.clone(),
        budget: pool.as_ref().map(|p| p.budget().status()),
        limits: svc.budget_limits(),
        models: svc.models(),
        aliases: svc.aliases(),
        vault: VaultView { configured: vc, unlocked: vu },
        privacy: privacy_view(&state),
    })
}

#[tauri::command]
pub fn ai_presets() -> Vec<creds::Preset> {
    creds::PRESETS.to_vec()
}

#[tauri::command]
pub fn ai_provider_add(preset: String, id: Option<String>, base_url: Option<String>, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.provider_add(&preset, id, base_url)
}

#[tauri::command]
pub fn ai_provider_remove(id: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.provider_remove(&id)
}

#[tauri::command]
pub fn ai_credential_add(provider: String, id: String, api_key: Option<String>, priority: Option<i32>, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.credential_add(&provider, &id, api_key, priority.unwrap_or(100))
}

#[tauri::command]
pub fn ai_credential_set_key(id: String, api_key: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.credential_set_key(&id, &api_key)
}

/// Returns whether the stored key was deleted too (needs the vault unlocked).
#[tauri::command]
pub fn ai_credential_remove(id: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<bool> {
    ai.service(&state)?.credential_remove(&id)
}

#[tauri::command]
pub fn ai_credential_update(id: String, priority: Option<i32>, limits: Option<mn_ai::BudgetLimits>, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.credential_update(&id, priority, limits)
}

/// Test a credential by listing the provider's models; returns the model ids.
#[tauri::command]
pub async fn ai_credential_test(id: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<Vec<String>> {
    ai.service(&state)?.credential_test(&id).await
}

#[tauri::command]
pub async fn ai_models_refresh(include_cloud: bool, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<Vec<(String, Result<usize, String>)>> {
    Ok(ai.service(&state)?.models_refresh(include_cloud).await)
}

#[tauri::command]
pub fn ai_fallback_set(steps: Vec<mn_ai::FallbackStep>, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.fallback_set(steps)
}

#[tauri::command]
pub fn ai_budget_set(limits: mn_ai::BudgetLimits, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.budget_set(limits)
}

/// Edit the `ai` section of `.maker/config.json` (privacy options, default model).
#[tauri::command]
#[allow(clippy::too_many_arguments)] // one argument per settings field
pub fn ai_privacy_set(
    cloud_allowed: bool,
    local_only: Vec<String>,
    whitelist: Vec<String>,
    blacklist: Vec<String>,
    context_radius: String,
    default_model: Option<String>,
    ai_metadata: Option<bool>,
    state: State<'_, AppState>,
) -> CmdResult<super::ProjectView> {
    use serde_json::{json, Value};
    let root = state.root()?;
    let mut cfg = state.config()?;
    let mut ai = cfg.extra.get("ai").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let obj = ai.as_object_mut().expect("object");
    obj.insert("cloud_allowed".into(), json!(cloud_allowed));
    if mn_privacy::Radius::parse(&context_radius).is_none() {
        return Err(format!("unknown context radius '{context_radius}'"));
    }
    obj.insert("context_radius".into(), json!(context_radius));
    if let Some(m) = ai_metadata {
        obj.insert("ai_metadata".into(), json!(m));
    }
    match default_model.filter(|m| !m.trim().is_empty()) {
        Some(m) => obj.insert("default_model".into(), json!(m)),
        None => obj.remove("default_model"),
    };
    let cb = obj.entry("context_boundary").or_insert_with(|| json!({}));
    if !cb.is_object() {
        *cb = json!({});
    }
    let cb = cb.as_object_mut().expect("object");
    cb.insert("local_only".into(), json!(local_only));
    cb.insert("whitelist".into(), json!(whitelist));
    cb.insert("blacklist".into(), json!(blacklist));
    Policy::from_ai_config(Some(&ai)).map_err(|e| e.to_string())?; // reject bad globs before saving
    cfg.extra.insert("ai".into(), ai);
    mn_config::save(&root, &cfg).map_err(super::err)?;
    let loaded = mn_config::load(&root).map_err(super::err)?;
    if let Some(p) = state.project.lock().unwrap().as_mut() {
        p.config = loaded.config.clone();
    }
    Ok(super::project_view(&root, loaded))
}

#[derive(Serialize)]
pub struct PrivacyPreview {
    pub payload: Payload,
    /// The exact text a provider would receive; `None` when the payload is
    /// ineligible for its destination (see `payload.cloud_error`).
    pub rendered: Option<String>,
    pub render_error: Option<String>,
}

#[derive(Serialize)]
pub struct AiPreview {
    #[serde(flatten)]
    preview: PrivacyPreview,
    /// "local" or "cloud": where the chosen model would send this.
    dest_class: &'static str,
    /// Set when the payload (or thread) must stay local.
    cloud_block: Option<String>,
    thread_tokens: u32,
}

/// Payload Inspector with the user's "block this item" choices applied.
/// `model_ref` decides the destination shown; nothing is sent.
#[tauri::command]
pub async fn ai_preview(
    items: Vec<ItemRequest>,
    blocked: Vec<String>,
    model_ref: Option<String>,
    thread_id: Option<String>,
    state: State<'_, AppState>,
    ai: State<'_, AiManager>,
) -> CmdResult<AiPreview> {
    let (root, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    let model_class = model_ref.as_deref().map(|m| svc.models().into_iter().find(|x| x.id == m).map(|x| x.class)).unwrap_or(None);
    let thread = thread_id.and_then(|t| svc.thread_get(&t));
    tauri::async_runtime::spawn_blocking(move || {
        let mut payload = Payload::assemble(&root, &policy, &items, Destination::Local);
        for id in &blocked {
            payload.drop_item(id);
        }
        let mut cloud_block = payload.eligibility(Destination::Cloud).err().map(|e| e.to_string());
        let mut thread_tokens = 0u32;
        if let Some(t) = &thread {
            let li: Vec<&str> = t.messages.iter().flat_map(|m| m.local_items.iter().map(String::as_str)).collect();
            if !li.is_empty() && cloud_block.is_none() {
                cloud_block = Some(format!("earlier messages in this thread included local-only items: {}", li.join(", ")));
            }
            thread_tokens = t.messages.iter().map(|m| mn_privacy::estimate_tokens(m.wire.as_deref().unwrap_or(&m.text))).sum();
        }
        let dest_class = if model_class.as_deref() == Some("cloud") && cloud_block.is_none() { "cloud" } else { "local" };
        let (rendered, render_error) = match payload.render() {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e.to_string())),
        };
        AiPreview { preview: PrivacyPreview { payload, rendered, render_error }, dest_class, cloud_block, thread_tokens }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri injects state handles as arguments
pub async fn ai_chat_send(
    thread_id: String,
    model_ref: String,
    messages: Vec<service::UiMessage>,
    context_items: Vec<ItemRequest>,
    blocked: Option<Vec<String>>,
    focus: Option<service::FocusIn>,
    open_files: Option<Vec<String>>,
    mode: Option<mn_agents::backend::RunMode>,
    unrestricted: Option<bool>,
    on_event: Channel<ChatEvent>,
    app: AppHandle,
    state: State<'_, AppState>,
    ai: State<'_, AiManager>,
    mcp: State<'_, super::mcp::McpState>,
) -> CmdResult<()> {
    let (root, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    svc.set_tool_router(Some(Arc::new(GatewayRouter { gw: mcp.gateway.clone(), app: app.clone() })));
    state.secure.touch();
    // Agents first: an agent picked for the thread, an `@agent` / `@role`
    // mention, or a role that resolves to an agent hands the turn to an agent run.
    let mut messages = messages;
    let prompt = messages.iter().rev().find(|m| m.role == "user").map(|m| m.text.clone()).unwrap_or_default();
    // "… for sub agents" / "split this up": Blade hands the thread's draft out as plan steps (M3).
    {
        let (app2, thread2, prompt2) = (app.clone(), thread_id.clone(), prompt.clone());
        let events: Vec<ChatEvent> = tauri::async_runtime::spawn_blocking(move || {
            let out = std::sync::Mutex::new(Vec::new());
            let handled = super::manager::chat_fan_out(&app2, &thread2, &prompt2, &|ev| out.lock().unwrap().push(ev));
            handled.map(|h| if h { out.into_inner().unwrap() } else { Vec::new() })
        })
        .await
        .map_err(|e| e.to_string())??;
        if !events.is_empty() {
            for ev in events {
                let _ = on_event.send(ev);
            }
            return Ok(());
        }
    }
    let models = super::agents::model_infos(&svc.models());
    let a = mn_agents::store::effective(&state.data_dir, Some(&root)).0;
    let cx = super::agents::resolve_cx(&app, models, Some(&root), Some(&thread_id), None);
    let model_ref = match super::agents::route_chat(&model_ref, &prompt, &a, &cx)? {
        super::agents::ChatRoute::Pool { model_ref: m, prompt: p } => {
            if p != prompt {
                if let Some(last) = messages.iter_mut().rev().find(|m| m.role == "user") {
                    last.text = p;
                }
            }
            m
        }
        super::agents::ChatRoute::Agent { agent, role, task, .. } => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let on = Arc::new(on_event);
            let emit_ch = on.clone();
            let sink = Arc::new(super::agents::ChatSink { emit: Arc::new(move |ev| {
                let _ = emit_ch.send(ev);
            }), done: std::sync::Mutex::new(Some(tx)) });
            let resume = mn_agents::history::load(&root)
                .into_iter()
                .find(|r| r.thread_id.as_deref() == Some(thread_id.as_str()) && r.agent.kind == agent.kind && r.summary.session_id.is_some())
                .and_then(|r| r.summary.session_id);
            let req = super::agents::StartRequest {
                agent: Some(agent.to_string()),
                role: Some(role),
                task,
                thread_id: Some(thread_id.clone()),
                focus: focus.map(|f| mn_agents::brief::Focus { path: Some(f.path), lines: f.cursor_line.map(|l| l.to_string()), selection: f.selection }),
                mode,
                model: None,
                unrestricted: unrestricted.unwrap_or(false),
                resume,
                user_text: Some(prompt.clone()),
            };
            let app2 = app.clone();
            let sink2 = sink.clone();
            tauri::async_runtime::spawn_blocking(move || super::agents::start_impl(&app2, req, Some(sink2))).await.map_err(|e| e.to_string())??;
            let _ = rx.await;
            drop(sink);
            return Ok(());
        }
    };
    // `fleet/<model>`: the fleet scheduler picks the host and worker.
    let routed = super::cluster::fleet_route(&app, &model_ref, &thread_id).await?;
    let model_ref = routed.as_ref().map(|r| r.model_ref.clone()).unwrap_or(model_ref);
    let input = ChatInput {
        thread_id,
        model_ref,
        messages,
        context_items,
        blocked: blocked.unwrap_or_default(),
        focus,
        open_files: open_files.unwrap_or_default(),
    };
    let started = std::time::Instant::now();
    let ok = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tokens = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (ok2, tokens2) = (ok.clone(), tokens.clone());
    let r = svc
        .chat(input, &policy, &move |ev| {
            if let ChatEvent::Done { attribution } = &ev {
                ok2.store(true, std::sync::atomic::Ordering::Relaxed);
                tokens2.store(attribution.output_tokens, std::sync::atomic::Ordering::Relaxed);
            }
            let _ = on_event.send(ev);
        })
        .await;
    if let Some(job) = routed {
        super::cluster::fleet_complete(
            &app,
            &job.job_id,
            mn_cluster::fleet::JobOutcome {
                ok: r.is_ok() && ok.load(std::sync::atomic::Ordering::Relaxed),
                tokens: tokens.load(std::sync::atomic::Ordering::Relaxed) as u32,
                ms: started.elapsed().as_millis() as u64,
            },
        );
    }
    r
}

// ------------------------------------------------------------- guard

/// Guard settings for the open project (`.maker/ai/guard.json`).
#[tauri::command]
pub fn ai_guard_settings_get(state: State<'_, AppState>) -> CmdResult<mn_guard::Settings> {
    Ok(guard::load_settings(&state.root()?))
}

#[tauri::command]
pub fn ai_guard_settings_set(settings: mn_guard::Settings, state: State<'_, AppState>) -> CmdResult<mn_guard::Settings> {
    guard::save_settings(&state.root()?, &settings)
}

/// Newest guard findings first (rule ids and details only; never content).
#[tauri::command]
pub fn ai_guard_log(limit: Option<usize>, state: State<'_, AppState>) -> CmdResult<Vec<guard::LogEntry>> {
    Ok(guard::read_log(&state.root()?, limit.unwrap_or(200)))
}

// ------------------------------------------------- smart context, local models

/// Local-model settings (`.maker/ai/local.json`).
#[tauri::command]
pub fn ai_local_settings_get(state: State<'_, AppState>) -> CmdResult<tuning::LocalSettings> {
    Ok(tuning::load_local(&state.root()?))
}

#[tauri::command]
pub fn ai_local_settings_set(settings: tuning::LocalSettings, state: State<'_, AppState>) -> CmdResult<tuning::LocalSettings> {
    tuning::save_local(&state.root()?, &settings)
}

/// The smart context pack a chat message would carry (after the guard), for
/// the transparency view. Nothing is sent. With no `model_ref` the pack is
/// planned for a local model with the configured default window.
#[tauri::command]
pub async fn ai_context_preview(
    query: String,
    focus: Option<service::FocusIn>,
    open_files: Option<Vec<String>>,
    model_ref: Option<String>,
    state: State<'_, AppState>,
    ai: State<'_, AiManager>,
) -> CmdResult<mn_context::Pack> {
    let (_, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    let model = model_ref.unwrap_or_default();
    let cloud = !model.is_empty() && svc.models().into_iter().find(|m| m.id == model).is_some_and(|m| m.class == "cloud");
    tauri::async_runtime::spawn_blocking(move || {
        let local = tuning::load_local(&svc.root);
        let window = if cloud { 32_768 } else { svc.window_for(&model, &local) };
        let budget = mn_context::Budget::for_window(window).reserving(mn_privacy::estimate_tokens(&query));
        let settings = guard::load_settings(&svc.root);
        let mut cx = mn_guard::TurnState::new();
        let mut found = Vec::new();
        let req = service::PackRequest { query, focus, open_files: open_files.unwrap_or_default(), local: !cloud, ..Default::default() };
        svc.context_pack(&req, &policy, &budget, cloud, &mut cx, &settings, &mut found).0
    })
    .await
    .map_err(|e| e.to_string())
}

/// Called on `fs://changed` paths: the smart context forgets them.
pub fn on_files_changed(app: &AppHandle, paths: &[String]) {
    if let Some(ai) = app.try_state::<AiManager>() {
        if let Some(s) = ai.svc.lock().unwrap().as_ref() {
            for p in paths {
                s.invalidate_context(Some(p));
            }
        }
    }
}

#[tauri::command]
pub fn ai_chat_cancel(thread_id: String, app: AppHandle, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<bool> {
    if super::agents::cancel_thread(&app, &thread_id) {
        return Ok(true);
    }
    Ok(ai.service(&state)?.cancel(&thread_id))
}

#[tauri::command]
pub fn ai_threads_list(state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<service::ThreadList> {
    Ok(ai.service(&state)?.threads_list())
}

#[tauri::command]
pub fn ai_thread_get(id: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<Option<service::Thread>> {
    Ok(ai.service(&state)?.thread_get(&id))
}

#[tauri::command]
pub fn ai_thread_delete(id: String, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<()> {
    ai.service(&state)?.thread_delete(&id)
}

/// Write an accepted AI proposal through the normal atomic save path.
/// Refuses privacy-denied paths and encrypted notes; keeps the file's
/// encoding and line endings.
///
/// Provenance: `source` says where the text came from (a staged proposal or
/// a chat reply). The change is signed as that model only when every line it
/// adds is one the model wrote; otherwise as the human who applied it.
#[tauri::command]
pub fn ai_apply_write(path: String, text: String, source: Option<super::provenance::ApplySource>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    let before = super::read_for_record(&state, &path);
    ai_apply_write_impl(&path, &text, &state)?;
    let after = super::read_for_record(&state, &path);
    if let Some(actor) = super::provenance::actor_for_apply(&app, &path, before.as_deref().unwrap_or_default(), after.as_deref().unwrap_or_default(), source.as_ref()) {
        super::provenance::sign(&app, &actor, super::provenance::Sign::Edit { path: &path, before: before.as_deref(), after: after.as_deref() });
    }
    Ok(())
}

fn ai_apply_write_impl(path: &str, text: &str, state: &AppState) -> CmdResult<()> {
    let (path, text) = (path.to_string(), text.to_string());
    let (root, policy) = policy_for(state)?;
    let v = policy.verdict(&root, &path);
    if !v.allowed {
        return Err(format!("{path} is protected by the privacy firewall: {}", v.reason.unwrap_or_default()));
    }
    let full = super::resolve(&root, &path)?;
    let (enc, eol) = match std::fs::read(&full) {
        Ok(bytes) => {
            let (profile, _) = mn_file_engine::profile(&bytes);
            (super::encoding_id(profile.encoding).to_string(), super::eol_id(profile.line_endings.style()).to_string())
        }
        Err(_) => {
            if let Some(dir) = full.parent() {
                std::fs::create_dir_all(dir).map_err(super::err)?;
            }
            ("utf-8".to_string(), "lf".to_string())
        }
    };
    super::write_file_impl(state, &path, &text, &enc, &eol)
}


// ------------------------------------------------- Phase 8f: co-creation

fn cocreation_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("ai").join("cocreation.json")
}

fn read_cocreation(data_dir: &std::path::Path) -> bool {
    std::fs::read_to_string(cocreation_file(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("enabled").and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

/// State of the Co-Creation switch (true = background AI allowed).
#[tauri::command]
pub fn ai_cocreation_get(state: State<'_, AppState>, ai: State<'_, AiManager>) -> bool {
    ai.cocreation(&state)
}

/// Flip the Co-Creation switch. Standby (false) cancels every background
/// request in flight and makes `ai_complete` refuse, so no timer, request or
/// token is spent in the background. Explicit actions (sending a chat
/// message, "Suggest message", "Summarize") still work: the user asked.
#[tauri::command]
pub fn ai_cocreation_set(enabled: bool, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<bool> {
    let f = cocreation_file(&state.data_dir);
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(super::err)?;
    }
    std::fs::write(&f, serde_json::json!({ "enabled": enabled }).to_string()).map_err(super::err)?;
    *ai.cocreation.lock().unwrap() = Some(enabled);
    if !enabled {
        if let Some(s) = ai.svc.lock().unwrap().as_ref() {
            s.cancel_all_oneshots();
        }
    }
    Ok(enabled)
}

#[derive(Serialize)]
pub struct Completion {
    text: String,
    attribution: service::Attribution,
}

/// Ghost text: the text to insert at the cursor of `path`, or `None`
/// (cancelled, superseded, or nothing useful). Never persisted.
#[tauri::command]
pub async fn ai_complete(
    path: String,
    prefix: String,
    suffix: String,
    model_ref: String,
    deep: bool,
    app: AppHandle,
    state: State<'_, AppState>,
    ai: State<'_, AiManager>,
) -> CmdResult<Option<Completion>> {
    if !ai.cocreation(&state) {
        return Err("co-creation is in standby".into());
    }
    // `role:autocomplete`: the Autocomplete role picks the model.
    let model_ref = crate::agents::role_model(&app, &model_ref)?;
    let (_, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    let (pre, suf) = (assist::trim_prefix(&prefix), assist::trim_suffix(&suffix));
    let input = service::OneShotInput {
        slot: "complete".into(),
        model_ref,
        system: assist::complete_system(deep),
        // One snippet with the path: the path policy, the `#encrypted` check and secret masking all apply.
        context: vec![ItemRequest {
            kind: mn_privacy::ItemKind::Selection,
            path: Some(path.clone()),
            content: Some(format!("{pre}{}{suf}", assist::CURSOR)),
            cursor_line: None,
            radius: None,
            open_files: vec![],
        }],
        instruction: assist::complete_instruction(&path),
        max_tokens: if deep { 256 } else { 64 },
        temperature: Some(0.1),
        timeout_ms: if deep { 20_000 } else { 8_000 },
        strict: true,
    };
    let Some(out) = svc.oneshot(input, &policy).await? else { return Ok(None) };
    // Standby may have been switched on while the request was in flight.
    if !ai.cocreation(&state) {
        return Ok(None);
    }
    let text = assist::clean_completion(&out.text, pre, suf, deep);
    Ok((!text.is_empty()).then_some(Completion { text, attribution: out.attribution }))
}

#[tauri::command]
pub fn ai_complete_cancel(state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<bool> {
    Ok(ai.service(&state)?.cancel_oneshot("complete"))
}

#[derive(Serialize)]
pub struct CommitSuggestion {
    message: String,
    /// Changed files the privacy policy hid from the model.
    omitted: Vec<String>,
    redactions: usize,
    attribution: service::Attribution,
}

/// Draft a commit message from diffs (one `diff` item per file, so the path
/// policy applies to each). Fills the message box only; never commits.
#[tauri::command]
pub async fn ai_commit_message(
    diffs: Vec<ItemRequest>,
    model_ref: String,
    app: AppHandle,
    state: State<'_, AppState>,
    ai: State<'_, AiManager>,
) -> CmdResult<CommitSuggestion> {
    if diffs.is_empty() {
        return Err("there are no changes to describe".into());
    }
    // `role:quick`: the Quick role picks the model.
    let model_ref = crate::agents::role_model(&app, &model_ref)?;
    let (root, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    state.secure.touch();
    // Count what the firewall will hide so the prompt can say so.
    let hidden = diffs.iter().filter(|d| d.path.as_deref().is_some_and(|p| !policy.verdict(&root, p).allowed)).count();
    let input = service::OneShotInput {
        slot: "commit".into(),
        model_ref,
        system: assist::COMMIT_SYSTEM.into(),
        context: diffs,
        instruction: assist::commit_instruction(hidden),
        max_tokens: 400,
        temperature: Some(0.2),
        timeout_ms: 60_000,
        strict: false,
    };
    let out = svc.oneshot(input, &policy).await?.ok_or("cancelled")?;
    let message = assist::clean_commit_message(&out.text);
    if message.is_empty() {
        return Err("the model returned an empty message".into());
    }
    Ok(CommitSuggestion { message, omitted: out.omitted, redactions: out.redactions, attribution: out.attribution })
}

/// The T0 gate: a deterministic answer for a clear calculator question, or
/// `None`. No model, no tokens, no network.
#[tauri::command]
pub fn ai_hard_logic(text: String) -> Option<mn_calc::Answer> {
    mn_calc::answer(&text)
}

// ---------------------------------------------------- metadata sidecars

fn ai_config(state: &AppState) -> Option<serde_json::Value> {
    state.config().ok().and_then(|c| c.extra.get("ai").cloned())
}

/// The stored summary for a file, or `None` (no sidecar, or `ai_metadata: false`).
#[tauri::command]
pub fn ai_meta_get(path: String, state: State<'_, AppState>) -> CmdResult<Option<meta::FileMetaView>> {
    if !meta::enabled(ai_config(&state).as_ref()) {
        return Ok(None);
    }
    Ok(meta::load(&state.root()?, &path))
}

/// Summarise a file and store the result as a sidecar under `.maker/ai/meta/`.
/// With `ai_metadata: false` the summary is returned but nothing is written.
#[tauri::command]
pub async fn ai_summarize(path: String, model_ref: String, app: AppHandle, state: State<'_, AppState>, ai: State<'_, AiManager>) -> CmdResult<meta::FileMetaView> {
    // `role:quick`: the Quick role picks the model.
    let model_ref = crate::agents::role_model(&app, &model_ref)?;
    let (root, policy) = policy_for(&state)?;
    let svc = ai.service(&state)?;
    state.secure.touch();
    let rel = sandbox::safe_rel(&path)?;
    let source = std::fs::read(super::resolve(&root, &rel)?).map_err(super::err)?;
    let input = service::OneShotInput {
        slot: "summary".into(),
        model_ref,
        system: assist::SUMMARY_SYSTEM.into(),
        context: vec![ItemRequest { kind: mn_privacy::ItemKind::File, path: Some(rel.clone()), content: None, cursor_line: None, radius: Some(mn_privacy::Radius::File), open_files: vec![] }],
        instruction: format!("Summarise {rel}."),
        max_tokens: 300,
        temperature: Some(0.2),
        timeout_ms: 60_000,
        strict: true,
    };
    let out = svc.oneshot(input, &policy).await?.ok_or("cancelled")?;
    let (summary, tags) = assist::parse_summary(&out.text);
    if summary.is_empty() {
        return Err("the model returned an empty summary".into());
    }
    let m = meta::FileMeta {
        summary,
        tags,
        model: format!("{}/{}", out.attribution.provider, out.attribution.model),
        class: out.attribution.class.clone(),
        ts_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        source_hash: meta::hash(&source),
    };
    if meta::enabled(ai_config(&state).as_ref()) {
        meta::save(&root, &rel, &m)?;
    }
    Ok(meta::FileMetaView { meta: m, stale: false })
}

// ------------------------------------------------------------ AI sandbox

/// Remove empty sandboxes and those of deleted projects (called at startup).
pub fn sandbox_cleanup(data_dir: &std::path::Path) -> usize {
    sandbox::cleanup(data_dir)
}

fn sandbox_for(state: &AppState) -> CmdResult<sandbox::Sandbox> {
    Ok(sandbox::Sandbox::open(&state.data_dir, &state.root()?))
}

#[tauri::command]
pub fn ai_sandbox_list(state: State<'_, AppState>) -> CmdResult<Vec<sandbox::Entry>> {
    Ok(sandbox_for(&state)?.list())
}

/// Stage an AI proposal in the sandbox instead of writing the working file.
/// The same refusals as `ai_apply_write` apply, so nothing can be staged
/// that could not be merged.
#[tauri::command]
pub fn ai_sandbox_stage(path: String, text: String, thread_id: Option<String>, state: State<'_, AppState>) -> CmdResult<sandbox::Entry> {
    let (root, policy) = policy_for(&state)?;
    let v = policy.verdict(&root, &path);
    if !v.allowed {
        return Err(format!("{path} is protected by the privacy firewall: {}", v.reason.unwrap_or_default()));
    }
    super::resolve(&root, &path)?;
    // The thread is only a hint: applying checks the lines against that thread's replies.
    let origin = thread_id.filter(|t| !t.trim().is_empty()).map(|t| sandbox::StagedOrigin { thread: Some(t), ..Default::default() });
    sandbox_for(&state)?.stage_from(&path, &text, origin)
}

#[tauri::command]
pub fn ai_sandbox_read(path: String, state: State<'_, AppState>) -> CmdResult<String> {
    sandbox_for(&state)?.read(&path)
}

#[tauri::command]
pub fn ai_sandbox_drop(path: String, state: State<'_, AppState>) -> CmdResult<bool> {
    sandbox_for(&state)?.drop_file(&path)
}

#[tauri::command]
pub fn ai_sandbox_discard(state: State<'_, AppState>) -> CmdResult<usize> {
    Ok(sandbox_for(&state)?.discard())
}
