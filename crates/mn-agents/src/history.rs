//! Runs of any agent, remembered per project in
//! `.maker/cache/agent-runs.json` (git-ignored, safe to delete). Claude Code
//! runs started from its own column stay in `claude-runs.json`.

use crate::backend::AgentRef;
use crate::outcome_status;
use crate::result::RunSummary;
use crate::roles::Role;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_RUNS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Ok,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRunRecord {
    pub id: String,
    pub agent: AgentRef,
    #[serde(default)]
    pub role: Option<Role>,
    /// The user's request (not the whole brief), clipped.
    pub task: String,
    pub status: RunStatus,
    pub started_ms: u64,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    #[serde(default)]
    pub summary: RunSummary,
    /// Files that differ from the run's baseline; `None` without one.
    #[serde(default)]
    pub changed: Option<Vec<String>>,
    #[serde(default)]
    pub unrestricted: bool,
    /// Why this agent (fallback note from routing).
    #[serde(default)]
    pub note: Option<String>,
    /// Chat thread the run belongs to, if started from the chat.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// The project's checks run after this run (ClaudeVerify), when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<mn_claude::verify::ChecksOutcome>,
    /// A reviewer run's reply parsed as findings (the run card lists them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<crate::roles::Findings>,
}

impl AgentRunRecord {
    pub fn new(id: &str, agent: AgentRef, role: Option<Role>, task: &str, started_ms: u64) -> Self {
        AgentRunRecord {
            id: id.to_string(),
            agent,
            role,
            task: crate::event::clip(task, 4_000),
            status: RunStatus::Running,
            started_ms,
            finished_ms: None,
            summary: RunSummary::default(),
            changed: None,
            unrestricted: false,
            note: None,
            thread_id: None,
            checks: None,
            findings: None,
        }
    }

    pub fn finish(&mut self, out: &crate::runner::RunOutcome, now_ms: u64) {
        self.summary = out.summary.clone();
        self.changed = out.changed.clone();
        self.finished_ms = Some(now_ms);
        self.status = outcome_status(out);
        self.findings = if self.status == RunStatus::Ok { crate::roles::reviewer_findings(self.role, &self.summary.text) } else { None };
    }
}

/// The same run as a Claude Code run record, so the existing review and
/// verify commands (`claude_run_*`, `claude_verification`, which look runs
/// up by id) and `ClaudeReview.svelte` can serve every agent's runs.
pub fn to_claude_record(r: &AgentRunRecord) -> mn_claude::history::RunRecord {
    let mut c = mn_claude::history::RunRecord::new(r.id.clone(), &r.task, None, r.started_ms);
    c.status = match r.status {
        RunStatus::Running => mn_claude::history::Status::Running,
        RunStatus::Ok => mn_claude::history::Status::Ok,
        RunStatus::Error => mn_claude::history::Status::Error,
        RunStatus::Cancelled => mn_claude::history::Status::Cancelled,
    };
    c.session_id = r.summary.session_id.clone();
    c.finished_ms = r.finished_ms;
    c.turns = r.summary.turns;
    c.duration_ms = r.summary.duration_ms;
    c.cost_usd = r.summary.cost_usd;
    c.model = Some(if r.summary.model.is_empty() { r.agent.to_string() } else { r.summary.model.clone() });
    c.result = crate::event::clip(r.summary.text.trim(), 8_000);
    c.error = r.summary.error.as_ref().map(|e| e.1.clone());
    c.files = r.summary.files.clone();
    c.changed = r.changed.as_ref().map(|c| c.len() as u32);
    c.checks = r.checks.clone();
    c
}

pub fn file(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("agent-runs.json")
}

pub fn load(root: &Path) -> Vec<AgentRunRecord> {
    let mut runs: Vec<AgentRunRecord> = std::fs::read(file(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // A run still "running" in the file belongs to an app that closed.
    for r in runs.iter_mut().filter(|r| r.status == RunStatus::Running) {
        r.status = RunStatus::Error;
        r.summary.error.get_or_insert((crate::event::ErrorKind::Crash, "The app closed while this run was in progress.".into()));
    }
    runs
}

/// Newest first, at most [`MAX_RUNS`].
pub fn upsert(runs: &mut Vec<AgentRunRecord>, rec: AgentRunRecord) {
    runs.retain(|r| r.id != rec.id);
    runs.insert(0, rec);
    runs.truncate(MAX_RUNS);
}

pub fn save(root: &Path, runs: &[AgentRunRecord]) -> std::io::Result<()> {
    let path = file(root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(runs).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut runs = Vec::new();
        for i in 0..(MAX_RUNS + 5) {
            upsert(&mut runs, AgentRunRecord::new(&format!("agy-{i}"), "antigravity".parse().unwrap(), Some(Role::Coder), "x", i as u64));
        }
        assert_eq!(runs.len(), MAX_RUNS);
        assert_eq!(runs[0].id, format!("agy-{}", MAX_RUNS + 4));
        save(dir.path(), &runs).unwrap();
        let back = load(dir.path());
        assert_eq!(back.len(), MAX_RUNS);
        assert_eq!(back[0].status, RunStatus::Error, "a run left running is closed on load");
        assert!(load(&dir.path().join("none")).is_empty());
        let mut r = back[0].clone();
        r.status = RunStatus::Ok;
        r.changed = Some(vec!["a".into(), "b".into()]);
        let c = to_claude_record(&r);
        assert_eq!((c.id.as_str(), c.status, c.changed, c.model.as_deref()), (r.id.as_str(), mn_claude::history::Status::Ok, Some(2), Some("antigravity")));
    }
}
