//! The loop kernel: owns the [`Run`], enforces limits before every call,
//! journals every side effect, detects loops and progress, and emits events.
//! Recipes and strategies are straight-line Rust on top of it; every model
//! call they make is one small step with one job and a checked output.
//!
//! Checkpoint/resume works by journal replay: a resumed run re-executes the
//! (deterministic) recipe code from the start, and every model or tool call
//! whose request matches the next journal entry is answered from the journal
//! instead of being made again. No edit is applied twice, and the resumed run
//! ends exactly as an uninterrupted one would.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::detect::{self, LoopDetector};
use crate::model::{Escalator, Model, ModelProfile, StepReply, StepRequest, StepRole, Tier};
use crate::objective::{self, AcceptCtx, Inputs, Objective};
use crate::recipes::{self, Finish, Job};
use crate::run::{Entry, Event, Left, Limits, Outcome, PaidBudget, Phase, ProgressKind, Run, Stop, StopReason};
use crate::strategy::Strategy;
use crate::tools::{Cap, ToolMap, ToolOutcome, Tools};
use crate::util::{clip, fnv_str, norm_text};

/// Why the recipe code stopped early.
#[derive(Debug, Clone, PartialEq)]
pub enum Halt {
    Stop(StopReason, String),
    Paused,
}

impl Halt {
    pub fn stop(reason: StopReason, summary: impl Into<String>) -> Halt {
        Halt::Stop(reason, summary.into())
    }
}

/// Time source; injectable so tests and benchmarks are deterministic.
pub trait Clock {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
}

pub static SYSTEM_CLOCK: SystemClock = SystemClock;

/// Options for one contract-checked step.
#[derive(Debug, Clone, Default)]
pub struct SolveOpts {
    /// Strategy label shown in events.
    pub strategy: String,
    /// What was wrong last time (from recipe-level checks).
    pub feedback: Vec<String>,
    pub ctx: AcceptCtx,
    pub temperature: Option<f32>,
    /// Identical replies are expected (voting samples).
    pub allow_repeat: bool,
    /// Override the delivery's format retries.
    pub retries: Option<u32>,
    /// Do not escalate on failure even if the run allows it.
    pub no_escalate: bool,
    /// Send the first attempt straight to the bigger tier (the recipe saw the
    /// same errors come back). Ignored without an escalator.
    pub force_escalate: bool,
    /// Run every attempt of this step on this tier through the escalator
    /// (the sweep's cleanup stage). The delivery is computed for that tier;
    /// the objective (goal, inputs, output, checks) is unchanged.
    pub on_tier: Option<Tier>,
    /// Override `StepRequest.role` (routing and logs only; not part of the
    /// prompt, so the contract is unchanged).
    pub role: Option<StepRole>,
    /// Reason given to the escalator with `on_tier`.
    pub why: String,
}

impl SolveOpts {
    pub fn label(s: &str) -> Self {
        SolveOpts { strategy: s.to_string(), ..Default::default() }
    }
    pub fn with_ctx(mut self, ctx: AcceptCtx) -> Self {
        self.ctx = ctx;
        self
    }
    pub fn with_feedback(mut self, fb: Vec<String>) -> Self {
        self.feedback = fb;
        self
    }
}

/// Result of a project check.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckOut {
    pub passed: bool,
    /// Output text, diagnostics first.
    pub text: String,
    /// Error diagnostics.
    pub errors: Vec<mn_tune::retry::Diag>,
    /// Every diagnostic (errors, warnings, located notes), in output order.
    pub diags: Vec<mn_tune::retry::Diag>,
}

pub struct Kernel<'k> {
    pub run: Run,
    /// Outcome being built; copied into the run when it stops.
    pub out: Outcome,
    pub map: ToolMap,
    model: &'k dyn Model,
    tools: &'k dyn Tools,
    escalator: Option<&'k dyn Escalator>,
    clock: &'k dyn Clock,
    sink: Option<&'k mut dyn FnMut(&Event)>,
    replay: VecDeque<Entry>,
    emitted_before: usize,
    pause_after: Option<u32>,
    cancel: Option<&'k AtomicBool>,
    detect: LoopDetector,
    progressed: bool,
    world: u64,
    seen_outputs: BTreeSet<u64>,
    checks: BTreeMap<String, (bool, usize)>,
    step_no: u32,
    model_errors: u32,
    /// The paid tier's caps while they apply (set by the sweep's cleanup
    /// stage); every escalated call is checked against them first.
    pub paid: Option<PaidBudget>,
    /// Read-only tool results of this run. A repeated read (same tool, same
    /// arguments) is answered from here; any other tool call clears it.
    cache: mn_tune::cache::ResultCache,
}

/// Capabilities whose tools only read (their results may be cached).
const READ_ONLY_CAPS: &[Cap] = &[Cap::Search, Cap::Read, Cap::Calc, Cap::CadInfo, Cap::CadCheck, Cap::WebSearch, Cap::WebFetch, Cap::List, Cap::Diagnostics, Cap::Symbols, Cap::IndexAnswer];

/// The run cache: read-only tools of this run, 2 MB, kept for the whole run
/// (writes clear it, so entries never outlive the state they were read from).
fn run_cache(map: &ToolMap) -> mn_tune::cache::ResultCache {
    let names: Vec<&str> = READ_ONLY_CAPS.iter().filter_map(|c| map.get(*c)).collect();
    mn_tune::cache::ResultCache::new(2 << 20, std::time::Duration::from_secs(24 * 3600), &names)
}

fn estimate_msgs(req: &StepRequest) -> u32 {
    req.messages.iter().map(|m| mn_tune::estimate_tokens(&m.content) + 4).sum()
}

impl<'k> Kernel<'k> {
    pub fn profile(&self) -> &ModelProfile {
        &self.run.profile
    }

    pub fn tier(&self) -> Tier {
        self.run.profile.tier
    }

    pub fn uses(&self, s: impl Fn(&Strategy) -> bool) -> bool {
        self.run.strategies.iter().any(s)
    }

    pub fn emit(&mut self, e: Event) {
        let seq = self.run.events.len();
        if seq >= self.emitted_before {
            if let Some(sink) = self.sink.as_mut() {
                sink(&e);
            }
        }
        self.run.events.push(e);
    }

    /// Move the phase machine. Irregular transitions are recorded, not refused.
    pub fn enter(&mut self, to: Phase) {
        let from = self.run.phase;
        if from == to {
            return;
        }
        if !from.can_go(to) {
            self.decide(format!("irregular transition {from:?} -> {to:?}"));
        }
        self.run.phase = to;
        self.emit(Event::PhaseChanged { from, to });
    }

    pub fn decide(&mut self, why: impl Into<String>) {
        self.emit(Event::Decision { why: why.into() });
    }

    /// Text the user can always see (notes, restatements, critiques).
    pub fn scratch(&mut self, label: &str, text: &str) {
        self.out.scratchpad.push(format!("{label}: {text}"));
        self.emit(Event::Scratchpad { label: label.to_string(), text: text.to_string() });
    }

    pub fn progress(&mut self, kind: ProgressKind, detail: impl Into<String>) {
        self.progressed = true;
        self.emit(Event::Progress { kind, detail: detail.into() });
    }

    /// Close one iteration of a loop: stop after too many in a row without
    /// any progress signal.
    pub fn end_iteration(&mut self) -> Result<(), Halt> {
        self.run.usage.iterations += 1;
        if self.progressed {
            self.run.usage.no_progress_streak = 0;
        } else {
            self.run.usage.no_progress_streak += 1;
            if self.run.usage.no_progress_streak >= self.run.limits.max_no_progress {
                return Err(Halt::stop(StopReason::NoProgress, format!("{} iterations in a row without new information, a file change or a better check", self.run.usage.no_progress_streak)));
            }
        }
        self.progressed = false;
        Ok(())
    }

    fn guard(&self) -> Result<(), Halt> {
        if self.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(Halt::stop(StopReason::Cancelled, "cancelled by the user"));
        }
        let (l, u) = (&self.run.limits, &self.run.usage);
        if u.wall_ms >= l.max_wall_ms {
            return Err(Halt::stop(StopReason::WallTime, format!("used {} ms of {} ms", u.wall_ms, l.max_wall_ms)));
        }
        Ok(())
    }

    fn next_replay(&mut self, model: bool, key: u64) -> Option<Entry> {
        let matches = match self.replay.front() {
            Some(Entry::Model { key: k, .. }) => model && *k == key,
            Some(Entry::Tool { key: k, .. }) => !model && *k == key,
            None => return None,
        };
        if matches {
            self.replay.pop_front()
        } else {
            self.replay.clear();
            self.decide("the resumed run took a different path than the saved one; continuing live from here");
            None
        }
    }

    /// One raw model call with limits, journal, accounting and loop checks.
    pub fn call_model(&mut self, req: StepRequest, escalate: Option<(Tier, &str)>, allow_repeat: bool) -> Result<StepReply, Halt> {
        self.guard()?;
        if self.replay.is_empty() && self.pause_after.is_some_and(|n| self.run.usage.model_calls >= n) {
            return Err(Halt::Paused);
        }
        let est = estimate_msgs(&req);
        {
            let (l, u) = (&self.run.limits, &self.run.usage);
            if u.model_calls >= l.max_steps {
                return Err(Halt::stop(StopReason::MaxSteps, format!("{} model calls (limit {})", u.model_calls, l.max_steps)));
            }
            if u.tokens() + est > l.max_tokens {
                return Err(Halt::stop(StopReason::MaxTokens, format!("{} tokens used, the next step needs ~{est} (limit {})", u.tokens(), l.max_tokens)));
            }
            if let (Some(_), Some(b)) = (escalate, &self.paid) {
                if let Some(why) = b.refuse(u, est, req.max_tokens) {
                    return Err(Halt::stop(StopReason::PaidBudget, why));
                }
            }
        }
        let tier = escalate.map(|e| e.0);
        let key = fnv_str(&serde_json::to_string(&(&req, tier)).unwrap_or_default());
        let (reply, ms) = match self.next_replay(true, key) {
            Some(Entry::Model { reply, ms, .. }) => (reply, ms),
            _ => {
                let t0 = self.clock.now_ms();
                let r = match (escalate, self.escalator) {
                    (Some((t, why)), Some(e)) => e.complete(t, req.clone(), why),
                    (Some(_), None) => Err("no escalation target configured".to_string()),
                    (None, _) => self.model.complete(req.clone()),
                };
                (r, self.clock.now_ms().saturating_sub(t0))
            }
        };
        self.run.journal.push(Entry::Model { key, reply: reply.clone(), ms, escalated: tier });
        let u = &mut self.run.usage;
        u.model_calls += 1;
        u.wall_ms += ms;
        if tier.is_some() {
            u.escalated_calls += 1;
        }
        let mut reply = match reply {
            Ok(r) => r,
            Err(e) => {
                self.run.usage.prompt_tokens += est;
                if tier.is_some() {
                    self.run.usage.escalated_prompt_tokens += est;
                }
                self.model_errors += 1;
                self.decide(format!("model error: {}", clip(&e, 200)));
                if self.model_errors >= 2 || tier.is_some() {
                    return Err(Halt::stop(StopReason::ModelError, e));
                }
                return self.call_model(req, escalate, allow_repeat);
            }
        };
        self.model_errors = 0;
        let u = &mut self.run.usage;
        let (pt, ct) = (reply.prompt_tokens.unwrap_or(est), reply.completion_tokens.unwrap_or_else(|| mn_tune::estimate_tokens(&reply.text)));
        u.prompt_tokens += pt;
        u.completion_tokens += ct;
        if tier.is_some() {
            u.escalated_prompt_tokens += pt;
            u.escalated_completion_tokens += ct;
        }
        if detect::degenerate(&reply.text) {
            reply.text = mn_context::squeeze::trim_loop(&reply.text);
            self.decide("the reply kept repeating itself; trimmed the repeats");
        }
        if !allow_repeat {
            let n = self.detect.reply(req.role, req.objective, &norm_text(&reply.text));
            if n >= 3 {
                self.emit_budget();
                return Err(Halt::stop(StopReason::Looping, format!("the {} gave the same reply {n} times", req.role.as_str())));
            }
        }
        self.emit_budget();
        Ok(reply)
    }

    fn emit_budget(&mut self) {
        let used = self.run.usage.clone();
        let left = Left::of(&self.run.limits, &used);
        self.emit(Event::Budget { used, left });
    }

    /// One contract-checked step: render, call, parse, accept; re-ask with
    /// the problems as feedback; escalate once if allowed. `Ok(Err(..))`
    /// when the contract was not met (the caller decides what that means).
    pub fn try_solve(&mut self, obj: &Objective, inputs: &Inputs, opts: &SolveOpts) -> Result<Result<Value, Vec<String>>, Halt> {
        // On another tier (the cleanup stage) only the delivery changes: the
        // objective, and so Core, Format and Inputs, stay the same.
        let profile = match opts.on_tier {
            Some(t) => ModelProfile::new(format!("escalator ({t:?})"), t, t != Tier::Cloud && self.run.profile.grammar),
            None => self.run.profile.clone(),
        };
        let mut delivery = objective::delivery_for(obj, &profile);
        if let Some(t) = opts.temperature {
            delivery.temperature = t;
        }
        let retries = opts.retries.unwrap_or(delivery.format_retries);
        let mut feedback = opts.feedback.clone();
        let mut last = Vec::new();
        let may_escalate = opts.on_tier.is_none() && !opts.no_escalate && self.escalator.is_some() && self.uses(|s| matches!(s, Strategy::Escalate));
        let forced = may_escalate && opts.force_escalate;
        let attempts = retries + 1 + u32::from(may_escalate && !forced);
        for attempt in 0..attempts {
            let escalate = if let Some(t) = opts.on_tier {
                Some(t)
            } else if may_escalate && ((forced && attempt == 0) || (!forced && attempt == attempts - 1)) {
                let route = mn_tune::router::Route {
                    task: mn_tune::Task::Chat,
                    difficulty: mn_tune::router::Difficulty::Medium,
                    direct: None,
                    needs_plan: false,
                    suggested_tier: profile.tier,
                    reasons: vec![],
                };
                match mn_tune::router::escalate(&route, mn_tune::router::FailureKind::ValidationFailed, true) {
                    Some(t) => Some(t),
                    None => break,
                }
            } else {
                None
            };
            let prompt = objective::render_as(obj, &self.run.identity_name, &delivery, inputs, &feedback);
            let req = StepRequest {
                role: opts.role.unwrap_or(obj.role),
                objective: obj.id,
                messages: prompt.messages(),
                grammar: prompt.grammar.clone(),
                max_tokens: delivery.max_tokens,
                temperature: delivery.temperature,
                stop: vec![],
            };
            self.step_no += 1;
            let step = self.step_no;
            let why = if opts.on_tier.is_some() {
                if attempt == 0 {
                    opts.why.clone()
                } else {
                    format!("{} (attempt {}: {})", opts.why, attempt + 1, last.join("; "))
                }
            } else {
                format!("{:?} failed its checks {} time(s): {}", obj.id, attempt, last.join("; "))
            };
            if let Some(t) = escalate {
                self.emit(Event::Escalated { tier: t, why: why.clone() });
            }
            self.emit(Event::StepStarted {
                step,
                role: req.role.as_str().to_string(),
                objective: obj.id,
                strategy: if opts.strategy.is_empty() { "direct".into() } else { opts.strategy.clone() },
                prompt_tokens: estimate_msgs(&req),
                attempt: attempt + 1,
                grammar: req.grammar.is_some(),
            });
            let reply = self.call_model(req, escalate.map(|t| (t, why.as_str())), opts.allow_repeat || attempt > 0)?;
            let (parsed, problems) = match objective::parse_output(obj, inputs, &reply.text) {
                Ok(v) => {
                    let p = objective::accept(obj, inputs, &v, &opts.ctx);
                    (Some(v), p)
                }
                Err(e) => (None, vec![e]),
            };
            let accepted = problems.is_empty();
            self.emit(Event::ModelReply { step, text: reply.text.clone(), parsed: parsed.clone(), accepted, problems: problems.clone() });
            if accepted {
                return Ok(Ok(parsed.unwrap_or(Value::Null)));
            }
            feedback = opts.feedback.clone();
            feedback.push(format!("Your last reply was: \"{}\"", clip(reply.text.trim(), 240)));
            feedback.extend(problems.iter().cloned());
            last = problems;
        }
        Ok(Err(last))
    }

    /// Like [`Kernel::try_solve`], but an unmet contract stops the run.
    pub fn solve(&mut self, obj: &Objective, inputs: &Inputs, opts: &SolveOpts) -> Result<Value, Halt> {
        match self.try_solve(obj, inputs, opts)? {
            Ok(v) => Ok(v),
            Err(p) => Err(Halt::stop(StopReason::ContractNotMet, format!("{:?}: {}", obj.id, p.join("; ")))),
        }
    }

    /// Names of the read-only tools this run may call (for the task router).
    pub fn read_only_tools(&self) -> Vec<&str> {
        READ_ONLY_CAPS.iter().filter_map(|c| self.map.get(*c)).collect()
    }

    /// Stop unless every capability is offered.
    pub fn require(&mut self, caps: &[Cap]) -> Result<(), Halt> {
        let missing: Vec<&Cap> = caps.iter().filter(|c| !self.map.has(**c)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let lines: Vec<String> = missing.iter().map(|c| format!("{} (one of: {})", c.describe(), c.candidates().join(", "))).collect();
        Err(Halt::stop(StopReason::MissingTool, format!("{} needs tools that are not available: {}", self.run.job.kind().name(), lines.join("; "))))
    }

    /// Call the tool for `cap`, with the arguments in the shape it takes.
    pub fn tool(&mut self, cap: Cap, args: &[(&str, Value)]) -> Result<ToolOutcome, Halt> {
        self.tool_cap(cap, args, true)
    }

    fn tool_cap(&mut self, cap: Cap, args: &[(&str, Value)], guarded: bool) -> Result<ToolOutcome, Halt> {
        let Some(name) = self.map.get(cap).map(str::to_string) else {
            return Err(Halt::stop(StopReason::MissingTool, format!("no tool available to {}", cap.describe())));
        };
        let a: BTreeMap<&str, Value> = args.iter().cloned().collect();
        let v = cap.args(&name, &a);
        let read_only = READ_ONLY_CAPS.contains(&cap);
        let writes = matches!(cap, Cap::Edit | Cap::Write | Cap::CadSet | Cap::Restore);
        self.tool_inner(&name, v, read_only, writes, guarded)
    }

    pub fn tool_raw(&mut self, name: &str, args: Value, read_only: bool, writes: bool) -> Result<ToolOutcome, Halt> {
        self.tool_inner(name, args, read_only, writes, true)
    }

    fn tool_inner(&mut self, name: &str, args: Value, read_only: bool, writes: bool, guarded: bool) -> Result<ToolOutcome, Halt> {
        let canon = mn_tune::canonical_json(&args);
        if guarded {
            self.guard()?;
            let (l, u) = (&self.run.limits, &self.run.usage);
            if u.tool_calls >= l.max_tool_calls {
                return Err(Halt::stop(StopReason::MaxToolCalls, format!("{} tool calls (limit {})", u.tool_calls, l.max_tool_calls)));
            }
            let loop_key = fnv_str(&format!("{name}\u{1}{canon}\u{1}{}", self.world));
            if self.detect.tool(loop_key) >= 3 {
                return Err(Halt::stop(StopReason::Looping, format!("called {name} with the same arguments 3 times while nothing changed")));
            }
        }
        // A repeated read: same answer, no call, no journal entry (a resumed
        // run rebuilds the cache from the replayed calls and hits at the same point).
        if read_only && !writes {
            if let Some(text) = self.cache.get(name, &args) {
                let outcome: ToolOutcome = serde_json::from_str(&text).unwrap_or_else(|_| ToolOutcome::ok(text));
                self.emit(Event::ToolCalled { name: name.to_string(), args, ok: outcome.ok, output: clip(&outcome.output, 1500) });
                return Ok(outcome);
            }
        } else {
            self.cache.on_tool_call(name);
        }
        let key = fnv_str(&format!("{name}\u{1}{canon}"));
        let (outcome, ms) = match self.next_replay(false, key) {
            Some(Entry::Tool { outcome, ms, .. }) => (outcome, ms),
            _ => {
                let t0 = self.clock.now_ms();
                let o = self.tools.call(name, &args);
                (o, self.clock.now_ms().saturating_sub(t0))
            }
        };
        self.run.journal.push(Entry::Tool { key, outcome: outcome.clone(), ms });
        if read_only && !writes && outcome.ok && outcome.changed.is_empty() {
            if let Ok(text) = serde_json::to_string(&outcome) {
                self.cache.put(name, &args, &text, &[]);
            }
        } else if !outcome.changed.is_empty() {
            self.cache.clear();
        }
        self.run.usage.tool_calls += 1;
        self.run.usage.wall_ms += ms;
        self.emit(Event::ToolCalled { name: name.to_string(), args, ok: outcome.ok, output: clip(&outcome.output, 1500) });
        if !outcome.changed.is_empty() || (writes && outcome.ok) {
            self.world += 1;
            let what = if outcome.changed.is_empty() { name.to_string() } else { outcome.changed.join(", ") };
            self.progress(ProgressKind::FileChanged, what);
        } else if outcome.ok && read_only && self.seen_outputs.insert(fnv_str(&outcome.output)) {
            self.progress(ProgressKind::NewInformation, name.to_string());
        }
        Ok(outcome)
    }

    /// Run a configured project check and read its result.
    pub fn check(&mut self, id: &str) -> Result<CheckOut, Halt> {
        let out = self.tool(Cap::Check, &[("id", Value::String(id.to_string()))])?;
        let (passed, text) = interpret_check(&out);
        // The app's JSON diagnostics are rendered as `file:line:col: severity: message`
        // lines, which the generic extractor reads whatever the check's tool is.
        let app_json = serde_json::from_str::<Value>(&out.output).is_ok_and(|v| v.get("diagnostics").is_some());
        let kind = if app_json { mn_tune::retry::ToolKind::Generic } else { mn_tune::retry::ToolKind::guess(id) };
        let diags = mn_tune::retry::extract_errors(&text, kind);
        let errors: Vec<mn_tune::retry::Diag> = diags.iter().filter(|d| d.severity == mn_tune::retry::Severity::Error).cloned().collect();
        let n = if passed { 0 } else { errors.len().max(1) };
        match self.checks.get(id).copied() {
            Some((false, _)) if passed => self.progress(ProgressKind::CheckFixed, id.to_string()),
            Some((false, before)) if !passed && n < before => self.progress(ProgressKind::FewerErrors, format!("{id}: {before} -> {n} errors")),
            _ => {}
        }
        self.checks.insert(id.to_string(), (passed, n));
        let summary = if passed { "passed".to_string() } else { errors.first().map(|d| format!("{}{}", crate::util::loc(d), d.message)).unwrap_or_else(|| clip(text.lines().next().unwrap_or("failed"), 160)) };
        self.emit(Event::CheckResult { name: id.to_string(), passed, errors: n, summary });
        Ok(CheckOut { passed, text, errors, diags })
    }

    /// Record a file's new content; stops when edits oscillate (A → B → A).
    pub fn note_file(&mut self, path: &str, text: &str) -> Result<(), Halt> {
        if self.detect.file(path, fnv_str(text)) {
            return Err(Halt::stop(StopReason::Looping, format!("edits to {path} went back to an earlier version (oscillating)")));
        }
        Ok(())
    }

    /// Ask a bigger tier for one raw step (used by recipes when the retry
    /// loop says the same errors keep coming back).
    pub fn has_escalator(&self) -> bool {
        self.escalator.is_some() && self.uses(|s| matches!(s, Strategy::Escalate))
    }

    /// An escalation target is configured (whatever the strategy stack says).
    pub fn escalator_configured(&self) -> bool {
        self.escalator.is_some()
    }

    /// A tool call that skips the cancel flag, the wall-time and tool-call
    /// limits and the same-call loop check. Only for undoing an edit the run
    /// made and could not verify: leaving the project in a state nobody
    /// checked is worse than one call over a limit.
    pub fn tool_unguarded(&mut self, cap: Cap, args: &[(&str, Value)]) -> Result<ToolOutcome, Halt> {
        self.tool_cap(cap, args, false)
    }
}

/// Read a check tool's output: the app's `run_check` JSON (`status`,
/// `diagnostics`, `tail`) or plain text with `ok`.
pub fn interpret_check(out: &ToolOutcome) -> (bool, String) {
    if let Ok(v) = serde_json::from_str::<Value>(&out.output) {
        if let Some(status) = v.get("status").and_then(Value::as_str) {
            let mut lines = Vec::new();
            for d in v.get("diagnostics").and_then(Value::as_array).into_iter().flatten() {
                let s = |k: &str| d.get(k).map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).unwrap_or_default();
                let sev = d.get("severity").and_then(Value::as_str).unwrap_or("error");
                lines.push(format!("{}:{}:{}: {sev}: {}", s("file"), s("line"), d.get("column").or(d.get("col")).map(|x| x.to_string()).unwrap_or("1".into()), s("message")));
            }
            for k in ["tail", "output"] {
                if let Some(t) = v.get(k).and_then(Value::as_str) {
                    lines.push(t.to_string());
                }
            }
            return (status == "passed" && out.ok, lines.join("\n"));
        }
    }
    (out.ok, out.output.clone())
}

/// A live event callback.
pub type EventSink<'a> = Box<dyn FnMut(&Event) + 'a>;

/// Drives a [`Job`] to a stop, emitting events as it goes.
pub struct Runner<'a> {
    model: &'a dyn Model,
    tools: &'a dyn Tools,
    escalator: Option<&'a dyn Escalator>,
    clock: &'a dyn Clock,
    sink: Option<EventSink<'a>>,
    pause_after: Option<u32>,
    cancel: Option<&'a AtomicBool>,
    identity: Option<String>,
}

impl<'a> Runner<'a> {
    pub fn new(model: &'a dyn Model, tools: &'a dyn Tools) -> Self {
        Runner { model, tools, escalator: None, clock: &SYSTEM_CLOCK, sink: None, pause_after: None, cancel: None, identity: None }
    }
    pub fn escalator(mut self, e: &'a dyn Escalator) -> Self {
        self.escalator = Some(e);
        self
    }
    pub fn clock(mut self, c: &'a dyn Clock) -> Self {
        self.clock = c;
        self
    }
    /// Live event stream (events are also kept in `Run::events`). On resume,
    /// only events after the saved ones are sent.
    pub fn on_event(mut self, f: impl FnMut(&Event) + 'a) -> Self {
        self.sink = Some(Box::new(f));
        self
    }
    /// Pause before the model call that would exceed `n` calls (for
    /// step-by-step UIs and tests).
    pub fn pause_after(mut self, n: Option<u32>) -> Self {
        self.pause_after = n;
        self
    }
    pub fn cancel_flag(mut self, f: &'a AtomicBool) -> Self {
        self.cancel = Some(f);
        self
    }
    /// The assistant's name for new runs (default "Blade"). Every prompt's
    /// Core opens with "You are <name>, working inside BLADE, the Balanced
    /// Linear Action Dev Env." A resumed run keeps the name it was saved with.
    pub fn identity_name(mut self, name: impl Into<String>) -> Self {
        self.identity = Some(name.into());
        self
    }

    /// Start with the policy's strategies and the tier's limits.
    pub fn start(&mut self, job: Job, profile: ModelProfile) -> Run {
        // The core step's delivery says which strategies wrap it on this tier.
        let strategies = objective::delivery_for(&recipes::core_objective(&job), &profile).scaffolding;
        let limits = Limits::for_job(&job, profile.tier);
        self.start_with(job, profile, strategies, limits)
    }

    pub fn start_with(&mut self, job: Job, profile: ModelProfile, strategies: Vec<Strategy>, limits: Limits) -> Run {
        let id = format!("run-{:016x}", fnv_str(&serde_json::to_string(&job).unwrap_or_default()));
        let mut run = Run::new(id, job, profile, strategies, limits);
        if let Some(name) = &self.identity {
            run.identity_name = name.clone();
        }
        self.execute(run)
    }

    /// Continue a paused (or crashed) run from its snapshot.
    pub fn resume(&mut self, run: Run) -> Run {
        self.execute(run)
    }

    fn execute(&mut self, mut run: Run) -> Run {
        let journal = std::mem::take(&mut run.journal);
        let emitted_before = run.events.len();
        run.events.clear();
        run.usage = Default::default();
        run.phase = Phase::Plan;
        run.outcome = Outcome::default();
        run.stop = None;
        run.paused = false;
        let map = ToolMap::resolve(&self.tools.list());
        let cache = run_cache(&map);
        let sink: Option<&mut dyn FnMut(&Event)> = match self.sink.as_mut() {
            Some(b) => Some(&mut **b),
            None => None,
        };
        let mut k = Kernel {
            run,
            out: Outcome::default(),
            map,
            model: self.model,
            tools: self.tools,
            escalator: self.escalator,
            clock: self.clock,
            sink,
            replay: journal.into(),
            emitted_before,
            pause_after: self.pause_after,
            cancel: self.cancel,
            detect: LoopDetector::default(),
            progressed: false,
            world: 0,
            seen_outputs: BTreeSet::new(),
            checks: BTreeMap::new(),
            step_no: 0,
            model_errors: 0,
            paid: None,
            cache,
        };
        let started = Event::RunStarted {
            recipe: k.run.job.kind().name().to_string(),
            goal: k.run.job.goal(),
            model: k.run.profile.name.clone(),
            tier: k.run.profile.tier,
            strategies: k.run.strategies.iter().map(|s| s.name().to_string()).collect(),
        };
        k.emit(started);
        let res = recipes::drive(&mut k);
        finish(k, res)
    }
}

fn finish(mut k: Kernel<'_>, res: Result<Finish, Halt>) -> Run {
    match res {
        Err(Halt::Paused) => {
            k.run.paused = true;
            k.run.outcome = k.out.clone();
            // The journal so far stays; on resume it is replayed.
            let mut run = k.run;
            run.journal.extend(k.replay);
            return run;
        }
        Ok(f) => {
            let to = f.reason.phase();
            k.enter(to);
            match f.reason {
                StopReason::NeedsHuman => {
                    let q = if k.out.questions.is_empty() { f.summary.clone() } else { k.out.questions.join("\n") };
                    k.emit(Event::Ask { question: q });
                }
                _ => k.emit(Event::Done { summary: f.summary.clone() }),
            }
            k.run.stop = Some(Stop { reason: f.reason, summary: f.summary });
        }
        Err(Halt::Stop(reason, summary)) => {
            k.enter(reason.phase());
            k.emit(Event::GiveUp { reason, summary: summary.clone() });
            k.run.stop = Some(Stop { reason, summary });
        }
    }
    k.run.outcome = k.out.clone();
    k.run
}
