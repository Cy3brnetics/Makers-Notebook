//! Agent roster (`mn-agents`): the app's own models, Claude Code,
//! Antigravity and Codex behind one set of commands, role routing with
//! fallbacks and privacy rules, `@mentions` in the chat and attributed
//! results. See docs/agents.md ("Integration").
//!
//! Every external start:
//! 1. is routed (explicit agent, `@mention` or role) through
//!    `route::resolve`, so an explicit agent still passes the privacy rules;
//! 2. is reviewed by the assistant's constitution as a visible helper
//!    (`Proposal::Spawn`); "ask" becomes one approval prompt per thread and agent;
//! 3. gets a brief that went through the guard (cleaning, secret masking)
//!    and the privacy firewall for a cloud destination;
//! 4. runs with a baseline (one editing run per project at a time), so the
//!    Claude Code review / verify commands work for it.
//!
//! Tests use pure helpers and fakes only: no agent CLI is ever started.

use crate::ai::guard;
use crate::ai::service::{AiService, Attribution, ChatEvent};
use crate::{AppState, CmdResult};
use mn_agents::api::{self, ResolveResult, RoleSpecView, RolesView, Scope};
use mn_agents::backend::{AgentKind, AgentRef, Approval, BackendInfo, RunMode, RunRequest};
use mn_agents::brief::{self, BriefInput, Focus, Turn};
use mn_agents::builtin::{ChatEventParser, ModelInfo};
use mn_agents::detect::{Detection, SystemProbe};
use mn_agents::event::AgentEvent;
use mn_agents::history::{self, AgentRunRecord, RunStatus};
use mn_agents::mentions::{self, MentionName, MentionTarget};
use mn_agents::presets::{self, PresetInfo};
use mn_agents::quota::QuotaBook;
use mn_agents::result::{AttributedMessage, RunSummary};
use mn_agents::roles::{Role, RoleAssignment, RoleAssignments};
use mn_agents::roster::{self, PickerEntry, RosterEntry};
use mn_agents::route::{self, ResolveCx, Resolution};
use mn_agents::runner::{self, ReviewCfg, RunHandle};
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

type Cancel = Arc<dyn Fn() + Send + Sync>;

struct LiveAgent {
    root: PathBuf,
    record: AgentRunRecord,
    cancel: Cancel,
    /// An external CLI with a baseline (blocks other editing runs).
    external: bool,
}

#[derive(Default)]
pub struct AgentsState {
    live: Mutex<HashMap<String, LiveAgent>>,
    /// Serialises read-modify-write of `agent-runs.json`.
    records: Mutex<()>,
    quota: Mutex<Option<QuotaBook>>,
    detections: Mutex<BTreeMap<AgentKind, Detection>>,
    next: AtomicU32,
    /// Chat thread → live agent run (so the chat's Cancel stops it).
    by_thread: Mutex<HashMap<String, String>>,
    /// Constitution "ask" answered yes: `<thread or session>|<agent kind>`.
    approved: Mutex<HashSet<String>>,
    /// Antigravity `agy mcp add` already ran in this session.
    agy_bridge_added: Mutex<bool>,
    /// Cached connectivity check for routing's "offline" rule.
    net: NetCheck,
}

// ------------------------------------------------------------ connectivity

/// How long a connectivity check is trusted.
const NET_TTL_MS: u64 = 60_000;

/// Hosts the cloud agents talk to; reaching any one means online. Only a TCP
/// handshake: nothing is sent.
const NET_PROBES: [&str; 3] = ["api.anthropic.com:443", "api.openai.com:443", "generativelanguage.googleapis.com:443"];

/// Cheap, cached "are we online?": routing reads the last answer and never
/// waits; a stale answer starts one background probe.
#[derive(Default)]
pub struct NetCheck {
    /// (checked at, offline)
    last: Mutex<Option<(u64, bool)>>,
    probing: std::sync::atomic::AtomicBool,
}

impl NetCheck {
    /// Offline as last seen (online until a probe says otherwise), and
    /// whether a new probe is due.
    fn read(&self, now: u64) -> (bool, bool) {
        match *self.last.lock().unwrap() {
            Some((at, offline)) => (offline, now.saturating_sub(at) >= NET_TTL_MS),
            None => (false, true),
        }
    }

    fn record(&self, now: u64, offline: bool) {
        *self.last.lock().unwrap() = Some((now, offline));
    }

    /// A run just failed to reach its service: check again now.
    pub fn suspect(&self) {
        *self.last.lock().unwrap() = None;
    }

    /// Offline (cached); refreshes in the background when stale.
    pub fn offline(&self, now: u64, probe: impl FnOnce() -> bool + Send + 'static, done: impl FnOnce(bool) + Send + 'static) -> bool {
        let (offline, due) = self.read(now);
        if due && !self.probing.swap(true, Ordering::SeqCst) {
            let spawned = std::thread::Builder::new().name("net-probe".into()).spawn(move || done(!probe()));
            if spawned.is_err() {
                self.probing.store(false, Ordering::SeqCst);
            }
        }
        offline
    }
}

/// One quick reachability probe: any of [`NET_PROBES`] accepts a connection.
fn probe_online() -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    NET_PROBES.iter().any(|h| h.to_socket_addrs().ok().and_then(|mut a| a.next()).is_some_and(|a| TcpStream::connect_timeout(&a, Duration::from_millis(1500)).is_ok()))
}

/// Offline as routing sees it (cached; probes in the background).
pub fn offline_now(app: &AppHandle) -> bool {
    let ag = app.state::<AgentsState>();
    let app2 = app.clone();
    ag.net.offline(now_ms(), probe_online, move |offline| {
        let ag = app2.state::<AgentsState>();
        ag.net.record(now_ms(), offline);
        ag.net.probing.store(false, Ordering::SeqCst);
    })
}

/// Registry prices (USD per Mtok in/out) for the pool's models.
fn model_prices(root: Option<&Path>) -> BTreeMap<String, (f64, f64)> {
    let reg = mn_ai::Registry::load(root.map(|r| r.join(".maker/ai/registry.json")).as_deref()).unwrap_or_else(|_| mn_ai::Registry::builtin());
    reg.models.iter().filter(|m| m.price_in_per_mtok.is_some() || m.price_out_per_mtok.is_some()).map(|m| (m.id.clone(), (m.price_in_per_mtok.unwrap_or(0.0), m.price_out_per_mtok.unwrap_or(0.0)))).collect()
}

/// Characters an external agent's brief will hold for this task: the task,
/// the thread's recent turns (as capped by the brief) and the core
/// instructions.
fn brief_chars(task: &str, turns: &[Turn]) -> usize {
    const CORE: usize = 4_000;
    task.len() + turns.iter().rev().take(6).map(|t| t.text.len()).sum::<usize>().min(24_000) + CORE
}

// --------------------------------------------------------- provider configs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderInstanceConfig {
    pub id: String,
    /// `"codex"`, `"claude-code"`, `"antigravity"`, or `"custom"`.
    pub kind: String,
    pub display_name: String,
    pub enabled: bool,
    pub binary_path: Option<String>,
    pub home_path: Option<String>,
    pub shadow_home_path: Option<String>,
    pub launch_args: String,
    pub default_model: Option<String>,
    pub env_vars: Vec<EnvVar>,
    /// Custom CLI only: `"stdin"` (default) or `"arg"` (last argument). A
    /// launch argument `{prompt}` places it anywhere instead.
    pub prompt_mode: String,
}

impl Default for ProviderInstanceConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: String::new(),
            display_name: String::new(),
            enabled: true,
            binary_path: None,
            home_path: None,
            shadow_home_path: None,
            launch_args: String::new(),
            default_model: None,
            env_vars: Vec::new(),
            prompt_mode: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProvidersFile {
    pub instances: Vec<ProviderInstanceConfig>,
}

impl ProvidersFile {
    pub fn for_kind(&self, kind: AgentKind) -> Option<ProviderInstanceConfig> {
        let key = kind.key();
        let matching: Vec<&ProviderInstanceConfig> = self.instances.iter().filter(|i| i.kind == key).collect();
        if matching.is_empty() {
            return None;
        }
        matching.iter().find(|i| i.enabled).or_else(|| matching.first()).map(|c| (*c).clone())
    }

    /// The config an agent runs with: its named instance, else the kind's
    /// default (first enabled entry). A named instance must exist, match the
    /// kind and be enabled.
    pub fn for_agent(&self, agent: &AgentRef) -> CmdResult<Option<ProviderInstanceConfig>> {
        let Some(id) = agent.instance.as_deref() else { return Ok(self.for_kind(agent.kind)) };
        let inst = self.instances.iter().find(|i| i.id == id).ok_or_else(|| format!("no provider instance '{id}' in Settings -> Providers"))?;
        if inst.kind != agent.kind.key() {
            return Err(format!("provider instance '{id}' is a {}, not a {}", inst.kind, agent.kind.label()));
        }
        if !inst.enabled {
            return Err(format!("{} is disabled in Settings -> Providers", inst.display_name));
        }
        Ok(Some(inst.clone()))
    }

    /// Every enabled instance that is not its kind's default, as an agent
    /// ref with its display name (custom CLIs always).
    pub fn extra_instances(&self) -> Vec<(AgentRef, String)> {
        let mut out = Vec::new();
        for i in self.instances.iter().filter(|i| i.enabled) {
            if !mn_agents::backend::valid_instance_id(&i.id) {
                continue;
            }
            let Some(kind) = AgentKind::EXTERNAL.into_iter().chain([AgentKind::Custom]).find(|k| k.key() == i.kind) else { continue };
            if kind != AgentKind::Custom && self.for_kind(kind).is_some_and(|d| d.id == i.id) {
                continue;
            }
            let name = if i.display_name.trim().is_empty() { i.id.clone() } else { i.display_name.trim().to_string() };
            out.push((AgentRef::instance(kind, &i.id, None), name));
        }
        out
    }
}

/// The backend for a run: the built-in CLIs, or a custom CLI built from its
/// Settings -> Providers entry.
pub fn backend_for(agent: &AgentRef, cfg: Option<&ProviderInstanceConfig>) -> CmdResult<Box<dyn mn_agents::backend::AgentBackend>> {
    if agent.kind != AgentKind::Custom {
        return mn_agents::backend::external(agent.kind).ok_or_else(|| "unknown agent".to_string());
    }
    let c = cfg.ok_or("a custom CLI needs its Settings -> Providers entry")?;
    let program = c.binary_path.as_deref().map(str::trim).unwrap_or_default().to_string();
    if program.is_empty() {
        return Err(format!("{}: set its binary path in Settings -> Providers", c.display_name));
    }
    Ok(Box::new(mn_agents::custom::CustomCli {
        id: c.id.clone(),
        label: if c.display_name.trim().is_empty() { c.id.clone() } else { c.display_name.clone() },
        program,
        args: split_launch_args(&c.launch_args)?,
        prompt: mn_agents::custom::PromptMode::parse(&c.prompt_mode),
    }))
}

fn default_providers() -> ProvidersFile {
    ProvidersFile {
        instances: vec![
            ProviderInstanceConfig {
                id: "codex".into(),
                kind: "codex".into(),
                display_name: "Codex".into(),
                enabled: true,
                binary_path: Some("codex".into()),
                home_path: Some("~/.codex".into()),
                shadow_home_path: None,
                launch_args: String::new(),
                default_model: None,
                env_vars: Vec::new(),
                prompt_mode: String::new(),
            },
            ProviderInstanceConfig {
                id: "claude-code".into(),
                kind: "claude-code".into(),
                display_name: "Claude Code".into(),
                enabled: true,
                binary_path: Some("claude".into()),
                home_path: Some("~/.claude".into()),
                shadow_home_path: None,
                launch_args: String::new(),
                default_model: None,
                env_vars: Vec::new(),
                prompt_mode: String::new(),
            },
            ProviderInstanceConfig {
                id: "antigravity".into(),
                kind: "antigravity".into(),
                display_name: "Antigravity".into(),
                enabled: true,
                binary_path: Some("agy".into()),
                home_path: Some("~/.antigravity".into()),
                shadow_home_path: None,
                launch_args: String::new(),
                default_model: None,
                env_vars: Vec::new(),
                prompt_mode: String::new(),
            },
        ],
    }
}

fn providers_path(data_dir: &Path, root: Option<&Path>, scope: Scope) -> CmdResult<PathBuf> {
    match scope {
        Scope::Global | Scope::Effective => Ok(data_dir.join("providers.json")),
        Scope::Project => root.map(|r| r.join(".maker/agents/providers.json")).ok_or_else(|| "no open project".to_string()),
    }
}

fn load_providers_at(path: &Path) -> Option<ProvidersFile> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn normalize_providers(mut file: ProvidersFile) -> ProvidersFile {
    for def in default_providers().instances {
        if !file.instances.iter().any(|i| i.id == def.id || i.kind == def.kind) {
            file.instances.push(def);
        }
    }
    file
}

pub(crate) fn effective_providers(data_dir: &Path, root: Option<&Path>) -> ProvidersFile {
    let global = load_providers_at(&data_dir.join("providers.json")).map(normalize_providers).unwrap_or_else(default_providers);
    let Some(project) = root.and_then(|r| load_providers_at(&r.join(".maker/agents/providers.json"))) else {
        return global;
    };
    let mut merged = global;
    for inst in project.instances {
        if let Some(slot) = merged.instances.iter_mut().find(|i| i.id == inst.id) {
            *slot = inst;
        } else {
            merged.instances.push(inst);
        }
    }
    merged
}

fn expand_tilde(raw: &str) -> String {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest).to_string_lossy().into_owned();
        }
    } else if s == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return home.to_string_lossy().into_owned();
        }
    }
    s.to_string()
}

fn split_launch_args(s: &str) -> CmdResult<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut in_token = false;
    for c in s.chars() {
        if escape {
            cur.push(c);
            escape = false;
            in_token = true;
            continue;
        }
        match quote {
            Some(q) => {
                if q == '"' && c == '\\' {
                    escape = true;
                } else if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_token = true;
                }
                '\\' => {
                    escape = true;
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        out.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                _ => {
                    cur.push(c);
                    in_token = true;
                }
            },
        }
    }
    if quote.is_some() || escape {
        return Err("unterminated quote or escape in launch arguments".into());
    }
    if in_token {
        out.push(cur);
    }
    Ok(out)
}

fn resolve_program_path(prog: &str, label: &str) -> CmdResult<PathBuf> {
    let expanded = expand_tilde(prog);
    if expanded.is_empty() {
        return Err(format!("{label} binary path is empty"));
    }
    if expanded.contains(std::path::MAIN_SEPARATOR) || expanded.contains('/') {
        let p = PathBuf::from(&expanded);
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("{label} binary not found at `{expanded}`"));
    }
    mn_agents::detect::find_program(&expanded).ok_or_else(|| format!("{label} is not installed (no `{expanded}` on PATH)"))
}

fn apply_provider_config(kind: AgentKind, inv: &mut mn_agents::backend::Invocation, cfg: &ProviderInstanceConfig) -> CmdResult<()> {
    if kind == AgentKind::Custom {
        // Binary and arguments came from the config already: only its variables.
        for ev in &cfg.env_vars {
            let k = ev.key.trim();
            if !k.is_empty() && !k.contains('=') && !k.contains('\0') {
                inv.env.push((k.to_string(), ev.value.clone()));
            }
        }
        return Ok(());
    }
    if let Some(bin) = cfg.binary_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        inv.program = bin.to_string();
    }
    let extra = split_launch_args(&cfg.launch_args)?;
    if !extra.is_empty() {
        if kind == AgentKind::Codex && inv.args.first().map(String::as_str) == Some("exec") {
            inv.args.splice(1..1, extra);
        } else if let Some(pos) = inv.args.iter().position(|a| a == "--") {
            inv.args.splice(pos..pos, extra);
        } else {
            inv.args.extend(extra);
        }
    }
    let eff_home = cfg
        .shadow_home_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| cfg.home_path.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map(expand_tilde);
    if let Some(h) = eff_home {
        let var = match kind {
            AgentKind::Codex => Some("CODEX_HOME"),
            AgentKind::ClaudeCode => Some("CLAUDE_CONFIG_DIR"),
            AgentKind::Antigravity => Some("AGY_HOME"),
            AgentKind::Builtin | AgentKind::Custom => None,
        };
        if let Some(v) = var {
            inv.env.push((v.into(), h));
        }
    }
    for ev in &cfg.env_vars {
        let k = ev.key.trim();
        if !k.is_empty() && !k.contains('=') && !k.contains('\0') {
            inv.env.push((k.to_string(), ev.value.clone()));
        }
    }
    Ok(())
}

fn blade_core_instructions(app: &AppHandle, root: &Path, task: &str) -> String {
    let mut parts = vec![crate::ai::service::system_prompt(root)];
    if let Some(hook) = crate::assistant::prompt_hook(app) {
        let prefix = hook.core_prefix();
        if !prefix.trim().is_empty() {
            parts.push(prefix);
        }
        for (title, body) in hook.addons(task, "", 240) {
            if !body.trim().is_empty() && title == "Memory" {
                parts.push(format!("## {title}\n{body}"));
            }
        }
    }
    parts.push(
        "## BLADE Harness & App Tools\n\
        You are operating inside Maker's Notebook through the BLADE harness (`makers-notebook` MCP server).\n\
        - Project & workspace: `project_tree`, `project_search`, `project_read`, `project_write`, `project_move`, `project_delete`, `git_*`.\n\
        - Engineering & workshop: `cad_*`, `library_find_part`, `circuit_*`, `plan_*`, `inventory_*`, `flash_*`, `serial_*`.\n\
        - BLADE memory & briefings: `blade_status`, `blade_memories`, `blade_remember`, `blade_briefing`.\n\
        - Live app UI: `ui_snapshot` to inspect open columns/state, `ui_open` to open/focus a column or file, `ui_send_key` to trigger shortcuts.\n\
        All file edits, commands, and tool calls go through the app's privacy firewall, secret guard, constitution, and provenance ledger."
            .to_string(),
    );
    parts.join("\n\n")
}

fn maybe_add_agy_bridge(app: &AppHandle, bridge: &mn_agents::backend::McpBridge, cfg: Option<&ProviderInstanceConfig>) {
    let ag = app.state::<AgentsState>();
    if *ag.agy_bridge_added.lock().unwrap() {
        return;
    }
    let prog = cfg.and_then(|c| c.binary_path.as_deref()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("agy");
    let Ok(exe) = resolve_program_path(prog, "Antigravity") else { return };
    let ok = std::process::Command::new(exe)
        .args(mn_agents::antigravity::mcp_add_args(bridge))
        .env_clear()
        .envs(mn_agents::env::env_for(AgentKind::Antigravity))
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        *ag.agy_bridge_added.lock().unwrap() = true;
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Run `id` is still running.
pub fn is_live(app: &AppHandle, id: &str) -> bool {
    app.try_state::<AgentsState>().is_some_and(|s| s.live.lock().unwrap().contains_key(id))
}

/// An external agent run (with a baseline) is live in `root`.
pub fn run_live_in(app: &AppHandle, root: &Path) -> bool {
    app.try_state::<AgentsState>().is_some_and(|s| s.live.lock().unwrap().values().any(|l| l.external && l.root == root))
}

/// The chat's Cancel: stop the agent run of this thread, if any.
pub fn cancel_thread(app: &AppHandle, thread_id: &str) -> bool {
    let Some(s) = app.try_state::<AgentsState>() else { return false };
    let Some(id) = s.by_thread.lock().unwrap().get(thread_id).cloned() else { return false };
    let c = s.live.lock().unwrap().get(&id).map(|l| l.cancel.clone());
    match c {
        Some(c) => {
            c();
            true
        }
        None => false,
    }
}

impl AgentsState {
    fn quota(&self, data_dir: &Path) -> QuotaBook {
        self.quota.lock().unwrap().get_or_insert_with(|| api::load_quota(data_dir)).clone()
    }
    fn with_quota<R>(&self, data_dir: &Path, f: impl FnOnce(&mut QuotaBook) -> R) -> R {
        let mut g = self.quota.lock().unwrap();
        let book = g.get_or_insert_with(|| api::load_quota(data_dir));
        let r = f(book);
        if let Err(e) = api::save_quota(data_dir, book) {
            eprintln!("agents: cannot save the quota book: {e}");
        }
        r
    }
}

// ------------------------------------------------------------- the pool

/// The tier string `ModelInfo` uses, from the model's name.
pub fn tier_of(model_ref: &str, cloud: bool) -> &'static str {
    if cloud {
        return "cloud";
    }
    match mn_loop::ModelProfile::from_name(crate::ai::tuning::model_name(model_ref)).tier {
        mn_loop::Tier::Tiny => "tiny",
        mn_loop::Tier::Small => "small",
        _ => "large",
    }
}

/// The pool's models as routing sees them (cluster providers are `cluster`,
/// cloud API keys are metered).
pub fn model_infos(models: &[crate::ai::service::ModelView]) -> Vec<ModelInfo> {
    models
        .iter()
        .map(|m| {
            let cloud = m.class == "cloud";
            let class = if cloud {
                AgentClass::Cloud
            } else if m.provider.starts_with("node-") || m.provider.starts_with("w-") {
                AgentClass::Cluster
            } else {
                AgentClass::Local
            };
            ModelInfo {
                id: m.id.clone(),
                provider: m.provider.clone(),
                tier: tier_of(&m.id, cloud).into(),
                class,
                usable: m.usable,
                autocomplete: m.autocomplete,
                vision: false,
                embeddings: crate::engine::looks_like_embedding(&m.id, None),
                context_tokens: None,
                metered: cloud,
            }
        })
        .collect()
}

fn svc(app: &AppHandle) -> CmdResult<Arc<AiService>> {
    let st = app.state::<AppState>();
    app.state::<crate::ai::AiManager>().service(&st)
}

fn cloud_allowed(app: &AppHandle) -> bool {
    app.state::<AppState>().config().ok().and_then(|c| c.extra.get("ai").and_then(|a| a.get("cloud_allowed")).and_then(serde_json::Value::as_bool)).unwrap_or(true)
}

/// USD spent today per role (from `agent-runs.json`).
fn spent_today(root: &Path) -> BTreeMap<Role, f64> {
    let day = now_ms() / 86_400_000;
    let mut out = BTreeMap::new();
    for r in history::load(root) {
        if r.started_ms / 86_400_000 == day {
            if let (Some(role), Some(c)) = (r.role, r.summary.cost_usd) {
                *out.entry(role).or_insert(0.0) += c;
            }
        }
    }
    out
}

pub(crate) fn resolve_cx(app: &AppHandle, models: Vec<ModelInfo>, root: Option<&Path>, thread_id: Option<&str>, coder: Option<AgentRef>) -> ResolveCx {
    let st = app.state::<AppState>();
    let ag = app.state::<AgentsState>();
    let local_only_context = match (thread_id, svc(app)) {
        (Some(t), Ok(s)) => !s.thread_local_items(t).is_empty(),
        _ => false,
    };
    let agents = ag.detections.lock().unwrap().clone();
    let quota = ag.quota(&st.data_dir);
    ResolveCx {
        models,
        agents,
        quota,
        now_ms: now_ms(),
        offline: offline_now(app),
        cloud_allowed: cloud_allowed(app),
        local_only_context,
        spent_today: root.map(spent_today).unwrap_or_default(),
        est_usd: None,
        est_tokens: None,
        prices: model_prices(root),
        coder,
        exclude: Vec::new(),
    }
}

/// Prefix of a model ref that names a role (`role:autocomplete`, `role:quick`).
pub const ROLE_REF: &str = "role:";

/// A model ref for a one-shot helper (ghost text, commit message, summary,
/// embeddings): `role:<key>` resolves through that role's assignment
/// (privacy, offline, cooldowns) to a pool model; anything else is used as
/// is. Pure.
pub fn role_model_with(model_ref: &str, a: &RoleAssignments, cx: &ResolveCx) -> Result<String, String> {
    let Some(key) = model_ref.strip_prefix(ROLE_REF) else { return Ok(model_ref.to_string()) };
    let role: Role = key.parse()?;
    let r = route::resolve(role, a, cx).map_err(|e| e.message)?;
    match (r.agent.kind, r.agent.model.clone()) {
        (AgentKind::Builtin, Some(m)) => Ok(m),
        _ => Err(format!("the {} role resolved to an agent CLI ({}); this needs a model from the pool", role.spec().label, route::label(&r.agent))),
    }
}

/// [`role_model_with`] for the open project. Used by ghost text
/// (`role:autocomplete`), the quick one-shot helpers (`role:quick`) and
/// semantic search (`role:embeddings`).
pub fn role_model(app: &AppHandle, model_ref: &str) -> CmdResult<String> {
    if !model_ref.starts_with(ROLE_REF) {
        return Ok(model_ref.to_string());
    }
    let root = app.state::<AppState>().root().ok();
    let models = model_infos(&svc(app)?.models());
    let cx = resolve_cx(app, models, root.as_deref(), None, None);
    role_model_with(model_ref, &assignments(app, root.as_deref()), &cx)
}

fn assignments(app: &AppHandle, root: Option<&Path>) -> RoleAssignments {
    mn_agents::store::effective(&app.state::<AppState>().data_dir, root).0
}

/// An explicit agent still passes the privacy rules: resolve with a
/// one-item assignment for the role.
pub fn resolve_explicit(role: Role, agent: &AgentRef, base: &RoleAssignments, cx: &ResolveCx) -> Result<Resolution, String> {
    let mut a = base.clone();
    let mut one = RoleAssignment::of(&[]);
    one.candidates.push(mn_agents::roles::Candidate { agent: agent.clone(), when: Default::default() });
    one.privacy = base.get(role).privacy;
    one.budget = base.get(role).budget;
    a.roles.insert(role, one);
    route::resolve(role, &a, cx).map_err(|e| e.message)
}

// -------------------------------------------------------------- chat route

/// Where a chat turn goes.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatRoute {
    /// The pool (possibly a swapped model), with the prompt to send.
    Pool { model_ref: String, prompt: String },
    /// An external agent run.
    Agent { agent: AgentRef, role: Role, task: String, note: Option<String> },
}

/// Route a chat turn: the picker's agent ref, then the first `@mention`
/// (agent, symbolic model or role). Pure.
pub fn route_chat(model_ref: &str, prompt: &str, a: &RoleAssignments, cx: &ResolveCx) -> Result<ChatRoute, String> {
    let routing = mentions::route_turn(prompt);
    // Per-run caps need a size: what this turn sends, unless the caller knew better.
    let cx = &if cx.est_tokens.is_none() { cx.clone().with_estimate(brief_chars(prompt, &[])) } else { cx.clone() };
    let picked: Option<AgentRef> = model_ref.parse::<AgentRef>().ok().filter(|r| model_ref.contains(':') || r.kind != AgentKind::Builtin);
    // `model:<ref>` from the picker is a plain pool model.
    let base_model = match &picked {
        Some(r) if r.kind == AgentKind::Builtin => r.model.clone().unwrap_or_default(),
        _ => model_ref.to_string(),
    };
    let target = routing.targets.first().cloned();
    let pool = |m: String, p: String| Ok(ChatRoute::Pool { model_ref: m, prompt: p });
    match (picked, target) {
        // A mention wins over the thread's model.
        (_, Some(MentionTarget::Agent(r))) if r.kind != AgentKind::Builtin => {
            let res = resolve_explicit(Role::Chat, &r, a, cx)?;
            Ok(ChatRoute::Agent { agent: res.agent, role: Role::Chat, task: routing.prompt, note: res.note })
        }
        (_, Some(MentionTarget::Agent(r))) => {
            let slot = r.model.clone().unwrap_or_default();
            let m = if slot.starts_with('@') { route::pick_model(&slot, &cx.models).map(|m| m.id.clone()).ok_or_else(|| format!("no usable model for {slot}"))? } else { slot };
            pool(m, routing.prompt)
        }
        (_, Some(MentionTarget::Role(role))) => {
            let res = route::resolve(role, a, cx).map_err(|e| e.message)?;
            if res.agent.kind == AgentKind::Builtin {
                pool(res.agent.model.clone().unwrap_or(base_model), routing.prompt)
            } else {
                Ok(ChatRoute::Agent { agent: res.agent, role, task: routing.prompt, note: res.note })
            }
        }
        (Some(r), None) if r.kind != AgentKind::Builtin => {
            let res = resolve_explicit(Role::Chat, &r, a, cx)?;
            Ok(ChatRoute::Agent { agent: res.agent, role: Role::Chat, task: prompt.to_string(), note: res.note })
        }
        _ => pool(base_model, prompt.to_string()),
    }
}

/// An agent event as a chat event (so the chat column streams agent turns).
pub fn chat_event_of(kind: AgentKind, e: &AgentEvent) -> Option<ChatEvent> {
    Some(match e {
        AgentEvent::Started { model, .. } => ChatEvent::Started { provider: kind.key().into(), credential: "agent".into(), model: model.clone(), class: "cloud".into() },
        AgentEvent::Text { delta } => ChatEvent::Text { delta: delta.clone() },
        AgentEvent::ToolUse { name, summary, .. } => ChatEvent::Tool { name: name.clone(), status: "calling".into(), detail: summary.clone() },
        AgentEvent::ToolResult { ok, summary, .. } => ChatEvent::Tool { name: "tool".into(), status: if *ok { "ok" } else { "error" }.into(), detail: summary.clone() },
        _ => return None,
    })
}

fn attribution_of(m: &AttributedMessage, class: &str) -> Attribution {
    Attribution {
        provider: m.agent.kind.key().into(),
        credential: format!("agent-run:{}", m.run_id),
        model: if m.model.is_empty() { m.agent_label.clone() } else { m.model.clone() },
        class: class.into(),
        ttft_ms: None,
        tokens_per_sec: None,
        input_tokens: m.input_tokens,
        output_tokens: m.output_tokens,
        total_ms: m.duration_ms,
    }
}

// -------------------------------------------------------------- start flow

#[derive(Debug, Clone, Deserialize)]
pub struct StartRequest {
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub role: Option<Role>,
    pub task: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub focus: Option<Focus>,
    #[serde(default)]
    pub mode: Option<RunMode>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub unrestricted: bool,
    #[serde(default)]
    pub resume: Option<String>,
    /// What the thread shows as the user's message (the text as typed, with
    /// its mentions); the brief uses `task`. Set by the chat only.
    #[serde(skip)]
    pub user_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartedRun {
    pub record: AgentRunRecord,
    pub note: Option<String>,
    pub warnings: Vec<String>,
}

/// Streams a chat turn's events and says when it ended.
pub struct ChatSink {
    pub emit: Arc<dyn Fn(ChatEvent) + Send + Sync>,
    pub done: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl ChatSink {
    fn finish(&self, ev: ChatEvent) {
        (self.emit)(ev);
        if let Some(tx) = self.done.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }
}

/// The constitution reviews an agent start (a visible helper); "ask" is one
/// approval prompt per thread (or session) and agent kind.
fn review_start(app: &AppHandle, agent: &AgentRef, task: &str, thread: Option<&str>) -> CmdResult<()> {
    match crate::assistant::review_spawn(app, &agent.to_string(), task, true) {
        mn_assistant::constitution::Verdict::Allow => Ok(()),
        mn_assistant::constitution::Verdict::Refuse { why, .. } => Err(format!("refused by the assistant's constitution: {why}")),
        mn_assistant::constitution::Verdict::AskUser { why } => {
            let key = format!("{}|{}", thread.unwrap_or("session"), agent.kind.key());
            let ag = app.state::<AgentsState>();
            if ag.approved.lock().unwrap().contains(&key) {
                return Ok(());
            }
            let req = mn_mcp::ApprovalRequest {
                tool: "agent_start".into(),
                device: None,
                safety: mn_mcp::Safety::StateChanging,
                origin: "chat".into(),
                args: json!({ "agent": agent.to_string(), "task": task.chars().take(400).collect::<String>() }),
                summary: format!("Start {} for: {}", route::label(agent), task.chars().take(200).collect::<String>()),
                reason: Some(why),
            };
            if app.state::<crate::mcp::McpState>().ask(&req) {
                ag.approved.lock().unwrap().insert(key);
                Ok(())
            } else {
                Err("you declined to start the agent".into())
            }
        }
    }
}

/// The brief for an external agent, through the guard and the privacy
/// firewall for a cloud destination.
pub fn guarded_brief(root: &Path, policy: &mn_privacy::Policy, input: &BriefInput, who_changed: Option<&str>) -> CmdResult<(String, u32)> {
    let b = brief::build_brief(input);
    let settings = guard::load_settings(root);
    let text = match who_changed {
        // Next to the focus: which agent (or person) last changed these lines.
        Some(w) => format!("{}\n\n## Who changed these lines\n{}\n", b.text.trim_end(), w.trim()),
        None => b.text,
    };
    // History is already guarded; this cleans and masks secrets once more.
    let cleaned = mn_guard::inbound(&text, &mn_guard::Source::History, &settings).text;
    let item = mn_privacy::ItemRequest { kind: mn_privacy::ItemKind::Text, path: None, content: Some(cleaned), cursor_line: None, radius: None, open_files: vec![] };
    let payload = mn_privacy::Payload::assemble(root, policy, &[item], mn_privacy::Destination::Cloud);
    let it = payload.items.first().ok_or("empty brief")?;
    if let Some(bl) = &it.blocked {
        return Err(format!("the brief cannot be sent to an external agent: {}", bl.message));
    }
    Ok((it.content.clone(), b.est_tokens))
}

fn turns_of(s: &AiService, thread: Option<&str>) -> Vec<Turn> {
    thread
        .and_then(|t| s.thread_get(t))
        .map(|t| t.messages.into_iter().filter(|m| !m.text.is_empty() && m.error.is_none()).map(|m| Turn { agent: m.attribution.as_ref().map(|a| a.model.clone()), role: m.role, text: m.text }).collect())
        .unwrap_or_default()
}

/// Start an agent run. Blocking (detects, approvals): call off async workers.
pub fn start_impl(app: &AppHandle, req: StartRequest, chat: Option<Arc<ChatSink>>) -> CmdResult<StartedRun> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let (_, policy) = crate::ai::policy_for(&st)?;
    let s = svc(app)?;
    let task = req.task.trim().to_string();
    if task.is_empty() {
        return Err("write what the agent should do first".into());
    }
    let shown = req.user_text.clone().unwrap_or_else(|| task.clone());
    let models = model_infos(&s.models());
    let turns = turns_of(&s, req.thread_id.as_deref());
    let cx = resolve_cx(app, models.clone(), Some(&root), req.thread_id.as_deref(), None).with_estimate(brief_chars(&task, &turns));
    let base = assignments(app, Some(&root));
    // A plan step (`[[plan:<id>#<n>]]`): its model-facing hand-off goes in
    // the brief and its role applies unless the caller named one.
    let step = crate::plans::step_brief(app, &root, &task);
    let role = req.role.or(step.as_ref().map(|s| s.0)).unwrap_or(Role::Chat);
    // 1. Route.
    let res = match req.agent.as_deref().map(str::parse::<AgentRef>) {
        Some(Ok(a)) => resolve_explicit(role, &a, &base, &cx)?,
        Some(Err(e)) => return Err(e),
        None => route::resolve(role, &base, &cx).map_err(|e| e.message)?,
    };
    let agent = res.agent.clone();
    // 2. The constitution (visible helper).
    review_start(app, &agent, &task, req.thread_id.as_deref())?;
    let ag = app.state::<AgentsState>();
    let n = ag.next.fetch_add(1, Ordering::Relaxed);
    let id = runner::run_id(agent.kind, now_ms(), n);
    let mut record = AgentRunRecord::new(&id, agent.clone(), Some(role), &task, now_ms());
    record.unrestricted = req.unrestricted && agent.kind != AgentKind::Builtin;
    record.note = res.note.clone();
    record.thread_id = req.thread_id.clone();

    if agent.kind == AgentKind::Builtin {
        return start_builtin(app, s, root, record, res.note, task, chat);
    }
    if shown.is_empty() {
        return Err("empty message".into());
    }

    // 3. One editing run per project (baselines would mix).
    if crate::claude::claude_live_in(app, &root) || run_live_in(app, &root) {
        return Err("another agent's run is in progress in this project; wait for it to finish".into());
    }
    // 4. Brief through the guard and the firewall. A hand-off gets the
    // structured work order (goal, referenced files and staged drafts, what
    // to do and not do, what to return), never only the user's sentence.
    let cfg = effective_providers(&st.data_dir, Some(&root)).for_agent(&agent)?;
    if cfg.as_ref().is_some_and(|c| !c.enabled) {
        return Err(format!("{} is disabled in Settings -> Providers", agent.kind.label()));
    }
    let read_only = req.mode.unwrap_or(res.mode) == RunMode::ReadOnly;
    let order = crate::manager::order_for_chat(app, &root, &policy, req.thread_id.as_deref(), &task, read_only);
    let input = BriefInput {
        core_instructions: blade_core_instructions(app, &root, &task),
        role,
        task: task.clone(),
        turns,
        focus: req.focus.clone(),
        last_n: 6,
        budget_chars: 24_000,
        older_summary: None,
        plan_step: step.map(|s| s.1),
        order,
    };
    // "Who changed these lines" for the focused file (signed provenance).
    let who = req.focus.as_ref().and_then(|f| f.path.clone()).filter(|p| policy.verdict(&root, p).allowed).and_then(|p| {
        let ps = app.try_state::<crate::provenance::ProvenanceState>()?;
        ps.context(&root, &[p], 2000).ok().filter(|t| !t.trim().is_empty())
    });
    let (prompt, _est) = guarded_brief(&root, &policy, &input, who.as_deref())?;
    // 5. The run request.
    let backend = backend_for(&agent, cfg.as_ref())?;
    let mode = req.mode.unwrap_or(res.mode);
    let mut rr = RunRequest::new(prompt, root.clone(), mode);
    rr.model = agent
        .model
        .clone()
        .or(req.model.clone())
        .or_else(|| cfg.as_ref().and_then(|c| c.default_model.clone()).filter(|m| !m.trim().is_empty()))
        .filter(|m| mn_agents::backend::valid_model(m));
    rr.approval = if req.unrestricted { Approval::Unrestricted { confirmed: true } } else { Approval::Ask };
    rr.bridge = crate::claude::bridge(&app.state::<crate::mcp::McpState>());
    rr.resume = req.resume.clone().filter(|r| !r.is_empty());
    rr.timeout_secs = Some(RUN_TIMEOUT.as_secs() as u32);
    if let Some(b) = res.budget {
        rr.max_usd = b.max_usd_per_run;
    }
    if agent.kind == AgentKind::ClaudeCode {
        let fw = crate::claude::firewall_for(&st, &root);
        if let Some(why) = &fw.blocked {
            return Err(why.clone());
        }
        rr.settings = Some(crate::claude::write_run_settings(&st.data_dir, &root, &fw)?);
        rr.allow = crate::claude::load_settings(&st.data_dir, &root).allow;
        rr.max_turns = Some(40);
    }
    if agent.kind == AgentKind::Antigravity {
        if let Some(bridge) = rr.bridge.as_ref() {
            maybe_add_agy_bridge(app, bridge, cfg.as_ref());
        }
    }
    let (invocation, exe) = match backend.launch(&rr)? {
        mn_agents::backend::Launch::InProcess { .. } => return Err("this agent runs in the app's chat".into()),
        mn_agents::backend::Launch::Process(mut inv) => {
            if let Some(c) = &cfg {
                apply_provider_config(agent.kind, &mut inv, c)?;
            }
            let exe = resolve_program_path(&inv.program, &backend.info().label)?;
            (inv, exe)
        }
    };
    let mut warnings = invocation.warnings.clone();
    // Codex and Antigravity sandboxes cannot deny paths inside the project:
    // the provenance files are read-only while they run (the ledger is
    // tamper-evident either way, and checked when the run ends).
    let protected = if agent.kind != AgentKind::ClaudeCode {
        let saved = crate::provenance::protect_for_run(&root);
        if let Some(ps) = app.try_state::<crate::provenance::ProvenanceState>() {
            ps.set_protected(&root, true);
        }
        warnings.push("The provenance ledger and published agent keys are read-only during this run.".into());
        saved
    } else {
        Vec::new()
    };
    // 6. Run it.
    let app2 = app.clone();
    let kind = agent.kind;
    let rid = id.clone();
    let chat2 = chat.clone();
    // The role's per-run caps, checked against the usage the run reports.
    let stop: Arc<Mutex<Option<Cancel>>> = Arc::new(Mutex::new(None));
    let budget = res.budget;
    let stop2 = stop.clone();
    let emit: runner::Emit = Arc::new(move |e: &AgentEvent| {
        let _ = app2.emit("agents://event", json!({ "run": rid, "event": e }));
        if let (Some(c), Some(ce)) = (&chat2, chat_event_of(kind, e)) {
            (c.emit)(ce);
        }
        if let (AgentEvent::Usage { input_tokens, output_tokens, cost_usd }, Some(b)) = (e, budget) {
            if let Some(why) = b.over_run(input_tokens + output_tokens, *cost_usd) {
                if let Some(c) = stop2.lock().unwrap().take() {
                    let notice = AgentEvent::Notice { text: format!("Stopped: over the role's budget ({why}).") };
                    let _ = app2.emit("agents://event", json!({ "run": rid, "event": notice }));
                    if let Some(ch) = &chat2 {
                        (ch.emit)(ChatEvent::Tool { name: "budget".into(), status: "error".into(), detail: format!("Stopped: over the role's budget ({why}).") });
                    }
                    c();
                }
            }
        }
    });
    let review = ReviewCfg { excludes: crate::claude::EXCLUDES.iter().map(|s| s.to_string()).collect(), lock: Some(&crate::claude::BASELINES) };
    let handle = runner::start(
        runner::RunSpec {
            id: id.clone(),
            kind: agent.kind,
            invocation,
            exe,
            timeout: Some(RUN_TIMEOUT),
            review: Some(review),
        },
        backend.parser(&rr.cwd),
        emit,
    )?;
    let slot: Arc<Mutex<Option<RunHandle>>> = Arc::new(Mutex::new(Some(handle)));
    let cancel: Cancel = {
        let slot = slot.clone();
        Arc::new(move || {
            if let Some(h) = slot.lock().unwrap().as_ref() {
                h.cancel();
            }
        })
    };
    *stop.lock().unwrap() = Some(cancel.clone());
    register(app, &root, &record, cancel, true);
    if let Some(c) = &chat {
        (c.emit)(ChatEvent::Agent { run_id: id.clone(), agent: agent.to_string(), note: res.note.clone(), warnings: warnings.clone() });
    }
    let app3 = app.clone();
    let rec2 = record.clone();
    std::thread::Builder::new()
        .name(format!("agent-{id}"))
        .spawn(move || {
            // Wait without holding the slot, so Cancel can reach the handle.
            loop {
                if slot.lock().unwrap().as_ref().is_none_or(|h| h.is_finished()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let Some(h) = slot.lock().unwrap().take() else { return };
            let out = h.wait();
            crate::provenance::unprotect(&protected);
            if let Some(ps) = app3.try_state::<crate::provenance::ProvenanceState>() {
                ps.set_protected(&root, false);
            }
            finish(&app3, &root, rec2, &shown, out.summary.clone(), out.changed.clone(), Some(&out), chat.as_deref());
        })
        .map_err(|e| e.to_string())?;
    Ok(StartedRun { record, note: res.note, warnings })
}

fn register(app: &AppHandle, root: &Path, record: &AgentRunRecord, cancel: Cancel, external: bool) {
    let ag = app.state::<AgentsState>();
    ag.live.lock().unwrap().insert(record.id.clone(), LiveAgent { root: root.to_path_buf(), record: record.clone(), cancel, external });
    if let Some(t) = &record.thread_id {
        ag.by_thread.lock().unwrap().insert(t.clone(), record.id.clone());
    }
    let _g = ag.records.lock().unwrap();
    let mut runs = history::load(root);
    history::upsert(&mut runs, record.clone());
    let _ = history::save(root, &runs);
}

/// A run ended: history, the attributed message (thread + event), the quota book.
#[allow(clippy::too_many_arguments)] // one run's outcome
fn finish(app: &AppHandle, root: &Path, mut record: AgentRunRecord, task: &str, summary: RunSummary, changed: Option<Vec<String>>, outcome: Option<&runner::RunOutcome>, chat: Option<&ChatSink>) {
    let ag = app.state::<AgentsState>();
    match outcome {
        Some(o) => record.finish(o, now_ms()),
        None => {
            record.summary = summary.clone();
            record.changed = changed.clone();
            record.finished_ms = Some(now_ms());
            record.status = if summary.ok == Some(true) { RunStatus::Ok } else { RunStatus::Error };
            record.findings = if record.status == RunStatus::Ok { mn_agents::roles::reviewer_findings(record.role, &record.summary.text) } else { None };
        }
    }
    {
        let _g = ag.records.lock().unwrap();
        let mut runs = history::load(root);
        history::upsert(&mut runs, record.clone());
        if let Err(e) = history::save(root, &runs) {
            eprintln!("agents: cannot save the run history: {e}");
        }
    }
    // A plan step's run: its result goes back into the step.
    let class = if record.agent.kind == AgentKind::Builtin { AgentClass::Local } else { AgentClass::Cloud };
    crate::plans::fold_agent_run(app, root, &record, class);
    // Provenance: every file the run changed (from its baseline), then the run.
    if let Some(spec) = crate::provenance::spec_for_agent(record.agent.kind, record.agent.model.as_deref().or(Some(record.summary.model.as_str()).filter(|m| !m.is_empty()))) {
        let actor = crate::provenance::Actor::new(spec, Some(record.id.clone()));
        let sm = &record.summary;
        crate::provenance::sign_external_run(app, root, &actor, &record.id, record.status == RunStatus::Ok, &sm.text, (sm.input_tokens, sm.output_tokens), sm.cost_usd);
        if record.agent.kind != AgentKind::ClaudeCode {
            if let Some(ps) = app.try_state::<crate::provenance::ProvenanceState>() {
                for w in crate::provenance::post_run_check(&ps, root) {
                    record.summary.notices.push(w);
                }
            }
        }
    }
    let msg = AttributedMessage::new(&record.id, &record.agent, record.role, &record.summary, record.changed.clone());
    let data_dir = app.state::<AppState>().data_dir.clone();
    let key = record.agent.quota_key();
    if matches!(record.summary.error, Some((mn_agents::ErrorKind::Network, _))) {
        ag.net.suspect();
    }
    match &record.summary.error {
        Some((kind, m)) if kind.falls_back() => ag.with_quota(&data_dir, |b| b.note(&key, *kind, record.summary.retry_after_ms, m, now_ms())),
        _ if record.status == RunStatus::Ok => ag.with_quota(&data_dir, |b| b.clear(&key)),
        _ => {}
    }
    let class = if record.agent.kind == AgentKind::Builtin { "local" } else { "cloud" };
    let attribution = attribution_of(&msg, class);
    let error = (record.status != RunStatus::Ok).then(|| record.summary.error.as_ref().map(|e| e.1.clone()).unwrap_or_else(|| if record.status == RunStatus::Cancelled { "Cancelled.".into() } else { "The agent did not finish.".into() }));
    // Built-in runs were stored by the chat service itself.
    if let (Some(t), true) = (&record.thread_id, record.agent.kind != AgentKind::Builtin) {
        if let Ok(s) = svc(app) {
            s.append_exchange(t, &record.agent.to_string(), task, &msg.to_markdown(), error.clone(), Some(attribution.clone()));
        }
    }
    ag.live.lock().unwrap().remove(&record.id);
    if let Some(t) = &record.thread_id {
        ag.by_thread.lock().unwrap().retain(|_, v| *v != record.id);
        let _ = t;
    }
    let _ = app.emit("agents://done", json!({ "run": record, "message": msg }));
    crate::assistant::observe(app, mn_assistant::ambient::ObsKind::TaskDone { task: format!("{}: {}", msg.agent_label, task.chars().take(60).collect::<String>()), secs: record.summary.duration_ms / 1000, ok: record.status == RunStatus::Ok }, &record.id);
    if let Some(c) = chat {
        match record.status {
            RunStatus::Ok => c.finish(ChatEvent::Done { attribution }),
            RunStatus::Cancelled => c.finish(ChatEvent::Cancelled),
            _ => c.finish(ChatEvent::Error { message: error.unwrap_or_default() }),
        }
    }
}

/// A built-in model as an agent: the chat service runs it; its chat events
/// become agent events.
fn start_builtin(app: &AppHandle, s: Arc<AiService>, root: PathBuf, mut record: AgentRunRecord, note: Option<String>, task: String, chat: Option<Arc<ChatSink>>) -> CmdResult<StartedRun> {
    let model_ref = record.agent.model.clone().ok_or("a built-in agent needs a model")?;
    let thread = record.thread_id.clone().unwrap_or_else(|| format!("agent-{}", record.id));
    record.thread_id = Some(thread.clone());
    let st = app.state::<AppState>();
    let (_, policy) = crate::ai::policy_for(&st)?;
    let rid = record.id.clone();
    let cancel: Cancel = {
        let s = s.clone();
        let t = thread.clone();
        Arc::new(move || {
            s.cancel(&t);
        })
    };
    register(app, &root, &record, cancel, false);
    let app2 = app.clone();
    let rec2 = record.clone();
    tauri::async_runtime::spawn(async move {
        let parser = Mutex::new(ChatEventParser::default());
        let summary = Mutex::new(RunSummary::default());
        let input = crate::ai::service::ChatInput {
            thread_id: thread,
            model_ref,
            messages: vec![crate::ai::service::UiMessage { role: "user".into(), text: task.clone() }],
            context_items: vec![],
            blocked: vec![],
            focus: None,
            open_files: vec![],
        };
        let app3 = app2.clone();
        let r = s
            .chat(input, &policy, &|ev: ChatEvent| {
                let v = serde_json::to_value(&ev).unwrap_or_default();
                for e in parser.lock().unwrap().event(&v) {
                    summary.lock().unwrap().apply(&e);
                    let _ = app3.emit("agents://event", json!({ "run": rid, "event": e }));
                }
            })
            .await;
        let mut sum = summary.into_inner().unwrap();
        if let Err(e) = r {
            sum.error = Some((mn_agents::ErrorKind::Other, e));
            sum.ok = Some(false);
        }
        finish(&app2, &root, rec2, &task, sum, None, None, chat.as_deref());
    });
    Ok(StartedRun { record, note, warnings: vec![] })
}

// --------------------------------------------------------------- commands

#[tauri::command]
pub fn agents_roster() -> Vec<BackendInfo> {
    roster::agents()
}

/// Zero-cost availability checks (`--version`, login status, model list).
#[tauri::command]
pub async fn agents_detect(kind: Option<AgentKind>, app: AppHandle) -> CmdResult<Vec<RosterEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let probe = SystemProbe::default();
        let entries: Vec<RosterEntry> = match kind {
            Some(k) => roster::detect(k, &probe).into_iter().collect(),
            None => roster::detect_all(&probe),
        };
        let ag = app.state::<AgentsState>();
        let data_dir = app.state::<AppState>().data_dir.clone();
        let book = ag.quota(&data_dir);
        let now = now_ms();
        let mut out = Vec::new();
        for mut e in entries {
            if let Some(d) = e.detection.take() {
                // Logged in again: an auth cooldown no longer applies.
                if d.logged_in == Some(true) && book.blocked(e.info.kind.key(), now).is_some_and(|c| c.kind == mn_agents::ErrorKind::Auth) {
                    ag.with_quota(&data_dir, |b| b.clear(e.info.kind.key()));
                }
                let d = api::with_quota(e.info.kind, d, &ag.quota(&data_dir), now);
                ag.detections.lock().unwrap().insert(e.info.kind, d.clone());
                e.detection = Some(d);
            }
            out.push(e);
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn agents_picker(app: AppHandle) -> CmdResult<Vec<PickerEntry>> {
    let st = app.state::<AppState>();
    let models = model_infos(&svc(&app)?.models());
    let det = app.state::<AgentsState>().detections.lock().unwrap().clone();
    let root = st.root().ok();
    let cfg = effective_providers(&st.data_dir, root.as_deref());
    let mut entries = roster::picker(&models, &det);
    let mut extra = Vec::new();
    let infos = roster::agents();
    for e in &mut entries {
        if e.agent.kind == AgentKind::Builtin {
            continue;
        }
        let kind_cfg = cfg.for_kind(e.agent.kind);
        let enabled = kind_cfg.as_ref().is_none_or(|c| c.enabled);
        if !enabled {
            e.usable = false;
            e.problem = Some("Disabled in Settings -> Providers".into());
        } else if let Some(dm) = kind_cfg.as_ref().and_then(|c| c.default_model.as_deref()).map(str::trim).filter(|m| !m.is_empty()) {
            e.label = format!("{} ({dm})", e.label);
        }
        let info = infos.iter().find(|i| i.kind == e.agent.kind);
        let known_models: Vec<String> = match det.get(&e.agent.kind).filter(|d| !d.models.is_empty()) {
            Some(d) => d.models.clone(),
            None => info.map(|i| i.models.clone()).unwrap_or_default(),
        };
        for m in known_models {
            if let Ok(agent) = format!("{}:{m}", e.agent.kind.key()).parse::<AgentRef>() {
                extra.push(PickerEntry {
                    agent,
                    label: format!("{} · {m}", e.agent.kind.label()),
                    group: e.group,
                    cost: e.cost,
                    class: e.class,
                    usable: e.usable,
                    problem: e.problem.clone(),
                    acts: e.acts,
                });
            }
        }
    }
    entries.extend(extra);
    // Every other enabled instance ("Claude Work", custom CLIs) by its id.
    for (agent, name) in cfg.extra_instances() {
        let base = entries.iter().find(|e| e.agent.kind == agent.kind && e.agent.instance.is_none() && e.agent.model.is_none());
        let custom = mn_agents::custom::info(&name, "");
        entries.push(PickerEntry {
            label: name,
            group: roster::PickerGroup::Agents,
            cost: base.map(|b| b.cost).unwrap_or(custom.caps.cost),
            class: base.map(|b| b.class).unwrap_or(custom.class),
            // Detection is per CLI, not per instance: the start checks the binary.
            usable: agent.kind == AgentKind::Custom || base.is_none_or(|b| b.usable || b.problem.as_deref() == Some("Disabled in Settings -> Providers")),
            problem: None,
            acts: true,
            agent,
        });
    }
    Ok(entries)
}

#[tauri::command]
pub fn agents_catalog() -> Vec<RoleSpecView> {
    api::catalog_view()
}

#[tauri::command]
pub fn agents_presets() -> Vec<PresetInfo> {
    presets::PRESETS.to_vec()
}

#[tauri::command]
pub fn agents_preset(id: String) -> CmdResult<RoleAssignments> {
    presets::preset(&id).ok_or_else(|| format!("unknown preset '{id}'"))
}

#[tauri::command]
pub fn agents_roles_get(scope: Scope, state: State<'_, AppState>) -> CmdResult<RolesView> {
    let root = state.root().ok();
    api::roles_get(&state.data_dir, root.as_deref(), scope)
}

#[tauri::command]
pub fn agents_roles_set(scope: Scope, roles: RoleAssignments, state: State<'_, AppState>) -> CmdResult<RolesView> {
    let root = state.root().ok();
    api::roles_set(&state.data_dir, root.as_deref(), scope, &roles)
}

#[tauri::command]
pub fn agents_roles_clear_project(state: State<'_, AppState>) -> CmdResult<RolesView> {
    api::roles_clear_project(&state.data_dir, &state.root()?)
}

#[tauri::command]
pub fn agents_resolve(role: Role, coder: Option<String>, app: AppHandle) -> CmdResult<ResolveResult> {
    let root = app.state::<AppState>().root().ok();
    let models = model_infos(&svc(&app)?.models());
    let coder = coder.and_then(|c| c.parse().ok());
    let cx = resolve_cx(&app, models, root.as_deref(), None, coder);
    Ok(api::resolve_view(role, &assignments(&app, root.as_deref()), &cx))
}

#[tauri::command]
pub fn agents_mentions() -> Vec<MentionName> {
    mentions::vocabulary()
}

#[tauri::command]
pub async fn agents_start(req: StartRequest, app: AppHandle) -> CmdResult<StartedRun> {
    app.state::<AppState>().secure.touch();
    tauri::async_runtime::spawn_blocking(move || start_impl(&app, req, None)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn agents_cancel(id: String, ag: State<'_, AgentsState>) -> CmdResult<()> {
    let c = ag.live.lock().unwrap().get(&id).map(|l| l.cancel.clone()).ok_or("that run is not running")?;
    c();
    Ok(())
}

/// Newest first: live runs, then the project's history.
#[tauri::command]
pub fn agents_runs(state: State<'_, AppState>, ag: State<'_, AgentsState>) -> CmdResult<Vec<AgentRunRecord>> {
    let root = state.root()?;
    let mut runs = history::load(&root);
    for l in ag.live.lock().unwrap().values().filter(|l| l.root == root) {
        runs.retain(|r| r.id != l.record.id);
        runs.insert(0, l.record.clone());
    }
    Ok(runs)
}

/// After a failure: the next agent for the role ("Use Claude Code instead?").
#[tauri::command]
pub fn agents_fallback(run_id: String, app: AppHandle) -> CmdResult<Option<route::Suggestion>> {
    let st = app.state::<AppState>();
    let root = st.root()?;
    let Some(rec) = history::load(&root).into_iter().find(|r| r.id == run_id) else { return Ok(None) };
    let Some((kind, msg)) = rec.summary.error.clone() else { return Ok(None) };
    let models = model_infos(&svc(&app)?.models());
    let mut cx = resolve_cx(&app, models, Some(&root), rec.thread_id.as_deref(), None);
    let a = assignments(&app, Some(&root));
    let s = route::after_failure(rec.role.unwrap_or(Role::Chat), &a, &mut cx, &rec.agent, kind, rec.summary.retry_after_ms, &msg);
    let ag = app.state::<AgentsState>();
    let book = cx.quota.clone();
    ag.with_quota(&st.data_dir, |b| *b = book);
    Ok(s)
}

/// One-time, from the confirm button only: `agy mcp add makers-notebook -- <bridge>`.
#[tauri::command]
pub async fn agents_antigravity_add_bridge(app: AppHandle) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let bridge = crate::claude::bridge(&app.state::<crate::mcp::McpState>()).ok_or("the app's MCP bridge (mn-mcp-server) is not available")?;
        let exe = mn_agents::detect::find_program("agy").ok_or("Antigravity (`agy`) is not installed")?;
        let out = std::process::Command::new(exe)
            .args(mn_agents::antigravity::mcp_add_args(&bridge))
            .env_clear()
            .envs(mn_agents::env::env_for(AgentKind::Antigravity))
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() {
            Ok(text.trim().to_string())
        } else {
            Err(format!("agy mcp add failed: {}", text.trim()))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn providers_config_get(scope: Option<Scope>, state: State<'_, AppState>) -> CmdResult<ProvidersFile> {
    let root = state.root().ok();
    match scope {
        None | Some(Scope::Effective) => Ok(effective_providers(&state.data_dir, root.as_deref())),
        Some(Scope::Global) => Ok(load_providers_at(&state.data_dir.join("providers.json")).map(normalize_providers).unwrap_or_else(default_providers)),
        Some(Scope::Project) => {
            let path = providers_path(&state.data_dir, root.as_deref(), Scope::Project)?;
            Ok(load_providers_at(&path).unwrap_or_else(|| effective_providers(&state.data_dir, None)))
        }
    }
}

#[tauri::command]
pub fn providers_config_set(file: ProvidersFile, scope: Option<Scope>, state: State<'_, AppState>) -> CmdResult<ProvidersFile> {
    let sc = match scope {
        Some(Scope::Project) => Scope::Project,
        _ => Scope::Global,
    };
    let root = state.root().ok();
    let path = providers_path(&state.data_dir, root.as_deref(), sc)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let clean = match sc {
        Scope::Global => normalize_providers(file),
        Scope::Project | Scope::Effective => file,
    };
    let text = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(clean)
}

#[tauri::command]
pub fn providers_config_reset(scope: Option<Scope>, state: State<'_, AppState>) -> CmdResult<ProvidersFile> {
    let root = state.root().ok();
    if matches!(scope, Some(Scope::Project)) {
        let path = providers_path(&state.data_dir, root.as_deref(), Scope::Project)?;
        let _ = std::fs::remove_file(&path);
        return Ok(effective_providers(&state.data_dir, None));
    }
    let path = state.data_dir.join("providers.json");
    let _ = std::fs::remove_file(&path);
    Ok(default_providers())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Vec<ModelInfo> {
        model_infos(&[
            crate::ai::service::ModelView { id: "engine/Qwen3.5-9B-Q4".into(), provider: "engine".into(), tier: "T2".into(), class: "local".into(), usable: true, autocomplete: false },
            crate::ai::service::ModelView { id: "node-rocky/qwen3.5-27b".into(), provider: "node-rocky".into(), tier: "T3".into(), class: "local".into(), usable: true, autocomplete: false },
            crate::ai::service::ModelView { id: "anthropic/claude-sonnet-5-5".into(), provider: "anthropic".into(), tier: "T4".into(), class: "cloud".into(), usable: true, autocomplete: false },
        ])
    }

    fn cx() -> ResolveCx {
        ResolveCx { models: models(), cloud_allowed: true, now_ms: 1, ..Default::default() }
    }

    #[test]
    fn pool_models_map_to_routing_classes() {
        let m = models();
        assert_eq!(m[0].class, AgentClass::Local);
        assert_eq!(m[0].tier, "small");
        assert_eq!(m[1].class, AgentClass::Cluster);
        assert_eq!(m[2].class, AgentClass::Cloud);
        assert!(m[2].metered && !m[0].metered);
    }

    #[test]
    fn mentions_and_picker_refs_route_without_starting_anything() {
        let a = presets::preset("local-first").unwrap();
        // A plain message stays on the thread's model.
        assert_eq!(route_chat("engine/Qwen3.5-9B-Q4", "hello", &a, &cx()).unwrap(), ChatRoute::Pool { model_ref: "engine/Qwen3.5-9B-Q4".into(), prompt: "hello".into() });
        // @claude goes to the agent with the mention stripped.
        match route_chat("engine/Qwen3.5-9B-Q4", "@claude fix the build", &a, &cx()).unwrap() {
            ChatRoute::Agent { agent, task, .. } => {
                assert_eq!(agent.kind, AgentKind::ClaudeCode);
                assert_eq!(task, "fix the build");
            }
            other => panic!("{other:?}"),
        }
        // @local picks the best local model.
        assert!(matches!(route_chat("anthropic/claude-sonnet-5-5", "@local summarise", &a, &cx()).unwrap(), ChatRoute::Pool { model_ref, .. } if model_ref == "engine/Qwen3.5-9B-Q4"));
        // The picker's agent ref goes to the agent; `model:` refs are pool models.
        assert!(matches!(route_chat("codex", "hi", &a, &cx()).unwrap(), ChatRoute::Agent { agent, .. } if agent.kind == AgentKind::Codex));
        assert!(matches!(route_chat("model:engine/Qwen3.5-9B-Q4", "hi", &a, &cx()).unwrap(), ChatRoute::Pool { model_ref, .. } if model_ref == "engine/Qwen3.5-9B-Q4"));
    }

    #[test]
    fn explicit_agents_still_obey_privacy() {
        let a = presets::preset("local-first").unwrap();
        let mut c = cx();
        c.local_only_context = true;
        assert!(route_chat("engine/Qwen3.5-9B-Q4", "@claude look at the secrets", &a, &c).is_err(), "a thread with local-only items never goes to a cloud agent");
        let mut c = cx();
        c.cloud_allowed = false;
        assert!(resolve_explicit(Role::Coder, &"codex".parse().unwrap(), &a, &c).is_err());
    }

    #[test]
    fn agent_events_stream_into_the_chat() {
        assert!(matches!(chat_event_of(AgentKind::Antigravity, &AgentEvent::Text { delta: "hi".into() }), Some(ChatEvent::Text { .. })));
        assert!(matches!(chat_event_of(AgentKind::Codex, &AgentEvent::ToolUse { id: "1".into(), name: "shell".into(), summary: "ls".into() }), Some(ChatEvent::Tool { .. })));
        assert!(chat_event_of(AgentKind::Codex, &AgentEvent::Notice { text: "x".into() }).is_none());
    }

    fn inst(id: &str, kind: &str, enabled: bool) -> ProviderInstanceConfig {
        ProviderInstanceConfig { id: id.into(), kind: kind.into(), display_name: id.to_uppercase(), enabled, ..Default::default() }
    }

    #[test]
    fn every_enabled_instance_is_reachable_by_id() {
        let mut f = default_providers();
        f.instances.push(inst("claude-work", "claude-code", true));
        f.instances.push(inst("old", "codex", false));
        let mut oc = inst("opencode", "custom", true);
        oc.binary_path = Some("/usr/bin/opencode".into());
        oc.launch_args = "run --model {model}".into();
        oc.prompt_mode = "arg".into();
        f.instances.push(oc);
        // The defaults keep working as before.
        assert_eq!(f.for_agent(&"claude-code".parse().unwrap()).unwrap().unwrap().id, "claude-code");
        // A second instance of a kind and a custom CLI, by id.
        assert_eq!(f.for_agent(&"claude-code@claude-work:opus".parse().unwrap()).unwrap().unwrap().id, "claude-work");
        assert_eq!(f.for_agent(&"custom@opencode".parse().unwrap()).unwrap().unwrap().id, "opencode");
        assert!(f.for_agent(&"codex@old".parse().unwrap()).is_err(), "disabled");
        assert!(f.for_agent(&"codex@claude-work".parse().unwrap()).is_err(), "wrong kind");
        assert!(f.for_agent(&"custom@nope".parse().unwrap()).is_err());
        let extra: Vec<String> = f.extra_instances().into_iter().map(|(a, _)| a.to_string()).collect();
        assert_eq!(extra, ["claude-code@claude-work", "custom@opencode"]);
        // The custom CLI runs its command with the prompt where configured.
        let agent: AgentRef = "custom@opencode".parse().unwrap();
        let cfg = f.for_agent(&agent).unwrap();
        let b = backend_for(&agent, cfg.as_ref()).unwrap();
        let mut rr = RunRequest::new("make it so", "/p", RunMode::Edit);
        rr.model = Some("qwen3".into());
        match b.launch(&rr).unwrap() {
            mn_agents::backend::Launch::Process(i) => {
                assert_eq!(i.program, "/usr/bin/opencode");
                assert_eq!(i.args, ["run", "--model", "qwen3", "make it so"]);
            }
            other => panic!("{other:?}"),
        }
        let mut no_bin = inst("x", "custom", true);
        no_bin.binary_path = None;
        assert!(backend_for(&"custom@x".parse().unwrap(), Some(&no_bin)).is_err());
        assert_eq!(backend_for(&"codex".parse().unwrap(), None).unwrap().kind(), AgentKind::Codex);
    }

    #[test]
    fn one_shot_helpers_resolve_role_refs_to_pool_models() {
        let mut a = presets::preset("local-first").unwrap();
        a.roles.insert(Role::Autocomplete, RoleAssignment::of(&["claude-code", "model:@autocomplete"]));
        a.roles.insert(Role::Quick, RoleAssignment::of(&["model:@local-small"]));
        a.roles.insert(Role::Embeddings, RoleAssignment::of(&["model:@embed"]));
        // Ghost text: the agent CLI cannot fill the role, the local model does.
        assert_eq!(role_model_with("role:autocomplete", &a, &cx()).unwrap(), "engine/Qwen3.5-9B-Q4");
        assert_eq!(role_model_with("role:quick", &a, &cx()).unwrap(), "engine/Qwen3.5-9B-Q4");
        // A plain model ref is used as is.
        assert_eq!(role_model_with("anthropic/claude-sonnet-5-5", &a, &cx()).unwrap(), "anthropic/claude-sonnet-5-5");
        // No embedding model set up: a clear error, never a chat model.
        assert!(role_model_with("role:embeddings", &a, &cx()).unwrap_err().contains("Embeddings"));
        assert!(role_model_with("role:nope", &a, &cx()).is_err());
        // A role that resolves to an agent CLI cannot serve a one-shot helper.
        a.roles.insert(Role::Writer, RoleAssignment::of(&["codex"]));
        assert!(role_model_with("role:writer", &a, &cx()).unwrap_err().contains("agent"));
    }

    #[test]
    fn connectivity_is_cached_and_refreshed_in_the_background() {
        let n = NetCheck::default();
        assert_eq!(n.read(1_000), (false, true), "online until a probe says otherwise");
        n.record(1_000, true);
        assert_eq!(n.read(2_000), (true, false));
        assert_eq!(n.read(1_000 + NET_TTL_MS), (true, true), "stale after the TTL");
        n.suspect();
        assert!(n.read(2_000).1, "a network failure asks for a new check");
        // A stale read starts one probe; its answer is recorded.
        let n = Arc::new(NetCheck::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let n2 = n.clone();
        assert!(!n.offline(5, || false, move |off| {
            n2.record(5, off);
            n2.probing.store(false, Ordering::SeqCst);
            tx.send(()).unwrap();
        }));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(n.offline(6, || true, |_| {}), "the probe failed: offline");
    }

    #[test]
    fn chat_routing_estimates_the_turn_for_token_caps() {
        let mut a = presets::preset("local-first").unwrap();
        let mut one = RoleAssignment::of(&["claude-code"]);
        one.budget = Some(mn_agents::roles::RoleBudget { max_tokens_per_run: Some(5_000), ..Default::default() });
        a.roles.insert(Role::Chat, one);
        // A short turn fits; a long one is over the cap before it starts.
        assert!(route_chat("engine/Qwen3.5-9B-Q4", "@claude hi", &a, &cx()).is_ok());
        let long = format!("@claude {}", "x".repeat(40_000));
        let e = route_chat("engine/Qwen3.5-9B-Q4", &long, &a, &cx()).unwrap_err();
        assert!(e.contains("tokens"), "{e}");
    }

    #[test]
    fn briefs_are_guarded_and_firewalled() {
        let d = tempfile::tempdir().unwrap();
        let policy = mn_privacy::Policy::from_ai_config(None).unwrap();
        let input = BriefInput {
            core_instructions: "core".into(),
            role: Role::Coder,
            task: "use key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD to deploy".into(),
            turns: vec![],
            focus: None,
            last_n: 6,
            budget_chars: 24_000,
            older_summary: None,
            plan_step: None,
            order: None,
        };
        let (text, _) = guarded_brief(d.path(), &policy, &input, None).unwrap();
        assert!(!text.contains("abcdefghijklmnopqrstuvwxyz0123456789ABCD"), "secrets are masked before an agent sees them");
        assert!(text.contains("deploy"));
        // The provenance section goes next to the focus, guarded like the rest.
        let who = "src/motor.cpp L13: last changed by Claude Code (claude-opus-5-5) in run r13, uncommitted, signature valid";
        let (text, _) = guarded_brief(d.path(), &policy, &input, Some(who)).unwrap();
        assert!(text.contains("## Who changed these lines\nsrc/motor.cpp L13: last changed by Claude Code"), "{text}");
    }
}
