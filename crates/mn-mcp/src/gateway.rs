//! The Layer-2 gateway. Every tool call, from any caller, goes through
//! [`Gateway::call`]:
//!
//! 1. tool lookup and the user's tool controls (off, read-only session, rate limit),
//! 2. schema validation,
//! 3. unattended-session refusal,
//! 4. device safety profile,
//! 5. approval (per call, once per session, or none, by the tool's mode),
//! 6. audit,
//! 7. handler,
//! 8. result size cap.
//!
//! The handler never runs unless every earlier step passed.

use crate::audit::{self, AuditRecord};
use crate::controls::{self, ControlsPatch, ModeChange, ModeTarget, ToolControls, ToolMode};
use crate::profile;
use crate::schema;
use crate::tool::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const DEFAULT_IDLE: Duration = Duration::from_secs(10 * 60);

/// What the human is asked to approve.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub tool: String,
    pub device: Option<String>,
    pub safety: Safety,
    pub origin: String,
    pub args: Value,
    pub summary: String,
    /// Why this prompt is shown although the tool would normally not ask
    /// (e.g. untrusted web content is in the conversation).
    #[serde(default)]
    pub reason: Option<String>,
}

/// Per-call options for [`Gateway::call_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallOpts {
    /// Ask the user for this call even when the tool is in `allow` mode or
    /// has a remembered approval. The answer is not remembered. Read-only
    /// tools in `allow` mode are not affected.
    pub force_approval: bool,
    /// Shown in the approval prompt ([`ApprovalRequest::reason`]).
    pub reason: Option<String>,
}

const RATE_WINDOW: Duration = Duration::from_secs(60);

/// Implemented by the UI. Blocks until the human answers; any failure to
/// ask (no UI, timeout) must return `false`.
pub trait Approver: Send + Sync {
    fn request(&self, req: &ApprovalRequest) -> bool;
}

/// Approver for processes with no UI: everything is declined.
pub struct DenyAll;
impl Approver for DenyAll {
    fn request(&self, _: &ApprovalRequest) -> bool {
        false
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalInfo {
    pub tool: String,
    pub device: Option<String>,
    pub expires_in_secs: u64,
}

pub struct Gateway {
    tools: RwLock<BTreeMap<String, Arc<ToolSpec>>>,
    approver: Arc<dyn Approver>,
    root: Mutex<Option<PathBuf>>,
    /// (tool, device) -> last use.
    approvals: Mutex<HashMap<(String, String), Instant>>,
    idle: Duration,
    controls: RwLock<ToolControls>,
    /// Start times of the calls in the last minute (rate limit).
    recent: Mutex<VecDeque<Instant>>,
}

impl Gateway {
    pub fn new(approver: Arc<dyn Approver>) -> Self {
        Self::with_idle(approver, DEFAULT_IDLE)
    }

    pub fn with_idle(approver: Arc<dyn Approver>, idle: Duration) -> Self {
        Self {
            tools: RwLock::new(BTreeMap::new()),
            approver,
            root: Mutex::new(None),
            approvals: Mutex::new(HashMap::new()),
            idle,
            controls: RwLock::new(ToolControls::default()),
            recent: Mutex::new(VecDeque::new()),
        }
    }

    pub fn register(&self, spec: ToolSpec) {
        self.tools.write().unwrap().insert(spec.name.clone(), Arc::new(spec));
    }

    /// Remove every tool whose name starts with `prefix`; returns the count.
    pub fn unregister_prefix(&self, prefix: &str) -> usize {
        let mut t = self.tools.write().unwrap();
        let before = t.len();
        t.retain(|k, _| !k.starts_with(prefix));
        before - t.len()
    }

    /// Every registered tool (including ones turned off), with its group and
    /// effective mode. For the settings UI.
    pub fn tools(&self) -> Vec<ToolInfo> {
        let c = self.controls.read().unwrap();
        self.tools
            .read()
            .unwrap()
            .values()
            .map(|t| {
                let mut i = t.info();
                i.mode = c.mode_for(&t.name, &t.group, t.mode_safety());
                i
            })
            .collect()
    }

    /// The tools a model may see: not turned off and, in a read-only
    /// session, read-only.
    pub fn enabled_tools(&self) -> Vec<ToolInfo> {
        let ro = self.controls.read().unwrap().read_only_session;
        self.tools().into_iter().filter(|t| t.mode != ToolMode::Off && (!ro || t.safety == Safety::ReadOnly || t.group == controls::INTERNAL_GROUP)).collect()
    }

    /// Tool definitions for the chat layer (`mn_ai::ChatRequest::tools`).
    /// Tools the user turned off are omitted, so the model never sees them.
    pub fn tool_defs(&self) -> Vec<mn_ai::ToolDef> {
        self.enabled_tools().iter().map(ToolInfo::to_ai).collect()
    }

    // ------------------------------------------------------------ controls

    pub fn controls(&self) -> ToolControls {
        self.controls.read().unwrap().clone()
    }

    /// Re-read `.maker/ai/tools.json` of the open project.
    pub fn reload_controls(&self) {
        let c = self.project_root().map(|r| self.clamped(ToolControls::load(&r))).unwrap_or_default();
        *self.controls.write().unwrap() = c;
    }

    /// Tighten stored per-tool modes that a known tool cannot have.
    fn clamped(&self, mut c: ToolControls) -> ToolControls {
        let tools = self.tools.read().unwrap();
        for (name, mode) in c.modes.iter_mut() {
            if let Some(t) = tools.get(name) {
                *mode = controls::clamp(t.mode_safety(), &t.group, *mode).0;
            }
        }
        c
    }

    fn store(&self, c: ToolControls) -> Result<ToolControls, String> {
        if let Some(r) = self.project_root() {
            c.save(&r).map_err(|e| format!("cannot save {}: {e}", controls::path(&r).display()))?;
        }
        *self.controls.write().unwrap() = c.clone();
        Ok(c)
    }

    /// Change the scalar controls and save them. Without an open project the
    /// change lasts until one is opened.
    pub fn update_controls(&self, patch: &ControlsPatch) -> Result<ToolControls, String> {
        let mut c = self.controls();
        c.apply(patch)?;
        self.store(c)
    }

    /// Set (or with `None`, clear) the mode of one tool or of a group, and
    /// save. A mode the tool cannot have is tightened; the reason is returned.
    pub fn set_mode(&self, target: ModeTarget, name: &str, mode: Option<ToolMode>) -> Result<ModeChange, String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err("name a tool or a group".into());
        }
        if name == controls::INTERNAL_GROUP || self.tools.read().unwrap().get(name).is_some_and(|t| t.group == controls::INTERNAL_GROUP) {
            return Err("this tool is part of the app and has no mode".into());
        }
        let mut c = self.controls();
        let mut change = ModeChange { mode, reason: None };
        match target {
            ModeTarget::Tool => {
                if let (Some(m), Some(t)) = (mode, self.tools.read().unwrap().get(name)) {
                    let (m2, why) = controls::clamp(t.mode_safety(), &t.group, m);
                    change = ModeChange { mode: Some(m2), reason: why };
                }
                match change.mode {
                    Some(m) => c.modes.insert(name.to_string(), m),
                    None => c.modes.remove(name),
                };
            }
            ModeTarget::Group => {
                if let Some(m) = mode {
                    let tightened = self.tools.read().unwrap().values().filter(|t| t.group == name && controls::clamp(t.mode_safety(), &t.group, m).0 != m).count();
                    if tightened > 0 {
                        change.reason = Some(format!(
                            "{tightened} tool(s) in this group keep asking: only read-only tools and project file edits can run without asking, and tools that drive a physical output ask every time"
                        ));
                    }
                }
                match mode {
                    Some(m) => c.groups.insert(name.to_string(), m),
                    None => c.groups.remove(name),
                };
            }
        }
        self.store(c)?;
        Ok(change)
    }

    /// Record a call in the sliding window; false when the limit is reached.
    fn rate_ok(&self, limit: u32) -> bool {
        if limit == 0 {
            return true;
        }
        let mut q = self.recent.lock().unwrap();
        let now = Instant::now();
        while q.front().is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW) {
            q.pop_front();
        }
        if q.len() >= limit as usize {
            return false;
        }
        q.push_back(now);
        true
    }

    pub fn project_root(&self) -> Option<PathBuf> {
        self.root.lock().unwrap().clone()
    }

    /// Switching (or reopening) a project revokes every approval and loads
    /// that project's tool controls.
    pub fn set_project(&self, root: Option<PathBuf>) {
        self.approvals.lock().unwrap().clear();
        *self.root.lock().unwrap() = root;
        self.reload_controls();
    }

    /// Human pre-grant from the UI (same scope and expiry as an answered prompt).
    pub fn grant(&self, tool: &str, device: Option<&str>) {
        self.approvals.lock().unwrap().insert((tool.to_string(), device.unwrap_or("").to_string()), Instant::now());
    }

    /// Revoke matching approvals (`None` = wildcard). Returns how many.
    pub fn revoke(&self, tool: Option<&str>, device: Option<&str>) -> usize {
        let mut a = self.approvals.lock().unwrap();
        let before = a.len();
        a.retain(|(t, d), _| !(tool.is_none_or(|x| x == t) && device.is_none_or(|x| x == d)));
        before - a.len()
    }

    pub fn approvals(&self) -> Vec<ApprovalInfo> {
        let mut a = self.approvals.lock().unwrap();
        a.retain(|_, t| t.elapsed() < self.idle);
        let mut v: Vec<_> = a
            .iter()
            .map(|((t, d), at)| ApprovalInfo {
                tool: t.clone(),
                device: (!d.is_empty()).then(|| d.clone()),
                expires_in_secs: self.idle.saturating_sub(at.elapsed()).as_secs(),
            })
            .collect();
        v.sort_by(|a, b| (&a.tool, &a.device).cmp(&(&b.tool, &b.device)));
        v
    }

    /// True (and refreshes the idle timer) when a live approval exists.
    fn approved(&self, tool: &str, device: &str) -> bool {
        let mut a = self.approvals.lock().unwrap();
        let key = (tool.to_string(), device.to_string());
        match a.get(&key) {
            Some(t) if t.elapsed() < self.idle => {
                a.insert(key, Instant::now());
                true
            }
            Some(_) => {
                a.remove(&key);
                false
            }
            None => false,
        }
    }

    pub fn audit_log(&self, limit: usize) -> Vec<AuditRecord> {
        self.project_root().map(|r| audit::read(&r, limit)).unwrap_or_default()
    }

    fn log(&self, root: Option<&Path>, rec: AuditRecord) -> std::io::Result<()> {
        match root {
            Some(r) => audit::append(r, &rec),
            None => Ok(()),
        }
    }

    pub fn call(&self, session: &Session, name: &str, args: Value) -> Result<Value, ToolError> {
        self.call_with(session, name, args, &CallOpts::default())
    }

    /// [`Gateway::call`] with per-call options (see [`CallOpts`]).
    pub fn call_with(&self, session: &Session, name: &str, args: Value, opts: &CallOpts) -> Result<Value, ToolError> {
        let root = self.project_root();
        let spec = self.tools.read().unwrap().get(name).cloned();
        let mut rec = AuditRecord {
            ts_ms: audit::now_ms(),
            tool: name.to_string(),
            origin: session.origin.clone(),
            device: None,
            args: audit::summarize(&args),
            decision: String::new(),
            status: "not_run".into(),
            detail: None,
        };
        let finish = |this: &Self, mut rec: AuditRecord, e: ToolError| -> ToolError {
            rec.decision = e.decision().to_string();
            rec.detail = Some(e.to_string());
            let _ = this.log(root.as_deref(), rec);
            e
        };

        let Some(spec) = spec else {
            return Err(finish(self, rec, ToolError::UnknownTool(name.to_string())));
        };
        // 1b. the user's tool controls
        let internal = spec.group == controls::INTERNAL_GROUP;
        let (mode, read_only_session, rate, max_result) = {
            let c = self.controls.read().unwrap();
            (c.mode_for(name, &spec.group, spec.mode_safety()), c.read_only_session, c.max_calls_per_minute, c.max_result_bytes)
        };
        if mode == ToolMode::Off {
            return Err(finish(self, rec, ToolError::Refused(format!("the tool \"{name}\" is turned off in the AI tool settings"))));
        }
        if !internal {
            if read_only_session && spec.safety != Safety::ReadOnly {
                return Err(finish(self, rec, ToolError::Refused(format!("read-only session: \"{name}\" changes things, and the user allowed only tools that read"))));
            }
            if !self.rate_ok(rate) {
                return Err(finish(self, rec, ToolError::Refused(format!("rate limit: more than {rate} tool calls in a minute; wait before calling again"))));
            }
        }
        // 2. schema
        if let Err(errs) = schema::validate(&spec.input_schema, &args) {
            return Err(finish(self, rec, ToolError::InvalidArgs(errs)));
        }
        let device: Option<String> = match &spec.device {
            DeviceRef::None => None,
            DeviceRef::Arg(a) => args.get(a).and_then(Value::as_str).map(str::to_string),
            DeviceRef::Fixed(f) => Some(f.clone()),
        };
        rec.device = device.clone();
        let gated = spec.safety != Safety::ReadOnly;

        if gated {
            // 3. no unattended state change or actuation
            if session.unattended {
                return Err(finish(
                    self,
                    rec,
                    ToolError::Refused(format!(
                        "{:?} tool \"{name}\" cannot run from an unattended session ({})",
                        spec.safety, session.origin
                    )),
                ));
            }
            // Fail closed: gated calls must be auditable.
            let Some(r) = root.as_deref() else {
                return Err(finish(self, rec, ToolError::Refused("no project is open, so the call cannot be audited".into())));
            };
            // 4. device profile
            if let Some(dev) = &device {
                match profile::load(r, dev) {
                    Err(e) => return Err(finish(self, rec, ToolError::Refused(format!("unreadable device profile: {e}")))),
                    Ok(Some(p)) => {
                        if let Err(e) = profile::check(&p, name, &args, &spec.limits, spec.safety == Safety::Actuating) {
                            return Err(finish(self, rec, ToolError::Refused(e)));
                        }
                    }
                    Ok(None) if spec.safety == Safety::Actuating => {
                        return Err(finish(
                            self,
                            rec,
                            ToolError::Refused(format!("no safety profile for device \"{dev}\" (.maker/devices/{dev}.json)")),
                        ));
                    }
                    Ok(None) => {}
                }
            } else if spec.safety == Safety::Actuating {
                return Err(finish(self, rec, ToolError::Refused("actuating tool has no device to check".into())));
            }
        }

        // 5. approval, by mode. A forced prompt ignores a remembered grant
        // and is not remembered itself.
        let dev_key = device.clone().unwrap_or_default();
        let prompt = match mode {
            ToolMode::Off => unreachable!("refused above"),
            ToolMode::Allow => opts.force_approval && gated,
            ToolMode::Ask => true,
            ToolMode::AskOnce => opts.force_approval || !self.approved(name, &dev_key),
        };
        if prompt {
            if session.unattended {
                return Err(finish(
                    self,
                    rec,
                    ToolError::Refused(format!("\"{name}\" needs the user's approval, and nobody is present in an unattended session ({})", session.origin)),
                ));
            }
            let req = ApprovalRequest {
                tool: name.to_string(),
                device: device.clone(),
                safety: spec.safety,
                origin: session.origin.clone(),
                args: args.clone(),
                summary: spec.describe.as_ref().and_then(|f| f(&args)).unwrap_or_else(|| rec.args.clone()),
                reason: opts.reason.clone().filter(|_| opts.force_approval),
            };
            if !self.approver.request(&req) {
                return Err(finish(self, rec, ToolError::NotApproved("the user did not approve this tool".into())));
            }
            if mode == ToolMode::AskOnce && !opts.force_approval {
                self.grant(name, device.as_deref());
            }
        }
        let decision = if prompt || (gated && mode != ToolMode::Allow) { "approved" } else { "allowed" };
        if gated {
            // 6. write intent before acting; failure to log stops the call
            let r = root.as_deref().expect("checked above");
            let mut intent = rec.clone();
            intent.decision = decision.into();
            intent.status = "pending".into();
            if let Err(e) = audit::append(r, &intent) {
                return Err(ToolError::Refused(format!("audit log unwritable: {e}")));
            }
        }

        // 7. handler
        let out = (spec.handler)(args);
        rec.decision = decision.into();
        match &out {
            Ok(_) => rec.status = "ok".into(),
            Err(e) => {
                rec.status = "error".into();
                rec.detail = Some(e.to_string());
            }
        }
        let _ = self.log(root.as_deref(), rec);
        // 8. a result can never flood the caller's context
        out.map(|v| controls::cap_result(v, max_result))
    }
}
