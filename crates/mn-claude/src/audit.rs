//! Self-hosting roadmap S6: the audit trail of agent runs.
//!
//! `.maker/ai/agent_runs.jsonl`, next to the MCP gateway's
//! `tool_audit.jsonl` and in the same style: append-only, one JSON object
//! per line. The gateway's record is one tool call (tool, arguments,
//! decision); a run does not fit that shape, so runs get this sibling.
//!
//! A line is written when a run ends (`kind: "run"`) and again each time
//! its checks are run afterwards (`kind: "checks"`). Nothing is rewritten.
//! A run cannot edit either log: see `firewall::WRITE_PROTECTED`.

use crate::history::RunRecord;
use crate::permission::Answer;
use crate::verify::{ChecksOutcome, Status as Verified};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_PROMPT: usize = 600;
const MAX_FILES: usize = 200;
const MAX_ANSWERS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckLine {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub errors: u32,
    #[serde(default)]
    pub warnings: u32,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunAudit {
    pub ts_ms: u64,
    /// run | checks
    pub kind: String,
    pub run: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub resumed: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The start of the prompt.
    #[serde(default)]
    pub prompt: String,
    /// ok | error | cancelled
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub duration_ms: u64,
    /// Project files that differ from the run's baseline (or, without a
    /// baseline, the files its edit tools reported).
    #[serde(default)]
    pub files: Vec<String>,
    /// How many files changed; more than are listed when the list was cut.
    #[serde(default)]
    pub files_total: u32,
    /// Permission requests that reached the approval prompt, with the answer.
    #[serde(default)]
    pub permissions: Vec<Answer>,
    /// Actions Claude Code refused without asking (deny rules, not on the allow-list).
    #[serde(default)]
    pub denials: Vec<String>,
    /// Deny rules of the privacy firewall the run started with.
    #[serde(default)]
    pub deny_rules: u32,
    /// Only the app's own MCP bridge was connected.
    #[serde(default)]
    pub strict_mcp: bool,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_usd: Option<f64>,
    /// Checks run after the run (`kind: "checks"`).
    #[serde(default)]
    pub checks: Vec<CheckLine>,
    /// verified | checks_failed | not_verified | no_checks, when checks ran.
    #[serde(default)]
    pub verified: Option<Verified>,
}

pub fn path(root: &Path) -> PathBuf {
    root.join(".maker").join("ai").join("agent_runs.jsonl")
}

fn status_word(s: crate::history::Status) -> &'static str {
    use crate::history::Status::*;
    match s {
        Running => "running",
        Ok => "ok",
        Error => "error",
        Cancelled => "cancelled",
    }
}

/// The record of a finished run. `changed` are the paths that differ from
/// its baseline, when one was taken.
pub fn run_record(rec: &RunRecord, changed: Option<&[String]>, ts_ms: u64) -> RunAudit {
    let all: &[String] = changed.unwrap_or(&rec.files);
    RunAudit {
        ts_ms,
        kind: "run".into(),
        run: rec.id.clone(),
        session_id: rec.session_id.clone(),
        resumed: rec.resumed.clone(),
        model: rec.model.clone(),
        prompt: crate::events::clip(&rec.prompt, MAX_PROMPT),
        outcome: status_word(rec.status).into(),
        error: rec.error.as_deref().map(|e| crate::events::clip(e, MAX_PROMPT)),
        cost_usd: rec.cost_usd,
        turns: rec.turns,
        duration_ms: rec.duration_ms,
        files: all.iter().take(MAX_FILES).cloned().collect(),
        files_total: all.len() as u32,
        permissions: rec.permissions.iter().take(MAX_ANSWERS).cloned().collect(),
        denials: rec.denials.iter().take(MAX_ANSWERS).cloned().collect(),
        deny_rules: rec.deny_rules,
        strict_mcp: rec.strict_mcp,
        max_turns: rec.limits.max_turns,
        max_usd: rec.limits.max_usd,
        checks: Vec::new(),
        verified: None,
    }
}

/// The record of checks run after run `rec`.
pub fn checks_record(rec: &RunRecord, outcome: &ChecksOutcome, verified: Verified) -> RunAudit {
    let mut a = run_record(rec, Some(&[][..]), outcome.finished_ms);
    a.kind = "checks".into();
    a.prompt = String::new();
    a.duration_ms = outcome.finished_ms.saturating_sub(outcome.started_ms);
    (a.cost_usd, a.turns, a.error) = (None, 0, None);
    a.permissions.clear();
    a.denials.clear();
    a.checks = outcome.results.iter().map(|r| CheckLine { id: r.id.clone(), status: r.status.clone(), errors: r.errors, warnings: r.warnings, duration_ms: r.duration_ms }).collect();
    a.verified = Some(verified);
    a
}

pub fn append(root: &Path, rec: &RunAudit) -> std::io::Result<()> {
    let p = path(root);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p)?;
    let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
    line.push('\n');
    f.write_all(line.as_bytes())
}

/// Every record, oldest first. Lines that do not parse are skipped.
pub fn read(root: &Path) -> Vec<RunAudit> {
    let Ok(text) = std::fs::read_to_string(path(root)) else { return Vec::new() };
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// One entry per run for the UI: the run's record with its latest checks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    #[serde(flatten)]
    pub run: RunAudit,
    /// When the checks shown were run.
    pub checks_ms: Option<u64>,
}

/// The newest `limit` runs, newest first.
pub fn entries(records: &[RunAudit], limit: usize) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for r in records {
        match r.kind.as_str() {
            "run" => out.push(Entry { run: r.clone(), checks_ms: None }),
            "checks" => {
                if let Some(e) = out.iter_mut().rev().find(|e| e.run.run == r.run) {
                    e.run.checks = r.checks.clone();
                    e.run.verified = r.verified;
                    e.checks_ms = Some(r.ts_ms);
                }
            }
            _ => {}
        }
    }
    out.reverse();
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Status;
    use crate::verify::CheckBrief;

    fn finished() -> RunRecord {
        let mut r = RunRecord::new("run-1".into(), &"p".repeat(MAX_PROMPT + 40), Some("old-session".into()), 1_000);
        r.session_id = Some("sess".into());
        r.model = Some("claude-x".into());
        r.status = Status::Ok;
        (r.turns, r.duration_ms, r.cost_usd) = (6, 24_000, Some(0.19));
        r.files = vec!["src/a.ts".into()];
        r.denials = vec!["Read: .env".into()];
        r.permissions = vec![Answer { ts_ms: 1_500, tool: "Bash".into(), summary: "npm install".into(), allowed: false }];
        (r.deny_rules, r.strict_mcp) = (88, true);
        r.limits = crate::budget::RunLimits { max_turns: Some(40), max_usd: Some(2.0) };
        r
    }

    #[test]
    fn a_run_record_holds_what_the_roadmap_asks_for() {
        let changed = vec!["src/a.ts".to_string(), "notes.md".to_string()];
        let a = run_record(&finished(), Some(&changed), 30_000);
        assert_eq!((a.kind.as_str(), a.run.as_str(), a.outcome.as_str()), ("run", "run-1", "ok"));
        assert!(a.prompt.ends_with("(40 more characters)"));
        assert_eq!((a.session_id.as_deref(), a.resumed.as_deref(), a.model.as_deref()), (Some("sess"), Some("old-session"), Some("claude-x")));
        assert_eq!((a.files.clone(), a.files_total), (changed, 2));
        assert_eq!(a.permissions[0].summary, "npm install");
        assert!(!a.permissions[0].allowed);
        assert_eq!((a.cost_usd, a.turns, a.duration_ms), (Some(0.19), 6, 24_000));
        assert_eq!((a.deny_rules, a.strict_mcp, a.max_turns, a.max_usd), (88, true, Some(40), Some(2.0)));
        // Without a baseline the edit tools' own list is used.
        assert_eq!(run_record(&finished(), None, 1).files, ["src/a.ts"]);
        // A long list is cut, and says how long it was.
        let many: Vec<String> = (0..MAX_FILES + 9).map(|i| format!("f{i}")).collect();
        let a = run_record(&finished(), Some(&many), 1);
        assert_eq!((a.files.len(), a.files_total as usize), (MAX_FILES, MAX_FILES + 9));
    }

    #[test]
    fn the_log_is_append_only_and_checks_join_their_run() {
        let d = tempfile::tempdir().unwrap();
        assert!(read(d.path()).is_empty());
        let rec = finished();
        append(d.path(), &run_record(&rec, None, 30_000)).unwrap();
        let mut second = finished();
        second.id = "run-2".into();
        second.status = Status::Cancelled;
        append(d.path(), &run_record(&second, None, 40_000)).unwrap();
        let brief = |id: &str, status: &str| CheckBrief { id: id.into(), label: String::new(), status: status.into(), errors: 2, warnings: 1, duration_ms: 900, diagnostics: Vec::new(), error: None };
        let failed = ChecksOutcome { started_ms: 50_000, finished_ms: 51_000, fingerprint: "f".into(), results: vec![brief("test", "failed")] };
        append(d.path(), &checks_record(&rec, &failed, Verified::ChecksFailed)).unwrap();
        let passed = ChecksOutcome { started_ms: 60_000, finished_ms: 62_000, fingerprint: "f".into(), results: vec![brief("test", "passed")] };
        append(d.path(), &checks_record(&rec, &passed, Verified::Verified)).unwrap();
        // A damaged line does not hide the rest.
        std::fs::OpenOptions::new().append(true).open(path(d.path())).unwrap().write_all(b"{half\n").unwrap();

        assert!(path(d.path()).ends_with(".maker/ai/agent_runs.jsonl"));
        let all = read(d.path());
        assert_eq!(all.iter().map(|r| r.kind.as_str()).collect::<Vec<_>>(), ["run", "run", "checks", "checks"]);
        assert_eq!(all[2].checks[0], CheckLine { id: "test".into(), status: "failed".into(), errors: 2, warnings: 1, duration_ms: 900 });
        assert!(all[2].prompt.is_empty() && all[2].cost_usd.is_none());

        let e = entries(&all, 10);
        assert_eq!(e.iter().map(|e| e.run.run.as_str()).collect::<Vec<_>>(), ["run-2", "run-1"]);
        assert_eq!((e[0].run.outcome.as_str(), e[0].checks_ms, e[0].run.verified), ("cancelled", None, None));
        // The latest checks of a run are the ones shown.
        assert_eq!((e[1].checks_ms, e[1].run.verified, e[1].run.checks[0].status.as_str()), (Some(62_000), Some(Verified::Verified), "passed"));
        assert_eq!(e[1].run.cost_usd, Some(0.19));
        assert_eq!(entries(&all, 1).len(), 1);
        let v = serde_json::to_value(&e[1]).unwrap();
        assert_eq!((v["run"].as_str(), v["verified"].as_str(), v["checks_ms"].as_u64()), (Some("run-1"), Some("verified"), Some(62_000)));
    }

    #[test]
    fn records_written_by_an_older_version_still_load() {
        let r: RunAudit = serde_json::from_str(r#"{"ts_ms":1,"kind":"run","run":"r"}"#).unwrap();
        assert_eq!((r.turns, r.files_total, r.verified), (0, 0, None));
    }
}
