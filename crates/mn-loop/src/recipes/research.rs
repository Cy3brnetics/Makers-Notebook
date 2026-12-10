//! `research_web`: search → outline → per section: extract facts (each tied
//! to a source, grounding checked by code) → write the section with `[n]`
//! citations → assemble with a source list.

use serde_json::Value;

use super::{step, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::model::Tier;
use crate::objective::{self, AcceptCtx, Inputs};
use crate::run::{Phase, ProgressKind, StopReason};
use crate::rubric;
use crate::tools::Cap;
use crate::util::clip;

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub title: String,
    pub url: String,
    pub text: String,
}

/// Results from a web search tool: JSON objects with `url` (+ `title`,
/// `snippet`), or lines containing a URL.
pub fn parse_sources(output: &str) -> Vec<Source> {
    fn walk(v: &Value, out: &mut Vec<Source>) {
        match v {
            Value::Object(m) if m.get("url").and_then(Value::as_str).is_some() => {
                let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                out.push(Source { title: s("title"), url: s("url"), text: format!("{} {}", s("snippet"), s("content")).trim().to_string() });
            }
            Value::Object(m) => m.values().for_each(|x| walk(x, out)),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(output) {
        walk(&v, &mut out);
    } else {
        for l in output.lines() {
            if let Some(i) = l.find("http") {
                let url: String = l[i..].chars().take_while(|c| !c.is_whitespace()).collect();
                out.push(Source { title: l[..i].trim().trim_end_matches(['-', ':', '|']).trim().to_string(), url, text: l.to_string() });
            }
        }
    }
    let mut seen = Vec::new();
    out.retain(|s| {
        let fresh = !seen.contains(&s.url);
        seen.push(s.url.clone());
        fresh
    });
    out
}

/// Share of a fact's keywords found in the source text.
pub fn grounding(fact: &str, source: &str) -> f32 {
    let kw = rubric::keywords(fact);
    if kw.is_empty() {
        return 0.0;
    }
    let s = source.to_lowercase();
    kw.iter().filter(|w| s.contains(w.as_str())).count() as f32 / kw.len() as f32
}

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, question: &str) -> Result<Finish, Halt> {
    k.enter(Phase::Observe);
    let out = k.tool(Cap::WebSearch, &[("query", Value::String(question.to_string()))])?;
    let mut sources = if out.ok { parse_sources(&out.output) } else { vec![] };
    sources.truncate(6);
    if sources.is_empty() {
        return Err(Halt::stop(StopReason::Unverified, "the web search returned no sources"));
    }
    if k.map.has(Cap::WebFetch) {
        for s in sources.iter_mut().take(2) {
            let page = k.tool(Cap::WebFetch, &[("url", Value::String(s.url.clone()))])?;
            if page.ok {
                s.text = format!("{} {}", s.text, clip(&page.output, 1500));
            }
        }
    }
    let src_text: Vec<String> = sources.iter().enumerate().map(|(i, s)| format!("[{}] {} ({})\n{}", i + 1, s.title, s.url, clip(&s.text, 700))).collect();
    let src_text = src_text.join("\n\n");
    k.enter(Phase::Plan);
    let sections: Vec<String> = if k.tier() >= Tier::Large {
        vec![question.to_string()]
    } else {
        let v = k.solve(&step(job, "outline"), &Inputs::new().with("goal", format!("the sections of a short, sourced answer to: {question}")), &SolveOpts::label("decompose"))?;
        let mut s: Vec<String> = v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        if s.len() > 3 {
            k.decide(format!("outline has {} sections; keeping the first 3", s.len()));
            s.truncate(3);
        }
        s
    };
    let ctx = AcceptCtx { sources: sources.len(), ..Default::default() };
    let mut md = Vec::new();
    let mut used: Vec<usize> = Vec::new();
    for sec in &sections {
        k.enter(Phase::Act);
        let inputs = Inputs::new().with("question", question).with("section", sec).with("sources", &src_text);
        let facts = k.solve(&step(job, "facts"), &inputs, &SolveOpts::label("research").with_ctx(ctx.clone()))?;
        let mut kept = Vec::new();
        for f in facts.get("facts").and_then(Value::as_array).into_iter().flatten() {
            let fact = f.get("fact").and_then(Value::as_str).unwrap_or("");
            let n = f.get("source").and_then(Value::as_u64).unwrap_or(0) as usize;
            let Some(s) = sources.get(n.wrapping_sub(1)) else { continue };
            let g = grounding(fact, &format!("{} {}", s.title, s.text));
            if g < 0.3 {
                k.decide(format!("dropped a fact not found in source [{n}] ({:.0}% of its words): {}", g * 100.0, clip(fact, 80)));
                continue;
            }
            kept.push(format!("- {fact} [{n}]"));
        }
        k.enter(Phase::Check);
        if kept.is_empty() {
            k.decide(format!("section \"{sec}\": no grounded facts; skipped"));
            continue;
        }
        k.enter(Phase::Act);
        let w_in = Inputs::new().with("question", question).with("section", sec).with("facts", kept.join("\n"));
        let text = k.solve(&step(job, "section"), &w_in, &SolveOpts::label("research").with_ctx(ctx.clone()))?;
        let t = text.as_str().unwrap_or("").to_string();
        used.extend(objective::number_citations(&t));
        md.push(if sections.len() > 1 { format!("## {sec}\n\n{t}") } else { t });
        k.progress(ProgressKind::PlanStepDone, sec.clone());
    }
    if md.is_empty() {
        return Err(Halt::stop(StopReason::Unverified, "no section could be written from facts found in the sources"));
    }
    used.sort_unstable();
    used.dedup();
    let refs: Vec<String> = used.iter().filter_map(|n| sources.get(n - 1).map(|s| format!("[{n}] {} {}", s.title, s.url))).collect();
    let answer = format!("{}\n\n## Sources\n{}", md.join("\n\n"), refs.join("\n"));
    k.out.citations = refs;
    k.out.answer = Some(answer);
    Ok(Finish::done(format!("{} section(s) from {} source(s)", md.len(), used.len())))
}
