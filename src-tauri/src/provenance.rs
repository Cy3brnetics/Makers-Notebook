//! BLADE provenance in the app shell (`docs/provenance.md` §6): every agent
//! signs what it does, through the app, at the point where it happens.
//!
//! - **Keys.** [`ProvenanceState`] opens the agent keyring
//!   (`<app data>/provenance/agent-keys.vault.json`) lazily, with a random
//!   secret kept in the OS keychain under [`SECRET_NAME`]. That name is not in
//!   `keychain.rs::allowed()`, so the webview can never read or set it.
//! - **Who acts.** An [`Actor`] is an `AgentSpec` plus a run id. Callers of the
//!   tool gateway put the actor in a thread-local ([`with_actor`]) around the
//!   call, the way `tooldest.rs` passes the destination; the gateway runs
//!   handlers on the calling thread, so tool handlers (file writes, commits)
//!   see who they act for.
//! - **Where.** Chat replies, tool calls ([`call_signed`]), built-in edits with
//!   their before/after bytes, plan operations, editor saves (as the human),
//!   assistant actions, external agent runs (at run end, from the baseline)
//!   and run summaries. Failures are logged and listed in the status, never
//!   fatal to the action; `NoChange` is ignored.
//! - **Never** a "sign this as agent X" command: the webview can only ask for
//!   status, verification and attribution.

use crate::{AppState, CmdResult};
use mn_mcp::{CallOpts, Gateway, Session, ToolError};
use mn_provenance::{AgentSpec, Agents, CommitReport, Entry, IdentityCard, LedgerCheck, LedgerReport, ProvError, Provenance, RangeReport, RunSummary, Signer, Span};
use serde::Serialize;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// OS keychain entry holding the secret that opens the agent keyring.
pub const SECRET_NAME: &str = "agent-keys";
/// Kept out of git on first write: hash chains from two branches cannot merge.
pub const GIT_EXCLUDES: [&str; 2] = [".maker/provenance/ledger.jsonl", ".maker/provenance/*.quarantined.jsonl"];
const MAX_ERRORS: usize = 50;
/// After a failure to open the keyring, wait this long before trying again.
const KEYRING_RETRY_MS: u64 = 60_000;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ------------------------------------------------------------------ secret

/// Where the keyring's secret comes from (the OS keychain in the app; fixed in tests).
pub trait SecretSource: Send + Sync {
    fn get_or_create(&self) -> Result<String, String>;
}

/// A random 32-byte base64 secret in the OS keychain (created on first use).
pub struct KeychainSecret;

impl SecretSource for KeychainSecret {
    fn get_or_create(&self) -> Result<String, String> {
        if let Some(s) = crate::keychain::get(SECRET_NAME).filter(|s| s.len() >= 8) {
            return Ok(s);
        }
        use base64::Engine as _;
        use rand::RngCore as _;
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        let secret = base64::engine::general_purpose::STANDARD.encode(raw);
        crate::keychain::set(SECRET_NAME, &secret)?;
        // Some keyrings accept a write and keep nothing: never create a keyring
        // whose secret is already lost.
        match crate::keychain::get(SECRET_NAME) {
            Some(back) if back == secret => Ok(secret),
            _ => Err("the OS keychain did not keep the agent-keys secret; agent signing is off until a keychain (Secret Service) is available".into()),
        }
    }
}

/// A fixed secret (tests, headless tools).
#[cfg_attr(not(test), allow(dead_code))]
pub struct FixedSecret(pub String);

impl SecretSource for FixedSecret {
    fn get_or_create(&self) -> Result<String, String> {
        Ok(self.0.clone())
    }
}

// ------------------------------------------------------------------ actors

/// Who acts, and in which run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Actor {
    pub spec: AgentSpec,
    /// `chat:<thread>`, a run id (`r…`, an agent run id), `editor`, `flow:<run>`, …
    pub run: Option<String>,
}

impl Actor {
    pub fn new(spec: AgentSpec, run: Option<String>) -> Self {
        Self { spec, run }
    }

    pub fn human(name: &str, run: &str) -> Self {
        Self::new(AgentSpec::human(name), Some(run.to_string()))
    }

    pub fn assistant(persona: &str, run: Option<String>) -> Self {
        Self::new(AgentSpec::assistant(persona), run)
    }

    pub fn flow(flow_id: &str, run: &str) -> Self {
        Self::new(AgentSpec::flow(flow_id), Some(run.to_string()))
    }

    pub fn agent_id(&self) -> String {
        self.spec.agent_id()
    }

}

/// The vendor of a cloud provider, for a stable `cloud/<vendor>/<model>` id
/// (the provider id is the user's name for an account and may change).
pub fn vendor_of(provider_id: &str, kind: &mn_ai::ProviderKind, base_url: &str) -> String {
    if matches!(kind, mn_ai::ProviderKind::Anthropic) {
        return "anthropic".into();
    }
    let host = base_url.split("://").nth(1).unwrap_or(base_url).split(['/', ':']).next().unwrap_or("").to_ascii_lowercase();
    let known = [
        ("openai.com", "openai"),
        ("anthropic.com", "anthropic"),
        ("openrouter.ai", "openrouter"),
        ("googleapis.com", "google"),
        ("groq.com", "groq"),
        ("mistral.ai", "mistral"),
        ("deepseek.com", "deepseek"),
        ("together.xyz", "together"),
        ("x.ai", "xai"),
        ("fireworks.ai", "fireworks"),
        ("cerebras.ai", "cerebras"),
    ];
    for (suffix, name) in known {
        if host == suffix || host.ends_with(&format!(".{suffix}")) {
            return name.into();
        }
    }
    provider_id.to_string()
}

/// The identity of the model that answered: the built-in engine and other
/// local servers are `local/<model>`, cluster nodes and spawned workers
/// `cluster/<node>/<model>`, everything else `cloud/<vendor>/<model>`.
pub fn spec_for_model(provider: &str, model: &str, local: bool, vendor: &str) -> AgentSpec {
    let model = if model.trim().is_empty() { "unknown-model" } else { model };
    if provider == "engine" || provider.starts_with("engine-") {
        return AgentSpec::local_model(model);
    }
    if let Some(node) = provider.strip_prefix("node-") {
        return AgentSpec::cluster_model(node, model);
    }
    if let Some(rest) = provider.strip_prefix("w-") {
        // `w-<node>-<worker>`: node ids may contain dashes, worker ids do not.
        let node = rest.rsplit_once('-').map(|(n, _)| n).unwrap_or(rest);
        return AgentSpec::cluster_model(node, model);
    }
    if local {
        AgentSpec::local_model(model)
    } else {
        AgentSpec::cloud_model(vendor, model)
    }
}

/// The identity for an external coding agent kind.
pub fn spec_for_agent(kind: mn_agents::backend::AgentKind, model: Option<&str>) -> Option<AgentSpec> {
    Some(match kind {
        mn_agents::backend::AgentKind::ClaudeCode => AgentSpec::claude_code(model),
        mn_agents::backend::AgentKind::Antigravity => AgentSpec::antigravity(model),
        mn_agents::backend::AgentKind::Codex => AgentSpec::codex(model),
        _ => return None,
    })
}

thread_local! {
    static ACTOR: RefCell<Option<Actor>> = const { RefCell::new(None) };
    static PROMPTED: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with `actor` as the one tool handlers on this thread act for.
pub fn with_actor<R>(actor: Option<Actor>, f: impl FnOnce() -> R) -> R {
    let prev = ACTOR.with(|a| a.replace(actor));
    let out = f();
    ACTOR.with(|a| *a.borrow_mut() = prev);
    out
}

/// The actor of the tool call running on this thread, if a caller set one.
pub fn current_actor() -> Option<Actor> {
    ACTOR.with(|a| a.borrow().clone())
}

/// The approval prompt was shown for the call on this thread (`mcp.rs`).
pub fn note_prompt() {
    PROMPTED.with(|p| p.set(true));
}

fn reset_prompted() {
    PROMPTED.with(|p| p.set(false));
}

fn take_prompted() -> bool {
    PROMPTED.with(|p| p.replace(false))
}

/// The gate's verdict for a ledger `action` record.
pub fn verdict_of(res: &Result<Value, ToolError>, prompted: bool) -> &'static str {
    match res {
        Ok(_) if prompted => "approved",
        Ok(_) => "allowed",
        Err(ToolError::Refused(_)) => "refused",
        Err(ToolError::NotApproved(_)) => "declined",
        Err(ToolError::UnknownTool(_)) | Err(ToolError::InvalidArgs(_)) => "invalid",
        Err(ToolError::Failed(_)) if prompted => "approved_failed",
        Err(ToolError::Failed(_)) => "failed",
    }
}

/// The bytes the caller gets back (what `result_sha256` hashes).
pub fn result_bytes(res: &Result<Value, ToolError>) -> Vec<u8> {
    match res {
        Ok(Value::String(s)) => s.as_bytes().to_vec(),
        Ok(v) => v.to_string().into_bytes(),
        Err(e) => e.to_string().into_bytes(),
    }
}

// ------------------------------------------------------------------ state

/// One thing to sign.
pub enum Sign<'a> {
    Chat { thread: &'a str, message: &'a str, text: &'a str },
    Action { tool: &'a str, args: &'a Value, result: Option<&'a [u8]>, verdict: &'a str },
    Edit { path: &'a str, before: Option<&'a [u8]>, after: Option<&'a [u8]> },
    Plan { plan: &'a str, op: &'a Value },
    Run { run: &'a str, summary: &'a RunSummary },
}

#[derive(Debug, Clone, Serialize)]
pub struct SignError {
    pub at_ms: u64,
    pub agent: String,
    pub what: String,
    pub error: String,
}

struct Keyring {
    agents: Agents,
    signers: HashMap<String, Signer>,
}

pub struct ProvenanceState {
    data_dir: PathBuf,
    secret: Arc<dyn SecretSource>,
    keyring: Mutex<Option<Keyring>>,
    /// Why the keyring is not open, and when that was found.
    keyring_error: Mutex<Option<(u64, String)>>,
    projects: Mutex<HashMap<PathBuf, Provenance>>,
    excluded: Mutex<HashSet<PathBuf>>,
    errors: Mutex<VecDeque<SignError>>,
    names: Mutex<HashMap<PathBuf, String>>,
    /// Projects whose provenance files an external run holds read-only.
    protected: Mutex<HashSet<PathBuf>>,
}

impl ProvenanceState {
    pub fn new(data_dir: &Path, secret: Arc<dyn SecretSource>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            secret,
            keyring: Mutex::new(None),
            keyring_error: Mutex::new(None),
            projects: Mutex::new(HashMap::new()),
            excluded: Mutex::new(HashSet::new()),
            errors: Mutex::new(VecDeque::new()),
            names: Mutex::new(HashMap::new()),
            protected: Mutex::new(HashSet::new()),
        }
    }

    /// An external run holds this project's provenance files read-only
    /// ([`protect_for_run`]): the app's own appends unlock them briefly.
    pub fn set_protected(&self, root: &Path, on: bool) {
        let key = Self::key(root);
        let mut g = self.protected.lock().unwrap();
        if on {
            g.insert(key);
        } else {
            g.remove(&key);
        }
    }

    /// `<app data>/provenance`: the registry, the keyring and the saved heads.
    pub fn state_dir(&self) -> PathBuf {
        self.data_dir.join("provenance")
    }

    fn key(root: &Path) -> PathBuf {
        root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
    }

    fn settings_path(&self) -> PathBuf {
        self.state_dir().join("settings.json")
    }

    /// Projects (canonical roots) that keep no before/after blobs. Kept in app
    /// data, so an agent working in the project cannot turn them back on.
    fn no_blobs(&self) -> HashSet<String> {
        std::fs::read(self.settings_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("no_blobs").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Whether signed edits keep their before/after contents as git blobs (default on).
    pub fn store_blobs(&self, root: &Path) -> bool {
        !self.no_blobs().contains(&Self::key(root).display().to_string())
    }

    pub fn set_store_blobs(&self, root: &Path, on: bool) -> Result<(), String> {
        let mut set = self.no_blobs();
        let k = Self::key(root).display().to_string();
        if on {
            set.remove(&k);
        } else {
            set.insert(k);
        }
        let mut list: Vec<String> = set.into_iter().collect();
        list.sort();
        std::fs::create_dir_all(self.state_dir()).map_err(|e| e.to_string())?;
        let body = serde_json::to_vec_pretty(&json!({ "no_blobs": list })).map_err(|e| e.to_string())?;
        let tmp = self.settings_path().with_extension("json.tmp");
        std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, self.settings_path())).map_err(|e| e.to_string())?;
        if let Some(p) = self.projects.lock().unwrap().get_mut(&Self::key(root)) {
            p.set_store_blobs(on);
        }
        Ok(())
    }

    /// Record `seq` as the exact bytes and signature `ssh-keygen -Y verify`
    /// checks; with `dir`, also written there as `record-<seq>.json` / `.sig`.
    pub fn export_signed(&self, root: &Path, seq: u64, dir: Option<&Path>) -> Result<ExportView, String> {
        let x = self.with_project(root, |p| p.export_signed(seq))?.map_err(|e| e.to_string())?;
        let payload = String::from_utf8(x.payload).map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        if let Some(d) = dir {
            let (j, g) = (d.join(format!("record-{seq}.json")), d.join(format!("record-{seq}.sig")));
            std::fs::write(&j, &payload).map_err(|e| format!("{}: {e}", j.display()))?;
            std::fs::write(&g, &x.sig).map_err(|e| format!("{}: {e}", g.display()))?;
            files = vec![j.display().to_string(), g.display().to_string()];
        }
        let verify_command = format!("ssh-keygen -Y verify -f .maker/agents/allowed_signers -I {} -n mn-agent -s record-{seq}.sig < record-{seq}.json", x.agent_id);
        Ok(ExportView { seq, agent_id: x.agent_id, payload, sig: x.sig, files, verify_command })
    }

    /// Open (or reopen) a project's ledger; returns the startup check.
    pub fn open_project(&self, root: &Path) -> Result<LedgerCheck, String> {
        let mut p = Provenance::open(root, &self.state_dir()).map_err(|e| e.to_string())?;
        p.set_store_blobs(self.store_blobs(root));
        let check = p.startup().clone();
        self.projects.lock().unwrap().insert(Self::key(root), p);
        Ok(check)
    }

    fn with_project<R>(&self, root: &Path, f: impl FnOnce(&mut Provenance) -> R) -> Result<R, String> {
        let key = Self::key(root);
        let mut g = self.projects.lock().unwrap();
        if !g.contains_key(&key) {
            let mut p = Provenance::open(root, &self.state_dir()).map_err(|e| e.to_string())?;
            p.set_store_blobs(!self.no_blobs().contains(&key.display().to_string()));
            g.insert(key.clone(), p);
        }
        Ok(f(g.get_mut(&key).expect("inserted")))
    }

    /// Open the keyring if it is not open (lazily: it needs the OS keychain).
    fn ensure_keyring(&self) -> Result<(), String> {
        if self.keyring.lock().unwrap().is_some() {
            return Ok(());
        }
        if let Some((at, why)) = self.keyring_error.lock().unwrap().clone() {
            if now_ms().saturating_sub(at) < KEYRING_RETRY_MS {
                return Err(why);
            }
        }
        let opened = self.secret.get_or_create().and_then(|s| Agents::open(&self.state_dir(), &s).map_err(|e| e.to_string()));
        match opened {
            Ok(agents) => {
                *self.keyring.lock().unwrap() = Some(Keyring { agents, signers: HashMap::new() });
                *self.keyring_error.lock().unwrap() = None;
                Ok(())
            }
            Err(e) => {
                let why = format!("the agent keyring cannot be opened: {e}");
                *self.keyring_error.lock().unwrap() = Some((now_ms(), why.clone()));
                Err(why)
            }
        }
    }

    /// Whether signing works now (`None`) or why not.
    pub fn keyring_problem(&self) -> Option<String> {
        self.ensure_keyring().err()
    }

    fn with_signer<R>(&self, spec: &AgentSpec, f: impl FnOnce(&Signer) -> R) -> Result<R, String> {
        self.ensure_keyring()?;
        let mut g = self.keyring.lock().unwrap();
        let k = g.as_mut().expect("opened above");
        let id = spec.agent_id();
        if !k.signers.contains_key(&id) {
            let card = k.agents.ensure(spec).map_err(|e| e.to_string())?;
            let s = k.agents.signer(&card.agent_id).map_err(|e| e.to_string())?;
            k.signers.insert(id.clone(), s);
        }
        Ok(f(k.signers.get(&id).expect("inserted")))
    }

    /// Sign one record as `actor`. `Ok(None)`: nothing changed. Errors are
    /// also kept for the status view.
    pub fn sign(&self, root: &Path, actor: &Actor, what: Sign<'_>) -> Result<Option<Entry>, String> {
        let label = match &what {
            Sign::Chat { .. } => "chat reply".to_string(),
            Sign::Action { tool, .. } => format!("tool call {tool}"),
            Sign::Edit { path, .. } => format!("edit of {path}"),
            Sign::Plan { plan, .. } => format!("plan {plan}"),
            Sign::Run { run, .. } => format!("run {run}"),
        };
        let run = actor.run.as_deref();
        let locked = self.protected.lock().unwrap().contains(&Self::key(root));
        let append = || {
            self.with_signer(&actor.spec, |s| {
                self.with_project(root, |p| match what {
                    Sign::Chat { thread, message, text } => p.sign_chat(s, run, thread, message, text),
                    Sign::Action { tool, args, result, verdict } => p.sign_action(s, run, tool, args, result, verdict),
                    Sign::Edit { path, before, after } => p.sign_edit(s, run, path, before, after),
                    Sign::Plan { plan, op } => p.sign_plan(s, run, plan, op),
                    Sign::Run { run, summary } => p.sign_run(s, run, summary),
                })
            })
        };
        let out = if locked { writable_while(root, append) } else { append() };
        let result = match out {
            Ok(Ok(Ok(e))) => Ok(Some(e)),
            Ok(Ok(Err(ProvError::NoChange))) => Ok(None),
            Ok(Ok(Err(e))) => Err(e.to_string()),
            Ok(Err(e)) | Err(e) => Err(e),
        };
        match &result {
            Ok(Some(_)) => self.exclude_once(root),
            Err(e) => self.note_error(&actor.agent_id(), &label, e),
            Ok(None) => {}
        }
        result
    }

    /// `.git/info/exclude` gets the ledger the first time this project is signed in.
    fn exclude_once(&self, root: &Path) {
        let key = Self::key(root);
        if !self.excluded.lock().unwrap().insert(key.clone()) {
            return;
        }
        if git2::Repository::open(&key).is_ok() {
            let pats: Vec<String> = GIT_EXCLUDES.iter().map(|s| s.to_string()).collect();
            if let Err(e) = mn_vcs::git::exclude(&key, &pats) {
                eprintln!("provenance: cannot add the ledger to .git/info/exclude: {e}");
            }
        }
    }

    fn note_error(&self, agent: &str, what: &str, error: &str) {
        eprintln!("provenance: signing the {what} as {agent} failed: {error}");
        let mut g = self.errors.lock().unwrap();
        g.push_back(SignError { at_ms: now_ms(), agent: agent.into(), what: what.into(), error: error.into() });
        while g.len() > MAX_ERRORS {
            g.pop_front();
        }
    }

    pub fn recent_errors(&self) -> Vec<SignError> {
        self.errors.lock().unwrap().iter().rev().cloned().collect()
    }

    /// The human's name for `human/<name>`: git `user.name` (project, then
    /// global), else the OS user.
    pub fn human_name(&self, root: &Path) -> String {
        let key = Self::key(root);
        if let Some(n) = self.names.lock().unwrap().get(&key) {
            return n.clone();
        }
        let from_git = git2::Repository::open(&key)
            .ok()
            .and_then(|r| r.config().ok())
            .or_else(|| git2::Config::open_default().ok())
            .and_then(|c| c.get_string("user.name").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let name = from_git.or_else(|| std::env::var("USER").ok()).or_else(|| std::env::var("USERNAME").ok()).unwrap_or_else(|| "you".into());
        self.names.lock().unwrap().insert(key, name.clone());
        name
    }

    // -------------------------------------------------------------- queries

    pub fn status(&self, root: &Path) -> Result<StatusView, String> {
        let startup = self.with_project(root, |p| p.startup().clone())?;
        let report = self.with_project(root, |p| p.verify_ledger())?.map_err(|e| e.to_string())?;
        Ok(StatusView { startup, report, keys_error: self.keyring_problem(), errors: self.recent_errors(), ledger: GIT_EXCLUDES[0].into() })
    }

    pub fn quarantine(&self, root: &Path) -> Result<String, String> {
        let kept = self.with_project(root, |p| p.quarantine())?.map_err(|e| e.to_string())?;
        Ok(kept.display().to_string())
    }

    /// This machine's identity cards (no secret needed).
    pub fn agents(&self) -> Result<Vec<IdentityCard>, String> {
        mn_provenance::load_registry(&self.state_dir()).map_err(|e| e.to_string())
    }

    pub fn who_changed(&self, root: &Path, path: &str, lines: Option<(u32, u32)>) -> Result<Vec<Span>, String> {
        self.with_project(root, |p| p.who_changed(path, lines))?.map_err(|e| e.to_string())
    }

    pub fn context(&self, root: &Path, paths: &[String], budget: usize) -> Result<String, String> {
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        self.with_project(root, |p| p.attribution_context(&refs, budget))?.map_err(|e| e.to_string())
    }

    pub fn verify_commit(&self, root: &Path, rev: &str) -> Result<CommitReport, String> {
        self.with_project(root, |p| p.verify_commit(rev))?.map_err(|e| e.to_string())
    }

    pub fn verify_range(&self, root: &Path, range: &str) -> Result<RangeReport, String> {
        self.with_project(root, |p| p.verify_range(range))?.map_err(|e| e.to_string())
    }

    /// An agent commit: the agent as author and committer, trailers, SSH signature.
    pub fn commit_as(&self, root: &Path, actor: &Actor, message: &str, paths: Option<&[String]>) -> Result<String, String> {
        let run = actor.run.clone();
        self.with_signer(&actor.spec, |s| self.with_project(root, |p| p.commit_as(s, message, run.as_deref(), paths)))??.map_err(|e| e.to_string())
    }

    /// All ledger records (unchecked) and the check of the whole ledger.
    pub fn entries_checked(&self, root: &Path) -> Result<(Vec<Entry>, LedgerReport, mn_provenance::TrustSet), String> {
        self.with_project(root, |p| -> Result<_, ProvError> { Ok((p.entries()?, p.verify_ledger()?, p.trust()?)) })?.map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusView {
    pub startup: LedgerCheck,
    pub report: LedgerReport,
    /// Why agent signing is off, if it is.
    pub keys_error: Option<String>,
    pub errors: Vec<SignError>,
    pub ledger: String,
}

// ------------------------------------------------------------------ app glue

fn project_root(app: &AppHandle) -> Option<PathBuf> {
    app.try_state::<AppState>()?.root().ok()
}

/// Sign as `actor` in the open project. Never fails the caller.
pub fn sign(app: &AppHandle, actor: &Actor, what: Sign<'_>) {
    let (Some(ps), Some(root)) = (app.try_state::<ProvenanceState>(), project_root(app)) else { return };
    let _ = ps.sign(&root, actor, what);
}

/// Sign in a given project (runs that outlive a project switch).
pub fn sign_in(app: &AppHandle, root: &Path, actor: &Actor, what: Sign<'_>) {
    if let Some(ps) = app.try_state::<ProvenanceState>() {
        let _ = ps.sign(root, actor, what);
    }
}

/// An edit by the actor of the current tool call (aitools, images, wiki).
/// Calls from outside the app's own loops (external MCP clients) have no
/// actor; their files are signed at the end of the agent's run instead.
pub fn sign_edit_current(app: &AppHandle, rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) {
    if let Some(a) = current_actor() {
        sign(app, &a, Sign::Edit { path: rel, before, after });
    }
}

/// An editor save (or another manual change) by the human.
pub fn sign_human_edit(app: &AppHandle, run: &str, rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) {
    let (Some(ps), Some(root)) = (app.try_state::<ProvenanceState>(), project_root(app)) else { return };
    let actor = Actor::human(&ps.human_name(&root), run);
    let _ = ps.sign(&root, &actor, Sign::Edit { path: rel, before, after });
}

/// The human, for manual plan edits and other user actions.
pub fn human_actor(app: &AppHandle, run: &str) -> Option<Actor> {
    let ps = app.try_state::<ProvenanceState>()?;
    let root = project_root(app)?;
    Some(Actor::human(&ps.human_name(&root), run))
}

/// A gateway call made for `actor`: the actor is visible to the tool's
/// handler (edits, commits), and the call is signed as an `action` record
/// with the gate's verdict and the hash of the result.
pub fn call_signed(app: &AppHandle, gw: &Gateway, session: &Session, name: &str, args: Value, opts: &CallOpts, actor: Option<Actor>) -> Result<Value, ToolError> {
    let Some(actor) = actor else { return gw.call_with(session, name, args, opts) };
    let (res, prompted) = with_actor(Some(actor.clone()), || {
        reset_prompted();
        let r = gw.call_with(session, name, args.clone(), opts);
        (r, take_prompted())
    });
    let bytes = result_bytes(&res);
    sign(app, &actor, Sign::Action { tool: name, args: &args, result: Some(&bytes), verdict: verdict_of(&res, prompted) });
    res
}

/// A call the guard or the constitution blocked before the gateway.
pub fn sign_blocked(app: &AppHandle, actor: &Actor, name: &str, args: &Value, why: &str) {
    sign(app, actor, Sign::Action { tool: name, args, result: Some(why.as_bytes()), verdict: "blocked" });
}

/// The actor for a pool model, from the open project's provider config.
pub fn actor_for_model(svc: &crate::ai::service::AiService, provider: &str, model: &str, run: Option<String>) -> Actor {
    let (local, vendor) = match svc.provider_info(provider) {
        Some((kind, base, local)) => (local, vendor_of(provider, &kind, &base)),
        None => (false, provider.to_string()),
    };
    Actor::new(spec_for_model(provider, model, local, &vendor), run)
}

/// An external agent run ended: sign each file it changed (before = the
/// baseline's saved content, after = the file now), then the run summary.
#[allow(clippy::too_many_arguments)] // one run's outcome
pub fn sign_external_run(app: &AppHandle, root: &Path, actor: &Actor, run_id: &str, ok: bool, summary: &str, tokens: (u64, u64), cost_usd: Option<f64>) {
    let Some(ps) = app.try_state::<ProvenanceState>() else { return };
    sign_external_run_with(&ps, root, actor, run_id, ok, summary, tokens, cost_usd);
}

#[allow(clippy::too_many_arguments)] // one run's outcome
pub fn sign_external_run_with(ps: &ProvenanceState, root: &Path, actor: &Actor, run_id: &str, ok: bool, summary: &str, tokens: (u64, u64), cost_usd: Option<f64>) -> Vec<String> {
    let mut files = Vec::new();
    if let Some(changes) = mn_claude::baseline::load_changes(root, run_id) {
        for c in &changes.changes {
            if mn_provenance::is_protected_path(&c.path) {
                continue;
            }
            let before = match &c.before {
                None => None,
                Some(e) => match e.hash.as_deref().filter(|_| e.saved).map(|h| mn_claude::baseline::read_object(root, h)) {
                    Some(Ok(b)) => Some(b),
                    // The content before the run was not kept (too large): the
                    // edit cannot be explained line by line, so it is not signed.
                    _ => {
                        ps.note_error(&actor.agent_id(), &format!("edit of {}", c.path), "the content before the run was not kept; this change is not signed");
                        continue;
                    }
                },
            };
            let after = match std::fs::read(root.join(&c.path)) {
                Ok(b) => Some(b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => continue,
            };
            if ps.sign(root, actor, Sign::Edit { path: &c.path, before: before.as_deref(), after: after.as_deref() }).is_ok() {
                files.push(c.path.clone());
            }
        }
    }
    let rs = RunSummary { ok, summary: summary.to_string(), files: files.clone(), tokens_in: tokens.0, tokens_out: tokens.1, cost_microusd: cost_usd.map(|c| (c * 1e6).round().max(0.0) as u64) };
    let _ = ps.sign(root, actor, Sign::Run { run: run_id, summary: &rs });
    files
}

/// After a run of an agent whose sandbox cannot express path denials
/// (Codex, Antigravity): the ledger must still verify and the published
/// keys must not contradict this machine's registry.
pub fn post_run_check(ps: &ProvenanceState, root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok((_, report, trust)) = ps.entries_checked(root) {
        if !report.ok {
            out.push(format!("the provenance ledger no longer verifies after this run ({} problem(s)); open AI controls > Provenance", report.problems.len()));
        }
        for (agent, why) in trust.conflicts {
            out.push(format!("published key conflict for {agent}: {why}"));
        }
    }
    out
}

/// Every line `after` adds to `before` is one of `source`'s lines (whitespace
/// at the ends aside): the change was written by whoever wrote `source`.
/// Used before signing an applied proposal as its model, so the webview
/// cannot get arbitrary text signed as an agent.
pub fn added_lines_within(before: &str, after: &str, source: &str) -> bool {
    let have: HashSet<&str> = source.lines().map(str::trim).collect();
    let d = similar::TextDiff::from_lines(before, after);
    let mut added = 0usize;
    for c in d.iter_all_changes() {
        if c.tag() == similar::ChangeTag::Insert {
            let line = c.value().trim();
            if line.is_empty() {
                continue;
            }
            if !have.contains(line) {
                return false;
            }
            added += 1;
        }
    }
    added > 0 || before != after
}

/// Who an applied AI proposal is signed as: the agent of a staged
/// `sandbox_run` result or the model of a chat reply when every added line
/// came from it; otherwise the human who applied it.
pub fn actor_for_apply(app: &AppHandle, rel: &str, before: &[u8], after: &[u8], source: Option<&ApplySource>) -> Option<Actor> {
    let (b, a) = (String::from_utf8_lossy(before), String::from_utf8_lossy(after));
    let st = app.try_state::<AppState>()?;
    let root = st.root().ok()?;
    let from_thread = |thread: &str| -> Option<Actor> {
        let svc = app.state::<crate::ai::AiManager>().service(&st).ok()?;
        let th = svc.thread_get(thread)?;
        th.messages.iter().rev().filter(|m| m.role == "assistant").take(4).find_map(|m| {
            let at = m.attribution.as_ref()?;
            added_lines_within(&b, &a, &m.text).then(|| svc.actor_for(&at.provider, &at.model, Some(format!("chat:{thread}"))))
        })
    };
    let agent = match source {
        Some(ApplySource::Staged) => {
            let sb = crate::ai::sandbox::Sandbox::open(&st.data_dir, &root);
            let origin = sb.origin(rel);
            let staged = sb.read(rel).ok();
            match (origin, staged) {
                (Some(o), Some(text)) if o.agent.is_some() => o.agent.filter(|_| added_lines_within(&b, &a, &text)).map(|spec| Actor::new(spec, o.run.clone())),
                (Some(o), _) => o.thread.as_deref().and_then(from_thread),
                _ => None,
            }
        }
        Some(ApplySource::Chat { thread_id }) => from_thread(thread_id),
        None => None,
    };
    agent.or_else(|| human_actor(app, "apply"))
}

/// Where an applied text came from (`ai_apply_write`).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApplySource {
    /// A proposal staged in the AI sandbox.
    Staged,
    /// A code block in a chat reply.
    Chat { thread_id: String },
}

/// Project-relative path → bytes.
pub type Snapshot = std::collections::BTreeMap<String, Vec<u8>>;
/// `(path, before, after)`.
pub type ChangedFile<'a> = (&'a str, Option<&'a [u8]>, Option<&'a [u8]>);

/// Text files under `dirs` (inside `root`), for tools that write files
/// without reporting each one (wiki renames rewrite links in many pages).
/// `None` when there are too many files to keep (no records then).
pub fn snapshot_files(root: &Path, dirs: &[PathBuf], max_files: usize, max_bytes: u64) -> Option<std::collections::BTreeMap<String, Vec<u8>>> {
    let canon = root.canonicalize().ok()?;
    let mut out = std::collections::BTreeMap::new();
    let mut total = 0u64;
    for d in dirs {
        let Ok(dc) = d.canonicalize() else { continue };
        if !dc.starts_with(&canon) {
            continue;
        }
        for e in walkdir::WalkDir::new(&dc).follow_links(false).into_iter().filter_entry(|e| !e.file_name().to_string_lossy().starts_with('.')).flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let ext = e.path().extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !["md", "markdown", "txt"].contains(&ext.as_str()) {
                continue;
            }
            let rel = e.path().strip_prefix(&canon).ok()?.to_string_lossy().replace('\\', "/");
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            total += len;
            if out.len() >= max_files || total > max_bytes {
                return None;
            }
            out.insert(rel, std::fs::read(e.path()).ok()?);
        }
    }
    Some(out)
}

/// `(path, before, after)` for every file that differs between two snapshots.
pub fn snapshot_changes<'a>(before: &'a Snapshot, after: &'a Snapshot) -> Vec<ChangedFile<'a>> {
    let mut v = Vec::new();
    for (p, b) in before {
        match after.get(p) {
            Some(a) if a == b => {}
            a => v.push((p.as_str(), Some(b.as_slice()), a.map(Vec::as_slice))),
        }
    }
    for (p, a) in after {
        if !before.contains_key(p) {
            v.push((p.as_str(), None, Some(a.as_slice())));
        }
    }
    v.sort_by(|x, y| x.0.cmp(y.0));
    v
}

/// The chat loop's provenance hook: replies, blocked calls, attribution context.
pub struct ChatHook {
    pub app: AppHandle,
}

impl crate::ai::service::ProvenanceHook for ChatHook {
    fn chat_reply(&self, actor: &Actor, thread_id: &str, message_id: &str, text: &str) {
        sign(&self.app, actor, Sign::Chat { thread: thread_id, message: message_id, text });
    }
    fn blocked(&self, actor: &Actor, tool: &str, args: &Value, why: &str) {
        sign_blocked(&self.app, actor, tool, args, why);
    }
    fn attribution(&self, paths: &[String], budget_chars: usize) -> String {
        let (Some(ps), Some(root)) = (self.app.try_state::<ProvenanceState>(), project_root(&self.app)) else { return String::new() };
        ps.context(&root, paths, budget_chars).unwrap_or_default()
    }
}

// ------------------------------------------------------------------ sandbox rules

/// Claude Code deny rules for the provenance files and the engine's folders
/// (`Edit(…)` covers every writing tool; `//` starts an absolute path).
pub fn claude_deny_rules(engine_roots: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> = mn_provenance::PROTECTED_PATHS.iter().flat_map(|p| [format!("Edit(./{p}/**)"), format!("Edit(./{p})")]).collect();
    for r in engine_roots {
        let s = r.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/');
        if s.is_empty() {
            continue;
        }
        let abs = format!("/{}", s.trim_start_matches('/'));
        v.push(format!("Edit(/{abs}/**)"));
    }
    v
}

/// Add `extra` to the `permissions.deny` list of a Claude Code settings JSON.
pub fn merge_deny(settings_json: &str, extra: &[String]) -> Result<String, String> {
    let mut v: Value = serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    let deny = v.pointer_mut("/permissions/deny").and_then(Value::as_array_mut).ok_or("the settings have no permissions.deny list")?;
    for r in extra {
        if !deny.iter().any(|d| d.as_str() == Some(r)) {
            deny.push(json!(r));
        }
    }
    Ok(v.to_string())
}


/// Make the provenance files read-only for the length of an external run
/// whose sandbox cannot deny paths (the ledger stays tamper-evident either
/// way). Returns what to restore.
pub fn protect_for_run(root: &Path) -> Vec<(PathBuf, u32)> {
    let mut changed = Vec::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in mn_provenance::PROTECTED_PATHS {
            let dir = root.join(p);
            let mut items: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
            items.push(dir);
            for path in items {
                let Ok(md) = std::fs::symlink_metadata(&path) else { continue };
                if md.file_type().is_symlink() {
                    continue;
                }
                let mode = md.permissions().mode();
                if mode & 0o222 != 0 && std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & !0o222)).is_ok() {
                    changed.push((path, mode));
                }
            }
        }
    }
    let _ = root;
    changed
}

pub fn unprotect(saved: &[(PathBuf, u32)]) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Folders last in the list were locked last; unlock in reverse.
        for (path, mode) in saved.iter().rev() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode));
        }
    }
    let _ = saved;
}

/// Run `f` with the provenance files writable again (the app's own appends
/// while an external run holds them read-only).
pub fn writable_while<R>(root: &Path, f: impl FnOnce() -> R) -> R {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut restore = Vec::new();
        for p in mn_provenance::PROTECTED_PATHS {
            let dir = root.join(p);
            let mut items = vec![dir.clone()];
            items.extend(std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()));
            for path in items {
                if let Ok(md) = std::fs::symlink_metadata(&path) {
                    let mode = md.permissions().mode();
                    if !md.file_type().is_symlink() && mode & 0o200 == 0 && std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o200)).is_ok() {
                        restore.push((path, mode));
                    }
                }
            }
        }
        let out = f();
        for (path, mode) in restore.into_iter().rev() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
        }
        out
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        f()
    }
}

// ------------------------------------------------------------------ project open

/// Open the project's ledger; a damaged one is announced with
/// `provenance://damaged` so the UI can offer "Quarantine ledger".
pub fn on_project_open(app: &AppHandle, root: &Path) {
    let Some(ps) = app.try_state::<ProvenanceState>() else { return };
    match ps.open_project(root) {
        Ok(check) if !check.ok => {
            let _ = app.emit("provenance://damaged", json!({ "root": root.display().to_string(), "check": check }));
        }
        Ok(_) => {}
        Err(e) => eprintln!("provenance: cannot open the ledger of {}: {e}", root.display()),
    }
}

// ------------------------------------------------------------------ commands

/// One ledger record exported for stock OpenSSH tools.
#[derive(Debug, Clone, Serialize)]
pub struct ExportView {
    pub seq: u64,
    pub agent_id: String,
    /// Canonical JSON without `hash` and `sig`: the signed bytes.
    pub payload: String,
    pub sig: String,
    /// Written files (`.json`, `.sig`) when a folder was given.
    pub files: Vec<String>,
    /// Run in the project folder next to the files.
    pub verify_command: String,
}

fn ps_root(app: &AppHandle) -> CmdResult<(PathBuf, PathBuf)> {
    let st = app.state::<AppState>();
    Ok((st.root()?, st.data_dir.clone()))
}

async fn blocking<T: Send + 'static>(app: AppHandle, f: impl FnOnce(&ProvenanceState, &Path) -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let (root, _) = ps_root(&app)?;
        let ps = app.state::<ProvenanceState>();
        f(&ps, &root)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The ledger's startup check, a full verification, and whether signing works.
#[tauri::command]
pub async fn provenance_status(app: AppHandle) -> CmdResult<StatusView> {
    blocking(app, |ps, root| ps.status(root)).await
}

/// Move a damaged ledger aside (kept as evidence) and start a new one.
#[tauri::command]
pub async fn provenance_quarantine(app: AppHandle) -> CmdResult<Value> {
    blocking(app, |ps, root| {
        let kept = ps.quarantine(root)?;
        Ok(json!({ "kept": kept, "status": ps.status(root)? }))
    })
    .await
}

/// This machine's agent identity cards (public keys only).
#[tauri::command]
pub fn provenance_agents(state: State<'_, ProvenanceState>) -> CmdResult<Vec<IdentityCard>> {
    state.agents()
}

/// Who last changed each line of a project file (1-based, inclusive range).
#[tauri::command]
pub async fn provenance_who_changed(path: String, from: Option<u32>, to: Option<u32>, app: AppHandle) -> CmdResult<Vec<Span>> {
    blocking(app, move |ps, root| {
        let lines = match (from, to) {
            (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
            (Some(a), None) => Some((a, u32::MAX)),
            (None, Some(b)) => Some((1, b)),
            (None, None) => None,
        };
        ps.who_changed(root, &path, lines)
    })
    .await
}

/// Compact "who changed these lines" text for a model's context.
#[tauri::command]
pub async fn provenance_context(paths: Vec<String>, budget: Option<usize>, app: AppHandle) -> CmdResult<String> {
    blocking(app, move |ps, root| ps.context(root, &paths, budget.unwrap_or(2000).clamp(100, 20_000))).await
}

/// Whether signed edits keep before/after blobs in the project's git objects.
#[tauri::command]
pub async fn provenance_store_blobs_get(app: AppHandle) -> CmdResult<bool> {
    blocking(app, |ps, root| Ok(ps.store_blobs(root))).await
}

#[tauri::command]
pub async fn provenance_store_blobs_set(on: bool, app: AppHandle) -> CmdResult<bool> {
    blocking(app, move |ps, root| ps.set_store_blobs(root, on).map(|_| on)).await
}

/// Export ledger record `seq` (signed bytes + signature), optionally into `dir`.
#[tauri::command]
pub async fn provenance_export_signed(seq: u64, dir: Option<String>, app: AppHandle) -> CmdResult<ExportView> {
    blocking(app, move |ps, root| ps.export_signed(root, seq, dir.as_deref().filter(|d| !d.is_empty()).map(Path::new))).await
}

#[tauri::command]
pub async fn provenance_verify_commit(rev: String, app: AppHandle) -> CmdResult<CommitReport> {
    blocking(app, move |ps, root| ps.verify_commit(root, &rev)).await
}

#[tauri::command]
pub async fn provenance_verify_range(range: String, app: AppHandle) -> CmdResult<RangeReport> {
    blocking(app, move |ps, root| ps.verify_range(root, &range)).await
}

// ------------------------------------------------------------------ origins (manual / AI)

/// Who made an artifact, from signed provenance.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    Manual { who: String },
    Ai { agent_id: String, display_name: String, model: Option<String> },
    /// Lines by the human and by one or more AIs.
    Mixed { agents: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileOrigin {
    pub path: String,
    /// The last change, when the file still matches its last signed record.
    pub last: Option<Origin>,
    /// Over the file's lines (only with `detail`).
    pub overall: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentShare {
    pub agent_id: String,
    pub display_name: String,
    pub lines: u64,
    pub share: f64,
}

/// Changed lines (added + removed, signed edits) by the human and each AI since a time.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OriginSummary {
    pub since_ms: u64,
    pub total_lines: u64,
    pub human_lines: u64,
    pub ai_lines: u64,
    pub ai_share: f64,
    /// AIs, most lines first.
    pub agents: Vec<AgentShare>,
    /// `62% AI (qwen3.5-2b 30%, Claude Code 32%), 38% manual`.
    pub headline: String,
}

fn origin_of(trust: &mn_provenance::TrustSet, agent: &str) -> Origin {
    if trust.is_human(agent) || agent.starts_with("human/") && !trust.knows(agent) {
        Origin::Manual { who: trust.display_name(agent).trim_start_matches("human/").to_string() }
    } else {
        Origin::Ai { agent_id: agent.to_string(), display_name: trust.display_name(agent), model: trust.card(agent).map(|c| c.model.clone()).filter(|m| !m.is_empty()) }
    }
}

impl ProvenanceState {
    /// Valid edit records (signature and chain checked), oldest first.
    fn valid_edits(&self, root: &Path) -> Result<(Vec<Entry>, mn_provenance::TrustSet), String> {
        let (entries, report, trust) = self.entries_checked(root)?;
        let bad: HashSet<u64> = report.problems.iter().filter_map(|p| p.seq).collect();
        Ok((entries.into_iter().filter(|e| e.kind == "edit" && !bad.contains(&e.seq)).collect(), trust))
    }

    /// Manual / AI origin per file (badges in the tree, the editor, cards).
    pub fn origins(&self, root: &Path, paths: &[String], detail: bool) -> Result<Vec<FileOrigin>, String> {
        let (edits, trust) = self.valid_edits(root)?;
        let mut latest: HashMap<&str, &Entry> = HashMap::new();
        for e in &edits {
            if let Some(p) = e.body.get("path").and_then(Value::as_str) {
                latest.insert(p, e);
            }
        }
        let mut out = Vec::new();
        for p in paths {
            let rel = p.trim().trim_start_matches("./").replace('\\', "/");
            let now = std::fs::read(root.join(&rel)).ok();
            let last = latest.get(rel.as_str()).and_then(|e| {
                let want = e.body.pointer("/after/sha256").and_then(Value::as_str);
                let same = match (&now, want) {
                    (Some(b), Some(h)) => mn_provenance::sha256_hex(b) == h,
                    (None, None) => true,
                    _ => false,
                };
                same.then(|| origin_of(&trust, &e.agent))
            });
            let overall = if detail && now.is_some() {
                let spans = self.who_changed(root, &rel, None).unwrap_or_default();
                let (mut human, mut ais) = (false, std::collections::BTreeSet::new());
                for s in &spans {
                    match s.by.agent_id.as_deref() {
                        Some(a) if matches!(origin_of(&trust, a), Origin::Manual { .. }) => human = true,
                        Some(a) => {
                            ais.insert(a.to_string());
                        }
                        None => {}
                    }
                }
                match (human, ais.len()) {
                    (false, 0) => None,
                    (true, 0) => Some(origin_of(&trust, spans.iter().find_map(|s| s.by.agent_id.clone()).as_deref().unwrap_or("human/you"))),
                    (false, 1) => Some(origin_of(&trust, ais.iter().next().expect("one"))),
                    _ => Some(Origin::Mixed { agents: ais.into_iter().collect() }),
                }
            } else {
                None
            };
            out.push(FileOrigin { path: rel, last, overall });
        }
        Ok(out)
    }

    pub fn summary(&self, root: &Path, since_ms: u64) -> Result<OriginSummary, String> {
        let (edits, trust) = self.valid_edits(root)?;
        let (mut human, mut per): (u64, HashMap<String, u64>) = (0, HashMap::new());
        for e in edits.iter().filter(|e| e.at >= since_ms) {
            let lines: u64 = e.body.get("hunks").and_then(Value::as_array).map(|hs| hs.iter().map(|h| h["new_lines"].as_u64().unwrap_or(0) + h["old_lines"].as_u64().unwrap_or(0)).sum()).unwrap_or(0);
            match origin_of(&trust, &e.agent) {
                Origin::Manual { .. } => human += lines,
                _ => *per.entry(e.agent.clone()).or_default() += lines,
            }
        }
        let ai: u64 = per.values().sum();
        let total = ai + human;
        let share = |n: u64| if total == 0 { 0.0 } else { n as f64 / total as f64 };
        let mut agents: Vec<AgentShare> = per.into_iter().map(|(a, n)| AgentShare { display_name: trust.display_name(&a), agent_id: a, lines: n, share: share(n) }).collect();
        agents.sort_by(|a, b| b.lines.cmp(&a.lines).then(a.agent_id.cmp(&b.agent_id)));
        let pct = |f: f64| (f * 100.0).round() as u64;
        let headline = if total == 0 {
            "no signed changes in this period".to_string()
        } else {
            let parts: Vec<String> = agents.iter().map(|a| format!("{} {}%", a.display_name, pct(a.share))).collect();
            format!("{}% AI{}, {}% manual", pct(share(ai)), if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) }, pct(share(human)))
        };
        Ok(OriginSummary { since_ms, total_lines: total, human_lines: human, ai_lines: ai, ai_share: share(ai), agents, headline })
    }
}

/// Manual / AI origin of files (tree badges; `detail`: over all lines too).
#[tauri::command]
pub async fn provenance_origins(paths: Vec<String>, detail: Option<bool>, app: AppHandle) -> CmdResult<Vec<FileOrigin>> {
    blocking(app, move |ps, root| ps.origins(root, &paths, detail.unwrap_or(false))).await
}

/// Share of changed lines by the human and each AI since `since_ms` (default: 7 days).
#[tauri::command]
pub async fn provenance_summary(since_ms: Option<u64>, app: AppHandle) -> CmdResult<OriginSummary> {
    blocking(app, move |ps, root| ps.summary(root, since_ms.unwrap_or_else(|| now_ms().saturating_sub(7 * 24 * 3600 * 1000)))).await
}

// ------------------------------------------------------------------ engine integrity

/// `library` picks the copy when the same model sits in more than one library.
fn model_files(dir: &mn_engine::EngineDir, model_id: &str, library: Option<&str>) -> CmdResult<(mn_engine::library::LibraryModel, Vec<(String, PathBuf)>)> {
    let m = mn_engine::library::resolve_model(dir, &mn_engine::drive::VolumeTable::snapshot(), model_id, library.filter(|l| !l.is_empty()))?;
    let depth = Path::new(&m.entry.path).components().count();
    let lib_root = m.abs_path.ancestors().nth(depth).map(Path::to_path_buf).unwrap_or_default();
    let mut files = vec![(m.entry.path.clone(), m.abs_path.clone())];
    files.extend(m.extra_files.iter().map(|r| (r.clone(), lib_root.join(r))));
    if let (Some(rel), Some(abs)) = (&m.entry.mmproj, &m.mmproj_abs) {
        if abs.is_file() {
            files.push((rel.clone(), abs.clone()));
        }
    }
    Ok((m, files))
}

fn engine_dir_of(app: &AppHandle) -> mn_engine::EngineDir {
    mn_engine::EngineDir::new(app.state::<AppState>().data_dir.join("engine"))
}

/// The integrity records of a model's files (weights, shards, projector).
#[tauri::command]
pub async fn engine_integrity(model_id: String, library: Option<String>, app: AppHandle) -> CmdResult<Vec<mn_engine::integrity::WeightRecord>> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = engine_dir_of(&app);
        let (m, files) = model_files(&dir, &model_id, library.as_deref())?;
        let recs = mn_engine::integrity::records(&dir)?;
        Ok(recs.into_iter().filter(|r| r.library_id == m.library_id && files.iter().any(|(rel, _)| *rel == r.rel)).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Hash every file of the model in full and compare with its record.
#[tauri::command]
pub async fn engine_integrity_verify(model_id: String, library: Option<String>, app: AppHandle) -> CmdResult<Vec<Value>> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = engine_dir_of(&app);
        let (m, files) = model_files(&dir, &model_id, library.as_deref())?;
        let mut out = Vec::new();
        for (rel, abs) in files {
            let r = mn_engine::integrity::verify_full(&dir, &m.library_id, &rel, &abs)?;
            out.push(json!({ "rel": rel, "check": r }));
        }
        // A local model's identity card carries the hash of its weights.
        if let (Some(ps), Some(first)) = (app.try_state::<ProvenanceState>(), out.first()) {
            if first["check"]["ok"].as_bool() == Some(true) {
                let sha = first["check"]["actual"].as_str().map(str::to_string);
                if ps.ensure_keyring().is_ok() {
                    let id = AgentSpec::local_model(&model_id).agent_id();
                    if let Some(k) = ps.keyring.lock().unwrap().as_mut() {
                        if k.agents.card(&id).is_some() {
                            let _ = k.agents.set_weights(&id, sha);
                        }
                    }
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The user accepts the model's files as they are now (loads work again).
#[tauri::command]
pub async fn engine_integrity_reapprove(model_id: String, library: Option<String>, app: AppHandle) -> CmdResult<Vec<mn_engine::integrity::WeightRecord>> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = engine_dir_of(&app);
        let (m, files) = model_files(&dir, &model_id, library.as_deref())?;
        files.into_iter().map(|(rel, abs)| mn_engine::integrity::reapprove(&dir, &m.library_id, &rel, &abs)).collect()
    })
    .await
    .map_err(|e| e.to_string())?
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn git_repo(dir: &Path) {
        let repo = git2::Repository::init(dir).unwrap();
        let mut c = repo.config().unwrap();
        c.set_str("user.name", "Gabe").unwrap();
        c.set_str("user.email", "gabe@example.com").unwrap();
        c.set_bool("commit.gpgsign", false).unwrap();
    }

    pub(crate) fn commit_all(dir: &Path, msg: &str) {
        let repo = git2::Repository::open(dir).unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None).unwrap();
        idx.write().unwrap();
        let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Gabe", "gabe@example.com").unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &parents).unwrap();
    }

    pub(crate) struct Env {
        pub data: tempfile::TempDir,
        pub proj: tempfile::TempDir,
        pub ps: ProvenanceState,
    }

    pub(crate) fn env() -> Env {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        git_repo(proj.path());
        let ps = ProvenanceState::new(data.path(), Arc::new(FixedSecret("test-secret-123".into())));
        Env { data, proj, ps }
    }

    fn qwen(run: &str) -> Actor {
        Actor::new(AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL"), Some(run.into()))
    }

    #[test]
    fn pool_references_map_to_stable_identities() {
        let id = |p: &str, m: &str, local: bool, v: &str| spec_for_model(p, m, local, v).agent_id();
        assert_eq!(id("engine", "Qwen3.5-2B:UD-Q4_K_XL", true, "engine"), "local/Qwen3.5-2B:UD-Q4_K_XL");
        assert_eq!(id("node-bench-pc", "qwen3-8b", true, "x"), "cluster/bench-pc/qwen3-8b");
        assert_eq!(id("w-rx-580-box-w3", "qwen3-8b", true, "x"), "cluster/rx-580-box/qwen3-8b");
        assert_eq!(id("lmstudio", "qwen/qwen3-4b", true, "lmstudio"), "local/qwen/qwen3-4b");
        assert_eq!(id("work-account", "claude-opus-5-5", false, "anthropic"), "cloud/anthropic/claude-opus-5-5");
        assert_eq!(vendor_of("mine", &mn_ai::ProviderKind::OpenaiCompat, "https://openrouter.ai/api/v1"), "openrouter");
        assert_eq!(vendor_of("mine", &mn_ai::ProviderKind::OpenaiCompat, "https://api.openai.com/v1"), "openai");
        assert_eq!(vendor_of("mine", &mn_ai::ProviderKind::Anthropic, ""), "anthropic");
        assert_eq!(vendor_of("my-box", &mn_ai::ProviderKind::OpenaiCompat, "https://llm.example.net/v1"), "my-box");
        assert_eq!(spec_for_agent(mn_agents::backend::AgentKind::ClaudeCode, Some("claude-opus-5-5")).unwrap().agent_id(), "claude-code/claude-opus-5-5");
        assert!(spec_for_agent(mn_agents::backend::AgentKind::Builtin, None).is_none());
    }

    #[test]
    fn the_actor_is_thread_local_and_restored() {
        assert!(current_actor().is_none());
        let a = qwen("r1");
        let inner = with_actor(Some(a.clone()), || (current_actor(), with_actor(None, current_actor)));
        assert_eq!(inner, (Some(a), None));
        assert!(current_actor().is_none());
        // Another thread never sees this thread's actor.
        with_actor(Some(qwen("r2")), || assert!(std::thread::spawn(current_actor).join().unwrap().is_none()));
    }

    #[test]
    fn verdicts_follow_the_gate() {
        assert_eq!(verdict_of(&Ok(json!(1)), false), "allowed");
        assert_eq!(verdict_of(&Ok(json!(1)), true), "approved");
        assert_eq!(verdict_of(&Err(ToolError::Refused("x".into())), false), "refused");
        assert_eq!(verdict_of(&Err(ToolError::NotApproved("x".into())), true), "declined");
        assert_eq!(verdict_of(&Err(ToolError::InvalidArgs(vec![])), false), "invalid");
        assert_eq!(verdict_of(&Err(ToolError::Failed("x".into())), false), "failed");
        assert_eq!(result_bytes(&Ok(json!("text"))), b"text");
    }

    #[test]
    fn every_kind_is_signed_chained_and_the_ledger_is_kept_out_of_git() {
        let e = env();
        let root = e.proj.path();
        std::fs::write(root.join("a.c"), "int a;\n").unwrap();
        let a = qwen("chat:t1");
        assert!(e.ps.sign(root, &a, Sign::Chat { thread: "t1", message: "m1", text: "hello" }).unwrap().is_some());
        e.ps.sign(root, &a, Sign::Action { tool: "read_file_lines", args: &json!({"path": "a.c"}), result: Some(b"int a;"), verdict: "allowed" }).unwrap();
        e.ps.sign(root, &a, Sign::Edit { path: "a.c", before: Some(b"int a;\n"), after: Some(b"int a;\nint b;\n") }).unwrap();
        // Nothing changed: no record, no error.
        assert!(e.ps.sign(root, &a, Sign::Edit { path: "a.c", before: Some(b"x"), after: Some(b"x") }).unwrap().is_none());
        e.ps.sign(root, &a, Sign::Plan { plan: "p1", op: &json!({"op": "set_state", "step": 1, "state": "done"}) }).unwrap();
        let rs = RunSummary { ok: true, summary: "done".into(), files: vec!["a.c".into()], tokens_in: 10, tokens_out: 5, cost_microusd: None };
        e.ps.sign(root, &a, Sign::Run { run: "r9", summary: &rs }).unwrap();
        let st = e.ps.status(root).unwrap();
        assert!(st.report.ok, "{:?}", st.report.problems);
        assert_eq!(st.report.entries, 5);
        assert_eq!(st.report.per_agent.get("local/Qwen3.5-2B:UD-Q4_K_XL"), Some(&5));
        assert!(st.keys_error.is_none() && st.errors.is_empty());
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert!(exclude.lines().any(|l| l == ".maker/provenance/ledger.jsonl"), "{exclude}");
        // The card is published for stock OpenSSH tools; the private key is not.
        let signers = std::fs::read_to_string(root.join(".maker/agents/allowed_signers")).unwrap();
        assert!(signers.contains("local/Qwen3.5-2B:UD-Q4_K_XL namespaces=\"mn-agent,git\" ssh-ed25519 "));
        assert!(!signers.contains("PRIVATE"));
        let cards = e.ps.agents().unwrap();
        assert_eq!(cards.len(), 1);
        // Provenance paths are never signed as edits.
        assert!(e.ps.sign(root, &a, Sign::Edit { path: ".maker/agents/allowed_signers", before: None, after: Some(b"x") }).is_err());
        drop(e.data);
    }

    fn has_blob(root: &Path, bytes: &[u8]) -> bool {
        let repo = git2::Repository::open(root).unwrap();
        let oid = git2::Oid::hash_object(git2::ObjectType::Blob, bytes).unwrap();
        let found = repo.find_blob(oid).is_ok();
        found
    }

    #[test]
    fn the_store_blobs_setting_persists_per_project_and_reaches_signing() {
        let e = env();
        let root = e.proj.path();
        let a = qwen("r1");
        assert!(e.ps.store_blobs(root), "on by default (docs/provenance.md)");
        e.ps.set_store_blobs(root, false).unwrap();
        // A new app start reads it back.
        let ps = ProvenanceState::new(e.data.path(), Arc::new(FixedSecret("test-secret-123".into())));
        assert!(!ps.store_blobs(root));
        std::fs::write(root.join("b.c"), "blob-off\n").unwrap();
        ps.sign(root, &a, Sign::Edit { path: "b.c", before: None, after: Some(b"blob-off\n") }).unwrap();
        assert!(!has_blob(root, b"blob-off\n"), "off: nothing written to the git object store");
        ps.set_store_blobs(root, true).unwrap();
        std::fs::write(root.join("b.c"), "blob-on\n").unwrap();
        ps.sign(root, &a, Sign::Edit { path: "b.c", before: Some(b"blob-off\n"), after: Some(b"blob-on\n") }).unwrap();
        assert!(has_blob(root, b"blob-on\n"), "on again for the open project at once");
    }

    #[test]
    fn a_record_exports_as_the_exact_signed_bytes() {
        let e = env();
        let root = e.proj.path();
        let entry = e.ps.sign(root, &qwen("r1"), Sign::Chat { thread: "t1", message: "m1", text: "hello" }).unwrap().unwrap();
        let out = tempfile::tempdir().unwrap();
        let x = e.ps.export_signed(root, entry.seq, Some(out.path())).unwrap();
        assert_eq!(x.agent_id, "local/Qwen3.5-2B:UD-Q4_K_XL");
        assert!(x.sig.contains("BEGIN SSH SIGNATURE"), "{}", x.sig);
        assert!(!x.payload.contains("\"sig\"") && !x.payload.contains("\"hash\""), "{}", x.payload);
        assert_eq!(std::fs::read_to_string(&x.files[0]).unwrap(), x.payload);
        assert_eq!(std::fs::read_to_string(&x.files[1]).unwrap(), x.sig);
        assert!(x.verify_command.contains("ssh-keygen -Y verify") && x.verify_command.contains("-I local/Qwen3.5-2B:UD-Q4_K_XL"));
        assert!(e.ps.export_signed(root, 999, None).is_err());
    }

    #[test]
    fn a_damaged_ledger_blocks_signing_until_quarantined() {
        let e = env();
        let root = e.proj.path();
        let a = qwen("chat:t1");
        e.ps.sign(root, &a, Sign::Chat { thread: "t1", message: "m1", text: "one" }).unwrap();
        e.ps.sign(root, &a, Sign::Chat { thread: "t1", message: "m2", text: "two" }).unwrap();
        // Drop the last record (truncation), then reopen as a new app start would.
        let ledger = root.join(".maker/provenance/ledger.jsonl");
        let text = std::fs::read_to_string(&ledger).unwrap();
        let first = text.lines().next().unwrap().to_string() + "\n";
        std::fs::write(&ledger, first).unwrap();
        let check = e.ps.open_project(root).unwrap();
        assert!(!check.ok && check.error.unwrap().contains("head"));
        assert!(e.ps.sign(root, &a, Sign::Chat { thread: "t1", message: "m3", text: "three" }).is_err());
        assert!(!e.ps.recent_errors().is_empty());
        let kept = e.ps.quarantine(root).unwrap();
        assert!(Path::new(&kept).is_file() && kept.contains("quarantined"));
        e.ps.sign(root, &a, Sign::Chat { thread: "t1", message: "m4", text: "four" }).unwrap();
        assert!(e.ps.status(root).unwrap().report.ok);
    }

    #[test]
    fn who_changed_tells_agent_and_human_lines_apart_and_commits_verify() {
        let e = env();
        let root = e.proj.path();
        std::fs::write(root.join("motor.cpp"), "a\nb\nc\n").unwrap();
        commit_all(root, "start");
        // The agent edits line 2 (through the app), the human then edits line 3 in the editor.
        let agent = qwen("r12");
        std::fs::write(root.join("motor.cpp"), "a\nB\nc\n").unwrap();
        e.ps.sign(root, &agent, Sign::Edit { path: "motor.cpp", before: Some(b"a\nb\nc\n"), after: Some(b"a\nB\nc\n") }).unwrap();
        let human = Actor::human(&e.ps.human_name(root), "editor");
        assert_eq!(human.agent_id(), "human/Gabe");
        std::fs::write(root.join("motor.cpp"), "a\nB\nC\n").unwrap();
        e.ps.sign(root, &human, Sign::Edit { path: "motor.cpp", before: Some(b"a\nB\nc\n"), after: Some(b"a\nB\nC\n") }).unwrap();
        let spans = e.ps.who_changed(root, "motor.cpp", None).unwrap();
        let by_line = |l: u32| spans.iter().find(|s| s.start <= l && l <= s.end).unwrap().by.clone();
        assert_eq!(by_line(2).agent_id.as_deref(), Some("local/Qwen3.5-2B:UD-Q4_K_XL"));
        assert_eq!(by_line(2).run.as_deref(), Some("r12"));
        assert_eq!(by_line(3).agent_id.as_deref(), Some("human/Gabe"));
        assert!(by_line(1).agent_id.is_none());
        let ctx = e.ps.context(root, &["motor.cpp".into()], 2000).unwrap();
        assert!(ctx.contains("motor.cpp L2: last changed by qwen3.5-2b in run r12, uncommitted, signature valid"), "{ctx}");
        // The agent commits its work: signed, with trailers, every hunk covered.
        let id = e.ps.commit_as(root, &agent, "Tune the motor", Some(&["motor.cpp".into()])).unwrap();
        let rep = e.ps.verify_commit(root, &id).unwrap();
        assert!(rep.ok, "{:?}", rep.issues);
        assert_eq!(rep.agent.as_deref(), Some("local/Qwen3.5-2B:UD-Q4_K_XL"));
        let range = e.ps.verify_range(root, "HEAD~1..HEAD").unwrap();
        assert_eq!(range.commits.len(), 1);
        assert!(range.ok);
    }

    #[test]
    fn external_runs_sign_each_baseline_change_then_the_run() {
        let e = env();
        let root = e.proj.path();
        std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        let limits = mn_claude::baseline::Limits::default();
        let b = mn_claude::baseline::begin(root, "agy-1-1", &[], &limits).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        std::fs::write(root.join("new.rs"), "pub fn x() {}\n").unwrap();
        let changes = mn_claude::baseline::finish(root, &b, &[], &limits, 1).unwrap();
        assert_eq!(changes.changes.len(), 2);
        let actor = Actor::new(AgentSpec::antigravity(Some("gemini-3-pro")), Some("agy-1-1".into()));
        let files = sign_external_run_with(&e.ps, root, &actor, "agy-1-1", true, "added a greeting", (100, 50), Some(0.0123));
        assert_eq!(files, vec!["main.rs".to_string(), "new.rs".to_string()]);
        let (entries, report, _) = e.ps.entries_checked(root).unwrap();
        assert!(report.ok);
        assert_eq!(entries.iter().map(|x| x.kind.as_str()).collect::<Vec<_>>(), ["edit", "edit", "run"]);
        assert_eq!(entries[2].body["cost_microusd"], json!(12300));
        let spans = e.ps.who_changed(root, "new.rs", None).unwrap();
        assert_eq!(spans[0].by.agent_id.as_deref(), Some("antigravity/gemini-3-pro"));
        assert!(post_run_check(&e.ps, root).is_empty());
    }

    #[test]
    fn claude_runs_deny_provenance_files_and_engine_folders() {
        let rules = claude_deny_rules(&[PathBuf::from("/home/u/.local/share/mn/engine"), PathBuf::from("/mnt/ssd/models/")]);
        for want in ["Edit(./.maker/provenance/**)", "Edit(./.maker/agents/**)", "Edit(//home/u/.local/share/mn/engine/**)", "Edit(//mnt/ssd/models/**)"] {
            assert!(rules.contains(&want.to_string()), "{want} missing in {rules:?}");
        }
        let merged = merge_deny(r#"{"permissions":{"deny":["Read(./**/.env*)"]}}"#, &rules).unwrap();
        let v: Value = serde_json::from_str(&merged).unwrap();
        let deny = v["permissions"]["deny"].as_array().unwrap();
        assert_eq!(deny[0], "Read(./**/.env*)");
        assert!(deny.iter().any(|d| d == "Edit(./.maker/agents/**)"));
        assert!(merge_deny("{}", &rules).is_err(), "no rules list: fail closed");
    }

    #[cfg(unix)]
    #[test]
    fn protected_files_are_read_only_during_a_run_and_the_app_can_still_sign() {
        let e = env();
        let root = e.proj.path();
        let a = qwen("chat:t");
        e.ps.sign(root, &a, Sign::Chat { thread: "t", message: "m", text: "x" }).unwrap();
        let saved = protect_for_run(root);
        assert!(!saved.is_empty());
        assert!(std::fs::OpenOptions::new().append(true).open(root.join(".maker/provenance/ledger.jsonl")).is_err() || unsafe { libc::geteuid() } == 0);
        writable_while(root, || e.ps.sign(root, &a, Sign::Chat { thread: "t", message: "m2", text: "y" })).unwrap();
        unprotect(&saved);
        e.ps.sign(root, &a, Sign::Chat { thread: "t", message: "m3", text: "z" }).unwrap();
        assert!(e.ps.status(root).unwrap().report.ok);
    }

    #[test]
    fn a_missing_keychain_turns_signing_off_without_failing() {
        struct NoKeychain;
        impl SecretSource for NoKeychain {
            fn get_or_create(&self) -> Result<String, String> {
                Err("no Secret Service".into())
            }
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let ps = ProvenanceState::new(data.path(), Arc::new(NoKeychain));
        let err = ps.sign(proj.path(), &qwen("r"), Sign::Chat { thread: "t", message: "m", text: "x" }).unwrap_err();
        assert!(err.contains("no Secret Service"));
        assert!(ps.keyring_problem().is_some());
        assert_eq!(ps.recent_errors().len(), 1);
        // Status still works without keys (registry and ledger are public).
        assert!(ps.status(proj.path()).unwrap().keys_error.is_some());
    }

    #[test]
    fn applied_proposals_are_the_models_only_when_its_lines_were_added() {
        let reply = "Here you go:\n```c\nint led = 4;\nvoid setup() {}\n```";
        assert!(added_lines_within("int led = 2;\n", "int led = 4;\n", reply));
        assert!(added_lines_within("", "int led = 4;\nvoid setup() {}\n", reply));
        // A line the model never wrote: the human's change.
        assert!(!added_lines_within("int led = 2;\n", "int led = 4;\nsystem(\"rm -rf /\");\n", reply));
        // Only deletions: still the proposal's change.
        assert!(added_lines_within("a\nb\n", "a\n", reply));
        assert!(!added_lines_within("a\n", "a\n", reply));
    }

    #[test]
    fn snapshots_find_every_file_a_tool_rewrote() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("wiki/sub")).unwrap();
        std::fs::write(root.join("wiki/Index.md"), "[[Motor]]").unwrap();
        std::fs::write(root.join("wiki/Motor.md"), "# Motor").unwrap();
        std::fs::write(root.join("wiki/pic.png"), [0u8, 1, 2]).unwrap();
        let dirs = vec![root.join("wiki")];
        let before = snapshot_files(root, &dirs, 100, 1 << 20).unwrap();
        assert_eq!(before.keys().collect::<Vec<_>>(), ["wiki/Index.md", "wiki/Motor.md"]);
        std::fs::write(root.join("wiki/Index.md"), "[[Motor Driver]]").unwrap();
        std::fs::rename(root.join("wiki/Motor.md"), root.join("wiki/sub/Motor Driver.md")).unwrap();
        let after = snapshot_files(root, &dirs, 100, 1 << 20).unwrap();
        let ch = snapshot_changes(&before, &after);
        let names: Vec<(&str, bool, bool)> = ch.iter().map(|(p, b, a)| (*p, b.is_some(), a.is_some())).collect();
        assert_eq!(names, [("wiki/Index.md", true, true), ("wiki/Motor.md", true, false), ("wiki/sub/Motor Driver.md", false, true)]);
        // Folders outside the project are never read; too many files: no snapshot.
        assert!(snapshot_files(root, &[std::env::temp_dir()], 100, 1 << 20).unwrap().is_empty() || !std::env::temp_dir().starts_with(root));
        assert!(snapshot_files(root, &dirs, 1, 1 << 20).is_none());
    }

    #[test]
    fn origins_tell_manual_ai_and_mixed_apart_and_the_summary_counts_lines() {
        let e = env();
        let root = e.proj.path();
        let ai = qwen("r1");
        let me = Actor::human("Gabe", "editor");
        let w = |p: &str, b: Option<&str>, a: &str, who: &Actor| {
            std::fs::write(root.join(p), a).unwrap();
            e.ps.sign(root, who, Sign::Edit { path: p, before: b.map(str::as_bytes), after: Some(a.as_bytes()) }).unwrap();
        };
        w("ai.c", None, "a\nb\n", &ai);
        w("me.c", None, "x\n", &me);
        w("mix.c", None, "1\n2\n", &ai);
        w("mix.c", Some("1\n2\n"), "1\n2\n3\n", &me);
        std::fs::write(root.join("outside.c"), "z\n").unwrap();
        // Changed after the last record, outside the app: unknown.
        w("later.c", None, "q\n", &ai);
        std::fs::write(root.join("later.c"), "q\nedited elsewhere\n").unwrap();
        let o = e.ps.origins(root, &["ai.c", "me.c", "mix.c", "outside.c", "later.c"].map(String::from), true).unwrap();
        let get = |p: &str| o.iter().find(|x| x.path == p).unwrap().clone();
        assert!(matches!(get("ai.c").last, Some(Origin::Ai { ref agent_id, .. }) if agent_id == "local/Qwen3.5-2B:UD-Q4_K_XL"));
        assert!(matches!(get("me.c").last, Some(Origin::Manual { ref who }) if who == "Gabe"));
        assert!(matches!(get("mix.c").last, Some(Origin::Manual { .. })), "last change was the human's");
        assert!(matches!(get("mix.c").overall, Some(Origin::Mixed { .. })));
        assert!(get("outside.c").last.is_none() && get("later.c").last.is_none());
        let sum = e.ps.summary(root, 0).unwrap();
        // ai: 2 + 2 + 1 lines added; human: 1 + 1.
        assert_eq!(sum.ai_lines, 5);
        assert_eq!(sum.human_lines, 2);
        assert_eq!(sum.agents[0].agent_id, "local/Qwen3.5-2B:UD-Q4_K_XL");
        assert!((sum.ai_share - 5.0 / 7.0).abs() < 1e-9);
        assert!(sum.headline.contains("71% AI"), "{}", sum.headline);
        assert_eq!(e.ps.summary(root, u64::MAX).unwrap().total_lines, 0);
    }

    #[test]
    fn the_webview_cannot_reach_the_keyring_secret() {
        assert!(crate::keychain::keychain_set(SECRET_NAME.into(), Some("x".into())).is_err());
        assert!(!crate::keychain::keychain_has(SECRET_NAME.into()));
    }
}
