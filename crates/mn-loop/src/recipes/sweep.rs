//! `sweep`: find one small thing, fix it, verify, repeat; then the paid
//! cleanup stage. The data model, the pure finders and the report live in
//! [`crate::sweep`].
//!
//! Every pass: scan (the scope's checks, then the finders in priority order)
//! → offer one issue → one `SweepFix` step (one SEARCH/REPLACE block) → write
//! → scan again → accept only if the issue is gone, no new issue appeared and
//! every check is no worse; otherwise undo the edit and mark the issue hard.
//! The cleanup stage hands the paid tier the local diff to review and the
//! hard issues to attempt, under the same contract and the same checks, then
//! everything is re-verified by code.

use std::collections::{BTreeMap, BTreeSet};

use mn_tune::retry::Severity;
use serde_json::{json, Value};

use super::{minimal_unique_edit, numbered, parse_read, search_hits, step, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::model::{StepRole, Tier};
use crate::objective::{self, AcceptCtx, Inputs};
use crate::run::{usd, Event, Left, Phase, StopReason, Usage};
use crate::sweep::{
    failing_tests, markdown_problems, todo_markers, CheckState, CleanupOpts, CleanupReport, CleanupStop, FailedTest, FinderKind, FixRecord, HardIssue, Issue, PassRecord, Privacy, Quality, ReviewNote, Scope, Skipped,
    Stage, SweepOpts, SweepReport, SweepStop, TierUsage, Verdict,
};
use crate::tools::Cap;
use crate::util::clip;

/// What the finders saw in one scan.
#[derive(Debug, Clone)]
struct Scan {
    issues: Vec<Issue>,
    checks: BTreeMap<String, CheckState>,
    quality: Quality,
}

/// How one fix attempt ended.
enum Attempt {
    Fixed { scan: Scan, fix: u32 },
    /// Applied, failed verification, undone.
    Reverted(String),
    /// No block met the contract (or it could not be written).
    NoEdit(String),
    /// A fixed issue came back; the edit was undone.
    Oscillation(String, Vec<Issue>),
    /// Not enough tool calls left to verify and undo; nothing written.
    NoBudget(String),
    /// The model kept giving the same reply.
    Stuck(String),
}

/// What a fix verification found.
struct Judgement {
    gone: bool,
    new: Vec<Issue>,
    worse: Vec<String>,
    reappeared: Vec<Issue>,
}

impl Judgement {
    fn rejection(&self) -> Option<String> {
        let mut why = Vec::new();
        if !self.gone {
            why.push("the issue is still there".to_string());
        }
        if !self.new.is_empty() {
            why.push(format!("the edit introduced {}", self.new.iter().map(Issue::headline).collect::<Vec<_>>().join("; ")));
        }
        why.extend(self.worse.iter().cloned());
        (!why.is_empty()).then(|| why.join("; "))
    }
}

fn counts(s: &Scan) -> BTreeMap<&str, usize> {
    let mut m = BTreeMap::new();
    for i in &s.issues {
        *m.entry(i.key.as_str()).or_insert(0) += 1;
    }
    m
}

/// Compare the scan after an edit with the scan before it.
fn judge(target: &Issue, before: &Scan, after: &Scan, floor: &BTreeMap<String, usize>) -> Judgement {
    let (cb, ca) = (counts(before), counts(after));
    let n = |m: &BTreeMap<&str, usize>, k: &str| m.get(k).copied().unwrap_or(0);
    let gone = n(&ca, &target.key) < n(&cb, &target.key);
    let (mut new, mut reappeared) = (Vec::new(), Vec::new());
    let mut seen = BTreeSet::new();
    for i in &after.issues {
        if !seen.insert(i.key.as_str()) {
            continue;
        }
        let (b, a) = (n(&cb, &i.key), n(&ca, &i.key));
        if a > b {
            if floor.get(&i.key).is_some_and(|f| a > *f) {
                reappeared.push(i.clone());
            } else {
                new.push(i.clone());
            }
        }
    }
    let worse = before.checks.iter().filter_map(|(id, b)| after.checks.get(id).and_then(|a| a.worse_than(b)).map(|w| format!("`{id}` got worse: {w}"))).collect();
    Judgement { gone, new, worse, reappeared }
}

fn quality(issues: &[Issue], checks: &BTreeMap<String, CheckState>) -> Quality {
    let count = |f: FinderKind| issues.iter().filter(|i| i.finder == f).count() as u32;
    Quality {
        issues: issues.len() as u32,
        errors: count(FinderKind::CheckErrors),
        warnings: count(FinderKind::Warnings),
        failing_tests: count(FinderKind::FailingTests),
        failing_checks: checks.values().filter(|c| !c.passed).count() as u32,
        other: count(FinderKind::Findings) + count(FinderKind::Todos) + count(FinderKind::Markdown),
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The changed region of `old → new`, widened until both sides are
/// non-empty and unique, so a fix can be found again (and undone) later.
fn region_edit(old: &str, new: &str) -> (String, String) {
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let mut p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut s = a[p..].iter().rev().zip(b[p..].iter().rev()).take_while(|(x, y)| x == y).count();
    loop {
        let ot: String = a[p..a.len() - s].concat();
        let nt: String = b[p..b.len() - s].concat();
        let ok = !ot.is_empty() && !nt.is_empty() && old.matches(ot.as_str()).count() == 1 && new.matches(nt.as_str()).count() == 1;
        if ok || (p == 0 && s == 0) {
            return (ot, nt);
        }
        if p > 0 && (s == 0 || p <= s) {
            p -= 1;
        } else {
            s -= 1;
        }
    }
}

/// The sweep's state for one run.
struct Sweep<'s> {
    job: &'s Job,
    scope: &'s Scope,
    opts: &'s SweepOpts,
    finders: Vec<FinderKind>,
    /// Text as the sweep last read or wrote it (it is the only writer during the run).
    files: BTreeMap<String, String>,
    /// The project's file list, read once (`true`: complete).
    listing: Option<(Vec<String>, bool)>,
    exists: BTreeMap<String, bool>,
    /// Evidence of findings that name none: their line's text at first sight.
    evidence: BTreeMap<usize, String>,
    /// Test name → file that defines it (searched once).
    test_files: BTreeMap<String, Option<String>>,
    /// Tool calls the last scan took.
    scan_cost: u32,
    start: Option<Scan>,
    hard: Vec<HardIssue>,
    hard_keys: BTreeMap<String, String>,
    /// key → count right after an accepted fix last lowered it.
    floor: BTreeMap<String, usize>,
    unstable: BTreeSet<String>,
    passes: Vec<PassRecord>,
    fixes: Vec<FixRecord>,
    skipped: Vec<Skipped>,
    pass_no: u32,
    /// The latest verified scan (what a stopped run reports).
    current: Option<Scan>,
    /// Usage when the local stage ended.
    local_usage: Option<Usage>,
    /// The cleanup stage's report while it runs.
    cleanup_rep: Option<CleanupReport>,
}

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, scope: &Scope, opts: &SweepOpts, cleanup: Option<&CleanupOpts>) -> Result<Finish, Halt> {
    if !scope.checks.is_empty() {
        k.require(&[Cap::Check])?;
    }
    let mut sw = Sweep {
        job,
        scope,
        opts,
        finders: Vec::new(),
        files: BTreeMap::new(),
        listing: None,
        exists: BTreeMap::new(),
        evidence: BTreeMap::new(),
        test_files: BTreeMap::new(),
        scan_cost: 0,
        start: None,
        hard: Vec::new(),
        hard_keys: BTreeMap::new(),
        floor: BTreeMap::new(),
        unstable: BTreeSet::new(),
        passes: Vec::new(),
        fixes: Vec::new(),
        skipped: Vec::new(),
        pass_no: 0,
        current: None,
        local_usage: None,
        cleanup_rep: None,
    };
    sw.finders = sw.usable_finders(k)?;
    let names: Vec<&str> = sw.finders.iter().map(|f| f.name()).collect();
    let detail = format!(
        "{} with {} ({:?}); finders: {}; stop after {} pass(es) in a row without improvement",
        scope.describe(),
        k.run.profile.name,
        k.tier(),
        names.join(", "),
        opts.stale_passes
    );
    k.emit(Event::Stage { name: "local sweep".into(), detail });
    k.enter(Phase::Observe);
    let (cur, stop, detail) = match sw.local(k, cleanup) {
        Ok(x) => x,
        Err(h) => return Err(sw.halted(k, h, None, cleanup)),
    };
    let local_usage = k.run.usage.clone();
    sw.local_usage = Some(local_usage.clone());
    let (fin, creport) = match cleanup {
        Some(c) => match sw.cleanup(k, cur, c) {
            Ok((fin, rep)) => (fin, Some(rep)),
            Err(h) => return Err(sw.halted(k, h, Some((stop, detail)), cleanup)),
        },
        None => (cur, None),
    };
    sw.finish(k, fin, stop, &detail, creport, cleanup, &local_usage)
}

impl Sweep<'_> {
    // --- tools and caches ------------------------------------------------------

    /// The scope's finders that can run with the offered tools.
    fn usable_finders(&self, k: &mut Kernel<'_>) -> Result<Vec<FinderKind>, Halt> {
        let explicit_files = self.scope.paths.iter().any(|p| !p.contains(['*', '?']) && p.contains('.'));
        let mut v = Vec::new();
        let mut off = Vec::new();
        for f in self.scope.finder_order() {
            let why = match f {
                FinderKind::CheckErrors | FinderKind::Warnings | FinderKind::FailingTests if self.scope.checks.is_empty() => Some("the scope names no checks"),
                FinderKind::Findings if self.scope.findings.is_empty() => Some("no findings were passed in"),
                FinderKind::Todos if !(k.map.has(Cap::Search) || k.map.has(Cap::List) || explicit_files) => Some("no search or file-list tool"),
                FinderKind::Markdown if !(k.map.has(Cap::List) || explicit_files) => Some("no file-list tool"),
                _ => None,
            };
            match why {
                Some(w) => off.push(format!("{} ({w})", f.name())),
                None => v.push(f),
            }
        }
        if !off.is_empty() {
            k.decide(format!("finders off: {}", off.join(", ")));
        }
        if v.is_empty() {
            return Err(Halt::stop(StopReason::MissingTool, format!("no finder can run for this scope: {}", off.join(", "))));
        }
        Ok(v)
    }

    fn read_paged(k: &mut Kernel<'_>, path: &str, guarded: bool) -> Result<Option<String>, Halt> {
        let mut lines: Vec<String> = Vec::new();
        let mut start = 1u32;
        for _ in 0..10 {
            let args = [("path", Value::String(path.to_string())), ("start", Value::from(start)), ("end", Value::from(start + 399))];
            let out = if guarded { k.tool(Cap::Read, &args)? } else { k.tool_unguarded(Cap::Read, &args)? };
            if !out.ok {
                return Ok(if lines.is_empty() { None } else { Some(lines.join("\n") + "\n") });
            }
            let (got, next) = parse_read(&out.output, start);
            let n = got.len();
            lines.extend(got.into_iter().map(|(_, l)| l));
            match next {
                Some(s) if n > 0 => start = s,
                _ => break,
            }
        }
        Ok(Some(if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" }))
    }

    /// A file's text, read once and then kept up to date by the sweep's own writes.
    fn read(&mut self, k: &mut Kernel<'_>, path: &str) -> Result<Option<String>, Halt> {
        if let Some(t) = self.files.get(path) {
            return Ok(Some(t.clone()));
        }
        let Some(t) = Self::read_paged(k, path, true)? else { return Ok(None) };
        // The first version seeds the oscillation detector (A → B → A).
        k.note_file(path, &t)?;
        self.files.insert(path.to_string(), t.clone());
        Ok(Some(t))
    }

    /// The project's files (once per run): the list tool, else the scope's explicit file paths.
    fn listing(&mut self, k: &mut Kernel<'_>) -> Result<(Vec<String>, bool), Halt> {
        if let Some(l) = &self.listing {
            return Ok(l.clone());
        }
        let l = if k.map.has(Cap::List) {
            let out = k.tool(Cap::List, &[("glob", Value::String("**/*".into()))])?;
            match serde_json::from_str::<Value>(&out.output) {
                Ok(v) if out.ok => {
                    let files: Vec<String> = v.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                    let complete = !v.get("truncated").and_then(Value::as_bool).unwrap_or(false);
                    (files, complete)
                }
                _ if out.ok => (out.output.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect(), true),
                _ => (vec![], false),
            }
        } else {
            (self.scope.paths.iter().filter(|p| !p.contains(['*', '?']) && p.contains('.')).cloned().collect(), false)
        };
        self.listing = Some(l.clone());
        Ok(l)
    }

    /// Does a project file exist? Answered by the list when it is complete,
    /// else by trying to read it (once).
    fn exists(&mut self, k: &mut Kernel<'_>, path: &str) -> Result<bool, Halt> {
        let (files, complete) = self.listing(k)?;
        if files.iter().any(|f| f == path) || self.files.contains_key(path) {
            return Ok(true);
        }
        if complete {
            return Ok(false);
        }
        if let Some(e) = self.exists.get(path) {
            return Ok(*e);
        }
        let out = k.tool(Cap::Read, &[("path", Value::String(path.to_string())), ("start", Value::from(1)), ("end", Value::from(1))])?;
        self.exists.insert(path.to_string(), out.ok);
        Ok(out.ok)
    }

    fn scope_files(&mut self, k: &mut Kernel<'_>) -> Result<Vec<String>, Halt> {
        let (files, _) = self.listing(k)?;
        Ok(files.into_iter().filter(|f| self.scope.contains(f)).collect())
    }

    fn issue(&self, finder: FinderKind, path: &str, line: u32, message: String, source: &str, fingerprint: &str) -> Issue {
        Issue {
            key: format!("{}|{path}|{fingerprint}", finder.name()),
            finder,
            path: path.to_string(),
            line,
            message,
            source: source.to_string(),
            privacy: self.scope.privacy_of(path),
        }
    }

    // --- scanning ----------------------------------------------------------------

    /// Run the scope's checks, then every finder in priority order.
    fn scan(&mut self, k: &mut Kernel<'_>) -> Result<Scan, Halt> {
        let calls0 = k.run.usage.tool_calls;
        let mut checks = BTreeMap::new();
        let mut outs: Vec<(String, Vec<mn_tune::retry::Diag>, Vec<FailedTest>)> = Vec::new();
        for id in &self.scope.checks {
            let out = k.check(id)?;
            let diags = out.diags;
            let tests = failing_tests(&out.text);
            let count = |s: Severity| diags.iter().filter(|d| d.severity == s).count() as u32;
            checks.insert(id.clone(), CheckState { passed: out.passed, errors: count(Severity::Error), warnings: count(Severity::Warning), failing_tests: tests.len() as u32 });
            outs.push((id.clone(), diags, tests));
        }
        let mut issues = Vec::new();
        for f in self.finders.clone() {
            match f {
                FinderKind::CheckErrors => {
                    for (id, diags, _) in &outs {
                        for d in diags.iter().filter(|d| d.severity == Severity::Error) {
                            if let (Some(file), Some(line)) = (&d.file, d.line) {
                                if self.scope.contains(file) {
                                    issues.push(self.issue(f, file, line, format!("error: {}", d.message), id, &format!("{id}|{}", norm(&d.message))));
                                }
                            }
                        }
                    }
                }
                FinderKind::Warnings => {
                    let mut ws: Vec<(String, String, u32, String)> = Vec::new();
                    if k.map.has(Cap::Diagnostics) {
                        let out = k.tool(Cap::Diagnostics, &[])?;
                        let v: Value = serde_json::from_str(&out.output).unwrap_or(Value::Null);
                        for r in v.get("results").and_then(Value::as_array).into_iter().flatten() {
                            let id = r.get("id").and_then(Value::as_str).unwrap_or("");
                            // Only checks this scan ran: a stale result could never show a fix.
                            if !self.scope.checks.iter().any(|c| c == id) {
                                continue;
                            }
                            for d in r.get("diagnostics").and_then(Value::as_array).into_iter().flatten() {
                                let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                                let line = d.get("line").and_then(Value::as_u64).unwrap_or(0) as u32;
                                if s("severity").to_lowercase().starts_with("warn") && !s("file").is_empty() && line > 0 {
                                    ws.push((id.to_string(), s("file"), line, s("message")));
                                }
                            }
                        }
                    } else {
                        for (id, diags, _) in &outs {
                            for d in diags.iter().filter(|d| d.severity == Severity::Warning) {
                                if let (Some(file), Some(line)) = (&d.file, d.line) {
                                    ws.push((id.clone(), file.clone(), line, d.message.clone()));
                                }
                            }
                        }
                    }
                    for (id, file, line, msg) in ws {
                        if self.scope.contains(&file) {
                            issues.push(self.issue(f, &file, line, format!("warning: {msg}"), &id, &format!("{id}|{}", norm(&msg))));
                        }
                    }
                }
                FinderKind::FailingTests => {
                    for (id, _, tests) in outs.clone() {
                        for t in tests {
                            let (path, line) = self.locate_test(k, &t)?;
                            let msg = format!("test `{}` fails{}", t.name, if t.message.is_empty() { String::new() } else { format!(": {}", t.message) });
                            let mut i = self.issue(f, &path, line, msg, &id, &format!("{id}|{}", t.name));
                            if path.is_empty() {
                                i.line = 0;
                            }
                            issues.push(i);
                        }
                    }
                }
                FinderKind::Findings => {
                    for (n, fd) in self.scope.findings.clone().iter().enumerate() {
                        let Some(text) = self.read(k, &fd.path)? else { continue };
                        let ev = match &fd.evidence {
                            Some(e) => e.clone(),
                            None => self.evidence.entry(n).or_insert_with(|| text.lines().nth(fd.line.saturating_sub(1) as usize).unwrap_or("").trim().to_string()).clone(),
                        };
                        if ev.is_empty() {
                            continue;
                        }
                        let hit = text.lines().enumerate().filter(|(_, l)| l.contains(&ev)).min_by_key(|(i, _)| (*i as i64 + 1 - i64::from(fd.line)).abs()).map(|(i, _)| i as u32 + 1);
                        if let Some(line) = hit {
                            let mut i = self.issue(f, &fd.path, line, format!("{}: {}", fd.rule, fd.message), &fd.rule, &format!("{}|{ev}", fd.rule));
                            if fd.local_only {
                                i.privacy = Privacy::LocalOnly;
                            }
                            issues.push(i);
                        }
                    }
                }
                FinderKind::Todos => {
                    let mut hits: Vec<(String, u32, String)> = Vec::new();
                    if k.map.has(Cap::Search) {
                        for q in ["TODO", "FIXME"] {
                            let out = k.tool(Cap::Search, &[("query", Value::String(q.into())), ("max_results", Value::from(100))])?;
                            if out.ok {
                                for h in search_hits(&out.output) {
                                    if self.scope.contains(&h.0) && !hits.iter().any(|x| x.0 == h.0 && x.1 == h.1) {
                                        hits.push(h);
                                    }
                                }
                            }
                        }
                    } else {
                        for p in self.scope_files(k)? {
                            if let Some(text) = self.read(k, &p)? {
                                hits.extend(text.lines().enumerate().map(|(i, l)| (p.clone(), i as u32 + 1, l.to_string())));
                            }
                        }
                    }
                    hits.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
                    for (path, line, snippet) in hits {
                        if let Some((_, m)) = todo_markers(&snippet).into_iter().next() {
                            issues.push(self.issue(f, &path, line, m.clone(), "todo", &norm(&m)));
                        }
                    }
                }
                FinderKind::Markdown => {
                    let (known, complete) = self.listing(k)?;
                    for p in self.scope_files(k)?.into_iter().filter(|p| p.ends_with(".md")) {
                        let Some(text) = self.read(k, &p)? else { continue };
                        let cached: BTreeSet<String> = self.files.keys().cloned().collect();
                        let probs = markdown_problems(&p, &text, &|t: &str| known.iter().any(|x| x == t) || cached.contains(t), &known);
                        for pr in probs {
                            if pr.kind == "broken_link" && !complete {
                                // The list is not complete: confirm by reading the target.
                                let dir = p.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                                let target = pr.detail.split(['#', '?']).next().unwrap_or("").to_string();
                                if !target.is_empty() && self.exists(k, &crate::sweep::resolve_link(dir, &target))? {
                                    continue;
                                }
                            }
                            issues.push(self.issue(f, &p, pr.line, pr.message.clone(), "markdown", &format!("{}|{}", pr.kind, pr.detail)));
                        }
                    }
                }
            }
        }
        self.scan_cost = k.run.usage.tool_calls - calls0;
        let q = quality(&issues, &checks);
        Ok(Scan { issues, checks, quality: q })
    }

    /// file:line of a failing test: its panic or traceback location, else
    /// its definition (found with the search tool, once per test).
    fn locate_test(&mut self, k: &mut Kernel<'_>, t: &FailedTest) -> Result<(String, u32), Halt> {
        if let (Some(f), Some(l)) = (&t.file, t.line) {
            if self.scope.contains(f) {
                return Ok((f.clone(), l));
            }
        }
        let short = t.name.rsplit("::").next().unwrap_or(&t.name).to_string();
        let file = match &t.file {
            Some(f) => Some(f.clone()),
            None => match self.test_files.get(&short) {
                Some(f) => f.clone(),
                None => {
                    let mut found = None;
                    if k.map.has(Cap::Search) {
                        for q in [format!("fn {short}"), format!("def {short}")] {
                            let out = k.tool(Cap::Search, &[("query", Value::String(q))])?;
                            found = search_hits(&out.output).into_iter().map(|h| h.0).find(|p| self.scope.contains(p));
                            if found.is_some() {
                                break;
                            }
                        }
                    }
                    self.test_files.insert(short.clone(), found.clone());
                    found
                }
            },
        };
        if let Some(f) = file.filter(|f| self.scope.contains(f)) {
            if let Some(text) = self.read(k, &f)? {
                let pats = [format!("fn {short}"), format!("def {short}")];
                if let Some(n) = text.lines().position(|l| pats.iter().any(|p| l.contains(p.as_str()))) {
                    return Ok((f, n as u32 + 1));
                }
            }
        }
        Ok((String::new(), 0))
    }

    /// The first eligible issue in finder priority order (each finder offers at most one).
    fn offer(&self, cur: &Scan) -> Option<Issue> {
        self.finders.iter().find_map(|f| cur.issues.iter().find(|i| i.finder == *f && i.located() && !self.hard_keys.contains_key(&i.key) && !self.unstable.contains(&i.key)).cloned())
    }

    fn mark_hard(&mut self, issue: &Issue, why: &str, pass: u32) {
        if !self.hard_keys.contains_key(&issue.key) {
            self.hard_keys.insert(issue.key.clone(), why.to_string());
            self.hard.push(HardIssue { issue: issue.clone(), why: why.to_string(), pass });
        }
    }

    // --- writing and undoing -------------------------------------------------------

    fn write(&mut self, k: &mut Kernel<'_>, path: &str, old: &str, new: &str) -> Result<Result<(), String>, Halt> {
        let out = if k.map.has(Cap::Edit) && !old.is_empty() {
            let (ot, nt) = minimal_unique_edit(old, new);
            k.tool(Cap::Edit, &[("path", Value::String(path.into())), ("old_text", Value::String(ot)), ("new_text", Value::String(nt))])?
        } else {
            k.tool(Cap::Write, &[("path", Value::String(path.into())), ("content", Value::String(new.into()))])?
        };
        if !out.ok {
            return Ok(Err(out.output));
        }
        self.files.insert(path.to_string(), new.to_string());
        Ok(Ok(()))
    }

    /// Undo an edit (`new` back to `old`): the inverse block through the
    /// edit tool, else the saved version through `restore_file_version`
    /// (read back to confirm), else the old text through the write tool.
    /// Unguarded: an edit nobody verified must never be left behind.
    fn revert(&mut self, k: &mut Kernel<'_>, path: &str, new: &str, old: &str) -> Result<(), Halt> {
        let p = Value::String(path.to_string());
        let mut tried = Vec::new();
        if k.map.has(Cap::Edit) && !new.is_empty() {
            let (ot, nt) = minimal_unique_edit(new, old);
            let out = k.tool_unguarded(Cap::Edit, &[("path", p.clone()), ("old_text", Value::String(ot)), ("new_text", Value::String(nt))])?;
            if out.ok {
                self.files.insert(path.to_string(), old.to_string());
                return Ok(());
            }
            tried.push(format!("edit: {}", clip(&out.output, 100)));
        }
        if k.map.has(Cap::Restore) {
            let out = k.tool_unguarded(Cap::Restore, &[("path", p.clone()), ("version", Value::from(1))])?;
            if out.ok {
                if Self::read_paged(k, path, false)?.as_deref() == Some(old) {
                    k.decide(format!("undid the edit to {path} by restoring the saved version"));
                    self.files.insert(path.to_string(), old.to_string());
                    return Ok(());
                }
                tried.push("restore: the restored text is not the text before the edit".into());
            } else {
                tried.push(format!("restore: {}", clip(&out.output, 100)));
            }
        }
        if k.map.has(Cap::Write) {
            let out = k.tool_unguarded(Cap::Write, &[("path", p), ("content", Value::String(old.to_string()))])?;
            if out.ok {
                self.files.insert(path.to_string(), old.to_string());
                return Ok(());
            }
            tried.push(format!("write: {}", clip(&out.output, 100)));
        }
        Err(Halt::stop(StopReason::RevertFailed, format!("could not undo the unverified edit to {path} ({}); restore it from local history", tried.join("; "))))
    }

    // --- one fix ---------------------------------------------------------------------

    /// One `SweepFix` step on `issue`, applied and verified against `before`.
    /// `tier`: the paid tier in the cleanup stage (through the escalator).
    fn attempt(&mut self, k: &mut Kernel<'_>, issue: &Issue, before: &Scan, stage: Stage, tier: Option<Tier>, earlier: &str) -> Result<Attempt, Halt> {
        let path = issue.path.clone();
        let Some(text) = self.read(k, &path)? else { return Ok(Attempt::NoEdit(format!("cannot read {path}"))) };
        let w = self.opts.window as usize;
        let line = issue.line as usize;
        let (lo, hi) = (line.saturating_sub(w).max(1), (line + w).min(text.lines().count().max(1)));
        let obj = step(self.job, "fix");
        let inputs = Inputs::new().with("issue", issue.headline()).with("file", &path).with("code", numbered(&text, lo, hi)).with("earlier", earlier);
        let mut ctx = AcceptCtx::default();
        ctx.files.insert(path.clone(), text.clone());
        ctx.default_path = Some(path.clone());
        ctx.window = Some((lo, hi));
        let opts = SolveOpts {
            strategy: if tier.is_some() { "cleanup" } else { "sweep" }.into(),
            ctx: ctx.clone(),
            no_escalate: true,
            on_tier: tier,
            role: tier.map(|_| StepRole::Cleanup),
            why: format!("cleanup: {}", clip(&issue.headline(), 160)),
            ..Default::default()
        };
        k.enter(Phase::Act);
        let v = match k.try_solve(&obj, &inputs, &opts) {
            Ok(Ok(v)) => v,
            Ok(Err(problems)) => return Ok(Attempt::NoEdit(format!("no edit met the contract: {}", problems.join("; ")))),
            Err(Halt::Stop(StopReason::Looping, why)) if tier.is_none() => return Ok(Attempt::Stuck(why)),
            Err(h) => return Err(h),
        };
        let new = match objective::apply_edits(&v, &ctx) {
            Ok(m) => match m.into_iter().next() {
                Some((_, t)) => t,
                None => return Ok(Attempt::NoEdit("the block changes nothing".into())),
            },
            Err(e) => return Ok(Attempt::NoEdit(e)),
        };
        // Keep enough tool calls to verify the edit and, if needed, undo it.
        let left = Left::of(&k.run.limits, &k.run.usage);
        if left.tool_calls < self.scan_cost + 2 {
            return Ok(Attempt::NoBudget(format!("{} tool call(s) left; verifying a fix needs {}", left.tool_calls, self.scan_cost + 2)));
        }
        if let Err(msg) = self.write(k, &path, &text, &new)? {
            return Ok(Attempt::NoEdit(format!("the edit could not be written: {}", clip(&msg, 160))));
        }
        k.enter(Phase::Check);
        let after = match self.scan(k) {
            Ok(s) => s,
            Err(h) => {
                self.revert(k, &path, &new, &text)?;
                return Err(h);
            }
        };
        let j = judge(issue, before, &after, &self.floor);
        if !j.reappeared.is_empty() {
            k.enter(Phase::Reflect);
            self.revert(k, &path, &new, &text)?;
            let names: Vec<String> = j.reappeared.iter().map(Issue::headline).collect();
            for i in &j.reappeared {
                self.unstable.insert(i.key.clone());
            }
            let why = format!("{} came back after it was fixed (a flaky check, or fixes that undo each other); undid the last edit", names.join("; "));
            return Ok(Attempt::Oscillation(why, j.reappeared));
        }
        if let Some(why) = j.rejection() {
            k.enter(Phase::Reflect);
            k.decide(format!("rejected the fix for {}: {why}; undoing it", issue.headline()));
            self.revert(k, &path, &new, &text)?;
            return Ok(Attempt::Reverted(why));
        }
        // An accepted edit that takes a file back to an earlier accepted version is oscillation too.
        if let Err(Halt::Stop(StopReason::Looping, why)) = k.note_file(&path, &new) {
            self.revert(k, &path, &new, &text)?;
            return Ok(Attempt::Oscillation(why, vec![]));
        }
        let (cb, ca) = (counts(before), counts(&after));
        for (key, nb) in &cb {
            let na = ca.get(key).copied().unwrap_or(0);
            if na < *nb {
                let f = self.floor.entry(key.to_string()).or_insert(na);
                *f = (*f).min(na);
            }
        }
        let n = self.fixes.len() as u32 + 1;
        let (old_text, new_text) = region_edit(&text, &new);
        self.fixes.push(FixRecord {
            n,
            pass: self.pass_no,
            stage,
            tier: tier.unwrap_or(k.tier()),
            issue: issue.clone(),
            path: path.clone(),
            old_text,
            new_text,
            diff: mn_tune::edits::unified_summary(&text, &new),
            replaces: None,
            replaced_by: None,
        });
        k.decide(format!("fix {n} verified: {}", issue.headline()));
        self.current = Some(after.clone());
        Ok(Attempt::Fixed { scan: after, fix: n })
    }

    #[allow(clippy::too_many_arguments)]
    fn record(&mut self, k: &mut Kernel<'_>, stage: Stage, tier: Tier, issue: &Issue, verdict: Verdict, why: &str, before: Quality, after: Quality, u0: &Usage) {
        let u = &k.run.usage;
        let p = PassRecord {
            n: self.pass_no,
            stage,
            tier,
            issue: issue.headline(),
            key: issue.key.clone(),
            verdict,
            why: why.to_string(),
            before,
            after,
            model_calls: u.model_calls - u0.model_calls,
            tokens: u.tokens() - u0.tokens(),
            ms: u.wall_ms - u0.wall_ms,
        };
        k.emit(Event::SweepPass { pass: p.clone() });
        self.passes.push(p);
    }

    fn skip(&mut self, what: String, why: String) {
        self.skipped.push(Skipped { what, why });
    }

    // --- the local stage ---------------------------------------------------------------

    /// Why the local stage should stop for budget: it keeps the paid tier's
    /// share of the run's limits, and one local step must fit.
    fn local_budget_short(&self, k: &Kernel<'_>, cleanup: Option<&CleanupOpts>) -> Option<String> {
        let left = Left::of(&k.run.limits, &k.run.usage);
        let d = objective::delivery_for(&step(self.job, "fix"), &k.run.profile);
        let need_calls = d.format_retries + 1;
        let need_tokens = need_calls * (d.max_tokens + 1500);
        let need_tools = self.scan_cost + 3;
        let (rc, rt, rtools) = cleanup.map_or((0, 0, 0), |c| (c.budget.max_calls, c.budget.max_tokens, (c.budget.max_calls + 1) * (self.scan_cost + 3)));
        let kept = |n: u32, what: &str| if cleanup.is_some() { format!(", {n} {what} kept for the paid tier") } else { String::new() };
        if left.model_calls < rc + need_calls {
            return Some(format!("{} model call(s) left{}, a local step may need {need_calls}", left.model_calls, kept(rc, "call(s)")));
        }
        if left.tokens < rt + need_tokens {
            return Some(format!("{} tokens left{}, a local step may need {need_tokens}", left.tokens, kept(rt, "tokens")));
        }
        if left.tool_calls < rtools + need_tools {
            return Some(format!("{} tool call(s) left{}, a pass needs {need_tools}", left.tool_calls, kept(rtools, "tool call(s)")));
        }
        None
    }

    /// Pass after pass until a stop rule fires.
    fn local(&mut self, k: &mut Kernel<'_>, cleanup: Option<&CleanupOpts>) -> Result<(Scan, SweepStop, String), Halt> {
        let mut cur = self.scan(k)?;
        self.start = Some(cur.clone());
        self.current = Some(cur.clone());
        let mut stale = 0u32;
        let mut passes = 0u32;
        loop {
            k.enter(Phase::Observe);
            if cur.issues.is_empty() {
                return Ok((cur, SweepStop::Clean, String::new()));
            }
            let Some(issue) = self.offer(&cur) else {
                let unlocated = cur.issues.iter().filter(|i| !i.located()).count();
                return Ok((cur, SweepStop::OnlyHardLeft, format!("{} hard, {unlocated} without a file:line, {} unstable", self.hard.len(), self.unstable.len())));
            };
            if stale >= self.opts.stale_passes {
                return Ok((cur, SweepStop::DiminishingReturns, format!("{stale} pass(es) in a row without a net improvement")));
            }
            if passes >= self.opts.max_passes {
                return Ok((cur, SweepStop::MaxPasses, format!("{passes} passes")));
            }
            if let Some(why) = self.local_budget_short(k, cleanup) {
                return Ok((cur, SweepStop::Budget, why));
            }
            passes += 1;
            self.pass_no += 1;
            let (u0, before) = (k.run.usage.clone(), cur.quality);
            k.decide(format!("pass {}: {}", self.pass_no, issue.headline()));
            let tier = k.tier();
            match self.attempt(k, &issue, &cur, Stage::Local, None, "")? {
                Attempt::Fixed { scan, .. } => {
                    stale = if scan.quality.better_than(&before) { 0 } else { stale + 1 };
                    self.record(k, Stage::Local, tier, &issue, Verdict::Fixed, "", before, scan.quality, &u0);
                    cur = scan;
                }
                Attempt::Reverted(why) => {
                    self.mark_hard(&issue, &why, self.pass_no);
                    self.record(k, Stage::Local, tier, &issue, Verdict::Reverted, &why, before, before, &u0);
                    stale += 1;
                }
                Attempt::NoEdit(why) => {
                    self.mark_hard(&issue, &why, self.pass_no);
                    self.record(k, Stage::Local, tier, &issue, Verdict::NoEdit, &why, before, before, &u0);
                    stale += 1;
                }
                Attempt::Oscillation(why, back) => {
                    cur.issues.extend(back);
                    cur.quality = quality(&cur.issues, &cur.checks);
                    self.current = Some(cur.clone());
                    self.record(k, Stage::Local, tier, &issue, Verdict::Oscillation, &why, before, cur.quality, &u0);
                    return Ok((cur, SweepStop::Oscillation, why));
                }
                Attempt::NoBudget(why) => {
                    self.pass_no -= 1;
                    return Ok((cur, SweepStop::Budget, why));
                }
                Attempt::Stuck(why) => {
                    self.mark_hard(&issue, &why, self.pass_no);
                    self.record(k, Stage::Local, tier, &issue, Verdict::NoEdit, &why, before, before, &u0);
                    return Ok((cur, SweepStop::DiminishingReturns, why));
                }
            }
            k.run.usage.iterations += 1;
        }
    }

    // --- the cleanup stage ---------------------------------------------------------------

    /// Run-level room for one more cleanup item (the paid caps are the kernel's).
    fn cleanup_budget_short(&self, k: &Kernel<'_>) -> Option<(CleanupStop, String)> {
        if let Some(why) = k.paid.as_ref().and_then(|b| b.refuse(&k.run.usage, 0, 0)) {
            return Some((CleanupStop::PaidBudget, format!("paid budget: {why}")));
        }
        let left = Left::of(&k.run.limits, &k.run.usage);
        let need_tools = 2 * self.scan_cost + 4;
        if left.model_calls < 2 || left.tool_calls < need_tools {
            return Some((CleanupStop::RunBudget, format!("run budget: {} model call(s) and {} tool call(s) left, an item needs 2 and {need_tools}", left.model_calls, left.tool_calls)));
        }
        None
    }

    fn cleanup(&mut self, k: &mut Kernel<'_>, cur: Scan, c: &CleanupOpts) -> Result<(Scan, CleanupReport), Halt> {
        let local: Vec<u32> = self.fixes.iter().filter(|f| f.stage == Stage::Local).map(|f| f.n).collect();
        let review_n = if c.review { local.len() } else { 0 };
        let hard_n = if c.hard { self.hard.len() } else { 0 };
        let caps = format!("{} call(s), {} tokens{}", c.budget.max_calls, c.budget.max_tokens, if c.budget.max_cost_micros > 0 { format!(", {}", usd(c.budget.max_cost_micros)) } else { String::new() });
        k.emit(Event::Stage {
            name: "cleanup".into(),
            detail: format!("paid tier ({:?}) through the escalator, role \"cleanup\": review {review_n} local fix(es), attempt {hard_n} hard issue(s); its own caps: {caps}", c.tier),
        });
        let mut rep = CleanupReport { tier: c.tier, stop: CleanupStop::Done, detail: String::new(), reviewed: 0, flagged: vec![] };
        self.cleanup_rep = Some(rep.clone());
        if review_n == 0 && hard_n == 0 {
            rep.stop = CleanupStop::NothingToDo;
            rep.detail = "nothing for the paid tier to do".into();
            return Ok((cur, rep));
        }
        if !k.escalator_configured() {
            rep.stop = CleanupStop::NoEscalator;
            rep.detail = "skipped: no paid tier is configured (Runner::escalator)".into();
            for h in self.hard.clone().iter().take(hard_n) {
                self.skip(format!("hard issue {}", h.issue.headline()), "no paid tier is configured (no escalator)".into());
            }
            return Ok((cur, rep));
        }
        k.paid = Some(c.budget.clone());
        let mut cur = cur;
        let res = self.cleanup_items(k, &mut cur, c, &mut rep);
        k.paid = None;
        self.cleanup_rep = Some(rep.clone());
        res?;
        if rep.detail.is_empty() {
            let fixed = self.fixes.iter().filter(|f| f.stage == Stage::Cleanup).count();
            rep.detail = format!("done: {fixed} fix(es) by the paid tier");
        }
        k.emit(Event::Stage { name: "final verification".into(), detail: "every scope check and finder runs again; the result is compared with the start".into() });
        k.enter(Phase::Check);
        let fin = self.scan(k)?;
        Ok((fin, rep))
    }

    fn cleanup_items(&mut self, k: &mut Kernel<'_>, cur: &mut Scan, c: &CleanupOpts, rep: &mut CleanupReport) -> Result<(), Halt> {
        let cloud = c.tier == Tier::Cloud;
        let mut stopped: Option<(CleanupStop, String)> = None;
        // (a) Review the accumulated local diff; redo the flagged fixes.
        if c.review {
            let local: Vec<FixRecord> = self.fixes.iter().filter(|f| f.stage == Stage::Local).cloned().collect();
            let (shown, hidden): (Vec<FixRecord>, Vec<FixRecord>) = local.into_iter().partition(|f| !(cloud && f.issue.privacy == Privacy::LocalOnly));
            for f in &hidden {
                self.skip(format!("review of fix {} ({})", f.n, f.issue.headline()), "local-only: not sent to the cloud tier".into());
            }
            if !shown.is_empty() {
                stopped = self.cleanup_budget_short(k);
            }
            if !shown.is_empty() && stopped.is_none() {
                // Numbered 1..n among the fixes shown, so nothing hidden is even hinted at.
                let text: Vec<String> = shown.iter().enumerate().map(|(i, f)| format!("Fix {}: {}\n{}", i + 1, f.issue.headline(), f.diff.trim_end())).collect();
                let obj = step(self.job, "review");
                let opts = SolveOpts {
                    strategy: "cleanup".into(),
                    ctx: AcceptCtx { fixes: shown.len(), ..Default::default() },
                    no_escalate: true,
                    on_tier: Some(c.tier),
                    role: Some(StepRole::Cleanup),
                    why: format!("cleanup: review {} local fix(es)", shown.len()),
                    ..Default::default()
                };
                k.enter(Phase::Act);
                match k.try_solve(&obj, &Inputs::new().with("fixes", text.join("\n\n")), &opts) {
                    Ok(Ok(v)) => {
                        rep.reviewed = shown.len() as u32;
                        let mut notes = Vec::new();
                        for f in v.get("findings").and_then(Value::as_array).into_iter().flatten() {
                            let i = f.get("fix").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let Some(fix) = shown.get(i.wrapping_sub(1)) else { continue };
                            let verdict = f.get("verdict").and_then(Value::as_str).unwrap_or("ok").to_string();
                            let problem = f.get("problem").and_then(Value::as_str).unwrap_or("").to_string();
                            if verdict != "ok" && !notes.iter().any(|n: &ReviewNote| n.fix == fix.n) {
                                notes.push(ReviewNote { fix: fix.n, verdict, problem });
                            }
                        }
                        k.decide(format!("cleanup review: {} of {} local fix(es) flagged", notes.len(), shown.len()));
                        rep.flagged = notes.clone();
                        for note in notes {
                            if let Some(s) = stopped.clone() {
                                self.skip(format!("redo of fix {}", note.fix), s.1);
                                continue;
                            }
                            stopped = self.redo(k, cur, c, &note)?;
                        }
                    }
                    Ok(Err(p)) => k.decide(format!("cleanup: the review did not meet its contract ({}); the local fixes stay as verified", p.join("; "))),
                    Err(Halt::Stop(StopReason::PaidBudget, why)) => stopped = Some((CleanupStop::PaidBudget, format!("paid budget: {why}"))),
                    Err(Halt::Stop(StopReason::ModelError, why)) => stopped = Some((CleanupStop::Refused, format!("the paid tier refused or failed: {why}"))),
                    Err(h) => return Err(h),
                }
                if let Some((_, why)) = &stopped {
                    if rep.reviewed == 0 {
                        self.skip(format!("review of {} local fix(es)", shown.len()), why.clone());
                    }
                }
            }
        }
        // (b) The issues the local model could not fix.
        if c.hard {
            for h in self.hard.clone() {
                let what = format!("hard issue {}", h.issue.headline());
                if let Some((_, why)) = &stopped {
                    self.skip(what, why.clone());
                    continue;
                }
                if cloud && h.issue.privacy == Privacy::LocalOnly {
                    self.skip(what, "local-only: not sent to the cloud tier".into());
                    continue;
                }
                let Some(issue) = cur.issues.iter().find(|i| i.key == h.issue.key).cloned() else {
                    self.skip(what, "already gone".into());
                    continue;
                };
                if let Some(s) = self.cleanup_budget_short(k) {
                    self.skip(what, s.1.clone());
                    stopped = Some(s);
                    continue;
                }
                self.pass_no += 1;
                let (u0, before) = (k.run.usage.clone(), cur.quality);
                let earlier = format!("A smaller model's attempt was rejected: {}", h.why);
                match self.attempt(k, &issue, cur, Stage::Cleanup, Some(c.tier), &earlier) {
                    Ok(Attempt::Fixed { scan, .. }) => {
                        self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::Fixed, "", before, scan.quality, &u0);
                        *cur = scan;
                    }
                    Ok(Attempt::Reverted(why)) => self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::Reverted, &why, before, before, &u0),
                    Ok(Attempt::NoEdit(why)) | Ok(Attempt::Stuck(why)) => self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::NoEdit, &why, before, before, &u0),
                    Ok(Attempt::Oscillation(why, back)) => {
                        cur.issues.extend(back);
                        cur.quality = quality(&cur.issues, &cur.checks);
                        self.current = Some(cur.clone());
                        self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::Oscillation, &why, before, cur.quality, &u0);
                        stopped = Some((CleanupStop::Done, why));
                    }
                    Ok(Attempt::NoBudget(why)) => {
                        self.pass_no -= 1;
                        self.skip(what, why.clone());
                        stopped = Some((CleanupStop::RunBudget, why));
                    }
                    Err(Halt::Stop(StopReason::PaidBudget, why)) => {
                        self.pass_no -= 1;
                        let why = format!("paid budget: {why}");
                        self.skip(what, why.clone());
                        stopped = Some((CleanupStop::PaidBudget, why));
                    }
                    Err(Halt::Stop(StopReason::ModelError, why)) => {
                        self.pass_no -= 1;
                        let why = format!("the paid tier refused or failed: {why}");
                        self.skip(what, why.clone());
                        stopped = Some((CleanupStop::Refused, why));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        if let Some((s, why)) = stopped {
            rep.stop = s;
            rep.detail = why;
        }
        Ok(())
    }

    /// Redo a local fix the review flagged: undo it, confirm its issue is
    /// back, let the paid tier fix it under the same contract; if that does
    /// not verify, put the local fix back (code verified it once).
    fn redo(&mut self, k: &mut Kernel<'_>, cur: &mut Scan, c: &CleanupOpts, note: &ReviewNote) -> Result<Option<(CleanupStop, String)>, Halt> {
        let Some(fix) = self.fixes.iter().find(|f| f.n == note.fix).cloned() else { return Ok(None) };
        let what = format!("redo of fix {} ({})", fix.n, fix.issue.headline());
        if let Some(s) = self.cleanup_budget_short(k) {
            self.skip(what, s.1.clone());
            return Ok(Some(s));
        }
        let Some(text) = self.read(k, &fix.path)? else {
            self.skip(what, format!("cannot read {}", fix.path));
            return Ok(None);
        };
        if text.matches(fix.new_text.as_str()).count() != 1 {
            self.skip(what, "cannot isolate the fix any more (later changes touched the same lines); it stays".into());
            return Ok(None);
        }
        let undone = text.replacen(&fix.new_text, &fix.old_text, 1);
        self.pass_no += 1;
        let (u0, before) = (k.run.usage.clone(), cur.quality);
        if let Err(msg) = self.write(k, &fix.path, &text, &undone)? {
            self.pass_no -= 1;
            self.skip(what, format!("could not undo it: {}", clip(&msg, 120)));
            return Ok(None);
        }
        let base = match self.scan(k) {
            Ok(s) => s,
            Err(h) => {
                self.revert(k, &fix.path, &undone, &text)?;
                return Err(h);
            }
        };
        let Some(issue) = base.issues.iter().find(|i| i.key == fix.issue.key).cloned() else {
            self.revert(k, &fix.path, &undone, &text)?;
            self.pass_no -= 1;
            self.skip(what, "undoing the fix did not bring its issue back; it stays".into());
            return Ok(None);
        };
        let earlier = format!("A reviewer flagged the earlier fix for this issue as {}: {}. The earlier fix was:\n{}", note.verdict, note.problem, fix.diff.trim_end());
        let res = self.attempt(k, &issue, &base, Stage::Cleanup, Some(c.tier), &earlier);
        match res {
            Ok(Attempt::Fixed { scan, fix: n }) => {
                if let Some(f) = self.fixes.iter_mut().find(|f| f.n == fix.n) {
                    f.replaced_by = Some(n);
                }
                if let Some(f) = self.fixes.iter_mut().find(|f| f.n == n) {
                    f.replaces = Some(fix.n);
                }
                self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::Replaced, &format!("redid fix {} ({})", fix.n, note.verdict), before, scan.quality, &u0);
                *cur = scan;
                Ok(None)
            }
            other => {
                // Put the verified local fix back.
                self.revert(k, &fix.path, &undone, &text)?;
                let (why, stop) = match other {
                    Ok(Attempt::Reverted(w)) | Ok(Attempt::NoEdit(w)) | Ok(Attempt::Stuck(w)) | Ok(Attempt::NoBudget(w)) => (w, None),
                    Ok(Attempt::Oscillation(w, _)) => (w.clone(), Some((CleanupStop::Done, w))),
                    Ok(Attempt::Fixed { .. }) => unreachable!("handled above"),
                    Err(Halt::Stop(StopReason::PaidBudget, w)) => (format!("paid budget: {w}"), Some((CleanupStop::PaidBudget, format!("paid budget: {w}")))),
                    Err(Halt::Stop(StopReason::ModelError, w)) => (format!("the paid tier refused or failed: {w}"), Some((CleanupStop::Refused, format!("the paid tier refused or failed: {w}")))),
                    Err(e) => return Err(e),
                };
                self.record(k, Stage::Cleanup, c.tier, &issue, Verdict::Kept, &format!("kept local fix {}: {why}", fix.n), before, before, &u0);
                Ok(stop)
            }
        }
    }

    // --- the end ------------------------------------------------------------------------

    /// The run stopped mid-way (a limit, a cancel, a pause): keep a report of
    /// the latest verified state, then pass the halt on.
    fn halted(&mut self, k: &mut Kernel<'_>, h: Halt, local: Option<(SweepStop, String)>, opts: Option<&CleanupOpts>) -> Halt {
        let why = match &h {
            Halt::Stop(r, summary) => format!("the run stopped ({}): {}", r.describe(), clip(summary, 160)),
            Halt::Paused => "paused".to_string(),
        };
        let cur = self.current.clone().unwrap_or(Scan { issues: vec![], checks: BTreeMap::new(), quality: Quality::default() });
        let usage = self.local_usage.clone().unwrap_or_else(|| k.run.usage.clone());
        let (stop, detail) = local.unwrap_or((SweepStop::Stopped, why.clone()));
        let cleanup = self.cleanup_rep.clone().map(|mut c| {
            c.stop = CleanupStop::Stopped;
            c.detail = why.clone();
            c
        });
        self.save(k, &cur, stop, &detail, cleanup, opts, &usage, vec![]);
        h
    }

    #[allow(clippy::too_many_arguments)]
    fn report(&self, k: &Kernel<'_>, fin: &Scan, stop: SweepStop, detail: &str, cleanup: Option<CleanupReport>, opts: Option<&CleanupOpts>, local: &Usage, regressions: Vec<String>) -> SweepReport {
        let total = &k.run.usage;
        let in_place = |s: Stage| self.fixes.iter().filter(|f| f.stage == s && f.replaced_by.is_none()).count() as u32;
        let local_usage = TierUsage {
            tier: k.tier(),
            model: k.run.profile.name.clone(),
            calls: local.model_calls - local.escalated_calls,
            prompt_tokens: local.prompt_tokens - local.escalated_prompt_tokens,
            completion_tokens: local.completion_tokens - local.escalated_completion_tokens,
            cost_micros: 0,
            ms: local.wall_ms,
            fixes: in_place(Stage::Local),
        };
        let paid = opts.map(|c| {
            let (pt, ct) = (total.escalated_prompt_tokens - local.escalated_prompt_tokens, total.escalated_completion_tokens - local.escalated_completion_tokens);
            TierUsage {
                tier: c.tier,
                model: format!("escalator ({:?})", c.tier),
                calls: total.escalated_calls - local.escalated_calls,
                prompt_tokens: pt,
                completion_tokens: ct,
                cost_micros: c.budget.pricing.cost_micros(pt, ct),
                ms: total.wall_ms - local.wall_ms,
                fixes: in_place(Stage::Cleanup),
            }
        });
        SweepReport {
            scope: self.scope.describe(),
            stop,
            stop_detail: detail.to_string(),
            start: self.start.as_ref().map(|s| s.quality).unwrap_or_default(),
            end: fin.quality,
            passes: self.passes.clone(),
            fixes: self.fixes.clone(),
            hard: self.hard.clone(),
            left: fin.issues.clone(),
            skipped: self.skipped.clone(),
            cleanup,
            regressions,
            local: local_usage,
            paid,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn save(&self, k: &mut Kernel<'_>, fin: &Scan, stop: SweepStop, detail: &str, cleanup: Option<CleanupReport>, opts: Option<&CleanupOpts>, local: &Usage, regressions: Vec<String>) -> SweepReport {
        let r = self.report(k, fin, stop, detail, cleanup, opts, local, regressions);
        k.out.data = json!({ "sweep": r });
        k.out.answer = Some(r.markdown());
        let mut changed: Vec<String> = Vec::new();
        for f in self.fixes.iter().filter(|f| f.replaced_by.is_none() || f.stage == Stage::Cleanup) {
            if !changed.contains(&f.path) {
                changed.push(f.path.clone());
            }
        }
        k.out.files_changed = changed;
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(&self, k: &mut Kernel<'_>, fin: Scan, stop: SweepStop, detail: &str, cleanup: Option<CleanupReport>, opts: Option<&CleanupOpts>, local: &Usage) -> Result<Finish, Halt> {
        // The end state against the start: anything new is a regression.
        let mut regressions = Vec::new();
        if let Some(start) = &self.start {
            let (cs, cf) = (counts(start), counts(&fin));
            let mut seen = BTreeSet::new();
            for i in &fin.issues {
                if seen.insert(i.key.as_str()) && cf.get(i.key.as_str()).copied().unwrap_or(0) > cs.get(i.key.as_str()).copied().unwrap_or(0) && !self.unstable.contains(&i.key) {
                    regressions.push(i.headline());
                }
            }
            for (id, b) in &start.checks {
                if let Some(w) = fin.checks.get(id).and_then(|a| a.worse_than(b)) {
                    regressions.push(format!("`{id}` is worse than at the start: {w}"));
                }
            }
        }
        let r = self.save(k, &fin, stop, detail, cleanup, opts, local, regressions.clone());
        if !regressions.is_empty() {
            return Err(Halt::stop(StopReason::CheckFailed, format!("the final re-verification found what was not there at the start: {}", regressions.join("; "))));
        }
        let headline = r.headline();
        if fin.issues.is_empty() && fin.quality.failing_checks == 0 {
            return Ok(Finish::done(headline));
        }
        for i in fin.issues.iter().take(10) {
            let why = self.hard_keys.get(&i.key).map(|w| format!(" (the local model: {})", clip(w, 120))).unwrap_or_default();
            let q = if self.unstable.contains(&i.key) {
                format!("{} keeps coming back after it is fixed: a flaky check or competing edits?", i.headline())
            } else if !i.located() {
                format!("{} has no file:line the sweep can fix", i.headline())
            } else {
                format!("{} is still open{why}", i.headline())
            };
            k.out.questions.push(q);
        }
        if fin.issues.len() > 10 {
            k.out.questions.push(format!("and {} more issue(s)", fin.issues.len() - 10));
        }
        for (id, c) in fin.checks.iter().filter(|(_, c)| !c.passed) {
            if !fin.issues.iter().any(|i| &i.source == id) {
                k.out.questions.push(format!("`{id}` fails ({} error(s)) without a file:line the sweep can fix", c.errors));
            }
        }
        Ok(Finish::ask(headline))
    }
}
