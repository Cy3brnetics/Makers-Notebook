//! Sweep: "find one small thing, fix it, verify, repeat", and the tiered
//! pipeline around it.
//!
//! Like running an image upscaler again and again: every pass should make the
//! project a little better, the gains shrink, and at some point another pass
//! only costs time. The small local model does the passes; a paid model
//! (through the [`crate::Escalator`]) cleans up after it and takes the issues
//! it could not fix. Both work under the same contracts and the same checks.
//!
//! ```text
//!  scope ──► scan (finders, in priority order) ──► one issue ──► SweepFix step (local model)
//!              ▲                                                    │ one SEARCH/REPLACE block
//!              │                                                    ▼
//!              │       accept ◄── verify: issue gone, no new issue, checks no worse ──► revert + mark hard
//!              └───────────┘ (quality curve; stop: clean, only hard left, N passes
//!                             without improvement, oscillation, budget)
//!  cleanup (paid tier, role "cleanup"): review the local diff (findings schema) → redo weak fixes;
//!                                       attempt the hard issues → same verify → final re-verify
//! ```
//!
//! This module holds the data model (scope, issues, quality, pass records,
//! the report and the [`Pipeline`] builder) and the pure finder parsers. The
//! recipe itself is `recipes::sweep`.

use serde::{Deserialize, Serialize};

use crate::model::Tier;
use crate::recipes::Job;
use crate::run::{usd, PaidBudget, Run};
use crate::util::clip;

// ---------------------------------------------------------------------------
// Scope and finders
// ---------------------------------------------------------------------------

/// Whether an item may be sent to a cloud tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    #[default]
    Shareable,
    /// Never leaves this machine: never sent to a cloud tier.
    LocalOnly,
}

/// A deterministic, code-run issue finder. Finders run in priority order and
/// each offers at most one issue per pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinderKind {
    /// Error diagnostics with a file:line from the scope's checks
    /// (`run_check` + `mn_tune` error extraction).
    CheckErrors,
    /// Compiler/lint warnings (`read_diagnostics` after the scope's checks
    /// ran; the check output when that tool is not offered).
    Warnings,
    /// A failing test in a scope check's output (cargo test, pytest).
    FailingTests,
    /// Guard/policy findings passed in by the caller.
    Findings,
    /// `TODO` / `FIXME` comments in scope.
    Todos,
    /// Markdown problems in notes: broken links, empty headings.
    Markdown,
}

/// The default priority order.
pub const DEFAULT_FINDERS: &[FinderKind] = &[FinderKind::CheckErrors, FinderKind::Warnings, FinderKind::FailingTests, FinderKind::Findings, FinderKind::Todos, FinderKind::Markdown];

impl FinderKind {
    pub fn name(self) -> &'static str {
        match self {
            FinderKind::CheckErrors => "check_errors",
            FinderKind::Warnings => "warnings",
            FinderKind::FailingTests => "failing_tests",
            FinderKind::Findings => "findings",
            FinderKind::Todos => "todos",
            FinderKind::Markdown => "markdown",
        }
    }
}

/// A guard/policy finding from the caller. It counts as an issue while its
/// evidence is still in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub path: String,
    pub line: u32,
    /// Rule id, e.g. `no-unwrap`, `secret`.
    pub rule: String,
    pub message: String,
    /// Text whose presence shows the problem is still there. Default: the
    /// text of `line` when the sweep first sees the file.
    #[serde(default)]
    pub evidence: Option<String>,
    /// Never send this item to a cloud tier.
    #[serde(default)]
    pub local_only: bool,
}

impl Finding {
    pub fn new(path: &str, line: u32, rule: &str, message: &str) -> Self {
        Finding { path: path.into(), line, rule: rule.into(), message: message.into(), evidence: None, local_only: false }
    }
    pub fn evidence(mut self, text: &str) -> Self {
        self.evidence = Some(text.into());
        self
    }
    pub fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }
}

/// What a sweep looks at and may change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// Files, folders or globs (`src/**/*.rs`, `notes/*.md`). Empty: the
    /// whole project.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Check ids (`run_check`), run on every scan. Their diagnostics are
    /// issues, and every fix must leave each of them no worse.
    #[serde(default)]
    pub checks: Vec<String>,
    /// Finders in priority order. Empty: [`DEFAULT_FINDERS`].
    #[serde(default)]
    pub finders: Vec<FinderKind>,
    /// Guard/policy findings to work through.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// Files, folders or globs whose content must stay on this machine.
    #[serde(default)]
    pub local_only: Vec<String>,
}

impl Scope {
    pub fn new(paths: &[&str]) -> Self {
        Scope { paths: paths.iter().map(|p| p.to_string()).collect(), ..Default::default() }
    }
    pub fn checks(mut self, ids: &[&str]) -> Self {
        self.checks = ids.iter().map(|p| p.to_string()).collect();
        self
    }
    pub fn finders(mut self, f: &[FinderKind]) -> Self {
        self.finders = f.to_vec();
        self
    }
    pub fn finding(mut self, f: Finding) -> Self {
        self.findings.push(f);
        self
    }
    pub fn local_only(mut self, globs: &[&str]) -> Self {
        self.local_only = globs.iter().map(|p| p.to_string()).collect();
        self
    }

    /// The finders to run, in priority order.
    pub fn finder_order(&self) -> Vec<FinderKind> {
        if self.finders.is_empty() {
            DEFAULT_FINDERS.to_vec()
        } else {
            self.finders.clone()
        }
    }

    /// Is `path` in scope?
    pub fn contains(&self, path: &str) -> bool {
        !path.is_empty() && (self.paths.is_empty() || self.paths.iter().any(|p| glob_match(p, path)))
    }

    /// The caller's privacy flag for `path`.
    pub fn privacy_of(&self, path: &str) -> Privacy {
        if self.local_only.iter().any(|p| glob_match(p, path)) {
            Privacy::LocalOnly
        } else {
            Privacy::Shareable
        }
    }

    /// One line for goals and reports.
    pub fn describe(&self) -> String {
        let paths = if self.paths.is_empty() { "the whole project".to_string() } else { self.paths.join(", ") };
        if self.checks.is_empty() {
            paths
        } else {
            format!("{paths} (checks: {})", self.checks.join(", "))
        }
    }
}

// ---------------------------------------------------------------------------
// Issues and quality
// ---------------------------------------------------------------------------

/// One thing a finder found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// Stable identity without line numbers (`finder|path|fingerprint`), so
    /// an edit that shifts lines does not make an old issue look new.
    pub key: String,
    pub finder: FinderKind,
    /// Empty when the finder could not locate it.
    pub path: String,
    /// 1-based; 0 when unknown.
    pub line: u32,
    /// One line: what is wrong.
    pub message: String,
    /// Where it came from: a check id, `read_diagnostics`, a rule id, ...
    pub source: String,
    pub privacy: Privacy,
}

impl Issue {
    /// Has a file:line the fix step can be pointed at.
    pub fn located(&self) -> bool {
        !self.path.is_empty() && self.line > 0
    }
    /// `path:line: message`.
    pub fn headline(&self) -> String {
        if self.located() {
            format!("{}:{}: {}", self.path, self.line, self.message)
        } else {
            self.message.clone()
        }
    }
}

/// The quality metric tracked per pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    /// Every issue the finders see.
    pub issues: u32,
    pub errors: u32,
    pub warnings: u32,
    pub failing_tests: u32,
    /// Scope checks that do not pass.
    pub failing_checks: u32,
    /// Findings, TODOs and Markdown problems.
    pub other: u32,
}

impl Quality {
    /// Lower is better: failing checks first, then errors and failing tests,
    /// then all issues.
    pub fn rank(&self) -> (u32, u32, u32) {
        (self.failing_checks, self.errors + self.failing_tests, self.issues)
    }
    pub fn better_than(&self, other: &Quality) -> bool {
        self.rank() < other.rank()
    }
}

/// One scope check's state in a scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckState {
    pub passed: bool,
    pub errors: u32,
    pub warnings: u32,
    pub failing_tests: u32,
}

impl CheckState {
    /// How this state is worse than `before`, if it is.
    pub fn worse_than(&self, before: &CheckState) -> Option<String> {
        let mut why = Vec::new();
        if before.passed && !self.passed {
            why.push("it passed before and fails now".to_string());
        }
        for (what, b, a) in [("errors", before.errors, self.errors), ("warnings", before.warnings, self.warnings), ("failing tests", before.failing_tests, self.failing_tests)] {
            if a > b {
                why.push(format!("{what} {b} -> {a}"));
            }
        }
        (!why.is_empty()).then(|| why.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Records and the report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The local model's passes.
    Local,
    /// The paid tier's review and attempts.
    Cleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Applied and verified.
    Fixed,
    /// Applied, failed verification, undone.
    Reverted,
    /// No block met the contract; nothing was written.
    NoEdit,
    /// Not attempted (privacy, budget, gone, no location).
    Skipped,
    /// A fixed issue came back (or an edit went back to an earlier version); undone, sweep stopped.
    Oscillation,
    /// The paid tier redid a fix the review flagged.
    Replaced,
    /// The review flagged a fix, the redo did not verify: the local fix stays.
    Kept,
}

/// One pass (local) or one cleanup item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassRecord {
    pub n: u32,
    pub stage: Stage,
    pub tier: Tier,
    /// The issue's headline (empty for a review step).
    pub issue: String,
    pub key: String,
    pub verdict: Verdict,
    pub why: String,
    pub before: Quality,
    pub after: Quality,
    pub model_calls: u32,
    pub tokens: u32,
    pub ms: u64,
}

/// An accepted fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixRecord {
    /// Fix number, from 1.
    pub n: u32,
    pub pass: u32,
    pub stage: Stage,
    pub tier: Tier,
    pub issue: Issue,
    pub path: String,
    /// The changed region before and after (the minimal unique edit).
    pub old_text: String,
    pub new_text: String,
    /// Compact unified diff of the file.
    pub diff: String,
    /// A paid fix that redid local fix `n`.
    #[serde(default)]
    pub replaces: Option<u32>,
    /// This (local) fix was redone by paid fix `n`.
    #[serde(default)]
    pub replaced_by: Option<u32>,
}

/// An issue the local model could not fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardIssue {
    pub issue: Issue,
    pub why: String,
    pub pass: u32,
}

/// Something the pipeline chose not to do, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub what: String,
    pub why: String,
}

/// Why the local sweep stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SweepStop {
    /// The finders found nothing.
    Clean,
    /// Every remaining issue is hard, unlocated or unstable.
    OnlyHardLeft,
    /// N passes in a row without a net improvement.
    DiminishingReturns,
    /// A fixed issue came back, or an accepted edit returned a file to an earlier version.
    Oscillation,
    MaxPasses,
    /// The run's limits (after the paid tier's reserved share) ran short.
    Budget,
    /// The run itself stopped (cancelled, a hard limit, paused) mid-sweep.
    Stopped,
}

impl SweepStop {
    pub fn describe(self) -> &'static str {
        match self {
            SweepStop::Clean => "nothing left to fix",
            SweepStop::OnlyHardLeft => "only issues the local model could not fix are left",
            SweepStop::DiminishingReturns => "passes stopped improving (diminishing returns)",
            SweepStop::Oscillation => "a fixed issue came back (oscillation)",
            SweepStop::MaxPasses => "reached the pass limit",
            SweepStop::Budget => "the local share of the budget ran out",
            SweepStop::Stopped => "the run was stopped before the sweep finished",
        }
    }
}

/// How the cleanup stage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStop {
    Done,
    NothingToDo,
    /// No escalator configured.
    NoEscalator,
    /// The paid tier's caps ran out.
    PaidBudget,
    /// The escalator refused or failed.
    Refused,
    /// The run's own limits ran short.
    RunBudget,
    /// The run itself stopped (cancelled, a hard limit, paused) mid-cleanup.
    Stopped,
}

/// The review's verdict on one local fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewNote {
    /// Local fix number.
    pub fix: u32,
    /// `ok`, `weak` or `regression`.
    pub verdict: String,
    pub problem: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupReport {
    pub tier: Tier,
    pub stop: CleanupStop,
    pub detail: String,
    /// Local fixes the review saw.
    pub reviewed: u32,
    /// Review notes that were not `ok`.
    pub flagged: Vec<ReviewNote>,
}

/// Calls, tokens, cost and time of one tier (stage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierUsage {
    pub tier: Tier,
    pub model: String,
    pub calls: u32,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cost_micros: u64,
    /// Time in model and tool calls during the stage.
    pub ms: u64,
    /// Fixes of this tier still in place.
    pub fixes: u32,
}

impl TierUsage {
    pub fn tokens(&self) -> u32 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// What the user sees after a sweep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SweepReport {
    pub scope: String,
    pub stop: SweepStop,
    pub stop_detail: String,
    pub start: Quality,
    pub end: Quality,
    pub passes: Vec<PassRecord>,
    pub fixes: Vec<FixRecord>,
    pub hard: Vec<HardIssue>,
    /// Issues still there at the end.
    pub left: Vec<Issue>,
    pub skipped: Vec<Skipped>,
    pub cleanup: Option<CleanupReport>,
    /// Issues present at the end that were not there at the start (the
    /// final re-verification; empty when everything held).
    pub regressions: Vec<String>,
    pub local: TierUsage,
    pub paid: Option<TierUsage>,
}

impl SweepReport {
    /// Fixes made in `stage` that are still in place.
    pub fn fixed_by(&self, stage: Stage) -> usize {
        self.fixes.iter().filter(|f| f.stage == stage && f.replaced_by.is_none()).count()
    }

    /// Issues remaining: the start, then after every pass (skipped items are
    /// not passes).
    pub fn curve(&self) -> Vec<(Stage, u32)> {
        let mut v = vec![(Stage::Local, self.start.issues)];
        v.extend(self.passes.iter().filter(|p| p.verdict != Verdict::Skipped).map(|p| (p.stage, p.after.issues)));
        v
    }

    /// `6 → 5 → 4 | cleanup → 3 → 2`.
    pub fn curve_text(&self) -> String {
        let c = self.curve();
        let local: Vec<String> = c.iter().filter(|x| x.0 == Stage::Local).map(|x| x.1.to_string()).collect();
        let paid: Vec<String> = c.iter().filter(|x| x.0 == Stage::Cleanup).map(|x| x.1.to_string()).collect();
        let mut t = local.join(" → ");
        if !paid.is_empty() {
            t.push_str(&format!(" | cleanup → {}", paid.join(" → ")));
        }
        t
    }

    /// One line: what was fixed by whom, what is left, why it stopped.
    pub fn headline(&self) -> String {
        let (l, p) = (self.fixed_by(Stage::Local), self.fixed_by(Stage::Cleanup));
        let mut h = format!("fixed {} issue(s) ({l} by the local model, {p} by the paid tier); {} left; the local sweep stopped because {}", l + p, self.left.len(), self.stop.describe());
        if let Some(c) = &self.cleanup {
            h.push_str(&format!("; cleanup: {}", c.detail));
        }
        h
    }

    /// The full report as Markdown.
    pub fn markdown(&self) -> String {
        let mut s = format!("## Sweep: {}\n\n{}.\n\n", self.scope, upper_first(&self.headline()));
        s.push_str(&format!("**Quality curve** (issues left, start then after each pass): {}\n\n", self.curve_text()));
        let q = |q: &Quality| format!("{} issue(s): {} error(s), {} warning(s), {} failing test(s), {} other; {} failing check(s)", q.issues, q.errors, q.warnings, q.failing_tests, q.other, q.failing_checks);
        s.push_str(&format!("- Start: {}\n- End: {}\n- Stopped: {}{}\n\n", q(&self.start), q(&self.end), self.stop.describe(), if self.stop_detail.is_empty() { String::new() } else { format!(" ({})", self.stop_detail) }));
        s.push_str("| tier | model | calls | tokens | cost | time | fixes |\n|---|---|---|---|---|---|---|\n");
        for (label, u) in std::iter::once(("local", Some(&self.local))).chain(std::iter::once(("paid", self.paid.as_ref()))) {
            if let Some(u) = u {
                s.push_str(&format!("| {label} ({:?}) | {} | {} | {} | {} | {} ms | {} |\n", u.tier, u.model, u.calls, u.tokens(), usd(u.cost_micros), u.ms, u.fixes));
            }
        }
        if !self.passes.is_empty() {
            s.push_str("\n### Passes\n\n| # | stage | issue | verdict | issues |\n|---|---|---|---|---|\n");
            for p in &self.passes {
                let issue = if p.issue.is_empty() { "-".to_string() } else { clip(&p.issue, 90).replace('|', "\\|") };
                let why = if p.why.is_empty() { String::new() } else { format!(": {}", clip(&p.why, 120).replace('|', "\\|")) };
                s.push_str(&format!("| {} | {} | {issue} | {}{why} | {} → {} |\n", p.n, stage_name(p.stage), verdict_name(p.verdict), p.before.issues, p.after.issues));
            }
        }
        if !self.fixes.is_empty() {
            s.push_str("\n### Fixes\n\n");
            for f in &self.fixes {
                let note = match (f.replaces, f.replaced_by) {
                    (Some(n), _) => format!(" (redoes fix {n})"),
                    (_, Some(n)) => format!(" (redone by fix {n})"),
                    _ => String::new(),
                };
                s.push_str(&format!("- Fix {} ({}, pass {}){note}: {}\n", f.n, stage_name(f.stage), f.pass, f.issue.headline()));
            }
        }
        let sections: [(&str, Vec<String>); 4] = [
            ("Hard for the local model", self.hard.iter().map(|h| format!("{} ({})", h.issue.headline(), h.why)).collect()),
            ("Left", self.left.iter().map(Issue::headline).collect()),
            ("Skipped", self.skipped.iter().map(|k| format!("{}: {}", k.what, k.why)).collect()),
            ("Regressions", self.regressions.clone()),
        ];
        for (title, items) in sections {
            if !items.is_empty() {
                s.push_str(&format!("\n### {title}\n\n"));
                for i in items {
                    s.push_str(&format!("- {i}\n"));
                }
            }
        }
        if let Some(c) = &self.cleanup {
            s.push_str(&format!("\n### Cleanup ({:?})\n\n{} local fix(es) reviewed; {}.\n", c.tier, c.reviewed, c.detail));
            for n in &c.flagged {
                s.push_str(&format!("- fix {}: {}: {}\n", n.fix, n.verdict, n.problem));
            }
        }
        s
    }
}

fn upper_first(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn stage_name(s: Stage) -> &'static str {
    match s {
        Stage::Local => "local",
        Stage::Cleanup => "cleanup",
    }
}

pub fn verdict_name(v: Verdict) -> &'static str {
    match v {
        Verdict::Fixed => "fixed",
        Verdict::Reverted => "reverted",
        Verdict::NoEdit => "no edit",
        Verdict::Skipped => "skipped",
        Verdict::Oscillation => "oscillation",
        Verdict::Replaced => "replaced",
        Verdict::Kept => "kept",
    }
}

/// The sweep report of a run, if it was a sweep.
pub fn report(run: &Run) -> Option<SweepReport> {
    serde_json::from_value(run.outcome.data.get("sweep")?.clone()).ok()
}

// ---------------------------------------------------------------------------
// The pipeline
// ---------------------------------------------------------------------------

/// Local sweep options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SweepOpts {
    /// Stop after this many passes in a row without a net improvement.
    pub stale_passes: u32,
    /// Most local passes.
    pub max_passes: u32,
    /// Lines of CODE on each side of the issue line.
    pub window: u32,
}

impl Default for SweepOpts {
    fn default() -> Self {
        SweepOpts { stale_passes: 2, max_passes: 12, window: 10 }
    }
}

/// The paid cleanup stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupOpts {
    /// The tier asked through the escalator (default Cloud). Privacy flags
    /// apply when it is Cloud.
    pub tier: Tier,
    pub budget: PaidBudget,
    /// (a) Review the local fixes and redo the weak ones.
    pub review: bool,
    /// (b) Attempt the issues the local model could not fix.
    pub hard: bool,
}

/// A local sweep, optionally followed by the paid cleanup stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pipeline {
    pub scope: Scope,
    pub sweep: SweepOpts,
    pub cleanup: Option<CleanupOpts>,
}

impl Pipeline {
    /// The local model only.
    pub fn local(scope: Scope) -> Self {
        Pipeline { scope, sweep: SweepOpts::default(), cleanup: None }
    }
    /// The local sweep, then the paid tier (Cloud) cleans up within `budget`.
    pub fn local_then_paid(scope: Scope, budget: PaidBudget) -> Self {
        Pipeline { scope, sweep: SweepOpts::default(), cleanup: Some(CleanupOpts { tier: Tier::Cloud, budget, review: true, hard: true }) }
    }
    pub fn paid_tier(mut self, tier: Tier) -> Self {
        if let Some(c) = self.cleanup.as_mut() {
            c.tier = tier;
        }
        self
    }
    pub fn review(mut self, on: bool) -> Self {
        if let Some(c) = self.cleanup.as_mut() {
            c.review = on;
        }
        self
    }
    pub fn hard(mut self, on: bool) -> Self {
        if let Some(c) = self.cleanup.as_mut() {
            c.hard = on;
        }
        self
    }
    pub fn stale_passes(mut self, n: u32) -> Self {
        self.sweep.stale_passes = n.max(1);
        self
    }
    pub fn max_passes(mut self, n: u32) -> Self {
        self.sweep.max_passes = n;
        self
    }
    pub fn job(self) -> Job {
        Job::Sweep { scope: self.scope, sweep: self.sweep, cleanup: self.cleanup }
    }
}

// ---------------------------------------------------------------------------
// Pure finder parsers
// ---------------------------------------------------------------------------

/// A compiled regex, cached for the life of the process (the finders run on
/// every scan of every pass).
fn re(p: &str) -> regex::Regex {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<String, regex::Regex>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut m = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = m.get(p) {
        return r.clone();
    }
    let r = regex::Regex::new(p).unwrap_or_else(|_| regex::Regex::new("$^").expect("static regex"));
    m.insert(p.to_string(), r.clone());
    r
}

/// Does `path` match a glob or sit under a folder pattern? `*` and `?` stay
/// inside one path segment, `**` crosses segments (`**/` may match none). A
/// pattern without `/` is matched against the file name (`*.md` is every
/// note); one without wildcards also matches everything under that folder.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat = pattern.trim().trim_start_matches("./").trim_end_matches('/');
    let path = path.trim_start_matches("./");
    if pat.is_empty() || path.is_empty() {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if !pat.contains(['*', '?']) {
        return path == pat || path.starts_with(&format!("{pat}/")) || (!pat.contains('/') && name == pat);
    }
    let chars: Vec<char> = pat.chars().collect();
    let mut rx = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                if chars.get(i + 2) == Some(&'/') {
                    rx.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    rx.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => rx.push_str("[^/]*"),
            '?' => rx.push_str("[^/]"),
            c => rx.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    rx.push('$');
    let target = if pat.contains('/') { path } else { name };
    re(&rx).is_match(target)
}

/// `TODO` / `FIXME` markers: (1-based line, `TODO: text`).
pub fn todo_markers(text: &str) -> Vec<(u32, String)> {
    let rx = re(r"\b(TODO|FIXME)\b(.*)$");
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let c = rx.captures(l)?;
            let mut rest = c[2].trim();
            for end in ["*/", "-->", "%>"] {
                rest = rest.strip_suffix(end).unwrap_or(rest).trim_end();
            }
            let rest = rest.trim_start_matches([':', '-', ' ']).trim();
            Some((i as u32 + 1, if rest.is_empty() { c[1].to_string() } else { format!("{}: {rest}", &c[1]) }))
        })
        .collect()
}

/// Levenshtein similarity in 0..=1.
fn similarity(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    1.0 - prev[b.len()] as f32 / a.len().max(b.len()) as f32
}

/// `target` relative to the folder `dir`, both project-relative.
fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') { vec![] } else { dir.split('/').filter(|s| !s.is_empty()).collect() };
    for seg in target.trim_start_matches('/').split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The project path a relative Markdown link written in folder `dir` points at.
pub fn resolve_link(dir: &str, target: &str) -> String {
    resolve(dir, &target.replace("%20", " "))
}

/// How a note in `dir` links to the project path `path`.
fn relative_to(dir: &str, path: &str) -> String {
    let d: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    let p: Vec<&str> = path.split('/').collect();
    let common = d.iter().zip(&p).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec!["..".to_string(); d.len() - common];
    parts.extend(p[common..].iter().map(|s| s.to_string()));
    parts.join("/")
}

fn stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name).to_lowercase()
}

fn ext(path: &str) -> &str {
    path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e).unwrap_or("")
}

/// A Markdown problem in one note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdProblem {
    pub line: u32,
    /// `broken_link` or `empty_heading`.
    pub kind: String,
    /// The link target, or the heading markers.
    pub detail: String,
    /// One line for the fix step (with a did-you-mean when one is close).
    pub message: String,
}

/// Broken relative links (`[text](path)`, `[[Note]]`) and empty headings in
/// the note at `path`. `exists` answers for project-relative paths; `known`
/// is the project's file list, for did-you-mean suggestions.
pub fn markdown_problems(path: &str, text: &str, exists: &dyn Fn(&str) -> bool, known: &[String]) -> Vec<MdProblem> {
    let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let link = re(r#"!?\[[^\]]*\]\(\s*<?([^)\s>]+)>?(?:\s+["'][^"']*["'])?\s*\)"#);
    let wiki = re(r"\[\[([^\]|#]+)(?:[#|][^\]]*)?\]\]");
    let heading = re(r"^ {0,3}#{1,6}[ \t]*#*[ \t]*$");
    let code_span = re(r"`[^`]*`");
    let mut out = Vec::new();
    let mut fence = false;
    for (i, l) in text.lines().enumerate() {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let n = i as u32 + 1;
        if heading.is_match(l) {
            out.push(MdProblem { line: n, kind: "empty_heading".into(), detail: t.trim().to_string(), message: "empty heading: give it a title or remove it".into() });
            continue;
        }
        let scan = code_span.replace_all(l, "");
        for c in link.captures_iter(&scan) {
            let target = c[1].to_string();
            let lower = target.to_lowercase();
            if target.contains("://") || ["mailto:", "tel:", "data:", "javascript:", "#"].iter().any(|p| lower.starts_with(p)) {
                continue;
            }
            let clean = target.split(['#', '?']).next().unwrap_or("").replace("%20", " ");
            if clean.is_empty() {
                continue;
            }
            let resolved = resolve(dir, &clean);
            if exists(&resolved) {
                continue;
            }
            // Did you mean: the file with the most similar name (same extension, not this note).
            let mut best: Option<(f32, &String)> = None;
            for k in known.iter().filter(|k| k.as_str() != path && ext(k) == ext(&resolved)) {
                let score = similarity(&stem(k), &stem(&resolved));
                if score >= 0.75 && best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, k));
                }
            }
            let best = best.map(|(_, k)| relative_to(dir, k));
            let hint = best.map(|b| format!(" (did you mean {b}?)")).unwrap_or_default();
            out.push(MdProblem { line: n, kind: "broken_link".into(), detail: target.clone(), message: format!("broken link: {target} does not exist{hint}") });
        }
        for c in wiki.captures_iter(&scan) {
            let name = c[1].trim().to_string();
            let found = [resolve(dir, &name), resolve(dir, &format!("{name}.md")), resolve("", &name), resolve("", &format!("{name}.md"))].iter().any(|p| exists(p))
                || known.iter().any(|k| stem(k) == stem(&name));
            if found {
                continue;
            }
            let mut best: Option<(f32, &String)> = None;
            for k in known.iter().filter(|k| k.as_str() != path && ext(k) == "md") {
                let score = similarity(&stem(k), &stem(&name));
                if score >= 0.75 && best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, k));
                }
            }
            let best = best.map(|(_, k)| k.rsplit('/').next().unwrap_or(k).trim_end_matches(".md").to_string());
            let hint = best.map(|b| format!(" (did you mean [[{b}]]?)")).unwrap_or_default();
            out.push(MdProblem { line: n, kind: "broken_link".into(), detail: name.clone(), message: format!("broken link: no note named \"{name}\"{hint}") });
        }
    }
    out
}

/// A failing test read from a check's output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedTest {
    pub name: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

/// Failing tests in cargo test or pytest output, in order, without duplicates.
pub fn failing_tests(output: &str) -> Vec<FailedTest> {
    let cargo_fail = re(r"^test (\S+) \.\.\. FAILED\s*$");
    let panic_new = re(r"^thread '([^']+)' panicked at ([^:\s']+):(\d+):\d+:?\s*$");
    let panic_old = re(r"^thread '([^']+)' panicked at '(.*)', ([^:\s]+):(\d+):\d+\s*$");
    let pytest = re(r"^FAILED (\S+?)::(\S+?)(?: - (.*))?\s*$");
    let py_loc = re(r"^(\S+\.py):(\d+): \S");
    let lines: Vec<&str> = output.lines().collect();
    let mut out: Vec<FailedTest> = Vec::new();
    let push = |t: FailedTest, out: &mut Vec<FailedTest>| {
        if !out.iter().any(|x| x.name == t.name) {
            out.push(t);
        }
    };
    for l in &lines {
        if let Some(c) = cargo_fail.captures(l.trim_end()) {
            push(FailedTest { name: c[1].to_string(), file: None, line: None, message: String::new() }, &mut out);
        } else if let Some(c) = pytest.captures(l.trim()) {
            push(FailedTest { name: c[2].to_string(), file: Some(c[1].to_string()), line: None, message: c.get(3).map_or("", |m| m.as_str()).trim().to_string() }, &mut out);
        }
    }
    for (i, l) in lines.iter().enumerate() {
        let l = l.trim_end();
        let (name, file, line, msg) = if let Some(c) = panic_new.captures(l) {
            let next = lines.iter().skip(i + 1).map(|x| x.trim()).find(|x| !x.is_empty()).unwrap_or("").to_string();
            (c[1].to_string(), c[2].to_string(), c[3].parse().ok(), next)
        } else if let Some(c) = panic_old.captures(l) {
            (c[1].to_string(), c[3].to_string(), c[4].parse().ok(), c[2].to_string())
        } else {
            continue;
        };
        if let Some(t) = out.iter_mut().find(|t| t.name == name) {
            t.file = Some(file);
            t.line = line;
            if t.message.is_empty() {
                t.message = msg;
            }
        }
    }
    for l in &lines {
        if let Some(c) = py_loc.captures(l.trim()) {
            if let Some(t) = out.iter_mut().find(|t| t.file.as_deref() == Some(&c[1]) && t.line.is_none()) {
                t.line = c[2].parse().ok();
            }
        }
    }
    out
}
