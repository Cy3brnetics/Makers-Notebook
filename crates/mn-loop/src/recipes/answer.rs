//! `answer`, `solve` and `answer_from_project`.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::{parse_read, produce, search_hits, step, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::objective::{self, AcceptCtx, Inputs, Objective, ObjectiveId, OutputSpec};
use crate::rubric::TaskKind;
use crate::run::{Phase, StopReason};
use crate::tools::Cap;
use crate::util::clip;

pub(super) fn answer(k: &mut Kernel<'_>, job: &Job, question: &str, _task: TaskKind) -> Result<Finish, Halt> {
    k.enter(Phase::Act);
    let obj = step(job, "answer");
    let v = produce(k, &obj, &Inputs::new().with("question", question), &SolveOpts::label("answer"))?;
    k.enter(Phase::Check);
    let text = v.as_str().unwrap_or("").to_string();
    k.out.answer = Some(text.clone());
    Ok(Finish::done(clip(&text, 160)))
}

/// Acceptance context from a Solve job's inputs: numbered `[n]` sources,
/// `path:line| text` source lines, and `file` + `code` for edit blocks.
pub fn ctx_from_inputs(inputs: &Inputs) -> AcceptCtx {
    let mut ctx = AcceptCtx::default();
    if let Some(src) = inputs.get("sources") {
        ctx.sources = src.lines().filter(|l| l.trim_start().starts_with('[') && l.trim_start()[1..].chars().next().is_some_and(|c| c.is_ascii_digit())).count();
        let re = regex::Regex::new(r"^([^\s:]+\.[A-Za-z0-9]+):(\d+)\|").expect("static regex");
        for l in src.lines() {
            if let Some(c) = re.captures(l.trim()) {
                let n: u32 = c[2].parse().unwrap_or(0);
                let e = ctx.citable.entry(c[1].to_string()).or_insert((n, n));
                e.0 = e.0.min(n);
                e.1 = e.1.max(n);
            }
        }
        if !ctx.citable.is_empty() {
            ctx.sources = 0;
        }
    }
    if let (Some(f), Some(code)) = (inputs.get("file"), inputs.get("code")) {
        ctx.files.insert(f.to_string(), code.to_string());
        ctx.default_path = Some(f.to_string());
    }
    if let Some(fixes) = inputs.get("fixes") {
        let re = regex::Regex::new(r"^Fix (\d+):").expect("static regex");
        ctx.fixes = fixes.lines().filter_map(|l| re.captures(l)).filter_map(|c| c[1].parse::<usize>().ok()).max().unwrap_or(0);
    }
    ctx
}

pub(super) fn solve(k: &mut Kernel<'_>, id: ObjectiveId, task: TaskKind, inputs: &Inputs) -> Result<Finish, Halt> {
    let obj = Objective::new(id, task);
    k.enter(Phase::Act);
    let opts = SolveOpts::label("solve").with_ctx(ctx_from_inputs(inputs));
    let v = if matches!(obj.output, OutputSpec::Text { .. }) { produce(k, &obj, inputs, &opts)? } else { k.solve(&obj, inputs, &opts)? };
    k.enter(Phase::Check);
    if let Some(t) = v.as_str() {
        k.out.answer = Some(t.to_string());
    }
    k.out.data = json!({"objective": id, "output": v});
    Ok(Finish::done(format!("{id:?} met its contract")))
}

pub use crate::rubric::{identifier_variants, search_terms};

type Hit = (String, u32, String);

fn add_hits(into: &mut Vec<Hit>, more: Vec<Hit>) {
    for h in more {
        if !into.iter().any(|x| x.0 == h.0 && x.1 == h.1) {
            into.push(h);
        }
    }
}

/// `file:line` places from `project_answer`: the references in a direct
/// answer, or the line ranges of the best matching sections.
fn index_hits(output: &str) -> Vec<Hit> {
    let Ok(v) = serde_json::from_str::<Value>(output) else { return search_hits(output) };
    let mut out = Vec::new();
    if let Some(a) = v.get("answer").and_then(Value::as_str) {
        let re = regex::Regex::new(r"([A-Za-z0-9_./\-]+\.[A-Za-z0-9]+):(\d+)").expect("static regex");
        for c in re.captures_iter(a) {
            out.push((c[1].to_string(), c[2].parse().unwrap_or(1), String::new()));
        }
    }
    for m in v.get("matches").and_then(Value::as_array).into_iter().flatten() {
        let file = m.get("file").and_then(Value::as_str).unwrap_or("");
        let lines = m.get("lines").and_then(Value::as_str).map(str::to_string).or_else(|| m.get("line").map(|l| l.to_string())).unwrap_or_default();
        let mut ends = lines.split('-').filter_map(|x| x.trim().parse::<u32>().ok());
        if let (false, Some(a)) = (file.is_empty(), ends.next()) {
            out.push((file.to_string(), a, String::new()));
            if let Some(b) = ends.next() {
                out.push((file.to_string(), b, String::new()));
            }
        }
    }
    out
}

/// What was tried to find the lines, for the next step and for the human.
#[derive(Default)]
struct Tried {
    index: bool,
    symbols: Vec<String>,
    searches: Vec<String>,
    suggested: Vec<String>,
}

impl Tried {
    fn terms(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for t in self.symbols.iter().chain(&self.searches) {
            if !v.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                v.push(t.clone());
            }
        }
        v
    }
    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.index {
            parts.push("the project index (project_answer)".to_string());
        }
        if !self.symbols.is_empty() {
            parts.push(format!("find_symbol for {}", self.symbols.join(", ")));
        }
        if !self.searches.is_empty() {
            parts.push(format!("searching for {}", self.searches.join(", ")));
        }
        if !self.suggested.is_empty() {
            parts.push(format!("names the model suggested ({})", self.suggested.join(", ")));
        }
        if parts.is_empty() {
            "nothing: no index or search tool is available".into()
        } else {
            parts.join("; ")
        }
    }
}

/// Look `terms` up: the symbol index first, plain search only when it found nothing.
fn lookup(k: &mut Kernel<'_>, terms: &[String], tried: &mut Tried) -> Result<Vec<Hit>, Halt> {
    let mut hits = Vec::new();
    if k.map.has(Cap::Symbols) {
        for t in terms {
            let out = k.tool(Cap::Symbols, &[("query", Value::String(t.clone()))])?;
            tried.symbols.push(t.clone());
            if out.ok {
                add_hits(&mut hits, search_hits(&out.output));
            }
            if !hits.is_empty() {
                return Ok(hits);
            }
        }
    }
    if k.map.has(Cap::Search) {
        for t in terms {
            let out = k.tool(Cap::Search, &[("query", Value::String(t.clone()))])?;
            tried.searches.push(t.clone());
            if out.ok {
                add_hits(&mut hits, search_hits(&out.output));
            }
            if hits.len() >= 8 {
                break;
            }
        }
    }
    Ok(hits)
}

/// One constrained call: the model suggests up to 5 names to look for.
fn suggest_terms(k: &mut Kernel<'_>, job: &Job, question: &str, tried: &Tried) -> Result<Vec<String>, Halt> {
    let obj = step(job, "search_terms");
    let done = tried.terms();
    let inputs = Inputs::new().with("question", question).with("tried", done.join(", "));
    let v = match k.try_solve(&obj, &inputs, &SolveOpts { no_escalate: true, ..SolveOpts::label("search_terms") })? {
        Ok(v) => v,
        Err(_) => {
            k.decide("search_terms: no usable suggestions");
            return Ok(vec![]);
        }
    };
    let mut terms: Vec<String> = Vec::new();
    for t in v.get("terms").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        let t = t.trim().trim_matches('`').to_string();
        if !t.is_empty() && t.chars().count() <= 60 && !done.iter().chain(&terms).any(|x| x.eq_ignore_ascii_case(&t)) {
            terms.push(t);
        }
    }
    terms.truncate(5);
    if !terms.is_empty() {
        k.scratch("search terms", &terms.join(", "));
    }
    Ok(terms)
}

/// Find the lines that may answer `question`: the project index, the
/// question's terms (symbols, then plain search), identifier spellings of
/// them, and finally names the model suggests. Empty when all of that failed.
fn locate(k: &mut Kernel<'_>, job: &Job, question: &str, tried: &mut Tried) -> Result<Vec<Hit>, Halt> {
    let mut hits = Vec::new();
    if k.map.has(Cap::IndexAnswer) {
        let out = k.tool(Cap::IndexAnswer, &[("question", Value::String(question.to_string()))])?;
        tried.index = true;
        if out.ok {
            add_hits(&mut hits, index_hits(&out.output));
        }
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    let terms: Vec<String> = search_terms(question).into_iter().take(3).collect();
    let hits = lookup(k, &terms, tried)?;
    if !hits.is_empty() {
        return Ok(hits);
    }
    let variants: Vec<String> = identifier_variants(question, &search_terms(question)).into_iter().filter(|v| !tried.terms().iter().any(|t| t.eq_ignore_ascii_case(v))).take(6).collect();
    if !variants.is_empty() {
        let hits = lookup(k, &variants, tried)?;
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    let suggested = suggest_terms(k, job, question, tried)?;
    if suggested.is_empty() {
        return Ok(vec![]);
    }
    tried.suggested = suggested.clone();
    lookup(k, &suggested, tried)
}

pub(super) fn from_project(k: &mut Kernel<'_>, job: &Job, question: &str) -> Result<Finish, Halt> {
    k.enter(Phase::Observe);
    let mut tried = Tried::default();
    let hits = locate(k, job, question, &mut tried)?;
    if hits.is_empty() {
        let q = format!("I found nothing in the project about \"{}\". I tried {}. Which file or note should I look in?", clip(question, 80), tried.describe());
        k.out.questions.push(q.clone());
        return Ok(Finish::ask(q));
    }
    // Files by number of hits, then first appearance.
    let mut files: Vec<(String, Vec<u32>)> = Vec::new();
    for (p, l, _) in &hits {
        match files.iter_mut().find(|f| f.0 == *p) {
            Some(f) => f.1.push(*l),
            None => files.push((p.clone(), vec![*l])),
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.1.len()));
    files.truncate(3);
    let mut sources = Vec::new();
    let mut citable: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for (path, lines) in &files {
        let lo = lines.iter().min().copied().unwrap_or(1).saturating_sub(12).max(1);
        let hi = (lines.iter().max().copied().unwrap_or(1) + 12).min(lo + 80);
        let out = k.tool(Cap::Read, &[("path", Value::String(path.clone())), ("start", Value::from(lo)), ("end", Value::from(hi))])?;
        if !out.ok {
            continue;
        }
        let (got, _) = parse_read(&out.output, lo);
        let Some(first) = got.first().map(|x| x.0) else { continue };
        let last = got.last().map(|x| x.0).unwrap_or(first);
        citable.insert(path.clone(), (first, last));
        sources.push(got.iter().map(|(n, t)| format!("{path}:{n}| {t}")).collect::<Vec<_>>().join("\n"));
    }
    if citable.is_empty() {
        return Err(Halt::stop(StopReason::Unverified, "search found matches but none of the files could be read"));
    }
    k.enter(Phase::Act);
    let obj = step(job, "answer");
    let ctx = AcceptCtx { citable: citable.clone(), ..Default::default() };
    let inputs = Inputs::new().with("question", question).with("sources", sources.join("\n\n"));
    let v = match produce(k, &obj, &inputs, &SolveOpts::label("answer_from_project").with_ctx(ctx.clone())) {
        Ok(v) => v,
        Err(Halt::Stop(StopReason::ContractNotMet, why)) => {
            return Err(Halt::stop(StopReason::Unverified, format!("refused to give an answer that is not backed by citations to lines that were read ({why})")));
        }
        Err(e) => return Err(e),
    };
    k.enter(Phase::Check);
    let text = v.as_str().unwrap_or("").to_string();
    let problems = objective::accept(&obj, &inputs, &v, &ctx);
    if !problems.is_empty() {
        return Err(Halt::stop(StopReason::Unverified, format!("the final answer failed citation checks: {}", problems.join("; "))));
    }
    let cites: Vec<String> = objective::path_citations(&text).into_iter().map(|(p, a, b)| if a == b { format!("{p}:{a}") } else { format!("{p}:{a}-{b}") }).collect();
    k.decide(format!("{} citation(s) checked against the lines read", cites.len()));
    k.out.citations = cites;
    k.out.answer = Some(text.clone());
    Ok(Finish::done(clip(&text, 160)))
}
