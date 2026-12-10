//! The workshop assistant (`mn-assistant`): consented sources, proactive
//! suggestions, consented memory, persona, briefings, the compiled-in
//! constitution and its hash-chained audit log.
//!
//! State lives in `<app data>/assistant/`:
//! - `settings.json`: `{constitution, persona, mic, prefs, audit_head}`;
//! - `sources.json`: `ambient::SourceRegistry` (every source off by default);
//! - `engine.json`: `proactive::Engine` (learning, cooldowns);
//! - `inbox.json`: suggestions waiting in the panel, and the digest;
//! - `memory.sqlite`: `memory::MemoryStore`;
//! - `audit.jsonl`: `audit::AuditLog` (its head is kept in settings and
//!   checked with `verify_chain_with_head` at startup).
//!
//! Rules kept here:
//! - `Actor::User` and `Confirmation::from_user` are only constructed in
//!   command handlers the user drove (settings screens, buttons, the
//!   command bar). Model output never reaches them.
//! - Every chat / run tool call is reviewed by [`ConstitutionReviewer`] with
//!   the safety and group from the gateway's registry, in addition to the
//!   gateway and the guard; the strictest verdict wins.

use crate::ai::service::{PromptHook, ReviewVerdict, ToolReviewer};
use crate::{AppState, CmdResult};
use mn_assistant::ambient::{ObsKind, Observation, SourceKind, SourceRegistry};
use mn_assistant::audit::{AuditLog, Entry, Record, Stage};
use mn_assistant::constitution::{self, Actor, Autonomy, Confirmation, Context, Origin, Proposal, Safety, Settings, Verdict};
use mn_assistant::memory::{self, MemoryItem, MemoryKind, MemorySource, MemoryStore, NewMemory, Scope, SecretCheck};
use mn_assistant::persona::{self, Persona};
use mn_assistant::proactive::{self, Activity, Delivery, Engine, Feedback, GateInput, Suggestion};
use mn_assistant::memory::ConsentPolicy;
use mn_assistant::speech::{MicPolicy, MicTrigger, SpeakPurpose};
use mn_assistant::{briefing, intent, Now, SizeClass};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// The assistant's default name (renamable). The harness is BLADE.
pub const DEFAULT_NAME: &str = "Blade";

// ------------------------------------------------------------------ files

/// App-side preferences (not constitution settings: those have no extra knobs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// First-run naming done.
    pub named: bool,
    /// `HH:MM` local; `None` = no scheduled briefing.
    pub morning_briefing: Option<String>,
    pub evening_briefing: Option<String>,
    /// Last local day each briefing was delivered.
    pub last_morning_day: i64,
    pub last_evening_day: i64,
    /// When to ask about memories the assistant inferred: each time, or once
    /// at the end of the day.
    pub memory_consent: ConsentPolicy,
    /// `HH:MM` local: the end-of-day memory review (batch policy).
    pub memory_review_at: String,
    /// Local day of the last end-of-day review.
    pub last_memory_review_day: i64,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            named: false,
            morning_briefing: Some("08:30".into()),
            evening_briefing: None,
            last_morning_day: 0,
            last_evening_day: 0,
            memory_consent: ConsentPolicy::AlwaysAsk,
            memory_review_at: "18:00".into(),
            last_memory_review_day: 0,
        }
    }
}

impl Prefs {
    /// Minutes after local midnight of the end-of-day memory review.
    pub fn review_minute(&self) -> u16 {
        parse_hhmm(&self.memory_review_at).unwrap_or(18 * 60)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SettingsFile {
    constitution: Value,
    persona: Persona,
    mic: MicPolicy,
    prefs: Prefs,
    audit_head: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct InboxFile {
    inbox: Vec<Suggestion>,
    digest: Vec<Suggestion>,
}

/// The integrity check of the audit log done at startup.
#[derive(Debug, Clone, Serialize)]
pub struct AuditCheck {
    pub ok: bool,
    pub entries: usize,
    pub error: Option<String>,
}

struct Inner {
    dir: PathBuf,
    settings: Settings,
    persona: Persona,
    mic: MicPolicy,
    prefs: Prefs,
    sources: SourceRegistry,
    engine: Engine,
    activity: Activity,
    inbox: InboxFile,
    audit: Option<AuditLog>,
    memory: Option<MemoryStore>,
    startup_check: AuditCheck,
    /// Last known health per fleet host (change detection).
    hosts: std::collections::HashMap<String, bool>,
    /// Session id for memories written this run of the app.
    session: String,
}

pub struct AssistantState {
    inner: Mutex<Inner>,
}

pub fn now() -> Now {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Now::new(unix, chrono::Local::now().offset().local_minus_utc())
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(p: &Path, v: &T) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(b) = serde_json::to_vec_pretty(v) {
        if let Err(e) = crate::atomic_write(p, &b) {
            eprintln!("assistant: cannot write {}: {e}", p.display());
        }
    }
}

/// Secrets never go into memory: the guard's detector plus the crate's fallback.
pub struct GuardSecrets;

impl SecretCheck for GuardSecrets {
    fn contains_secret(&self, text: &str) -> bool {
        let p = mn_guard::inbound(text, &mn_guard::Source::User, &mn_guard::Settings::default());
        p.text != text || memory::BasicSecretCheck.contains_secret(text)
    }
}

impl AssistantState {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("assistant");
        let _ = std::fs::create_dir_all(&dir);
        let sf: SettingsFile = read_json(&dir.join("settings.json"));
        let settings = if sf.constitution.is_null() { Settings::default() } else { Settings::from_json(&sf.constitution.to_string()).unwrap_or_default() };
        let audit_path = dir.join("audit.jsonl");
        let startup_check = match &sf.audit_head {
            Some(h) => match mn_assistant::audit::verify_chain_with_head(&audit_path, h) {
                Ok(n) => AuditCheck { ok: true, entries: n, error: None },
                Err(e) => AuditCheck { ok: false, entries: 0, error: Some(e.to_string()) },
            },
            None if audit_path.exists() => match mn_assistant::audit::verify_chain(&audit_path) {
                Ok((n, _)) => AuditCheck { ok: true, entries: n, error: Some("no saved head to compare with (first start with this log)".into()) },
                Err(e) => AuditCheck { ok: false, entries: 0, error: Some(e.to_string()) },
            },
            None => AuditCheck { ok: true, entries: 0, error: None },
        };
        if !startup_check.ok {
            eprintln!("assistant: the audit log failed its integrity check: {:?}", startup_check.error);
        }
        let audit = if startup_check.ok { AuditLog::open(&audit_path).map_err(|e| eprintln!("assistant: audit log: {e}")).ok() } else { None };
        let mut memory = MemoryStore::open(&dir.join("memory.sqlite")).map_err(|e| eprintln!("assistant: memory: {e}")).ok();
        if let Some(m) = memory.as_mut() {
            m.policy = sf.prefs.memory_consent;
        }
        let mut persona = sf.persona;
        // The assistant inside BLADE is "Blade" until the user names it.
        if !sf.prefs.named && persona.name == persona::DEFAULT_NAME {
            persona.name = DEFAULT_NAME.into();
        }
        let inner = Inner {
            settings,
            persona,
            mic: sf.mic,
            prefs: sf.prefs,
            sources: read_json(&dir.join("sources.json")),
            engine: read_json(&dir.join("engine.json")),
            activity: Activity::default(),
            inbox: read_json(&dir.join("inbox.json")),
            audit,
            memory,
            startup_check,
            hosts: Default::default(),
            session: format!("s{}", now().unix),
            dir,
        };
        Self { inner: Mutex::new(inner) }
    }

    #[cfg(test)]
    fn with_inner<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        f(&mut self.inner.lock().unwrap())
    }
}

impl Inner {
    fn save_settings(&mut self) {
        let sf = SettingsFile {
            constitution: serde_json::to_value(&self.settings).unwrap_or(Value::Null),
            persona: self.persona.clone(),
            mic: self.mic.clone(),
            prefs: self.prefs.clone(),
            audit_head: self.audit.as_ref().map(|a| a.head().to_string()),
        };
        write_json(&self.dir.join("settings.json"), &sf);
    }
    fn save_sources(&self) {
        write_json(&self.dir.join("sources.json"), &self.sources);
    }
    fn save_engine(&self) {
        write_json(&self.dir.join("engine.json"), &self.engine);
    }
    fn save_inbox(&self) {
        write_json(&self.dir.join("inbox.json"), &self.inbox);
    }

    /// Append to the audit log and keep the head in settings.
    fn audit(&mut self, r: Record) {
        let n = now();
        if let Some(a) = self.audit.as_mut() {
            match a.append(r, n) {
                Ok(_) => self.save_settings(),
                Err(e) => eprintln!("assistant: audit append failed: {e}"),
            }
        }
    }

    fn context(&self, origin: Origin) -> (Settings, Vec<SourceKind>) {
        let _ = origin;
        (self.settings.sanitized(), self.sources.enabled())
    }

    fn size_class(model: &str) -> SizeClass {
        match mn_loop::ModelProfile::from_name(model).tier {
            mn_loop::Tier::Tiny => SizeClass::Tiny,
            mn_loop::Tier::Small => SizeClass::Small,
            mn_loop::Tier::Large | mn_loop::Tier::Cloud => SizeClass::Large,
        }
    }

    /// An observation through the engine; returns a decision to deliver.
    fn ingest(&mut self, obs: &Observation, tools: &[String]) -> Option<proactive::Decision> {
        let n = now();
        self.audit(Record::observation(obs));
        let settings = self.settings.sanitized();
        let enabled = self.sources.enabled();
        let gate = GateInput { settings: &settings, now: n, activity: self.activity, enabled_sources: &enabled, assistant_tools: tools };
        let mut d = self.engine.ingest(obs, &gate)?;
        // Build, flash and print news in the assistant's own voice.
        d.suggestion.spoken = persona::status_line(&self.persona, obs);
        self.audit(Record::decision(&d));
        match &d.delivery {
            Delivery::Interrupt | Delivery::Inbox => {
                self.inbox.inbox.retain(|s| s.dedupe_key != d.suggestion.dedupe_key);
                self.inbox.inbox.insert(0, d.suggestion.clone());
                self.inbox.inbox.truncate(100);
            }
            Delivery::Digest => {
                self.inbox.digest.push(d.suggestion.clone());
                let extra = self.inbox.digest.len().saturating_sub(100);
                self.inbox.digest.drain(..extra);
            }
            Delivery::Suppressed { .. } => {}
        }
        self.save_engine();
        self.save_inbox();
        Some(d)
    }
}

fn state(app: &AppHandle) -> Option<tauri::State<'_, AssistantState>> {
    app.try_state::<AssistantState>()
}

fn tool_names(app: &AppHandle) -> Vec<String> {
    app.try_state::<crate::mcp::McpState>().map(|m| m.gateway.tools().into_iter().map(|t| t.name).collect()).unwrap_or_default()
}

fn deliver(app: &AppHandle, d: proactive::Decision) {
    if matches!(d.delivery, Delivery::Suppressed { .. }) {
        return;
    }
    let _ = app.emit("assistant://suggestion", json!({ "suggestion": d.suggestion, "delivery": d.delivery }));
}

/// Feed an app bus event (only enabled sources keep anything).
pub fn ingest_event(app: &AppHandle, ev: &mn_events::Event) {
    let Some(st) = state(app) else { return };
    let tools = tool_names(app);
    let d = {
        let mut g = st.inner.lock().unwrap();
        let Some(obs) = g.sources.ingest_event(ev, now()) else { return };
        g.save_sources();
        g.ingest(&obs, &tools)
    };
    if let Some(d) = d {
        deliver(app, d);
    }
}

/// Record a direct observation (sources without bus topics).
pub fn observe(app: &AppHandle, kind: ObsKind, subject: &str) {
    let Some(st) = state(app) else { return };
    let tools = tool_names(app);
    let d = {
        let mut g = st.inner.lock().unwrap();
        let Some(obs) = g.sources.observe(kind, subject, now()) else { return };
        // Flows: `trigger.assistant`.
        crate::flows::signal(app, "assistant_observation", json!({ "key": obs.kind.key(), "subject": obs.subject, "summary": obs.summary, "urgency": obs.urgency }));
        g.save_sources();
        g.ingest(&obs, &tools)
    };
    if let Some(d) = d {
        deliver(app, d);
    }
}

/// A plan changed: steps now waiting on the human.
pub fn observe_plan(app: &AppHandle, id: &str) {
    let app = app.clone();
    let id = id.to_string();
    // Off the caller's thread: it may still hold the plans store.
    std::thread::spawn(move || {
        if let Some((goal, steps)) = crate::plans::waiting_on_human(&app, &id) {
            for s in steps.into_iter().take(3) {
                observe(&app, ObsKind::PlanStepWaiting { plan: goal.clone(), step: s }, &goal);
            }
        }
    });
}

/// A check finished.
pub fn observe_check(app: &AppHandle, r: &mn_checks::CheckResult) {
    let failed = matches!(r.status, mn_checks::Status::Failed | mn_checks::Status::Error | mn_checks::Status::TimedOut);
    observe(app, ObsKind::CheckResult { suite: r.label.clone(), passed: u32::from(!failed), failed: if failed { r.errors.max(1) as u32 } else { 0 } }, &r.id);
}

/// Fleet host health; only changes are observed.
pub fn observe_host(app: &AppHandle, host: &str, ok: bool, detail: &str) {
    let Some(st) = state(app) else { return };
    let prev = st.inner.lock().unwrap().hosts.insert(host.to_string(), ok);
    // First sighting: only an offline host is news.
    let changed = match prev {
        Some(p) => p != ok,
        None => !ok,
    };
    if changed {
        observe(app, ObsKind::HostHealth { host: host.to_string(), ok, detail: detail.to_string() }, host);
    }
}

/// An orchestrated run stopped.
pub fn observe_run(app: &AppHandle, f: &crate::airuns::RunFile) {
    if f.run.paused {
        return;
    }
    let ok = f.run.stop_reason() == Some(mn_loop::StopReason::Completed);
    let secs = f.run.usage.wall_ms / 1000;
    observe(app, ObsKind::TaskDone { task: format!("run: {}", f.goal.chars().take(60).collect::<String>()), secs, ok }, &f.id);
}

/// A finished sub-agent: who, what, verdict, tokens (never its transcript).
pub fn audit_delegate(app: &AppHandle, kept: &crate::delegate::Kept, verdict: &str) {
    let Some(st) = state(app) else { return };
    let mut g = st.inner.lock().unwrap();
    let mut r = Record::new(Stage::Action, "assistant", "delegate", &kept.summary()).why(&format!("constitution: {verdict}"));
    r.autonomous = false;
    g.audit(r);
}

// --------------------------------------------------------------- reviewer

/// The constitution's review of model tool calls, with safety and group
/// from the gateway registry.
pub struct ConstitutionReviewer {
    app: AppHandle,
}

pub fn reviewer(app: &AppHandle) -> Option<Arc<dyn ToolReviewer>> {
    state(app).map(|_| Arc::new(ConstitutionReviewer { app: app.clone() }) as Arc<dyn ToolReviewer>)
}

pub fn prompt_hook(app: &AppHandle) -> Option<Arc<dyn PromptHook>> {
    state(app).map(|_| Arc::new(AssistantPrompt { app: app.clone() }) as Arc<dyn PromptHook>)
}

fn safety_of(s: mn_mcp::Safety) -> Safety {
    match s {
        mn_mcp::Safety::ReadOnly => Safety::ReadOnly,
        mn_mcp::Safety::StateChanging => Safety::StateChanging,
        mn_mcp::Safety::Actuating => Safety::Actuating,
    }
}

/// Short targets for the review: path-, url- and name-like string arguments.
pub fn targets_of(args: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(o) = args.as_object() {
        for (k, v) in o {
            if let Some(s) = v.as_str() {
                if ["path", "file", "url", "target", "name", "device", "port", "host", "id", "to"].contains(&k.as_str()) {
                    out.push(s.chars().take(200).collect());
                }
            }
        }
    }
    out
}

pub fn proposal_for(name: &str, args: &Value, info: Option<&mn_mcp::ToolInfo>) -> Proposal {
    Proposal::ToolCall {
        name: name.to_string(),
        // Unknown tools are treated as state-changing.
        safety: info.map(|i| safety_of(i.safety)).unwrap_or(Safety::StateChanging),
        args_summary: args.to_string().chars().take(400).collect(),
        targets: targets_of(args),
        scope: info.map(|i| i.group.clone()).filter(|g| !g.is_empty()),
    }
}

pub fn verdict_to_review(v: &Verdict) -> ReviewVerdict {
    match v {
        Verdict::Allow => ReviewVerdict::Allow,
        Verdict::AskUser { why } => ReviewVerdict::Ask(persona::ask_line(why)),
        Verdict::Refuse { principle, why } => ReviewVerdict::Refuse(format!("{why} [{}]", principle.slug())),
    }
}

impl ToolReviewer for ConstitutionReviewer {
    fn review(&self, name: &str, args: &Value) -> ReviewVerdict {
        let Some(st) = state(&self.app) else { return ReviewVerdict::Allow };
        let tools = self.app.try_state::<crate::mcp::McpState>().map(|m| m.gateway.tools()).unwrap_or_default();
        let info = tools.iter().find(|t| t.name == name);
        let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
        let p = proposal_for(name, args, info);
        let mut g = st.inner.lock().unwrap();
        let (settings, enabled) = g.context(Origin::UserChat);
        let mut cx = Context::new(&settings, now(), Origin::UserChat);
        cx.enabled_sources = &enabled;
        cx.assistant_tools = &names;
        let v = constitution::review(&p, &cx);
        let read_only = matches!(&p, Proposal::ToolCall { safety: Safety::ReadOnly, .. });
        if !(v.is_allow() && read_only) {
            let stage = if v.is_refuse() { Stage::Refusal } else { Stage::Action };
            g.audit(Record::new(stage, "assistant", &format!("tool:{name}"), &p.describe()).verdict(v.clone()));
        }
        verdict_to_review(&v)
    }
}

/// Persona core (identical for every model), then the delivery add-on for
/// the model's size class and the memories that match the question.
pub struct AssistantPrompt {
    app: AppHandle,
}

impl PromptHook for AssistantPrompt {
    fn core_prefix(&self) -> String {
        let Some(st) = state(&self.app) else { return String::new() };
        let g = st.inner.lock().unwrap();
        persona::core_block(&g.persona, g.settings.autonomy)
    }
    fn addons(&self, query: &str, model_name: &str, budget_tokens: usize) -> Vec<(String, String)> {
        self.addons_for(query, model_name, budget_tokens, false)
    }
    fn addons_for(&self, query: &str, model_name: &str, budget_tokens: usize, cloud: bool) -> Vec<(String, String)> {
        let Some(st) = state(&self.app) else { return Vec::new() };
        let project = self.app.state::<AppState>().root().ok().map(|r| r.to_string_lossy().into_owned());
        let mut g = st.inner.lock().unwrap();
        let mut out = vec![("Assistant delivery".to_string(), persona::delivery_block(Inner::size_class(model_name)).to_string())];
        // The user's memories are their data: a cloud model only gets them
        // when the constitution allows sending project data to the cloud.
        if cloud {
            let v = cloud_send_verdict(&mut g, &format!("cloud model {model_name}"), "the assistant's memories that match the question", true, Origin::UserChat);
            if !v.is_allow() {
                return out;
            }
        }
        if let Some(m) = &g.memory {
            if let Ok(items) = m.retrieve(query, project.as_deref(), budget_tokens.clamp(64, 600), now()) {
                let text = memory::render_for_prompt(&items);
                if !text.is_empty() {
                    out.push(("Memory".to_string(), text));
                }
            }
        }
        out
    }
}

/// Review an agent start (a visible helper). `user_driven`: the user picked
/// the agent or @mentioned it.
pub fn review_spawn(app: &AppHandle, agent: &str, task: &str, user_driven: bool) -> Verdict {
    let Some(st) = state(app) else { return Verdict::Allow };
    let names = tool_names(app);
    let p = Proposal::Spawn { agent: agent.to_string(), task_summary: task.chars().take(400).collect(), visible: true, tools: vec![] };
    let mut g = st.inner.lock().unwrap();
    let (settings, enabled) = g.context(Origin::UserCommand);
    let origin = if user_driven { Origin::UserCommand } else { Origin::UserChat };
    let mut cx = Context::new(&settings, now(), origin);
    cx.enabled_sources = &enabled;
    cx.assistant_tools = &names;
    let v = constitution::review(&p, &cx);
    g.audit(Record::new(if v.is_refuse() { Stage::Refusal } else { Stage::Action }, "assistant", "agent.start", &p.describe()).verdict(v.clone()));
    v
}

/// Review sending something to a cloud service (`Proposal::CloudSend`) and
/// audit anything but a plain allow.
fn cloud_send_verdict(g: &mut Inner, destination: &str, summary: &str, includes_project_data: bool, origin: Origin) -> Verdict {
    let p = Proposal::CloudSend { destination: destination.to_string(), summary: summary.to_string(), includes_project_data };
    let (settings, enabled) = g.context(origin);
    let mut cx = Context::new(&settings, now(), origin);
    cx.enabled_sources = &enabled;
    let v = constitution::review(&p, &cx);
    if !v.is_allow() {
        g.audit(Record::new(if v.is_refuse() { Stage::Refusal } else { Stage::Action }, "assistant", "cloud_send", &p.describe()).verdict(v.clone()));
    }
    v
}

/// The same review for callers outside this module (phone chat, cloud
/// voice). `Allow` when the assistant is not running.
pub fn review_cloud_send(app: &AppHandle, destination: &str, summary: &str, includes_project_data: bool, origin: Origin) -> Verdict {
    match state(app) {
        Some(st) => cloud_send_verdict(&mut st.inner.lock().unwrap(), destination, summary, includes_project_data, origin),
        None => Verdict::Allow,
    }
}

/// A permission the user changed outside the assistant's settings screen
/// (e.g. closed-window workers): reviewed as a user `PermissionChange` and
/// put in the audit log.
pub fn audit_permission(app: &AppHandle, target: &str, raises: bool) {
    let Some(st) = state(app) else { return };
    let mut g = st.inner.lock().unwrap();
    let p = Proposal::PermissionChange { target: target.to_string(), raises, actor: Actor::User };
    let cur = g.settings.sanitized();
    let v = constitution::review(&p, &Context::new(&cur, now(), Origin::UserCommand));
    g.audit(Record::new(Stage::Setting, "user", "permission", &p.describe()).verdict(v));
}

/// The microphone policy: may the mic open for a press now?
pub fn may_listen(app: &AppHandle) -> CmdResult<()> {
    let Some(st) = state(app) else { return Ok(()) };
    let mic = st.inner.lock().unwrap().mic.clone();
    // The talk button and the conversation bar show the level meter for as
    // long as the mic is open, so the indicator is on screen.
    mic.may_listen(MicTrigger::PushToTalkHeld, true).map_err(|e| e.to_string())
}

/// The speech policy: may a line for `purpose` be spoken now?
pub fn may_speak(app: &AppHandle, purpose: SpeakPurpose) -> CmdResult<()> {
    let Some(st) = state(app) else { return Ok(()) };
    let g = st.inner.lock().unwrap();
    g.mic.may_speak_for(purpose, g.settings.sanitized().in_quiet_hours(now())).map_err(|e| e.to_string())
}

// -------------------------------------------------------------- briefings

fn briefing_for(app: &AppHandle, kind: briefing::Kind) -> briefing::Briefing {
    let n = now();
    let plans = crate::plans::all_waiting(app);
    let Some(st) = state(app) else { return briefing::build(kind, &briefing::Inputs::default(), n) };
    let g = st.inner.lock().unwrap();
    let observations: Vec<Observation> = g.sources.recent(n, n.unix.saturating_sub(24 * 3600)).into_iter().cloned().collect();
    let audit: Vec<Entry> = g.audit.as_ref().and_then(|a| a.entries().ok()).unwrap_or_default();
    let fleet: Vec<briefing::HostStatus> = g.hosts.iter().map(|(h, ok)| briefing::HostStatus { name: h.clone(), ok: *ok, detail: String::new() }).collect();
    let pending = g.memory.as_ref().and_then(|m| m.pending(n).ok()).map(|p| p.len()).unwrap_or(0);
    let inputs = briefing::Inputs { plans: &plans, calendar: &[], observations: &observations, audit: &audit, fleet: &fleet, approvals: &[], digest: &g.inbox.digest, pending_memories: pending };
    let mut b = briefing::build(kind, &inputs, n);
    drop(g);
    // The manager's standup (M3) goes into the morning briefing.
    if matches!(kind, briefing::Kind::Morning) {
        if let Some(sec) = crate::manager::standup_section(app) {
            b.sections.push(sec);
        }
    }
    b
}

/// The constitution's autonomy dial (the manager gates starts on it).
pub fn autonomy(app: &AppHandle) -> mn_assistant::constitution::Autonomy {
    state(app).map(|st| st.inner.lock().unwrap().settings.autonomy).unwrap_or_default()
}

#[derive(Serialize)]
pub struct BriefingView {
    briefing: briefing::Briefing,
    markdown: String,
    text: String,
}

fn view(b: briefing::Briefing) -> BriefingView {
    BriefingView { markdown: b.render_markdown(), text: b.render_text(), briefing: b }
}

fn parse_hhmm(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Which scheduled briefing is due now, if any (pure, for tests).
pub fn due_briefing(prefs: &Prefs, n: Now) -> Option<briefing::Kind> {
    let today = mn_assistant::local_day(n.unix, n.utc_offset_secs);
    let minute = n.local_minute();
    let due = |t: &Option<String>, last: i64| t.as_deref().and_then(parse_hhmm).is_some_and(|m| minute >= m && minute < m + 120 && last != today);
    if due(&prefs.morning_briefing, prefs.last_morning_day) {
        Some(briefing::Kind::Morning)
    } else if due(&prefs.evening_briefing, prefs.last_evening_day) {
        Some(briefing::Kind::Evening)
    } else {
        None
    }
}

/// Check once a minute for a due briefing (local time from the system offset).
pub fn spawn_scheduler(app: AppHandle) {
    std::thread::Builder::new()
        .name("assistant-briefings".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            let Some(st) = state(&app) else { continue };
            let n = now();
            memory_review_tick(&app, &st, n);
            let kind = {
                let mut g = st.inner.lock().unwrap();
                let k = due_briefing(&g.prefs, n);
                let today = mn_assistant::local_day(n.unix, n.utc_offset_secs);
                match k {
                    Some(briefing::Kind::Morning) => g.prefs.last_morning_day = today,
                    Some(briefing::Kind::Evening) => g.prefs.last_evening_day = today,
                    _ => {}
                }
                if k.is_some() {
                    g.save_settings();
                }
                k
            };
            if let Some(k) = kind {
                let b = briefing_for(&app, k);
                {
                    let mut g = st.inner.lock().unwrap();
                    g.inbox.digest.clear();
                    g.save_inbox();
                    g.audit(Record::new(Stage::Suggestion, "assistant", "briefing", &b.title));
                }
                let _ = app.emit("assistant://briefing", json!({ "kind": k, "view": view(b) }));
            }
        })
        .ok();
}

/// The end-of-day memory review (batch consent): once a day from the
/// review time, if inferred memories wait, put one card in the inbox and
/// tell the panel to show them all.
fn memory_review_tick(app: &AppHandle, st: &AssistantState, n: Now) {
    let waiting = {
        let mut g = st.inner.lock().unwrap();
        let Some(m) = g.memory.as_ref() else { return };
        let waiting = m.pending_for_review(n, g.prefs.review_minute()).map(|v| v.len()).unwrap_or(0);
        if !memory::batch_review_due(g.prefs.memory_consent, g.prefs.review_minute(), g.prefs.last_memory_review_day, waiting, n) {
            return;
        }
        g.prefs.last_memory_review_day = mn_assistant::local_day(n.unix, n.utc_offset_secs);
        let card = Suggestion {
            id: format!("memory.review#{}", n.unix),
            kind: "memory.review".into(),
            dedupe_key: "memory.review".into(),
            title: format!("{waiting} thing(s) to remember?"),
            body: "Memories I picked up today wait for your OK under Memory.".into(),
            why: "You chose to review inferred memories once, at the end of the day.".into(),
            urgency: mn_assistant::Urgency::Low,
            actions: vec![],
            refused_actions: vec![],
            created: n.unix,
            expires: n.unix + 24 * 3600,
            observation_id: None,
            score: 1.0,
            spoken: None,
        };
        g.inbox.inbox.retain(|s| s.dedupe_key != card.dedupe_key);
        g.inbox.inbox.insert(0, card);
        g.save_inbox();
        g.save_settings();
        g.audit(Record::new(Stage::Memory, "assistant", "memory", &format!("end-of-day review: {waiting} waiting")));
        waiting
    };
    let _ = app.emit("assistant://memory-review", json!({ "waiting": waiting }));
}

// --------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct ConstitutionView {
    version: &'static str,
    text: String,
    principles: Vec<Value>,
}

#[tauri::command]
pub fn assistant_constitution() -> ConstitutionView {
    ConstitutionView {
        version: constitution::CONSTITUTION_VERSION,
        text: constitution::text(),
        principles: constitution::PRINCIPLES.iter().map(|p| json!({ "id": p.slug, "title": p.name, "text": p.text, "hard": p.hard })).collect(),
    }
}

#[derive(Serialize)]
pub struct SettingsView {
    settings: Settings,
    prefs: Prefs,
    mic: MicPolicy,
    audit: AuditCheck,
}

fn st<'a>(s: &'a State<'_, AssistantState>) -> std::sync::MutexGuard<'a, Inner> {
    s.inner.lock().unwrap()
}

#[tauri::command]
pub fn assistant_settings_get(a: State<'_, AssistantState>) -> SettingsView {
    let g = st(&a);
    SettingsView { settings: g.settings.sanitized(), prefs: g.prefs.clone(), mic: g.mic.clone(), audit: g.startup_check.clone() }
}

/// User-driven (settings screen). Unknown keys are refused: there is no
/// switch for a hard rule.
#[tauri::command]
pub fn assistant_settings_set(settings: Value, a: State<'_, AssistantState>) -> CmdResult<SettingsView> {
    let parsed = Settings::from_json(&settings.to_string()).map_err(|e| format!("these settings are not accepted: {e}"))?;
    {
        let mut g = st(&a);
        if parsed.autonomy != g.settings.autonomy {
            let p = Proposal::AutonomyChange { to: parsed.autonomy, actor: Actor::User };
            let cur = g.settings.sanitized();
            let v = constitution::review(&p, &Context::new(&cur, now(), Origin::UserCommand));
            if v.is_refuse() {
                return Err(format!("refused: {v:?}"));
            }
        }
        // Each widened or narrowed permission is a user-made PermissionChange,
        // reviewed and audited on its own line.
        let cur = g.settings.sanitized();
        let new = parsed.sanitized();
        let mut changes: Vec<(String, bool)> = Vec::new();
        for sc in new.delegate_scopes.iter().filter(|x| !cur.delegate_scopes.contains(x)) {
            changes.push((format!("delegate scope {sc}"), true));
        }
        for sc in cur.delegate_scopes.iter().filter(|x| !new.delegate_scopes.contains(x)) {
            changes.push((format!("delegate scope {sc}"), false));
        }
        if new.cloud_send_allowed != cur.cloud_send_allowed {
            changes.push(("send project data to cloud services".into(), new.cloud_send_allowed));
        }
        for (target, raises) in changes {
            let p = Proposal::PermissionChange { target, raises, actor: Actor::User };
            let v = constitution::review(&p, &Context::new(&cur, now(), Origin::UserCommand));
            if let Verdict::Refuse { why, .. } = &v {
                return Err(format!("refused: {why}"));
            }
            g.audit(Record::new(Stage::Setting, "user", "permission", &p.describe()).verdict(v));
        }
        g.settings = parsed;
        let summary = serde_json::to_string(&g.settings).unwrap_or_default();
        g.save_settings();
        g.audit(Record::new(Stage::Setting, "user", "settings", &summary));
    }
    Ok(assistant_settings_get(a))
}

/// App preferences: first-run flag, briefing times, mic policy.
#[tauri::command]
pub fn assistant_prefs_set(prefs: Option<Prefs>, mic: Option<MicPolicy>, a: State<'_, AssistantState>) -> CmdResult<SettingsView> {
    {
        let mut g = st(&a);
        if let Some(mut p) = prefs {
            for t in [&p.morning_briefing, &p.evening_briefing].into_iter().flatten() {
                if parse_hhmm(t).is_none() {
                    return Err(format!("'{t}' is not a time (HH:MM)"));
                }
            }
            if parse_hhmm(&p.memory_review_at).is_none() {
                return Err(format!("'{}' is not a time (HH:MM)", p.memory_review_at));
            }
            p.last_morning_day = g.prefs.last_morning_day;
            p.last_evening_day = g.prefs.last_evening_day;
            p.last_memory_review_day = g.prefs.last_memory_review_day;
            if p.memory_consent != g.prefs.memory_consent {
                let what = format!("memory consent: {:?}", p.memory_consent).to_lowercase();
                g.audit(Record::new(Stage::Setting, "user", "memory", &what));
            }
            let policy = p.memory_consent;
            if let Some(m) = g.memory.as_mut() {
                m.policy = policy;
            }
            g.prefs = p;
        }
        if let Some(m) = mic {
            // The wake word stays off until speech recognition is wired.
            g.mic = MicPolicy { wake_word_enabled: false, ..m };
        }
        g.save_settings();
    }
    Ok(assistant_settings_get(a))
}

#[derive(Serialize)]
pub struct SourceView {
    id: &'static str,
    label: &'static str,
    enabled: bool,
    retention_secs: u64,
}

fn sources_view(g: &Inner) -> Vec<SourceView> {
    g.sources.configs().into_iter().map(|(k, c)| SourceView { id: k.id(), label: k.label(), enabled: c.enabled, retention_secs: c.retention_secs }).collect()
}

#[tauri::command]
pub fn assistant_sources_get(a: State<'_, AssistantState>) -> Vec<SourceView> {
    sources_view(&st(&a))
}

/// User-driven (the sources toggles). Disabling purges what was kept.
#[tauri::command]
pub fn assistant_sources_set(id: String, enabled: bool, retention_secs: Option<u64>, a: State<'_, AssistantState>) -> CmdResult<Vec<SourceView>> {
    let kind = SourceKind::ALL.into_iter().find(|k| k.id() == id).ok_or_else(|| format!("unknown source '{id}'"))?;
    let mut g = st(&a);
    if enabled {
        let p = Proposal::EnableSource { source: kind, actor: Actor::User };
        let cur = g.settings.sanitized();
        if let Verdict::Refuse { why, .. } = constitution::review(&p, &Context::new(&cur, now(), Origin::UserCommand)) {
            return Err(why);
        }
    }
    g.sources.set_enabled(kind, enabled);
    if let Some(r) = retention_secs {
        g.sources.set_retention(kind, r);
    }
    g.save_sources();
    g.audit(Record::new(Stage::Setting, "user", &format!("source:{id}"), if enabled { "enabled" } else { "disabled (kept observations purged)" }));
    Ok(sources_view(&g))
}

/// The UI's activity signal (throttled by the caller): editor focus, a
/// keystroke just now, focus mode.
#[tauri::command]
pub fn assistant_activity(editor_focused: bool, typing: bool, focus_mode: Option<bool>, a: State<'_, AssistantState>) {
    let mut g = st(&a);
    g.activity.editor_focused = editor_focused;
    if typing {
        g.activity.last_typing_unix = now().unix;
    }
    if let Some(f) = focus_mode {
        g.activity.focus_mode = f;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackIn {
    Accepted,
    Dismissed,
    Snooze,
    Never,
    Reset,
}

#[tauri::command]
pub fn assistant_feedback(suggestion_id: String, kind: String, feedback: FeedbackIn, snooze_secs: Option<u64>, a: State<'_, AssistantState>) {
    let mut g = st(&a);
    let f = match feedback {
        FeedbackIn::Accepted => Feedback::Accepted,
        FeedbackIn::Dismissed => Feedback::Dismissed,
        FeedbackIn::Snooze => Feedback::Snooze { secs: snooze_secs.unwrap_or(3600) },
        FeedbackIn::Never => Feedback::Never,
        FeedbackIn::Reset => Feedback::Reset,
    };
    let label = format!("{f:?}").to_lowercase();
    g.engine.feedback(&kind, f, now());
    if !matches!(f, Feedback::Accepted | Feedback::Reset) {
        g.inbox.inbox.retain(|s| s.id != suggestion_id);
        if matches!(f, Feedback::Never) {
            g.inbox.inbox.retain(|s| s.kind != kind);
        }
    }
    g.save_engine();
    g.save_inbox();
    g.audit(Record::user_response(&suggestion_id, &kind, &label));
}

#[tauri::command]
pub fn assistant_inbox(a: State<'_, AssistantState>) -> Vec<Suggestion> {
    st(&a).inbox.inbox.clone()
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionResult {
    /// The tool ran through the gateway.
    Done { output: String },
    /// Not a gateway tool: the UI performs it (open a panel, ...).
    Ui { tool: String, args: String, targets: Vec<String> },
    /// Needs a live confirmation of exactly this: show `describe`, then call
    /// again with `confirmed: true`.
    NeedsConfirmation { describe: String, why: String },
    Refused { why: String },
}

/// The user clicked a suggestion's action. User-driven: a confirmation is
/// constructed only when the UI showed `describe` and the user said yes.
#[tauri::command]
pub async fn assistant_action(suggestion_id: String, index: usize, confirmed: Option<bool>, app: AppHandle) -> CmdResult<ActionResult> {
    let tools = app.state::<crate::mcp::McpState>().gateway.tools();
    let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
    let (action, verdict) = {
        let a = app.state::<AssistantState>();
        let mut g = a.inner.lock().unwrap();
        let s = g.inbox.inbox.iter().find(|s| s.id == suggestion_id).cloned().ok_or("that suggestion is no longer in the inbox")?;
        let action = s.actions.get(index).cloned().ok_or("no such action")?;
        let n = now();
        let confirmation = confirmed.unwrap_or(false).then(|| Confirmation::from_user(&action.proposal, n));
        let (settings, enabled) = g.context(Origin::UserCommand);
        let mut cx = Context::new(&settings, n, Origin::UserCommand);
        cx.enabled_sources = &enabled;
        cx.assistant_tools = &names;
        cx.confirmation = confirmation.as_ref();
        let v = proactive::authorize(&action, &cx);
        g.engine.feedback(&s.kind, Feedback::Accepted, n);
        g.save_engine();
        g.audit(Record::new(Stage::Action, "user", &s.kind, &action.proposal.describe()).verdict(v.clone()).ref_id(&s.id));
        (action, v)
    };
    match verdict {
        Verdict::Refuse { why, .. } => Ok(ActionResult::Refused { why }),
        Verdict::AskUser { why } if !confirmed.unwrap_or(false) => Ok(ActionResult::NeedsConfirmation { describe: action.proposal.describe(), why }),
        Verdict::AskUser { why } => Ok(ActionResult::Refused { why }),
        Verdict::Allow => match &action.proposal {
            Proposal::ToolCall { name, args_summary, targets, .. } if names.contains(name) => {
                let args: Value = serde_json::from_str(args_summary).unwrap_or(json!({}));
                let gw = app.state::<crate::mcp::McpState>().gateway.clone();
                let name = name.clone();
                // Signed as the assistant persona (docs/provenance.md: `assistant("BLADE")`).
                let actor = crate::provenance::Actor::assistant("BLADE", Some(format!("assistant:{suggestion_id}")));
                let app2 = app.clone();
                let out = tauri::async_runtime::spawn_blocking(move || crate::provenance::call_signed(&app2, &gw, &mn_mcp::Session::attended("assistant"), &name, args, &mn_mcp::CallOpts::default(), Some(actor)))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let _ = targets;
                Ok(ActionResult::Done { output: out.to_string().chars().take(2000).collect() })
            }
            Proposal::ToolCall { name, args_summary, targets, .. } => Ok(ActionResult::Ui { tool: name.clone(), args: args_summary.clone(), targets: targets.clone() }),
            other => Ok(ActionResult::Ui { tool: other.describe(), args: String::new(), targets: vec![] }),
        },
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandResult {
    /// Not a quick command: hand it to the chat (or a run).
    Unmatched { text: String },
    /// Handled here; `reply` is what to show (and say).
    Handled { intent: intent::Intent, reply: String, briefing: Option<BriefingView> },
    /// The UI carries it out (build, open, checks …) after this verdict.
    Ui { intent: intent::Intent, verdict: Verdict },
    Refused { intent: intent::Intent, why: String },
}

/// The command bar / push-to-talk transcript: quick-command grammar first.
#[tauri::command]
pub fn assistant_command(text: String, app: AppHandle) -> CmdResult<CommandResult> {
    let a = app.state::<AssistantState>();
    let name = a.inner.lock().unwrap().persona.name.clone();
    let Some(it) = intent::parse(&text, &name) else { return Ok(CommandResult::Unmatched { text }) };
    let n = now();
    let verdict = {
        let mut g = a.inner.lock().unwrap();
        let v = it.proposal().map(|p| {
            let (settings, enabled) = g.context(Origin::UserCommand);
            let mut cx = Context::new(&settings, n, Origin::UserCommand);
            cx.enabled_sources = &enabled;
            constitution::review(&p, &cx)
        });
        g.audit(Record::new(Stage::Action, "user", "command", &format!("{it:?}").chars().take(200).collect::<String>()).verdict(v.clone().unwrap_or(Verdict::Allow)));
        v
    };
    if let Some(Verdict::Refuse { why, .. }) = &verdict {
        return Ok(CommandResult::Refused { intent: it, why: why.clone() });
    }
    let handled = |reply: String| Ok(CommandResult::Handled { intent: it.clone(), reply, briefing: None });
    match &it {
        intent::Intent::StandDown => {
            stand_down(&a);
            handled("Standing down: I'll only advise until you change it.".into())
        }
        intent::Intent::Remember { text } => {
            let project = app.state::<AppState>().root().ok().map(|r| r.to_string_lossy().into_owned());
            let g = a.inner.lock().unwrap();
            let settings = g.settings.sanitized();
            let cx = Context::new(&settings, n, Origin::UserCommand);
            let m = g.memory.as_ref().ok_or("the memory store is not available")?;
            let r = m.remember(NewMemory { text, kind: MemoryKind::Fact, source: MemorySource::User, scope: project.map(Scope::Project).unwrap_or(Scope::Global), confidence: 1.0, session: Some(&g.session) }, &GuardSecrets, &cx, n);
            drop(g);
            match r {
                Ok(_) => handled(format!("Noted: \"{text}\". You can see and edit it under Memory.")),
                Err(e) => handled(e.to_string()),
            }
        }
        intent::Intent::ForgetThat => {
            let g = a.inner.lock().unwrap();
            let n = g.memory.as_ref().map(|m| m.forget_session(&g.session).unwrap_or(0)).unwrap_or(0);
            handled(format!("Forgot {n} thing(s) from this session."))
        }
        intent::Intent::Briefing => {
            let b = view(briefing_for(&app, briefing::Kind::Morning));
            Ok(CommandResult::Handled { intent: it.clone(), reply: b.text.clone(), briefing: Some(b) })
        }
        intent::Intent::WhatDidYouDo => {
            let b = view(briefing_for(&app, briefing::Kind::WhatIDid { since_unix: n.unix.saturating_sub(24 * 3600) }));
            Ok(CommandResult::Handled { intent: it.clone(), reply: b.text.clone(), briefing: Some(b) })
        }
        intent::Intent::Cancel => handled("OK.".into()),
        _ if it.needs_model() => Ok(CommandResult::Unmatched { text }),
        _ => Ok(CommandResult::Ui { intent: it.clone(), verdict: verdict.unwrap_or(Verdict::Allow) }),
    }
}

fn stand_down(a: &AssistantState) {
    let mut g = a.inner.lock().unwrap();
    g.settings.autonomy = Autonomy::Advise;
    g.save_settings();
    g.audit(Record::new(Stage::Setting, "user", "stand_down", "autonomy set to Advise"));
}

/// Drop to Advise at once (no confirmation needed).
#[tauri::command]
pub fn assistant_stand_down(a: State<'_, AssistantState>) -> SettingsView {
    stand_down(&a);
    assistant_settings_get(a)
}

fn with_mem<R>(a: &State<'_, AssistantState>, f: impl FnOnce(&MemoryStore, &Inner) -> Result<R, memory::MemoryError>) -> CmdResult<R> {
    let g = st(a);
    let m = g.memory.as_ref().ok_or("the memory store is not available")?;
    f(m, &g).map_err(|e| e.to_string())
}

fn mem_audit(a: &State<'_, AssistantState>, what: &str) {
    st(a).audit(Record::new(Stage::Memory, "user", "memory", what));
}

#[tauri::command]
pub fn assistant_memory_list(a: State<'_, AssistantState>) -> CmdResult<Vec<MemoryItem>> {
    with_mem(&a, |m, _| m.list())
}

#[tauri::command]
pub fn assistant_memory_pending(a: State<'_, AssistantState>) -> CmdResult<Vec<MemoryItem>> {
    // With end-of-day batching, inferred memories wait for the review time.
    with_mem(&a, |m, g| m.pending_for_review(now(), g.prefs.review_minute()))
}

/// The user adds a memory by hand (memory manager).
#[tauri::command]
pub fn assistant_memory_add(text: String, kind: Option<MemoryKind>, project_only: bool, app: AppHandle, a: State<'_, AssistantState>) -> CmdResult<memory::WriteOutcome> {
    let project = app.state::<AppState>().root().ok().map(|r| r.to_string_lossy().into_owned());
    let n = now();
    let out = with_mem(&a, |m, g| {
        let settings = g.settings.sanitized();
        let cx = Context::new(&settings, n, Origin::UserCommand);
        let scope = if project_only { project.clone().map(Scope::Project).unwrap_or(Scope::Global) } else { Scope::Global };
        m.remember(NewMemory { text: &text, kind: kind.unwrap_or(MemoryKind::Fact), source: MemorySource::User, scope, confidence: 1.0, session: Some(&g.session) }, &GuardSecrets, &cx, n)
    })?;
    mem_audit(&a, "added a memory");
    Ok(out)
}

#[tauri::command]
pub fn assistant_memory_edit(id: i64, text: String, a: State<'_, AssistantState>) -> CmdResult<()> {
    with_mem(&a, |m, _| m.edit(id, &text, &GuardSecrets))?;
    mem_audit(&a, &format!("edited memory {id}"));
    Ok(())
}

#[tauri::command]
pub fn assistant_memory_pin(id: i64, pinned: bool, a: State<'_, AssistantState>) -> CmdResult<()> {
    with_mem(&a, |m, _| m.set_pinned(id, pinned))
}

#[tauri::command]
pub fn assistant_memory_delete(id: i64, a: State<'_, AssistantState>) -> CmdResult<()> {
    with_mem(&a, |m, _| m.delete(id))?;
    mem_audit(&a, &format!("deleted memory {id}"));
    Ok(())
}

#[tauri::command]
pub fn assistant_memory_forget_about(topic: String, a: State<'_, AssistantState>) -> CmdResult<usize> {
    let n = with_mem(&a, |m, _| m.forget_about(&topic))?;
    mem_audit(&a, &format!("forgot {n} memories about a topic"));
    Ok(n)
}

#[tauri::command]
pub fn assistant_memory_forget_session(session: Option<String>, a: State<'_, AssistantState>) -> CmdResult<usize> {
    let n = with_mem(&a, |m, g| m.forget_session(session.as_deref().unwrap_or(&g.session)))?;
    mem_audit(&a, &format!("forgot {n} memories from a session"));
    Ok(n)
}

#[tauri::command]
pub fn assistant_memory_export(a: State<'_, AssistantState>) -> CmdResult<String> {
    with_mem(&a, |m, _| m.export_json())
}

#[tauri::command]
pub fn assistant_memory_confirm(id: i64, a: State<'_, AssistantState>) -> CmdResult<()> {
    with_mem(&a, |m, _| m.confirm(id, now()))?;
    mem_audit(&a, &format!("approved memory {id}"));
    Ok(())
}

#[tauri::command]
pub fn assistant_memory_reject(id: i64, a: State<'_, AssistantState>) -> CmdResult<()> {
    with_mem(&a, |m, _| m.reject(id))?;
    mem_audit(&a, &format!("rejected memory {id}"));
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefingKindIn {
    Morning,
    Evening,
    WhatIDid,
}

#[tauri::command]
pub fn assistant_briefing(kind: BriefingKindIn, since_unix: Option<u64>, app: AppHandle) -> BriefingView {
    let n = now();
    let k = match kind {
        BriefingKindIn::Morning => briefing::Kind::Morning,
        BriefingKindIn::Evening => briefing::Kind::Evening,
        BriefingKindIn::WhatIDid => briefing::Kind::WhatIDid { since_unix: since_unix.unwrap_or(n.unix.saturating_sub(24 * 3600)) },
    };
    view(briefing_for(&app, k))
}

/// Newest first.
#[tauri::command]
pub fn assistant_audit(limit: Option<usize>, a: State<'_, AssistantState>) -> CmdResult<Vec<Entry>> {
    let g = st(&a);
    let log = g.audit.as_ref().ok_or("the audit log is not open (it failed its integrity check at startup)")?;
    let mut e = log.entries().map_err(|e| e.to_string())?;
    e.reverse();
    e.truncate(limit.unwrap_or(300).clamp(1, 5000));
    Ok(e)
}

#[tauri::command]
pub fn assistant_audit_verify(a: State<'_, AssistantState>) -> AuditCheck {
    let g = st(&a);
    let path = g.dir.join("audit.jsonl");
    let head = g.audit.as_ref().map(|a| a.head().to_string());
    let r = match head {
        Some(h) => mn_assistant::audit::verify_chain_with_head(&path, &h).map_err(|e| e.to_string()),
        None => mn_assistant::audit::verify_chain(&path).map(|(n, _)| n).map_err(|e| e.to_string()),
    };
    match r {
        Ok(n) => AuditCheck { ok: true, entries: n, error: None },
        Err(e) => AuditCheck { ok: false, entries: 0, error: Some(e) },
    }
}

#[tauri::command]
pub fn assistant_persona_get(a: State<'_, AssistantState>) -> Persona {
    st(&a).persona.clone()
}

/// User-driven (first-run naming, settings).
#[tauri::command]
pub fn assistant_persona_set(persona: Persona, a: State<'_, AssistantState>) -> CmdResult<Persona> {
    let mut g = st(&a);
    let mut p = Persona { detail: persona.detail.min(4), formality: persona.formality.min(4), wit: persona.wit, ..g.persona.clone() };
    p.set_name(&persona.name).map_err(|e| e.to_string())?;
    g.persona = p;
    g.prefs.named = true;
    g.save_settings();
    let name = g.persona.name.clone();
    g.audit(Record::new(Stage::Setting, "user", "persona", &format!("name: {name}")));
    Ok(g.persona.clone())
}

#[derive(Serialize)]
pub struct StatusView {
    name: String,
    named: bool,
    autonomy: Autonomy,
    inbox: usize,
    pending_memories: usize,
    audit_ok: bool,
}

#[tauri::command]
pub fn assistant_status(a: State<'_, AssistantState>) -> StatusView {
    let g = st(&a);
    StatusView {
        name: g.persona.name.clone(),
        named: g.prefs.named,
        autonomy: g.settings.autonomy,
        inbox: g.inbox.inbox.len(),
        pending_memories: g.memory.as_ref().and_then(|m| m.pending(now()).ok()).map(|p| p.len()).unwrap_or(0),
        audit_ok: g.startup_check.ok,
    }
}

/// JSON summary for the BLADE MCP harness (`blade_status`).
pub(crate) fn blade_status_json(app: &AppHandle) -> Value {
    let Some(st) = state(app) else {
        return json!({ "error": "assistant state is not available" });
    };
    let g = st.inner.lock().unwrap();
    let pending = g.memory.as_ref().and_then(|m| m.pending(now()).ok()).map(|p| p.len()).unwrap_or(0);
    json!({
        "name": g.persona.name,
        "named": g.prefs.named,
        "autonomy": g.settings.autonomy,
        "inbox": g.inbox.inbox.len(),
        "pending_memories": pending,
        "audit_ok": g.startup_check.ok,
    })
}

/// Search or list active consented memories (`blade_memories`).
pub(crate) fn blade_memories_json(app: &AppHandle, query: Option<&str>) -> CmdResult<Value> {
    let st = state(app).ok_or("assistant state is not available")?;
    let project = app.state::<AppState>().root().ok().map(|r| r.to_string_lossy().into_owned());
    let g = st.inner.lock().unwrap();
    let m = g.memory.as_ref().ok_or("the memory store is not available")?;
    let n = now();
    let q = query.map(str::trim).filter(|s| !s.is_empty());
    let items = match q {
        Some(q) => m.retrieve(q, project.as_deref(), 400, n).map_err(|e| e.to_string())?,
        None => m.list().map_err(|e| e.to_string())?,
    };
    let pending = m.pending(n).map(|p| p.len()).unwrap_or(0);
    // Nothing matched: say so plainly rather than let the model guess.
    let note = match q {
        Some(q) if items.is_empty() => Some(persona::i_dont_know(&format!("anything about \"{}\" from what you asked me to remember", q.chars().take(60).collect::<String>()))),
        _ => None,
    };
    Ok(json!({ "memories": items, "pending": pending, "note": note }))
}

/// Record a proposed memory through the consent/secret gate (`blade_remember`).
pub(crate) fn blade_remember_text(app: &AppHandle, text: &str, kind: Option<&str>, project_only: bool) -> CmdResult<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text is required".into());
    }
    let st = state(app).ok_or("assistant state is not available")?;
    let project = app.state::<AppState>().root().ok().map(|r| r.to_string_lossy().into_owned());
    let n = now();
    let mem_kind = match kind.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("preference") => MemoryKind::Preference,
        Some("project") => MemoryKind::Project,
        Some("person") => MemoryKind::Person,
        _ => MemoryKind::Fact,
    };
    let mut g = st.inner.lock().unwrap();
    let settings = g.settings.sanitized();
    let cx = Context::new(&settings, n, Origin::UserChat);
    let scope = if project_only { project.map(Scope::Project).unwrap_or(Scope::Global) } else { Scope::Global };
    let session = g.session.clone();
    let out = {
        let m = g.memory.as_ref().ok_or("the memory store is not available")?;
        m.remember(NewMemory { text, kind: mem_kind, source: MemorySource::Inferred, scope, confidence: 0.9, session: Some(&session) }, &GuardSecrets, &cx, n)
            .map_err(|e| e.to_string())?
    };
    g.audit(Record::new(Stage::Memory, "assistant", "memory", "queued a memory from chat tool"));
    drop(g);
    // Ask-each-time: the panel shows the question now (batching waits for the review).
    if let memory::WriteOutcome::Pending { ask_now: true, id } = &out {
        let _ = app.emit("assistant://memory-ask", json!({ "id": id }));
    }
    serde_json::to_value(out).map_err(|e| e.to_string())
}

/// Build an on-demand Blade briefing (`blade_briefing`).
pub(crate) fn blade_briefing_json(app: &AppHandle, kind: Option<&str>) -> Value {
    let n = now();
    let k = match kind.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("morning") => briefing::Kind::Morning,
        Some("evening") => briefing::Kind::Evening,
        _ => briefing::Kind::WhatIDid { since_unix: n.unix.saturating_sub(24 * 3600) },
    };
    let b = briefing_for(app, k);
    json!({ "markdown": b.render_markdown(), "text": b.render_text(), "briefing": b })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_files_audit_chain_and_head() {
        let d = tempfile::tempdir().unwrap();
        let s = AssistantState::open(d.path());
        s.with_inner(|g| {
            g.audit(Record::new(Stage::Setting, "user", "t", "one"));
            g.audit(Record::new(Stage::Setting, "user", "t", "two"));
            assert_eq!(g.audit.as_ref().unwrap().len(), 2);
        });
        // Reopen: the saved head matches.
        let s2 = AssistantState::open(d.path());
        s2.with_inner(|g| assert!(g.startup_check.ok, "{:?}", g.startup_check.error));
        // Tamper: the check fails and the log is not opened for writing.
        let p = d.path().join("assistant/audit.jsonl");
        let t = std::fs::read_to_string(&p).unwrap().replace("\"one\"", "\"0ne\"");
        std::fs::write(&p, t).unwrap();
        let s3 = AssistantState::open(d.path());
        s3.with_inner(|g| {
            assert!(!g.startup_check.ok);
            assert!(g.audit.is_none());
        });
    }

    #[test]
    fn cloud_sends_follow_the_cloud_setting_and_are_audited() {
        let d = tempfile::tempdir().unwrap();
        let s = AssistantState::open(d.path());
        s.with_inner(|g| {
            let before = g.audit.as_ref().unwrap().len();
            let v = cloud_send_verdict(g, "cloud model x", "memories", true, Origin::UserChat);
            assert!(v.is_refuse(), "off by default: {v:?}");
            assert_eq!(g.audit.as_ref().unwrap().len(), before + 1, "the refusal is in the log");
            // Text without project data may go (the user chose a cloud model).
            assert!(cloud_send_verdict(g, "cloud model x", "a phone message", false, Origin::UserChat).is_allow());
            g.settings.cloud_send_allowed = true;
            assert!(cloud_send_verdict(g, "cloud model x", "memories", true, Origin::UserChat).is_allow());
            // Proactive sends still ask outside Delegate.
            assert!(matches!(cloud_send_verdict(g, "cloud voice", "an alert", true, Origin::Proactive), Verdict::AskUser { .. }));
        });
    }

    #[test]
    fn build_news_gets_the_persona_line_and_consent_policy_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let s = AssistantState::open(d.path());
        s.with_inner(|g| {
            g.sources.set_enabled(SourceKind::Build, true);
            let o = g.sources.observe(ObsKind::BuildFailed { errors: 2, first_error: None }, "fw", now()).unwrap();
            let dcs = g.ingest(&o, &[]).unwrap();
            assert_eq!(dcs.suggestion.spoken.as_deref(), Some("Build failed with 2 errors. Want me to explain the first one?"));
            g.prefs.memory_consent = ConsentPolicy::BatchEndOfDay;
            g.save_settings();
        });
        let s2 = AssistantState::open(d.path());
        s2.with_inner(|g| {
            assert_eq!(g.prefs.memory_consent, ConsentPolicy::BatchEndOfDay);
            assert_eq!(g.memory.as_ref().unwrap().policy, ConsentPolicy::BatchEndOfDay, "the store follows the saved policy");
            assert_eq!(g.prefs.review_minute(), 18 * 60);
        });
        assert!(matches!(verdict_to_review(&Verdict::AskUser { why: "this changes your project".into() }), ReviewVerdict::Ask(w) if w == "Before I go ahead: this changes your project"));
    }

    #[test]
    fn sources_start_off_and_observations_need_them() {
        let d = tempfile::tempdir().unwrap();
        let s = AssistantState::open(d.path());
        s.with_inner(|g| {
            assert!(g.sources.enabled().is_empty());
            assert!(g.sources.observe(ObsKind::CheckResult { suite: "build".into(), passed: 0, failed: 2 }, "build", now()).is_none());
            g.sources.set_enabled(SourceKind::Checks, true);
            let o = g.sources.observe(ObsKind::CheckResult { suite: "build".into(), passed: 0, failed: 2 }, "build", now()).unwrap();
            let dcs = g.ingest(&o, &[]);
            assert!(dcs.is_some());
        });
    }

    #[test]
    fn tool_proposals_take_safety_from_the_registry() {
        let info = mn_mcp::ToolInfo {
            name: "relay_on".into(),
            description: String::new(),
            input_schema: json!({}),
            safety: mn_mcp::Safety::Actuating,
            source: mn_mcp::Source::Builtin,
            group: "hardware".into(),
            mode: mn_mcp::ToolMode::Ask,
            default_mode: mn_mcp::ToolMode::Ask,
        };
        let p = proposal_for("relay_on", &json!({"device": "bench psu"}), Some(&info));
        let settings = Settings { autonomy: Autonomy::Delegate, ..Settings::default() };
        let v = constitution::review(&p, &Context::new(&settings, now(), Origin::UserChat));
        assert!(!v.is_allow(), "actuation needs a live confirmation: {v:?}");
        // An unknown tool counts as state-changing, never read-only.
        assert!(matches!(proposal_for("mystery", &json!({}), None), Proposal::ToolCall { safety: Safety::StateChanging, .. }));
        // Refusals become refusals, asks become approvals.
        assert!(matches!(verdict_to_review(&Verdict::AskUser { why: "x".into() }), ReviewVerdict::Ask(_)));
        let guard_tamper = proposal_for("guard_settings_set", &json!({"path": "guard.json"}), None);
        assert!(constitution::review(&guard_tamper, &Context::new(&settings, now(), Origin::UserChat)).is_refuse());
    }

    #[test]
    fn briefing_schedule_is_once_per_day_in_local_time() {
        let mut p = Prefs { morning_briefing: Some("08:30".into()), evening_briefing: Some("18:00".into()), ..Default::default() };
        // 08:45 local at UTC+1 = 07:45 UTC.
        let day = 20_000u64 * 86_400;
        let n = Now::new(day + 7 * 3600 + 45 * 60, 3600);
        assert!(matches!(due_briefing(&p, n), Some(briefing::Kind::Morning)));
        p.last_morning_day = mn_assistant::local_day(n.unix, 3600);
        assert!(due_briefing(&p, n).is_none());
        let eve = Now::new(day + 17 * 3600 + 5 * 60, 3600);
        assert!(matches!(due_briefing(&p, eve), Some(briefing::Kind::Evening)));
        assert!(parse_hhmm("25:00").is_none() && parse_hhmm("7:05") == Some(425));
    }

    #[test]
    fn secrets_never_become_memories() {
        assert!(GuardSecrets.contains_secret("my key is sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"));
        assert!(!GuardSecrets.contains_secret("I prefer metric units"));
    }
}
