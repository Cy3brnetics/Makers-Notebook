//! The Layer-2 gateway. Every tool call, from any caller, goes through
//! [`Gateway::call`]:
//!
//! 1. tool lookup, 2. schema validation, 3. unattended-session refusal,
//! 4. device safety profile, 5. per-session approval, 6. audit, 7. handler.
//!
//! The handler never runs unless every earlier step passed.

use crate::audit::{self, AuditRecord};
use crate::profile;
use crate::schema;
use crate::tool::*;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const DEFAULT_IDLE: Duration = Duration::from_secs(10 * 60);

/// What the human is asked to approve.
#[derive(Debug, Clone, Serialize)]
pub struct ApprovalRequest {
    pub tool: String,
    pub device: Option<String>,
    pub safety: Safety,
    pub origin: String,
    pub args: Value,
    pub summary: String,
}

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

    pub fn tools(&self) -> Vec<ToolInfo> {
        self.tools.read().unwrap().values().map(|t| t.info()).collect()
    }

    /// Tool definitions for the chat layer (`mn_ai::ChatRequest::tools`).
    pub fn tool_defs(&self) -> Vec<mn_ai::ToolDef> {
        self.tools().iter().map(ToolInfo::to_ai).collect()
    }

    pub fn project_root(&self) -> Option<PathBuf> {
        self.root.lock().unwrap().clone()
    }

    /// Switching (or reopening) a project revokes every approval.
    pub fn set_project(&self, root: Option<PathBuf>) {
        self.approvals.lock().unwrap().clear();
        *self.root.lock().unwrap() = root;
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
            // 5. approval
            let dev_key = device.clone().unwrap_or_default();
            if !self.approved(name, &dev_key) {
                let req = ApprovalRequest {
                    tool: name.to_string(),
                    device: device.clone(),
                    safety: spec.safety,
                    origin: session.origin.clone(),
                    args: args.clone(),
                    summary: rec.args.clone(),
                };
                if !self.approver.request(&req) {
                    return Err(finish(self, rec, ToolError::NotApproved("the user did not approve this tool".into())));
                }
                self.grant(name, device.as_deref());
            }
            // 6. write intent before acting; failure to log stops the call
            let mut intent = rec.clone();
            intent.decision = "approved".into();
            intent.status = "pending".into();
            if let Err(e) = audit::append(r, &intent) {
                return Err(ToolError::Refused(format!("audit log unwritable: {e}")));
            }
        }

        // 7. handler
        let out = (spec.handler)(args);
        rec.decision = if gated { "approved" } else { "allowed" }.into();
        match &out {
            Ok(_) => rec.status = "ok".into(),
            Err(e) => {
                rec.status = "error".into();
                rec.detail = Some(e.to_string());
            }
        }
        let _ = self.log(root.as_deref(), rec);
        out
    }
}
