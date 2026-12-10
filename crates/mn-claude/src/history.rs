//! What the app remembers about a run, and the compact per-project history
//! in `.maker/cache/claude-runs.json` (git-ignored, safe to delete).

use crate::events::{clip, Event};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// Runs kept per project.
pub const MAX_RUNS: usize = 50;
const MAX_PROMPT: usize = 4_000;
const MAX_RESULT: usize = 8_000;
/// Tools that write a file named in their input.
const EDIT_TOOLS: [(&str, &str); 4] = [("Edit", "file_path"), ("Write", "file_path"), ("MultiEdit", "file_path"), ("NotebookEdit", "notebook_path")];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Ok,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// App-side id (the session id is not known until the first event).
    pub id: String,
    pub prompt: String,
    /// Claude Code session, for "continue this session".
    #[serde(default)]
    pub session_id: Option<String>,
    /// Session this run continued, if any.
    #[serde(default)]
    pub resumed: Option<String>,
    pub status: Status,
    pub started_ms: u64,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    /// Final answer (Markdown), clipped.
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub error: Option<String>,
    /// Project-relative files a file-editing tool changed, in first-edit order.
    #[serde(default)]
    pub files: Vec<String>,
    /// Actions Claude Code refused for lack of permission, e.g. `Bash: npm install`.
    #[serde(default)]
    pub denials: Vec<String>,
    /// True when permission requests went to the app's approval prompt.
    #[serde(default)]
    pub asked: bool,
    /// Files that differ from the run's baseline (`baseline.rs`), however
    /// they were changed. `None` when no baseline was recorded.
    #[serde(default)]
    pub changed: Option<u32>,
    /// Requests that reached the app's approval prompt, with the answer.
    #[serde(default)]
    pub permissions: Vec<crate::permission::Answer>,
    /// Deny rules of the privacy firewall the run started with.
    #[serde(default)]
    pub deny_rules: u32,
    /// Only the app's own MCP bridge was connected (`--strict-mcp-config`).
    #[serde(default)]
    pub strict_mcp: bool,
    /// The turn and cost limits the run started with.
    #[serde(default)]
    pub limits: crate::budget::RunLimits,
    /// Set when the runner stopped the run for passing its cost limit.
    #[serde(default)]
    pub over_budget: Option<String>,
    /// The project's checks as last run after this run (`verify.rs`).
    #[serde(default)]
    pub checks: Option<crate::verify::ChecksOutcome>,
}

impl RunRecord {
    pub fn new(id: String, prompt: &str, resumed: Option<String>, started_ms: u64) -> Self {
        Self {
            id,
            prompt: clip(prompt, MAX_PROMPT),
            session_id: None,
            resumed,
            status: Status::Running,
            started_ms,
            finished_ms: None,
            turns: 0,
            duration_ms: 0,
            cost_usd: None,
            model: None,
            result: String::new(),
            error: None,
            files: Vec::new(),
            denials: Vec::new(),
            asked: false,
            changed: None,
            permissions: Vec::new(),
            deny_rules: 0,
            strict_mcp: false,
            limits: Default::default(),
            over_budget: None,
            checks: None,
        }
    }
}

/// `file` as a project-relative path with `/` separators, or `None` when it
/// is outside `root`. Purely lexical: the file may not exist any more.
pub fn rel_path(root: &Path, file: &str) -> Option<String> {
    let p = Path::new(file);
    let abs: PathBuf = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
    let mut norm = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                norm.pop();
            }
            other => norm.push(other),
        }
    }
    let rel = norm.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The project file a file-editing tool call is about to write, if any.
pub fn edit_target(root: &Path, tool: &str, input: &serde_json::Value) -> Option<String> {
    let (_, key) = EDIT_TOOLS.iter().find(|(n, _)| *n == tool)?;
    input.get(*key).and_then(|v| v.as_str()).and_then(|f| rel_path(root, f))
}

/// Why the CLI ended a run with an error result and no text of its own.
pub fn stop_reason(subtype: &str, limits: &crate::budget::RunLimits) -> String {
    match subtype {
        "error_max_turns" => match limits.max_turns {
            Some(n) => format!("Stopped: the run reached its limit of {n} turns. A follow-up continues the session."),
            None => "Stopped: the run reached its turn limit.".to_string(),
        },
        "error_max_budget_usd" => match limits.max_usd {
            Some(c) => format!("Stopped: the run reached its cost limit of ${c:.2}. A follow-up continues the session."),
            None => "Stopped: the run reached its cost limit.".to_string(),
        },
        "" | "error" | "error_during_execution" => "Claude Code reported an error".to_string(),
        other => format!("Claude Code stopped ({})", other.replace('_', " ")),
    }
}

/// Folds a run's events into its record.
pub struct Tracker {
    pub record: RunRecord,
    root: PathBuf,
    /// tool_use id -> project path, until the result says it worked.
    pending: HashMap<String, String>,
    saw_result: bool,
}

impl Tracker {
    pub fn new(record: RunRecord, root: &Path) -> Self {
        Self { record, root: root.to_path_buf(), pending: HashMap::new(), saw_result: false }
    }

    /// True once the CLI printed its final `result` line.
    pub fn saw_result(&self) -> bool {
        self.saw_result
    }

    /// Update the record. Returns the project path when this event completes
    /// a successful file edit (the UI reloads that file).
    pub fn apply(&mut self, ev: &Event) -> Option<String> {
        let r = &mut self.record;
        match ev {
            Event::Init { session_id, model, .. } => {
                if !session_id.is_empty() {
                    r.session_id = Some(session_id.clone());
                }
                if !model.is_empty() {
                    r.model = Some(model.clone());
                }
            }
            Event::ToolUse { id, name, input, .. } => {
                if let Some(p) = edit_target(&self.root, name, input) {
                    self.pending.insert(id.clone(), p);
                }
            }
            Event::ToolResult { id, is_error, .. } => {
                if let Some(p) = self.pending.remove(id) {
                    if !*is_error {
                        if !r.files.contains(&p) {
                            r.files.push(p.clone());
                        }
                        return Some(p);
                    }
                }
            }
            Event::Result { session_id, subtype, is_error, text, turns, duration_ms, cost_usd, denials } => {
                self.saw_result = true;
                if !session_id.is_empty() {
                    r.session_id = Some(session_id.clone());
                }
                r.turns = *turns;
                r.duration_ms = *duration_ms;
                r.cost_usd = *cost_usd;
                r.denials = denials.iter().map(|d| format!("{}: {}", d.tool, crate::permission::summarize(&d.tool, &d.input))).collect();
                if *is_error {
                    r.status = Status::Error;
                    r.error = Some(if text.is_empty() { stop_reason(subtype, &r.limits) } else { clip(text, 2_000) });
                } else {
                    r.status = Status::Ok;
                    r.result = clip(text, MAX_RESULT);
                }
            }
            _ => {}
        }
        None
    }

    /// Close the record when the process has exited. `cancelled` wins over
    /// everything; a run that ended without a result line is an error.
    pub fn finish(&mut self, now_ms: u64, cancelled: bool, exit_ok: bool, stderr_tail: &str) {
        let r = &mut self.record;
        r.finished_ms = Some(now_ms);
        if r.duration_ms == 0 {
            r.duration_ms = now_ms.saturating_sub(r.started_ms);
        }
        if cancelled {
            r.status = Status::Cancelled;
            r.error = None;
        } else if !self.saw_result {
            r.status = Status::Error;
            let tail = stderr_tail.trim();
            r.error = Some(clip(if tail.is_empty() { if exit_ok { "Claude Code ended without a result" } else { "Claude Code exited with an error" } } else { tail }, 2_000));
        }
    }
}

pub fn file(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("claude-runs.json")
}

/// Newest first. A missing or damaged file is an empty history. Runs still
/// marked running belong to an app that is gone.
pub fn load(root: &Path) -> Vec<RunRecord> {
    let mut runs: Vec<RunRecord> = std::fs::read(file(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    for r in &mut runs {
        if r.status == Status::Running {
            r.status = Status::Error;
            r.error = Some("The app closed before this run finished.".into());
        }
    }
    runs.truncate(MAX_RUNS);
    runs
}

/// Insert or replace by id, keep newest first and at most [`MAX_RUNS`].
pub fn upsert(runs: &mut Vec<RunRecord>, rec: RunRecord) {
    match runs.iter_mut().find(|r| r.id == rec.id) {
        Some(slot) => *slot = rec,
        None => runs.insert(0, rec),
    }
    runs.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
    runs.truncate(MAX_RUNS);
}

/// Write through a temp file so a crash never leaves half a history.
pub fn save(root: &Path, runs: &[RunRecord]) -> std::io::Result<()> {
    let path = file(root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(runs).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::parse_line;

    const EDIT: &str = include_str!("../testdata/edit.jsonl");
    const DENIED: &str = include_str!("../testdata/denied.jsonl");

    fn run(sample: &str, root: &str) -> (Tracker, Vec<String>) {
        let mut t = Tracker::new(RunRecord::new("r1".into(), "do it", None, 1_000), Path::new(root));
        let mut changed = Vec::new();
        for ev in sample.lines().flat_map(parse_line) {
            changed.extend(t.apply(&ev));
        }
        (t, changed)
    }

    #[test]
    fn recorded_edit_run_fills_the_record() {
        let (mut t, changed) = run(EDIT, "/tmp/mn-claude-samples/work");
        assert_eq!(changed, ["a.txt"]);
        t.finish(9_000, false, true, "");
        let r = &t.record;
        assert_eq!(r.status, Status::Ok);
        assert_eq!(r.session_id.as_deref(), Some("b962aa11-afee-4f1a-8b56-e84e26441235"));
        assert_eq!(r.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!((r.turns, r.duration_ms, r.result.as_str()), (4, 6731, "done"));
        assert!((r.cost_usd.unwrap() - 0.00354309).abs() < 1e-9);
        assert_eq!(r.files, ["a.txt"]);
        assert_eq!(r.finished_ms, Some(9_000));
        assert!(r.error.is_none() && r.denials.is_empty());
    }

    #[test]
    fn edits_outside_the_project_are_not_listed() {
        let (t, changed) = run(EDIT, "/home/u/project");
        assert!(changed.is_empty() && t.record.files.is_empty());
    }

    #[test]
    fn denied_commands_are_recorded() {
        let (t, _) = run(DENIED, "/tmp/mn-claude-samples/work");
        assert_eq!(t.record.denials.len(), 1);
        assert!(t.record.denials[0].starts_with("Bash: python3"), "{:?}", t.record.denials);
    }

    #[test]
    fn failed_edit_is_not_a_changed_file_and_repeats_count_once() {
        use serde_json::json;
        let mut t = Tracker::new(RunRecord::new("r".into(), "p", None, 0), Path::new("/p"));
        let edit = |id: &str, f: &str| Event::ToolUse { id: id.into(), name: "Edit".into(), input: json!({"file_path": f}), parent: None };
        let res = |id: &str, err: bool| Event::ToolResult { id: id.into(), content: String::new(), is_error: err };
        t.apply(&edit("1", "/p/src/a.rs"));
        assert_eq!(t.apply(&res("1", true)), None);
        t.apply(&edit("2", "/p/src/a.rs"));
        assert_eq!(t.apply(&res("2", false)).as_deref(), Some("src/a.rs"));
        t.apply(&edit("3", "src/a.rs"));
        assert_eq!(t.apply(&res("3", false)).as_deref(), Some("src/a.rs"));
        t.apply(&Event::ToolUse { id: "4".into(), name: "NotebookEdit".into(), input: json!({"notebook_path": "/p/n.ipynb"}), parent: None });
        t.apply(&res("4", false));
        t.apply(&Event::ToolUse { id: "5".into(), name: "Bash".into(), input: json!({"command": "rm x", "file_path": "/p/x"}), parent: None });
        assert_eq!(t.apply(&res("5", false)), None);
        assert_eq!(t.record.files, ["src/a.rs", "n.ipynb"]);
    }

    #[test]
    fn finish_decides_the_final_status() {
        let rec = || RunRecord::new("r".into(), "p", None, 1_000);
        let mut t = Tracker::new(rec(), Path::new("/p"));
        t.finish(4_000, false, false, "error: not logged in\n");
        assert_eq!((t.record.status, t.record.error.as_deref(), t.record.duration_ms), (Status::Error, Some("error: not logged in"), 3_000));

        let mut t = Tracker::new(rec(), Path::new("/p"));
        t.finish(2_000, false, true, "");
        assert_eq!(t.record.error.as_deref(), Some("Claude Code ended without a result"));

        let mut t = Tracker::new(rec(), Path::new("/p"));
        t.finish(2_000, true, false, "killed");
        assert_eq!((t.record.status, t.record.error.clone()), (Status::Cancelled, None));

        let mut t = Tracker::new(rec(), Path::new("/p"));
        t.apply(&Event::Result { session_id: "s".into(), subtype: "error_max_turns".into(), is_error: true, text: String::new(), turns: 8, duration_ms: 10, cost_usd: Some(0.1), denials: vec![] });
        t.finish(2_000, false, true, "");
        assert_eq!((t.record.status, t.record.error.as_deref(), t.record.turns), (Status::Error, Some("Stopped: the run reached its turn limit."), 8));

        // The limits the run started with are named when they end it.
        let mut limited = rec();
        limited.limits = crate::budget::RunLimits { max_turns: Some(8), max_usd: Some(0.5) };
        for (subtype, want) in [
            ("error_max_turns", "Stopped: the run reached its limit of 8 turns. A follow-up continues the session."),
            ("error_max_budget_usd", "Stopped: the run reached its cost limit of $0.50. A follow-up continues the session."),
            ("error_during_execution", "Claude Code reported an error"),
            ("error_something_new", "Claude Code stopped (error something new)"),
        ] {
            let mut t = Tracker::new(limited.clone(), Path::new("/p"));
            t.apply(&Event::Result { session_id: "s".into(), subtype: subtype.into(), is_error: true, text: String::new(), turns: 8, duration_ms: 10, cost_usd: Some(0.6), denials: vec![] });
            assert_eq!(t.record.error.as_deref(), Some(want));
        }
    }

    #[test]
    fn rel_path_is_lexical_and_stays_inside() {
        let root = Path::new("/home/u/proj");
        assert_eq!(rel_path(root, "/home/u/proj/src/lib/a.ts").as_deref(), Some("src/lib/a.ts"));
        assert_eq!(rel_path(root, "src/./x/../a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(rel_path(root, "/home/u/proj/../other/a.ts"), None);
        assert_eq!(rel_path(root, "/etc/hosts"), None);
        assert_eq!(rel_path(root, "/home/u/proj"), None);
        assert_eq!(rel_path(root, "/home/u/project2/a"), None);
    }

    #[test]
    fn history_round_trips_newest_first_and_is_capped() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(d.path()).is_empty());
        let mut runs = Vec::new();
        for i in 0..(MAX_RUNS as u64 + 5) {
            let mut r = RunRecord::new(format!("r{i}"), "p", None, i);
            r.status = Status::Ok;
            upsert(&mut runs, r);
        }
        assert_eq!(runs.len(), MAX_RUNS);
        assert_eq!(runs[0].id, format!("r{}", MAX_RUNS + 4));
        // Replacing keeps one entry.
        let mut again = runs[3].clone();
        again.result = "changed".into();
        upsert(&mut runs, again);
        assert_eq!(runs.len(), MAX_RUNS);
        assert_eq!(runs[3].result, "changed");
        // A run that was in flight when the app died is closed on load.
        upsert(&mut runs, RunRecord::new("live".into(), "p", Some("sess".into()), 10_000));
        save(d.path(), &runs).unwrap();
        assert!(file(d.path()).ends_with(".maker/cache/claude-runs.json"));
        let back = load(d.path());
        assert_eq!(back.len(), MAX_RUNS);
        assert_eq!((back[0].id.as_str(), back[0].status, back[0].resumed.as_deref()), ("live", Status::Error, Some("sess")));
        assert!(back[0].error.is_some());
        assert_eq!(back[1..], runs[1..]);
        // Garbage is an empty history, not a failure.
        std::fs::write(file(d.path()), b"{not json").unwrap();
        assert!(load(d.path()).is_empty());
        // Old files without newer fields still load.
        std::fs::write(file(d.path()), br#"[{"id":"a","prompt":"p","status":"ok","started_ms":1}]"#).unwrap();
        assert_eq!(load(d.path())[0].id, "a");
    }

    #[test]
    fn long_prompts_are_clipped_in_the_record() {
        let r = RunRecord::new("r".into(), &"p".repeat(MAX_PROMPT + 10), None, 0);
        assert!(r.prompt.ends_with("(10 more characters)"));
    }
}
