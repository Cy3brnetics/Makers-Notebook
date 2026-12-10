//! Plugins in the app (ADR 0026 §3–§8): discovery with hot reload, the real
//! `Host` behind plugin code, the iframe bridge, the `mnplugin://` scheme,
//! MCP tools for agents, and the kill switch.
//!
//! The capability checks themselves live in `mn_plugins::runtime::dispatch`,
//! shared by the QuickJS tier and the UI bridge.

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_mcp::tool::{Safety, ToolError, ToolSpec};
use mn_plugins::approval::{ApprovalStore, PluginState};
use mn_plugins::discover::{self, PluginRecord, Scope};
use mn_plugins::manifest::{self, describe_cap, Contributes};
use mn_plugins::runtime::{self, AiRequest, Caps, FsEntry, HttpRequest, HttpResponse, Runtime, UiAction};
use mn_plugins::ui_shim::{self, UiMessage};
use mn_plugins::{scaffold, skills};
use mn_privacy::Policy;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

const LOG_LINES: usize = 300;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct Active {
    hash: String,
    granted: Vec<String>,
    runtime: Arc<Runtime>,
}

#[derive(Default)]
struct Inner {
    root: Option<PathBuf>,
    records: Vec<PluginRecord>,
    states: HashMap<String, PluginState>,
    active: HashMap<String, Active>,
    /// Plugin ids whose MCP tools are registered (`plugin_<id>_*`).
    tool_ids: Vec<String>,
    /// Fingerprint of the last emitted list, to emit `plugins:changed` only on change.
    signature: String,
}

pub struct PluginManager {
    data_dir: PathBuf,
    inner: Mutex<Inner>,
    logs: Mutex<HashMap<String, VecDeque<String>>>,
    killed: AtomicBool,
}

impl PluginManager {
    pub fn new(data_dir: &Path) -> Self {
        Self { data_dir: data_dir.to_path_buf(), inner: Mutex::default(), logs: Mutex::default(), killed: AtomicBool::new(false) }
    }

    pub fn log(&self, id: &str, line: &str) {
        let mut g = self.logs.lock().unwrap();
        let q = g.entry(id.to_string()).or_default();
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() % 86_400).unwrap_or(0);
        q.push_back(format!("{:02}:{:02}:{:02} {line}", stamp / 3600, stamp / 60 % 60, stamp % 60));
        while q.len() > LOG_LINES {
            q.pop_front();
        }
    }

    fn store(&self, root: Option<&Path>, scope: Scope) -> Option<ApprovalStore> {
        ApprovalStore::for_scope(&self.data_dir, root, scope)
    }

    fn runtime(&self, id: &str) -> Option<(Arc<Runtime>, Vec<String>)> {
        let g = self.inner.lock().unwrap();
        g.active.get(id).map(|a| (a.runtime.clone(), a.granted.clone()))
    }

    fn record(&self, id: &str) -> Option<PluginRecord> {
        self.inner.lock().unwrap().records.iter().find(|r| r.id == id).cloned()
    }

    /// Rediscover plugins, update states, (re)start or stop runtimes and MCP tools.
    pub fn refresh(&self, app: &AppHandle) {
        let root = app.state::<AppState>().root().ok();
        let records = discover::discover(root.as_deref(), &self.data_dir);
        let mut g = self.inner.lock().unwrap();
        let killed = self.killed.load(Ordering::SeqCst);
        let mut states = HashMap::new();
        for r in &records {
            let st = if killed {
                PluginState::Quarantined { reason: "all plugins are off until the next start (kill switch)".into() }
            } else {
                match self.store(root.as_deref(), r.scope) {
                    Some(s) => s.state(r),
                    None => PluginState::Quarantined { reason: "open the project to review its plugins".into() },
                }
            };
            states.insert(r.id.clone(), st);
        }
        // Stop runtimes that are no longer active or whose content changed.
        let stale: Vec<String> = g
            .active
            .iter()
            .filter(|(id, a)| {
                let rec = records.iter().find(|r| &r.id == *id);
                let st = states.get(*id);
                rec.is_none_or(|r| r.hash != a.hash) || !st.is_some_and(|s| s.active()) || st.and_then(|s| s.granted()).is_none_or(|gr| gr != a.granted.as_slice())
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut stopped = Vec::new();
        for id in &stale {
            if let Some(active) = g.active.remove(id) {
                active.runtime.cancel();
                stopped.push(active);
            }
        }
        let mut started = Vec::new();
        for r in &records {
            let Some(granted) = states.get(&r.id).and_then(|s| s.granted()) else { continue };
            if g.active.contains_key(&r.id) {
                continue;
            }
            let wasm = r.manifest.as_ref().is_some_and(|m| m.runtime == mn_plugins::manifest::LogicRuntime::Wasmtime);
            let entry = if wasm { "main.wasm" } else { "main.js" };
            let Ok((hash, code)) = mn_plugins::discover::fingerprint(&r.dir, entry) else { continue };
            if hash != r.hash { continue; }
            let host: Arc<dyn runtime::Host> = Arc::new(AppHost { app: app.clone(), id: r.id.clone(), data_dir: self.data_dir.clone() });
            let rt = if wasm {
                let Some(bytes) = code else { continue };
                Runtime::start_wasm(&r.id, bytes, Caps::new(granted), host)
            } else {
                Runtime::start(&r.id, code.and_then(|b| String::from_utf8(b).ok()), Caps::new(granted), host)
            };
            g.active.insert(r.id.clone(), Active { hash: r.hash.clone(), granted: granted.to_vec(), runtime: Arc::new(rt) });
            started.push(r.id.clone());
        }
        let signature = records.iter().map(|r| format!("{}:{}:{:?}", r.id, r.hash, states.get(&r.id))).collect::<Vec<_>>().join("|");
        let changed = signature != g.signature || root != g.root;
        g.root = root;
        g.records = records;
        g.states = states;
        g.signature = signature;
        let previous_tools = std::mem::take(&mut g.tool_ids);
        let tool_plugins: Vec<(String, Contributes, Vec<String>)> = g
            .records
            .iter()
            .filter(|r| g.active.contains_key(&r.id))
            .filter_map(|r| r.manifest.as_ref().map(|m| (r.id.clone(), m.contributes.clone(), g.active[&r.id].granted.clone())))
            .filter(|(_, c, gr)| !c.tools.is_empty() && gr.iter().any(|x| x == "cap:agent.tools"))
            .collect();
        g.tool_ids = tool_plugins.iter().map(|(id, _, _)| id.clone()).collect();
        drop(g);
        drop(stopped);
        for id in &started {
            self.log(id, "started");
        }
        for id in &stale {
            self.log(id, "stopped (changed, revoked or switched off)");
        }
        if changed || !started.is_empty() || !stale.is_empty() {
            register_plugin_tools(app, &previous_tools, &tool_plugins);
            let _ = app.emit("plugins:changed", ());
        }
    }

    /// The app data folder plugins keep their state in.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// A plugin's folder and scope.
    pub fn record_dir(&self, id: &str) -> Option<(PathBuf, Scope)> {
        self.record(id).map(|r| (r.dir, r.scope))
    }

    /// After the user applied a reviewed change: approve the plugin's new files
    /// with the capabilities it already had plus exactly `extra` (what the user
    /// ticked). A plugin that was never approved stays quarantined.
    pub fn reapprove(&self, app: &AppHandle, id: &str, extra: &[String]) -> Result<(), String> {
        self.refresh(app);
        let r = self.record(id).ok_or("no plugin with that id")?;
        let root = app.state::<AppState>().root().ok();
        let store = self.store(root.as_deref(), r.scope).ok_or("open the project first")?;
        let Some(prev) = store.get(id) else { return Ok(()) };
        if !r.errors.is_empty() {
            return Ok(());
        }
        let requested = r.manifest.as_ref().map(|m| m.capabilities.clone()).unwrap_or_default();
        let mut granted: Vec<String> = prev.granted.into_iter().filter(|c| requested.contains(c)).collect();
        for c in extra {
            if requested.contains(c) && !granted.contains(c) {
                granted.push(c.clone());
            }
        }
        store.approve(id, &r.hash, granted, now_ms())?;
        self.log(id, "reviewed change applied and approved by the user");
        self.refresh(app);
        Ok(())
    }

    fn views(&self) -> Vec<PluginView> {
        let g = self.inner.lock().unwrap();
        g.records.iter().map(|r| view(r, g.states.get(&r.id))).collect()
    }
}

// ------------------------------------------------------------------ views

#[derive(Debug, Clone, Serialize)]
pub struct CapView {
    cap: String,
    text: String,
    granted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginView {
    runtime: Option<manifest::LogicRuntime>,
    id: String,
    name: String,
    version: String,
    description: String,
    scope: Scope,
    state: Value,
    capabilities: Vec<CapView>,
    errors: Vec<manifest::ValidationError>,
    contributes: Option<Contributes>,
    dev_mode: bool,
}

fn view(r: &PluginRecord, st: Option<&PluginState>) -> PluginView {
    let granted: Vec<String> = st.and_then(|s| s.granted()).map(|g| g.to_vec()).unwrap_or_default();
    let m = r.manifest.as_ref();
    PluginView {
        runtime: m.map(|m| m.runtime),
        id: r.id.clone(),
        name: m.map(|m| m.name.clone()).unwrap_or_else(|| r.id.clone()),
        version: m.map(|m| m.version.clone()).unwrap_or_default(),
        description: m.map(|m| m.description.clone()).unwrap_or_default(),
        scope: r.scope,
        state: serde_json::to_value(st.cloned().unwrap_or(PluginState::Quarantined { reason: "unknown".into() })).unwrap_or(Value::Null),
        capabilities: m.map(|m| m.capabilities.iter().map(|c| CapView { cap: c.clone(), text: describe_cap(c), granted: granted.contains(c) }).collect()).unwrap_or_default(),
        errors: r.errors.clone(),
        contributes: m.map(|m| m.contributes.clone()),
        dev_mode: matches!(st, Some(PluginState::DevMode { .. })),
    }
}

// ------------------------------------------------------------------ host

struct AppHost {
    app: AppHandle,
    id: String,
    data_dir: PathBuf,
}

fn hidden_first(path: &str) -> bool {
    path.split('/').next().is_some_and(|f| f.starts_with('.'))
}

impl AppHost {
    fn root_policy(&self) -> Result<(PathBuf, Policy), String> {
        let st = self.app.state::<AppState>();
        let root = st.root()?;
        let cfg = st.config()?;
        let policy = Policy::from_ai_config(cfg.extra.get("ai")).map_err(|e| e.to_string())?;
        Ok((root, policy))
    }

    fn storage_file(&self) -> PathBuf {
        self.data_dir.join("plugins").join("data").join(format!("{}.json", self.id))
    }

    fn storage(&self) -> BTreeMap<String, Value> {
        std::fs::read_to_string(self.storage_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
}

/// What api.md promises plugins: one flat part object (`sku`, `name`, `unit_cost`, …)
/// with the stock figures (`on_hand`, `reserved`, `available`, `locations`, `low`) beside it.
fn flat_stock(row: &Value) -> Value {
    let mut out = row.get("part").and_then(|p| p.as_object()).cloned().unwrap_or_default();
    out.remove("id");
    if let Some(o) = row.as_object() {
        for (k, v) in o {
            if k != "part" {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

impl runtime::Host for AppHost {
    fn fs_read(&self, path: &str) -> Result<String, String> {
        if hidden_first(path) {
            return Err(format!("{path} is hidden from plugins"));
        }
        let (root, policy) = self.root_policy()?;
        policy.read_allowed(&root, path).map(|(_, text)| text).map_err(|e| e.to_string())
    }

    fn fs_list(&self, dir: &str) -> Result<Vec<FsEntry>, String> {
        if hidden_first(dir) {
            return Err(format!("{dir} is hidden from plugins"));
        }
        let (root, policy) = self.root_policy()?;
        let base = if dir.is_empty() { root.clone() } else { root.join(dir) };
        let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
        let canon = base.canonicalize().map_err(|e| format!("{dir}: {e}"))?;
        if !canon.starts_with(&canon_root) {
            return Err(format!("{dir} is outside the project"));
        }
        let mut out = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir(&canon).map_err(|e| format!("{dir}: {e}"))?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let rel = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
            if ft.is_dir() {
                out.push(FsEntry { name, path: rel, dir: true, size: 0 });
            } else if policy.permits(&rel) {
                out.push(FsEntry { name, path: rel, dir: false, size: e.metadata().map(|m| m.len()).unwrap_or(0) });
            }
            if out.len() >= 2000 {
                break;
            }
        }
        Ok(out)
    }

    fn fs_write(&self, path: &str, text: &str) -> Result<(), String> {
        let (root, policy) = self.root_policy()?;
        let norm = policy.check_rel(path).map_err(|e| e.to_string())?;
        let first = norm.split('/').next().unwrap_or("");
        if first.starts_with('.') || matches!(first, "node_modules" | "target") {
            return Err(format!("plugins may not write to {first}"));
        }
        let full = root.join(&norm);
        if let Some(p) = full.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            let canon = p.canonicalize().map_err(|e| e.to_string())?;
            if !canon.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
                return Err(format!("{norm} is outside the project"));
            }
        }
        std::fs::write(&full, text).map_err(|e| format!("{norm}: {e}"))?;
        let _ = self.app.emit("plugins:ui", json!({ "plugin": self.id, "action": "file_written", "path": norm }));
        Ok(())
    }

    fn http_fetch(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .max_redirects(0)
            .user_agent("makers-notebook-plugin")
            .build()
            .into();
        let method = req.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
        let mut b = ureq::http::Request::builder().method(method.as_str()).uri(&req.url);
        for (k, v) in &req.headers {
            b = b.header(k, v);
        }
        let request = b.body(req.body.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
        let mut resp = agent.run(request).map_err(|e| format!("{}: {e}", req.url))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.to_string(), v.to_string()))).collect();
        let text = resp.body_mut().with_config().limit(4 << 20).read_to_string().map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, headers, text })
    }

    fn ai_complete(&self, req: AiRequest) -> Result<String, String> {
        let st = self.app.state::<AppState>();
        let ai = self.app.state::<super::ai::AiManager>();
        let handle = tauri::async_runtime::handle().inner().clone();
        let provider = ai.template_provider(&st, handle).ok_or("no AI provider is configured for this project")?;
        let prompt = match &req.system {
            Some(s) if !s.trim().is_empty() => format!("{s}\n\n{}", req.prompt),
            _ => req.prompt.clone(),
        };
        provider.complete(&mn_template::AiRequest { prompt, model: None, max_tokens: req.max_tokens.or(Some(1024)) }).map(|r| r.text)
    }

    fn inventory_search(&self, query: &str) -> Result<Value, String> {
        let rows = super::inventory::inventory_search(query.to_string(), false, self.app.state(), self.app.state())?;
        let rows = serde_json::to_value(rows).map_err(|e| e.to_string())?;
        Ok(Value::Array(rows.as_array().map(|a| a.iter().map(flat_stock).collect()).unwrap_or_default()))
    }

    fn inventory_part(&self, sku: &str) -> Result<Value, String> {
        match super::inventory::inventory_part_get(sku.to_string(), self.app.state(), self.app.state()) {
            Ok(p) => {
                let v = serde_json::to_value(p).map_err(|e| e.to_string())?;
                Ok(v.get("stock").map(flat_stock).unwrap_or(Value::Null))
            }
            Err(_) => Ok(Value::Null),
        }
    }

    fn serial_tail(&self, n: usize) -> Vec<String> {
        super::ai::ai_serial_tail(n).lines().map(str::to_string).collect()
    }

    fn ui(&self, action: UiAction) {
        let mut v = serde_json::to_value(&action).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.insert("plugin".into(), Value::String(self.id.clone()));
        }
        let _ = self.app.emit("plugins:ui", v);
    }

    fn storage_get(&self, key: &str) -> Option<Value> {
        self.storage().get(key).cloned()
    }

    fn storage_set(&self, key: &str, value: Value) -> Result<(), String> {
        let mut m = self.storage();
        if value.is_null() {
            m.remove(key);
        } else {
            m.insert(key.to_string(), value);
        }
        let p = self.storage_file();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    fn project_root_name(&self) -> String {
        self.app.state::<AppState>().root().ok().and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
    }

    fn project_config(&self) -> Value {
        let mut v = self.app.state::<AppState>().config().ok().and_then(|c| serde_json::to_value(c).ok()).unwrap_or(Value::Null);
        fn scrub(v: &mut Value) {
            match v {
                Value::Object(m) => {
                    m.retain(|k, _| {
                        let k = k.to_ascii_lowercase();
                        !["key", "token", "secret", "password", "credential"].iter().any(|w| k.contains(w))
                    });
                    m.values_mut().for_each(scrub);
                }
                Value::Array(a) => a.iter_mut().for_each(scrub),
                _ => {}
            }
        }
        scrub(&mut v);
        v
    }

    fn log(&self, line: &str) {
        self.app.state::<PluginManager>().log(&self.id, line);
    }
}

// ------------------------------------------------------------------ setup

/// Start the manager's background work: the 2 s rescan (hot reload) and event forwarding.
pub fn start(app: &AppHandle) {
    register_dev_tools(app);
    super::plugin_evolve::start(app);
    let a = app.clone();
    std::thread::Builder::new()
        .name("plugins-watch".into())
        .spawn(move || loop {
            a.state::<PluginManager>().refresh(&a);
            std::thread::sleep(Duration::from_secs(2));
        })
        .ok();
    let a = app.clone();
    let mut rx = app.state::<AppState>().bus.subscribe();
    std::thread::Builder::new()
        .name("plugins-events".into())
        .spawn(move || {
            let mut window = Instant::now();
            let mut serial_count = 0u32;
            while let Ok(ev) = rx.blocking_recv() {
                let (topic, payload) = match ev.topic {
                    Topic::FileSave => ("on_file_save", ev.payload.clone()),
                    Topic::CompileSuccess => ("on_build_done", json!({ "ok": true, "detail": ev.payload })),
                    Topic::CompileError => ("on_build_done", json!({ "ok": false, "detail": ev.payload })),
                    Topic::SerialData => {
                        if window.elapsed() >= Duration::from_secs(1) {
                            window = Instant::now();
                            serial_count = 0;
                        }
                        serial_count += 1;
                        if serial_count > 20 {
                            continue;
                        }
                        let line = ev.payload.pointer("/parsed_json/line").cloned().unwrap_or(Value::Null);
                        ("on_serial_line", json!({ "line": line }))
                    }
                    _ => continue,
                };
                let pm = a.state::<PluginManager>();
                let runtimes: Vec<Arc<Runtime>> = pm.inner.lock().unwrap().active.values().map(|x| x.runtime.clone()).collect();
                for rt in runtimes {
                    rt.event(topic, &payload);
                }
            }
        })
        .ok();
}

fn tool_err(e: String) -> ToolError {
    ToolError::Failed(e)
}

/// `plugin_<id>_<name>` tools for active plugins with `cap:agent.tools`.
fn register_plugin_tools(app: &AppHandle, previous: &[String], plugins: &[(String, Contributes, Vec<String>)]) {
    let gw = app.state::<super::mcp::McpState>().gateway.clone();
    for id in previous {
        gw.unregister_prefix(&format!("plugin_{}_", id.replace('-', "_")));
    }
    for (id, contributes, granted) in plugins {
        let writes = granted.iter().any(|c| c == "cap:fs.project_only:write" || c == "cap:inventory.write");
        for t in &contributes.tools {
            let (app2, id2, func) = (app.clone(), id.clone(), t.func.clone());
            let name = format!("plugin_{}_{}", id.replace('-', "_"), t.name);
            gw.register(ToolSpec::new(
                name,
                format!("[plugin {id}] {}", t.description),
                t.input_schema.clone(),
                if writes { Safety::StateChanging } else { Safety::ReadOnly },
                move |args| {
                    let pm = app2.state::<PluginManager>();
                    let (rt, _) = pm.runtime(&id2).ok_or_else(|| ToolError::Refused(format!("plugin {id2} is not active")))?;
                    let r = rt.call(&func, &args, mn_plugins::TOOL_TIMEOUT);
                    super::plugin_evolve::note_call(&app2, &id2, &func, r.as_ref().err().map(String::as_str));
                    r.map_err(tool_err)
                },
            ));
        }
    }
}

fn s(a: &Value, k: &str) -> String {
    a.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

/// The plugin development tools every agent gets (ADR 0026 §7). None of them can approve.
fn register_dev_tools(app: &AppHandle) {
    let gw = app.state::<super::mcp::McpState>().gateway.clone();
    let id_schema = json!({ "type": "object", "required": ["id"], "properties": { "id": { "type": "string" } } });

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_list",
        "List Maker's Notebook plugins with their state (quarantined, approved, dev mode, invalid) and capabilities.",
        json!({ "type": "object", "properties": {} }),
        Safety::ReadOnly,
        move |_| {
            let pm = a.state::<PluginManager>();
            pm.refresh(&a);
            Ok(json!({ "plugins": pm.views(), "review": "The user approves plugins in the Plugins column (Ctrl+K ')." }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_scaffold",
        "Create a working plugin skeleton. kind: column | command | statusbar | tool. where: project (default, .maker/plugins/<id>) or user. Returns the files written. The plugin starts quarantined until the user approves it.",
        json!({ "type": "object", "required": ["id", "name", "kind"], "properties": {
            "id": { "type": "string", "pattern": "^[a-z0-9-]{3,40}$" }, "name": { "type": "string" },
            "kind": { "type": "string", "enum": scaffold::KINDS }, "where": { "type": "string", "enum": ["project", "user"] } } }),
        Safety::StateChanging,
        move |args| {
            let pm = a.state::<PluginManager>();
            let id = s(&args, "id");
            let dest = if s(&args, "where") == "user" {
                discover::user_dir(&pm.data_dir).join(&id)
            } else {
                discover::project_dir(&a.state::<AppState>().root().map_err(tool_err)?).join(&id)
            };
            let files = scaffold::scaffold(&dest, &id, &s(&args, "name"), &s(&args, "kind")).map_err(tool_err)?;
            pm.refresh(&a);
            Ok(json!({ "dir": dest.display().to_string(), "files": files, "next": "Edit the files, call plugin_validate, then ask the user to review and approve it in Plugins (Ctrl+K ')." }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_validate",
        "Check a plugin's manifest and files. Returns every problem with its JSON path.",
        id_schema.clone(),
        Safety::ReadOnly,
        move |args| {
            let pm = a.state::<PluginManager>();
            pm.refresh(&a);
            let r = pm.record(&s(&args, "id")).ok_or_else(|| ToolError::Failed("no plugin with that id".into()))?;
            Ok(json!({ "id": r.id, "valid": r.errors.is_empty(), "errors": r.errors }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_reload",
        "Reload a plugin now. Takes effect for approved plugins and plugins in dev mode; otherwise explains what the user must review.",
        id_schema.clone(),
        Safety::ReadOnly,
        move |args| {
            let pm = a.state::<PluginManager>();
            let id = s(&args, "id");
            pm.inner.lock().unwrap().active.remove(&id);
            pm.refresh(&a);
            let st = pm.inner.lock().unwrap().states.get(&id).cloned();
            Ok(json!({ "id": id, "state": st }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_logs",
        "A plugin's log: start/stop, mn.log output, exceptions with stack traces from main.js and the UI.",
        json!({ "type": "object", "required": ["id"], "properties": { "id": { "type": "string" }, "lines": { "type": "integer", "minimum": 1, "maximum": 300 } } }),
        Safety::ReadOnly,
        move |args| {
            let n = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(80) as usize;
            let g = a.state::<PluginManager>().logs.lock().unwrap().get(&s(&args, "id")).cloned().unwrap_or_default();
            Ok(json!({ "lines": g.iter().skip(g.len().saturating_sub(n)).collect::<Vec<_>>() }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_call",
        "Call a function in an approved or dev-mode plugin with a JSON argument, for testing.",
        json!({ "type": "object", "required": ["id", "fn"], "properties": { "id": { "type": "string" }, "fn": { "type": "string" }, "args": {} } }),
        Safety::StateChanging,
        move |args| {
            let pm = a.state::<PluginManager>();
            let id = s(&args, "id");
            let (rt, _) = pm.runtime(&id).ok_or_else(|| ToolError::Refused(format!("plugin {id} is not approved or in dev mode")))?;
            rt.call(&s(&args, "fn"), args.get("args").unwrap_or(&Value::Null), mn_plugins::CALL_TIMEOUT).map(|v| json!({ "result": v })).map_err(tool_err)
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "read_skill",
        "Read an agent skill's full instructions, for example maker-plugin (how to extend Maker's Notebook with a plugin).",
        json!({ "type": "object", "required": ["name"], "properties": { "name": { "type": "string" } } }),
        Safety::ReadOnly,
        move |args| {
            let root = a.state::<AppState>().root().ok();
            let name = s(&args, "name");
            skills::read(&name, root.as_deref())
                .map(|text| json!({ "name": name, "text": text }))
                .ok_or_else(|| ToolError::Failed(format!("no skill named {name}; available: {}", skills::list(root.as_deref()).iter().map(|k| k.name.clone()).collect::<Vec<_>>().join(", "))))
        },
    ));
}

// ------------------------------------------------------------------ mnplugin://

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

const PLUGIN_CSP: &str = "default-src 'none'; script-src mnplugin: http://mnplugin.localhost 'unsafe-inline'; style-src mnplugin: http://mnplugin.localhost 'unsafe-inline'; img-src mnplugin: http://mnplugin.localhost data:; font-src mnplugin: http://mnplugin.localhost; connect-src 'none'";

fn respond(status: u16, ctype: &str, body: Vec<u8>) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", ctype)
        .header("Content-Security-Policy", PLUGIN_CSP)
        .header("Cross-Origin-Resource-Policy", "cross-origin")
        .header("Cross-Origin-Embedder-Policy", "require-corp")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap_or_default()
}

/// Serve `/<plugin id>/<path>` from active plugins only, and `/_mn/ui.js`.
pub fn serve(app: &AppHandle, uri_path: &str) -> tauri::http::Response<Vec<u8>> {
    let path = percent_decode(uri_path.trim_start_matches('/'));
    if path == "_mn/ui.js" {
        return respond(200, "text/javascript; charset=utf-8", ui_shim::UI_JS.as_bytes().to_vec());
    }
    let Some((id, rel)) = path.split_once('/') else { return respond(404, "text/plain", b"not found".to_vec()) };
    if !manifest::safe_rel(rel) {
        return respond(400, "text/plain", b"bad path".to_vec());
    }
    let pm = app.state::<PluginManager>();
    if pm.runtime(id).is_none() {
        return respond(403, "text/plain", b"this plugin is not approved".to_vec());
    }
    let Some(rec) = pm.record(id) else { return respond(404, "text/plain", b"not found".to_vec()) };
    let full = rec.dir.join(rel);
    let (Ok(canon), Ok(base)) = (full.canonicalize(), rec.dir.canonicalize()) else { return respond(404, "text/plain", b"not found".to_vec()) };
    if !canon.starts_with(&base) || !canon.is_file() {
        return respond(404, "text/plain", b"not found".to_vec());
    }
    match std::fs::read(&canon) {
        Ok(bytes) => respond(200, content_type(rel), bytes),
        Err(_) => respond(404, "text/plain", b"not found".to_vec()),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ------------------------------------------------------------------ commands

#[derive(Serialize)]
pub struct PluginDetail {
    #[serde(flatten)]
    view: PluginView,
    dir: String,
    hash: String,
    files: Vec<discover::ReviewFile>,
}

#[tauri::command]
pub fn plugins_list(app: AppHandle, pm: State<'_, PluginManager>) -> Vec<PluginView> {
    pm.refresh(&app);
    pm.views()
}

#[tauri::command]
pub fn plugin_get(id: String, app: AppHandle, pm: State<'_, PluginManager>) -> CmdResult<PluginDetail> {
    pm.refresh(&app);
    let r = pm.record(&id).ok_or("no plugin with that id")?;
    let st = pm.inner.lock().unwrap().states.get(&id).cloned();
    let files = if r.hash.is_empty() { Vec::new() } else { discover::inspect(&r)? };
    Ok(PluginDetail { view: view(&r, st.as_ref()), dir: r.dir.display().to_string(), hash: r.hash.clone(), files })
}

#[tauri::command]
pub fn plugin_approve(id: String, hash: String, granted: Vec<String>, app: AppHandle, pm: State<'_, PluginManager>) -> CmdResult<Vec<PluginView>> {
    pm.refresh(&app);
    let r = pm.record(&id).ok_or("no plugin with that id")?;
    if r.hash != hash {
        return Err("The plugin changed. Reopen its details before approving.".into());
    }
    if !r.errors.is_empty() {
        return Err("fix the plugin's problems before approving it".into());
    }
    let requested = r.manifest.as_ref().map(|m| m.capabilities.clone()).unwrap_or_default();
    let granted: Vec<String> = granted.into_iter().filter(|c| requested.contains(c)).collect();
    let root = app.state::<AppState>().root().ok();
    pm.store(root.as_deref(), r.scope).ok_or("open the project first")?.approve(&id, &r.hash, granted, now_ms())?;
    pm.log(&id, "approved by the user");
    pm.refresh(&app);
    Ok(pm.views())
}

#[tauri::command]
pub fn plugin_dev_mode(id: String, on: bool, app: AppHandle, pm: State<'_, PluginManager>) -> CmdResult<Vec<PluginView>> {
    let r = pm.record(&id).ok_or("no plugin with that id")?;
    let root = app.state::<AppState>().root().ok();
    pm.store(root.as_deref(), r.scope).ok_or("open the project first")?.set_dev_mode(&id, on)?;
    pm.log(&id, if on { "dev mode on" } else { "dev mode off" });
    pm.refresh(&app);
    Ok(pm.views())
}

#[tauri::command]
pub fn plugin_reject(id: String, app: AppHandle, pm: State<'_, PluginManager>) -> CmdResult<Vec<PluginView>> {
    let r = pm.record(&id).ok_or("no plugin with that id")?;
    let root = app.state::<AppState>().root().ok();
    let allowed_parent = match r.scope {
        Scope::Project => root.as_deref().map(discover::project_dir),
        Scope::User => Some(discover::user_dir(&pm.data_dir)),
    }
    .ok_or("open the project first")?;
    if r.dir.parent() != Some(allowed_parent.as_path()) {
        return Err("refusing to delete a folder outside the plugin directories".into());
    }
    std::fs::remove_dir_all(&r.dir).map_err(|e| e.to_string())?;
    if let Some(s) = pm.store(root.as_deref(), r.scope) {
        let _ = s.revoke(&id);
    }
    pm.refresh(&app);
    Ok(pm.views())
}

#[tauri::command]
pub fn plugin_call(id: String, func: String, args: Option<Value>, app: AppHandle, pm: State<'_, PluginManager>) -> CmdResult<Value> {
    let (rt, _) = pm.runtime(&id).ok_or("this plugin is not approved")?;
    let r = rt.call(&func, &args.unwrap_or(Value::Null), mn_plugins::CALL_TIMEOUT);
    super::plugin_evolve::note_call(&app, &id, &func, r.as_ref().err().map(String::as_str));
    r
}

#[tauri::command]
pub fn plugin_logs(id: String, pm: State<'_, PluginManager>) -> Vec<String> {
    pm.logs.lock().unwrap().get(&id).map(|q| q.iter().cloned().collect()).unwrap_or_default()
}

/// The iframe bridge: every message from a plugin UI comes through here.
#[tauri::command]
pub async fn plugin_ui_request(id: String, message: Value, app: AppHandle) -> CmdResult<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let pm = app.state::<PluginManager>();
        match ui_shim::parse_message(&message)? {
            UiMessage::Hello => Ok(Value::Null),
            UiMessage::Log { line } => {
                pm.log(&id, &format!("ui: {}", line.chars().take(2000).collect::<String>()));
                Ok(Value::Null)
            }
            UiMessage::Req { method, args, .. } => {
                let (rt, granted) = pm.runtime(&id).ok_or("this plugin is not approved")?;
                if method == "call" {
                    let func = args.get(0).and_then(|v| v.as_str()).ok_or("mn.call needs a function name")?;
                    return rt.call(func, args.get(1).unwrap_or(&Value::Null), mn_plugins::CALL_TIMEOUT);
                }
                let host = AppHost { app: app.clone(), id: id.clone(), data_dir: pm.data_dir.clone() };
                runtime::dispatch(&Caps::new(&granted), &host, &method, &args)
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn plugins_kill_switch(app: AppHandle, pm: State<'_, PluginManager>) -> Vec<PluginView> {
    pm.killed.store(true, Ordering::SeqCst);
    let active = std::mem::take(&mut pm.inner.lock().unwrap().active);
    for plugin in active.values() { plugin.runtime.cancel(); }
    drop(active);
    pm.refresh(&app);
    pm.views()
}

#[tauri::command]
pub fn plugin_skill_install(targets: Vec<skills::Target>, state: State<'_, AppState>) -> CmdResult<skills::InstallReport> {
    let root = state.root()?;
    skills::install(&root, &targets)
}
