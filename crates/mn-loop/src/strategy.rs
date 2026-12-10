//! Scaffolding strategies ("synthetic thinking"): hard-coded recipes of
//! small, checked calls that get more reasoning out of a small model. They
//! change how many calls are made and what goes into the inputs; they never
//! change an objective's goal, output shape or acceptance checks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::model::{StepRole, Tier};
use crate::objective::{self, Inputs, Objective, ObjectiveId, OutputSpec};
use crate::rubric::{self, TaskKind};
use crate::run::{Phase, ProgressKind, StopReason};
use crate::tools::Cap;
use crate::util::{self, clip};
use crate::vote::{self, VoteMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum Strategy {
    /// One contract-checked call (with format retries).
    Direct,
    /// Numbered plan, then one call per step with only that step's context.
    Decompose { max_steps: u8 },
    /// Visible notes under a cap, then the answer using them.
    ThinkThenAnswer,
    /// N samples (optionally rephrased), voted by code.
    SelfConsistency { n: u8, rephrase: bool },
    /// Synthetic reviewer finds exactly one problem; code decides to revise.
    Critic { rounds: u8 },
    /// Proposer / skeptic rounds, judged by code checks or a yes/no verdict.
    DebateLite { rounds: u8 },
    /// Checkable claims extracted and checked by code with tools.
    VerifyWithTools,
    /// Restate the task first; code checks keyword coverage and corrects.
    RubberDuck,
    /// Arithmetic goes to the calculator; model arithmetic is never trusted.
    StepwiseMath,
    /// Hand a stuck step (not the run) to a bigger tier.
    Escalate,
}

/// Rough cost of a strategy in model calls (tool calls not counted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cost {
    pub min_calls: u32,
    pub max_calls: u32,
    pub note: &'static str,
}

/// One call a strategy plans to make.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Call {
    pub role: StepRole,
    pub objective: ObjectiveId,
    pub purpose: String,
    /// Made only when an earlier result calls for it.
    pub optional: bool,
}

fn call(role: StepRole, objective: ObjectiveId, purpose: &str, optional: bool) -> Call {
    Call { role, objective, purpose: purpose.to_string(), optional }
}

impl Strategy {
    pub fn name(&self) -> &'static str {
        match self {
            Strategy::Direct => "direct",
            Strategy::Decompose { .. } => "decompose",
            Strategy::ThinkThenAnswer => "think_then_answer",
            Strategy::SelfConsistency { .. } => "self_consistency",
            Strategy::Critic { .. } => "critic",
            Strategy::DebateLite { .. } => "debate_lite",
            Strategy::VerifyWithTools => "verify_with_tools",
            Strategy::RubberDuck => "rubber_duck",
            Strategy::StepwiseMath => "stepwise_math",
            Strategy::Escalate => "escalate",
        }
    }

    pub fn cost(&self) -> Cost {
        match *self {
            Strategy::Direct => Cost { min_calls: 1, max_calls: 3, note: "1 call, up to 2 format retries" },
            Strategy::Decompose { max_steps } => Cost { min_calls: 2, max_calls: u32::from(max_steps) + 1, note: "plan + one call per step (the final answer call is the core)" },
            Strategy::ThinkThenAnswer => Cost { min_calls: 1, max_calls: 1, note: "+1 notes call before the answer" },
            Strategy::SelfConsistency { n, .. } => Cost { min_calls: u32::from(n), max_calls: u32::from(n) * 2, note: "replaces the core call with n samples" },
            Strategy::Critic { rounds } => Cost { min_calls: 1, max_calls: u32::from(rounds) * 2, note: "critique, + revision when a high-severity problem is found" },
            Strategy::DebateLite { rounds } => Cost { min_calls: 1, max_calls: u32::from(rounds) * 2 + 1, note: "objection (+ revision) per round, + verdict" },
            Strategy::VerifyWithTools => Cost { min_calls: 1, max_calls: 2, note: "claim extraction (+ revision on a contradiction); checks are tool calls" },
            Strategy::RubberDuck => Cost { min_calls: 1, max_calls: 1, note: "+1 restatement call; coverage compared by code" },
            Strategy::StepwiseMath => Cost { min_calls: 1, max_calls: 1, note: "+1 expressions call; values from the calculator" },
            Strategy::Escalate => Cost { min_calls: 0, max_calls: 1, note: "1 bigger-tier call per stuck step" },
        }
    }

    /// The calls this strategy adds around the core step of `core`.
    pub fn plan_calls(&self, core: ObjectiveId) -> Vec<Call> {
        use ObjectiveId as O;
        use StepRole as R;
        match *self {
            Strategy::Direct => vec![call(R::Answerer, core, "the step itself", false)],
            Strategy::Decompose { max_steps } => {
                let mut v = vec![call(R::Planner, O::PlanOutline, "numbered plan", false)];
                for i in 1..=max_steps {
                    v.push(call(R::Worker, O::StepResult, &format!("step {i} with only its context"), i > 1));
                }
                v
            }
            Strategy::ThinkThenAnswer => vec![call(R::Scratchpad, O::Notes, "visible notes", false), call(R::Answerer, core, "answer using the notes", false)],
            Strategy::SelfConsistency { n, rephrase } => {
                (0..n).map(|i| call(R::Answerer, core, &if rephrase && i > 0 { format!("sample {} (rephrased)", i + 1) } else { format!("sample {}", i + 1) }, false)).collect()
            }
            Strategy::Critic { rounds } => (0..rounds).flat_map(|_| [call(R::Critic, O::Critique, "find one problem", false), call(R::Answerer, core, "revise for it", true)]).collect(),
            Strategy::DebateLite { rounds } => {
                let mut v: Vec<Call> = (0..rounds).flat_map(|_| [call(R::Skeptic, O::Objection, "strongest objection", false), call(R::Proposer, core, "revise or keep", true)]).collect();
                v.push(call(R::Judge, O::Verdict, "yes/no verdict", true));
                v
            }
            Strategy::VerifyWithTools => vec![call(R::Extractor, O::ExtractClaims, "list checkable claims", false), call(R::Answerer, core, "fix contradicted claims", true)],
            Strategy::RubberDuck => vec![call(R::Restater, O::Restate, "restate task and constraints", false)],
            Strategy::StepwiseMath => vec![call(R::Extractor, O::Expressions, "expressions for the calculator", false)],
            Strategy::Escalate => vec![call(R::Answerer, core, "bigger tier, only if stuck", true)],
        }
    }
}

/// The hard-coded policy: task kind × size class → strategies.
///
/// Tiny: rubber_duck + decompose + think_then_answer + verify_with_tools (+ math);
/// Small: the same with critic instead of notes; Large/Cloud: mostly direct.
/// Math always routes arithmetic to the calculator.
pub fn select(task: TaskKind, tier: Tier) -> Vec<Strategy> {
    let math = task == TaskKind::Math;
    let mut v = match tier {
        Tier::Tiny => vec![Strategy::RubberDuck, Strategy::Decompose { max_steps: 4 }, Strategy::ThinkThenAnswer, Strategy::VerifyWithTools],
        Tier::Small => vec![Strategy::RubberDuck, Strategy::Decompose { max_steps: 5 }, Strategy::VerifyWithTools, Strategy::Critic { rounds: 1 }],
        Tier::Large => vec![Strategy::Direct, Strategy::VerifyWithTools],
        Tier::Cloud => vec![Strategy::Direct],
    };
    if math {
        v.push(Strategy::StepwiseMath);
        if tier <= Tier::Small {
            v.push(Strategy::SelfConsistency { n: 3, rephrase: true });
        }
    }
    if tier != Tier::Cloud {
        v.push(Strategy::Escalate);
    }
    v
}

/// Total planned calls for a stack around one core step (min, max).
pub fn estimate(stack: &[Strategy]) -> (u32, u32) {
    let core_replaced = stack.iter().any(|s| matches!(s, Strategy::SelfConsistency { .. }));
    let base = if core_replaced { (0, 0) } else { (1, 3) };
    stack.iter().filter(|s| !matches!(s, Strategy::Direct)).fold(base, |(a, b), s| {
        let c = s.cost();
        (a + if matches!(s, Strategy::Escalate) { 0 } else { c.min_calls }, b + c.max_calls)
    })
}

// ---------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ArithMismatch {
    pub stated_text: String,
    pub expr: String,
    pub stated: f64,
    pub actual: String,
    pub actual_value: f64,
}

/// Every `a op b ... = c` in `text` that the calculator disagrees with.
pub fn wrong_arithmetic(text: &str) -> Vec<ArithMismatch> {
    let num = r"\d+(?:\.\d+)?\s*(?:[kKMmunpµ]?(?:V|A|W|ohm|Ω|F|H)|[kKM])?";
    let re = regex::Regex::new(&format!(r"\(?((?:{num}\s*\)?\s*[-+*/×÷]\s*\(?\s*)+{num})\)?\s*=\s*(-?\d+(?:\.\d+)?)\s*([kKMmunpµ]?(?:V|A|W|ohm|Ω|F|H)?)")).expect("static regex");
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let expr = c[1].trim().to_string();
        let Some(actual) = util::calc(&expr) else { continue };
        let Some(av) = util::leading_number(&actual) else { continue };
        let stated: f64 = c[2].parse().unwrap_or(f64::NAN);
        let sv = stated * util::prefix_scale(c.get(3).map_or("", |m| m.as_str()));
        if !util::close(sv, av) {
            out.push(ArithMismatch { stated_text: c[0].trim().to_string(), expr, stated: sv, actual, actual_value: av });
        }
    }
    out
}

/// Replace wrong results with the calculator's.
pub fn fix_arithmetic(text: &str) -> (String, Vec<ArithMismatch>) {
    let bad = wrong_arithmetic(text);
    let mut s = text.to_string();
    for m in &bad {
        s = s.replacen(&m.stated_text, &format!("{} = {}", m.expr, m.actual), 1);
    }
    (s, bad)
}

// ---------------------------------------------------------------------------
// The pipeline
// ---------------------------------------------------------------------------

fn ask_of(obj: &Objective, inputs: &Inputs) -> String {
    for k in ["question", "task", "request", "topic", "goal"] {
        if obj.inputs.contains(&k) {
            if let Some(v) = inputs.get(k) {
                return v.to_string();
            }
        }
    }
    String::new()
}

fn hint(obj: &Objective, inputs: &mut Inputs, opts: &mut SolveOpts, key: &str, text: &str) {
    if obj.inputs.contains(&key) {
        inputs.push(key, text);
    } else {
        opts.feedback.push(text.to_string());
    }
}

fn find<T>(k: &Kernel<'_>, f: impl Fn(&Strategy) -> Option<T>) -> Option<T> {
    k.run.strategies.iter().find_map(f)
}

/// Produce the output of a text objective with the run's strategy stack:
/// pre-steps (rubber duck, calculator, decomposition, notes), the core
/// (direct, self-consistency or debate), then post-checks (arithmetic,
/// tool verification, critic). Every accepted output meets `obj`'s checks.
pub fn produce(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts) -> Result<Value, Halt> {
    let mut inputs = inputs.clone();
    let mut opts = opts.clone();
    let ask = ask_of(obj, &inputs);
    let task = obj.task;
    let context = inputs.get("context").or(inputs.get("sources")).unwrap_or("").to_string();

    // The router sees the run's read-only tools: a query it can answer with
    // one of them ("calculate 3.3/220", "search servo") runs that tool first
    // and its result goes in as material. The objective is unchanged.
    let tools: Vec<String> = k.read_only_tools().into_iter().map(str::to_string).collect();
    let names: Vec<&str> = tools.iter().map(String::as_str).collect();
    let route = mn_tune::router::route(&ask, false, &names);
    if let (Some(d), false) = (&route.direct, ask.is_empty()) {
        let out = k.tool_raw(&d.tool, d.args.clone(), true, false)?;
        let text = if out.ok { out.output.trim().to_string() } else { d.local_result.clone().unwrap_or_default() };
        if !text.is_empty() {
            k.decide(format!("router: answered part of the request with `{}` before asking the model", d.tool));
            let key = if d.local_result.is_some() { "computed" } else { "context" };
            hint(obj, &mut inputs, &mut opts, key, &format!("`{}` returned: {}", d.tool, clip(&text, 1500)));
        }
    }
    if k.uses(|s| matches!(s, Strategy::RubberDuck)) && !ask.is_empty() {
        if let Some(c) = rubber_duck(k, &ask)? {
            hint(obj, &mut inputs, &mut opts, "corrections", &c);
        }
    }
    if k.uses(|s| matches!(s, Strategy::StepwiseMath)) && (task == TaskKind::Math || rubric::has_arithmetic(&ask)) {
        if let Some(c) = stepwise_math(k, &ask, inputs.get("notes").unwrap_or(""))? {
            hint(obj, &mut inputs, &mut opts, "computed", &c);
        }
    }
    if let Some(max) = find(k, |s| if let Strategy::Decompose { max_steps } = s { Some(*max_steps) } else { None }) {
        let worth = route.needs_plan || route.difficulty == mn_tune::router::Difficulty::Hard || (k.tier() == Tier::Tiny && route.difficulty != mn_tune::router::Difficulty::Easy);
        if worth && !ask.is_empty() {
            if let Some(r) = decompose(k, &ask, &context, max)? {
                hint(obj, &mut inputs, &mut opts, "notes", &r);
            }
        }
    }
    if k.uses(|s| matches!(s, Strategy::ThinkThenAnswer)) && !ask.is_empty() {
        if let Some(n) = think(k, &ask, &context)? {
            hint(obj, &mut inputs, &mut opts, "notes", &n);
        }
    }

    let mut value = if let Some((n, re)) = find(k, |s| if let Strategy::SelfConsistency { n, rephrase } = s { Some((*n, *rephrase)) } else { None }) {
        self_consistency(k, obj, &inputs, &opts, n, re)?
    } else if let Some(r) = find(k, |s| if let Strategy::DebateLite { rounds } = s { Some(*rounds) } else { None }) {
        debate(k, obj, &inputs, &opts, r)?
    } else {
        k.solve(obj, &inputs, &opts)?
    };

    if k.uses(|s| matches!(s, Strategy::StepwiseMath)) {
        if let Some(t) = value.as_str() {
            let (fixed, bad) = fix_arithmetic(t);
            if !bad.is_empty() {
                let list: Vec<String> = bad.iter().map(|m| format!("{} (calculator: {})", m.stated_text, m.actual)).collect();
                k.decide(format!("corrected model arithmetic with the calculator: {}", list.join("; ")));
                value = Value::String(fixed);
            }
        }
    }
    if k.uses(|s| matches!(s, Strategy::VerifyWithTools)) && value.is_string() {
        value = verify(k, obj, &inputs, &opts, value)?;
    }
    if let Some(r) = find(k, |s| if let Strategy::Critic { rounds } = s { Some(*rounds) } else { None }) {
        value = critic(k, obj, &inputs, &opts, value, r)?;
    }
    Ok(value)
}

/// Restate the task; return a correction when the restatement misses
/// important words (numbers, names, paths, negations).
pub fn rubber_duck(k: &mut Kernel<'_>, task_text: &str) -> Result<Option<String>, Halt> {
    let obj = Objective::new(ObjectiveId::Restate, TaskKind::General);
    let inputs = Inputs::new().with("task", task_text);
    let v = match k.try_solve(&obj, &inputs, &SolveOpts { no_escalate: true, ..SolveOpts::label("rubber_duck") })? {
        Ok(v) => v,
        Err(_) => {
            k.decide("rubber_duck: no usable restatement; continuing with the task as written");
            return Ok(None);
        }
    };
    let s = |f: &str| v.get(f).and_then(Value::as_str).unwrap_or("").to_string();
    let cons: Vec<String> = v.get("constraints").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let restated = format!("{} | constraints: {} | result: {}", s("task"), cons.join("; "), s("deliverable"));
    k.scratch("restatement", &restated);
    let (cov, missing) = rubric::coverage(task_text, &restated);
    if missing.is_empty() && cov >= 0.5 {
        k.decide(format!("rubber_duck: restatement covers {:.0}% of the task's key words", cov * 100.0));
        return Ok(None);
    }
    let miss = if missing.is_empty() { "several key words".to_string() } else { missing.iter().map(|m| format!("\"{m}\"")).collect::<Vec<_>>().join(", ") };
    k.decide(format!("rubber_duck: restatement covers {:.0}% and misses {miss}; adding a correction", cov * 100.0));
    Ok(Some(format!("Careful: your restatement missed {miss}. The task, exactly as written: \"{}\"", task_text.trim())))
}

/// Ask for expressions only; compute them with the calculator tool (or the
/// built-in calculator when no tool is offered).
pub fn stepwise_math(k: &mut Kernel<'_>, question: &str, notes: &str) -> Result<Option<String>, Halt> {
    let obj = Objective::new(ObjectiveId::Expressions, TaskKind::Math);
    let inputs = Inputs::new().with("question", question).with("notes", notes);
    let v = match k.try_solve(&obj, &inputs, &SolveOpts::label("stepwise_math"))? {
        Ok(v) => v,
        Err(_) => {
            k.decide("stepwise_math: no usable expressions");
            return Ok(None);
        }
    };
    let mut lines = Vec::new();
    for s in v.get("steps").and_then(Value::as_array).into_iter().flatten() {
        let name = s.get("name").and_then(Value::as_str).unwrap_or("value");
        let expr = s.get("expr").and_then(Value::as_str).unwrap_or("");
        if let Some(r) = calculate(k, expr)? {
            lines.push(format!("{name} = {expr} = {r}"));
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let text = lines.join("\n");
    k.scratch("calculator", &text);
    Ok(Some(text))
}

/// Evaluate with the calculator tool when offered, else locally.
pub fn calculate(k: &mut Kernel<'_>, expr: &str) -> Result<Option<String>, Halt> {
    let local = util::calc(expr);
    if k.map.has(Cap::Calc) {
        let out = k.tool(Cap::Calc, &[("expr", Value::String(expr.to_string()))])?;
        if out.ok {
            let text = serde_json::from_str::<Value>(&out.output).ok().and_then(|v| v.get("result").map(|r| r.as_str().map(str::to_string).unwrap_or_else(|| r.to_string()))).unwrap_or_else(|| out.output.trim().to_string());
            if util::leading_number(&text).is_some() {
                return Ok(Some(text));
            }
        }
    }
    Ok(local)
}

/// Numbered plan, then one call per step with only that step's context.
pub fn decompose(k: &mut Kernel<'_>, goal: &str, context: &str, max: u8) -> Result<Option<String>, Halt> {
    let plan = Objective::new(ObjectiveId::PlanOutline, TaskKind::General);
    let steps: Vec<String> = match k.try_solve(&plan, &Inputs::new().with("goal", goal).with("context", clip(context, 1200)), &SolveOpts { no_escalate: true, ..SolveOpts::label("decompose") })? {
        Ok(v) => v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).take(max as usize).collect(),
        Err(_) => {
            k.decide("decompose: no usable plan; answering directly");
            return Ok(None);
        }
    };
    k.scratch("plan", &steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n"));
    if steps.len() < 2 {
        return Ok(None);
    }
    let step_obj = Objective::new(ObjectiveId::StepResult, TaskKind::General);
    let mut results: Vec<String> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let inputs = Inputs::new().with("goal", goal).with("step", format!("{} of {}: {s}", i + 1, steps.len())).with("results_so_far", results.join("\n")).with("context", clip(context, 1200));
        match k.try_solve(&step_obj, &inputs, &SolveOpts { no_escalate: true, ..SolveOpts::label("decompose") })? {
            Ok(v) => results.push(format!("Step {} ({s}): {}", i + 1, v.as_str().unwrap_or(""))),
            Err(_) => k.decide(format!("decompose: step {} gave no usable result; skipped", i + 1)),
        }
    }
    if results.is_empty() {
        return Ok(None);
    }
    Ok(Some(results.join("\n")))
}

/// Visible working notes under a token cap.
pub fn think(k: &mut Kernel<'_>, question: &str, context: &str) -> Result<Option<String>, Halt> {
    let obj = Objective::new(ObjectiveId::Notes, TaskKind::General);
    match k.try_solve(&obj, &Inputs::new().with("question", question).with("context", clip(context, 1500)), &SolveOpts { no_escalate: true, ..SolveOpts::label("think_then_answer") })? {
        Ok(v) => {
            let t = v.as_str().unwrap_or("").to_string();
            k.scratch("notes", &t);
            Ok(Some(t))
        }
        Err(_) => Ok(None),
    }
}

fn vote_mode(obj: &Objective) -> VoteMode {
    match &obj.output {
        OutputSpec::Choice => VoteMode::Choice,
        OutputSpec::Json { schema } => {
            let first = schema.get("required").and_then(Value::as_array).and_then(|r| r.first()).and_then(Value::as_str).unwrap_or("value");
            VoteMode::JsonField(first.to_string())
        }
        _ if obj.task == TaskKind::Math => VoteMode::Numeric,
        _ => VoteMode::Exact,
    }
}

/// N samples at a higher temperature (rephrased by template), voted by code.
pub fn self_consistency(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts, n: u8, rephrase: bool) -> Result<Value, Halt> {
    let mut cands = Vec::new();
    let qkey = ["question", "request", "task"].into_iter().find(|q| obj.inputs.contains(q) && inputs.get(q).is_some());
    for i in 0..n as usize {
        let mut inp = inputs.clone();
        if let (true, Some(q)) = (rephrase, qkey) {
            let text = inputs.get(q).unwrap_or("").to_string();
            inp.set(q, rubric::rephrase(&text, i));
        }
        let o = SolveOpts { strategy: "self_consistency".into(), temperature: Some(0.7), allow_repeat: true, retries: Some(1), no_escalate: true, ..opts.clone() };
        if let Ok(v) = k.try_solve(obj, &inp, &o)? {
            cands.push(v);
        }
    }
    let mode = vote_mode(obj);
    let Some(t) = vote::vote(&cands, &mode) else {
        return match k.try_solve(obj, inputs, opts)? {
            Ok(v) => Ok(v),
            Err(p) => Err(Halt::stop(StopReason::ContractNotMet, format!("{:?}: no sample passed its checks: {}", obj.id, p.join("; ")))),
        };
    };
    let tally: Vec<String> = t.counts.iter().map(|(k, n)| format!("{} x{n}", clip(k, 40))).collect();
    k.decide(format!("self_consistency: {} of {} samples agree ({:.0}%): {}", t.counts[0].1, cands.len(), t.agreement * 100.0, tally.join(", ")));
    Ok(cands[t.winner].clone())
}

/// Proposer/skeptic rounds; the verdict is a yes/no vote by the judge role,
/// and an alternative is only taken when it passes the same checks.
pub fn debate(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts, rounds: u8) -> Result<Value, Halt> {
    let mut answer = k.solve(obj, inputs, &SolveOpts { strategy: "debate_lite".into(), ..opts.clone() })?;
    let question = ask_of(obj, inputs);
    let objection_obj = Objective::new(ObjectiveId::Objection, obj.task);
    let mut last: Option<(String, String)> = None;
    for _ in 0..rounds {
        let a = answer.as_str().map(str::to_string).unwrap_or_else(|| answer.to_string());
        let inp = Inputs::new().with("question", &question).with("answer", &a).with("context", clip(inputs.get("context").unwrap_or(""), 1200));
        k.enter(Phase::Reflect);
        let Ok(o) = k.try_solve(&objection_obj, &inp, &SolveOpts { no_escalate: true, ..SolveOpts::label("debate_lite") })? else { break };
        let objection = o.get("objection").and_then(Value::as_str).unwrap_or("").to_string();
        let better = o.get("better").and_then(Value::as_str).unwrap_or("").to_string();
        k.scratch("skeptic", &objection);
        if o.get("wrong").and_then(Value::as_str) != Some("yes") {
            k.decide("debate_lite: the skeptic found no fatal flaw");
            k.progress(ProgressKind::Accepted, "debate_lite: no fatal flaw");
            last = None;
            break;
        }
        k.enter(Phase::Revise);
        let fb = vec![format!("A skeptic objects: {objection}"), format!("Your previous answer: {}", clip(&a, 400)), "Fix the answer if the objection is right; otherwise give the same answer again.".into()];
        let revised = k.solve(obj, inputs, &SolveOpts { strategy: "debate_lite".into(), feedback: fb, allow_repeat: true, ..opts.clone() })?;
        last = Some((objection, better));
        if revised == answer {
            break;
        }
        answer = revised;
    }
    if let Some((objection, better)) = last {
        let a = answer.as_str().unwrap_or("").to_string();
        let judge = Objective::new(ObjectiveId::Verdict, obj.task);
        let inp = Inputs::new().with("question", &question).with("answer", &a).with("objection", &objection);
        k.enter(Phase::Reflect);
        if let Ok(v) = k.try_solve(&judge, &inp, &SolveOpts { no_escalate: true, ..SolveOpts::label("debate_lite") })? {
            if v.get("verdict").and_then(Value::as_str) == Some("yes") {
                k.progress(ProgressKind::Accepted, "debate_lite: the judge accepted the answer");
            }
            if v.get("verdict").and_then(Value::as_str) == Some("no") && !better.trim().is_empty() {
                let alt = Value::String(better);
                if objective::accept(obj, inputs, &alt, &opts.ctx).is_empty() {
                    k.decide("debate_lite: the judge rejected the answer; using the skeptic's alternative, which passes the same checks");
                    return Ok(alt);
                }
                k.decide("debate_lite: the judge rejected the answer but the alternative fails the checks; keeping the answer");
            }
        }
    }
    Ok(answer)
}

/// Extract checkable claims, check them with tools, send contradictions back.
pub fn verify(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts, value: Value) -> Result<Value, Halt> {
    let draft = value.as_str().unwrap_or("").to_string();
    let mut contradictions: Vec<String> = wrong_arithmetic(&draft).iter().map(|m| format!("\"{}\" is wrong: the calculator gives {}", m.stated_text, m.actual)).collect();
    let claims_obj = Objective::new(ObjectiveId::ExtractClaims, obj.task);
    k.enter(Phase::Reflect);
    let claims = match k.try_solve(&claims_obj, &Inputs::new().with("draft", &draft), &SolveOpts { no_escalate: true, ..SolveOpts::label("verify_with_tools") })? {
        Ok(v) => v.get("claims").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(_) => vec![],
    };
    let mut checked = 0;
    for c in &claims {
        let g = |f: &str| c.get(f).and_then(Value::as_str).unwrap_or("").trim().to_string();
        match g("kind").as_str() {
            "calc" if !g("expr").is_empty() => {
                let Some(actual) = calculate(k, &g("expr"))? else { continue };
                checked += 1;
                let (Some(want), Some(got)) = (vote::first_number(&g("expect")), util::leading_number(&actual)) else { continue };
                if !util::close(want, got) {
                    contradictions.push(format!("\"{}\": {} is {}, not {}", g("text"), g("expr"), actual, g("expect")));
                }
            }
            "file" if !g("path").is_empty() && k.map.has(Cap::Read) => {
                checked += 1;
                let out = k.tool(Cap::Read, &[("path", Value::String(g("path"))), ("start", Value::from(1)), ("end", Value::from(400))])?;
                if !out.ok {
                    contradictions.push(format!("\"{}\": the file {} could not be read ({})", g("text"), g("path"), clip(&out.output, 80)));
                } else if !g("expect").is_empty() && !out.output.to_lowercase().contains(&g("expect").to_lowercase()) {
                    contradictions.push(format!("\"{}\": {} does not contain \"{}\"", g("text"), g("path"), g("expect")));
                }
            }
            "search" if !g("query").is_empty() && k.map.has(Cap::Search) => {
                checked += 1;
                let out = k.tool(Cap::Search, &[("query", Value::String(g("query")))])?;
                let empty = !out.ok || out.output.trim().is_empty() || out.output.contains("\"matches\":[]") || out.output.to_lowercase().contains("no matches");
                if empty {
                    contradictions.push(format!("\"{}\": a search for \"{}\" found nothing", g("text"), g("query")));
                }
            }
            _ => {}
        }
    }
    if contradictions.is_empty() {
        k.decide(format!("verify_with_tools: {checked} claim(s) checked, no contradictions"));
        if checked > 0 {
            k.progress(ProgressKind::Accepted, format!("verify_with_tools: {checked} claim(s) hold"));
        }
        return Ok(value);
    }
    k.decide(format!("verify_with_tools: {} contradiction(s): {}", contradictions.len(), contradictions.join("; ")));
    k.enter(Phase::Revise);
    let mut inp = inputs.clone();
    if obj.inputs.contains(&"draft") {
        inp.set("draft", &draft);
    }
    let mut fb = opts.feedback.clone();
    fb.push(format!("Your previous answer: {}", clip(&draft, 400)));
    fb.extend(contradictions.iter().map(|c| format!("Checked by tools and found wrong: {c}")));
    let revised = k.solve(obj, &inp, &SolveOpts { strategy: "verify_with_tools".into(), feedback: fb, allow_repeat: true, ..opts.clone() })?;
    let (fixed, bad) = fix_arithmetic(revised.as_str().unwrap_or(""));
    if !bad.is_empty() {
        k.decide("verify_with_tools: the revision still had wrong arithmetic; corrected with the calculator");
        return Ok(Value::String(fixed));
    }
    Ok(revised)
}

/// A synthetic reviewer finds exactly one problem; code decides to revise.
pub fn critic(k: &mut Kernel<'_>, obj: &Objective, inputs: &Inputs, opts: &SolveOpts, mut value: Value, rounds: u8) -> Result<Value, Halt> {
    let crit = Objective::new(ObjectiveId::Critique, obj.task);
    let rub: Vec<String> = rubric::rubric(obj.task).iter().map(|c| format!("{}: {}", c.id, c.question)).collect();
    let request = ask_of(obj, inputs);
    for _ in 0..rounds {
        let draft = value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string());
        let inp = Inputs::new().with("request", &request).with("draft", &draft).with("rubric", rub.join("\n"));
        k.enter(Phase::Reflect);
        let Ok(c) = k.try_solve(&crit, &inp, &SolveOpts { no_escalate: true, ..SolveOpts::label("critic") })? else {
            k.decide("critic: no usable review; keeping the draft");
            break;
        };
        let g = |f: &str| c.get(f).and_then(Value::as_str).unwrap_or("").to_string();
        if g("criterion") == "none" || g("severity") != "high" {
            k.decide(format!("critic: accepted ({}{})", if g("criterion") == "none" { "no problem found".to_string() } else { format!("only a minor issue: {}", g("problem")) }, ""));
            k.progress(ProgressKind::Accepted, "critic: no high-severity problem");
            break;
        }
        k.scratch("critic", &format!("[{}] {} (fix: {})", g("criterion"), g("problem"), g("fix")));
        k.decide(format!("critic: high-severity problem on '{}'; revising", g("criterion")));
        k.enter(Phase::Revise);
        let mut fb = opts.feedback.clone();
        fb.push(format!("Your previous answer: {}", clip(&draft, 400)));
        fb.push(format!("A reviewer found this problem: {} Suggested fix: {}", g("problem"), g("fix")));
        let mut inp2 = inputs.clone();
        if obj.inputs.contains(&"draft") {
            inp2.set("draft", &draft);
        }
        let revised = k.solve(obj, &inp2, &SolveOpts { strategy: "critic".into(), feedback: fb, allow_repeat: true, ..opts.clone() })?;
        if revised == value {
            break;
        }
        value = revised;
    }
    Ok(value)
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn arithmetic_checker_catches_and_fixes() {
        let bad = wrong_arithmetic("I = 3.3V / 220 ohm = 0.15 A, and 2 + 2 = 4.");
        assert_eq!(bad.len(), 1, "{bad:?}");
        let (fixed, _) = fix_arithmetic("So 3.3 / 220 = 0.15 A here");
        assert!(fixed.contains("0.015"), "{fixed}");
        assert!(wrong_arithmetic("5 * 3 = 15 and 10 / 4 = 2.5").is_empty());
        assert!(wrong_arithmetic("3.3V / 220 ohm = 15 mA").is_empty());
    }

    #[test]
    fn policy_table() {
        let tiny = select(TaskKind::Code, Tier::Tiny);
        assert!(tiny.contains(&Strategy::RubberDuck) && tiny.contains(&Strategy::VerifyWithTools));
        assert!(tiny.iter().any(|s| matches!(s, Strategy::Decompose { .. })));
        let small = select(TaskKind::Code, Tier::Small);
        assert!(small.iter().any(|s| matches!(s, Strategy::Critic { .. })));
        let large = select(TaskKind::General, Tier::Large);
        assert_eq!(large[0], Strategy::Direct);
        assert!(select(TaskKind::Math, Tier::Cloud).contains(&Strategy::StepwiseMath));
        let (lo, hi) = estimate(&tiny);
        assert!(lo >= 4 && hi > lo, "{lo} {hi}");
        assert_eq!(estimate(&[Strategy::Direct]), (1, 3));
    }
}
