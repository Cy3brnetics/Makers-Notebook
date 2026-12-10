//! The grant ledger: capabilities the user granted *on this machine*.
//!
//! A flow file lists its capabilities so reviews and git diffs show them,
//! but a file alone grants nothing: a flow pulled from git, synced or
//! copied in could claim anything. The effective capabilities are the
//! file's list intersected with this ledger, which lives outside the
//! project (the app data dir) and is keyed by project root and flow id.
//! [`crate::import_flow`] gives imported flows a fresh id, so they can
//! never match an existing entry.

use crate::caps::{Capabilities, Capability};
use crate::model::Flow;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub capabilities: Capabilities,
    /// When the user last granted something.
    pub granted_at_ms: u64,
    /// [`Flow::fingerprint`] at that moment.
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: BTreeMap<String, LedgerEntry>,
}

impl Default for Ledger {
    fn default() -> Self {
        Ledger { schema_version: 1, entries: BTreeMap::new() }
    }
}

impl Ledger {
    pub fn key(project: &str, flow_id: &str) -> String {
        format!("{project}#{flow_id}")
    }

    /// Record a grant made by the user (only call this from a UI path the
    /// user drove, never from model output).
    pub fn grant(&mut self, project: &str, flow: &Flow, cap: Capability, now_ms: u64) {
        let e = self.entries.entry(Self::key(project, &flow.id)).or_insert_with(|| LedgerEntry { capabilities: Capabilities::new(), granted_at_ms: now_ms, fingerprint: String::new() });
        e.capabilities.insert(cap);
        e.granted_at_ms = now_ms;
        e.fingerprint = flow.fingerprint();
    }

    pub fn revoke(&mut self, project: &str, flow: &Flow, cap: &Capability) {
        let key = Self::key(project, &flow.id);
        if let Some(e) = self.entries.get_mut(&key) {
            e.capabilities.remove(cap);
            if e.capabilities.is_empty() {
                self.entries.remove(&key);
            }
        }
    }

    /// Replace the whole set (the panel's "save").
    pub fn set(&mut self, project: &str, flow: &Flow, caps: Capabilities, now_ms: u64) {
        let key = Self::key(project, &flow.id);
        if caps.is_empty() {
            self.entries.remove(&key);
        } else {
            self.entries.insert(key, LedgerEntry { capabilities: caps, granted_at_ms: now_ms, fingerprint: flow.fingerprint() });
        }
    }

    pub fn forget(&mut self, project: &str, flow_id: &str) {
        self.entries.remove(&Self::key(project, flow_id));
    }

    pub fn granted(&self, project: &str, flow_id: &str) -> Capabilities {
        self.entries.get(&Self::key(project, flow_id)).map(|e| e.capabilities.clone()).unwrap_or_default()
    }

    /// What the flow may actually use: its file's list ∩ this machine's grants.
    pub fn effective(&self, project: &str, flow: &Flow) -> Capabilities {
        let mine = self.granted(project, &flow.id);
        flow.capabilities.intersection(&mine).cloned().collect()
    }

    /// The file claims capabilities this machine never granted (pulled,
    /// copied, edited by hand): show them as "requested".
    pub fn requested(&self, project: &str, flow: &Flow) -> Capabilities {
        let mine = self.granted(project, &flow.id);
        flow.capabilities.difference(&mine).cloned().collect()
    }

    /// The flow's behaviour changed since the user last granted something.
    pub fn changed_since_grant(&self, project: &str, flow: &Flow) -> bool {
        self.entries.get(&Self::key(project, &flow.id)).is_some_and(|e| e.fingerprint != flow.fingerprint())
    }

    /// Missing or unreadable file: an empty ledger (nothing granted).
    pub fn load(path: &Path) -> Ledger {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Atomic save (temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::store::write_atomic(path, &crate::json::pretty(&serde_json::to_value(self).map_err(|e| e.to_string())?))
    }
}
