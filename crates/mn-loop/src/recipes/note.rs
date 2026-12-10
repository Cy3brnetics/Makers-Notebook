//! `write_note`: pick a template (by code when the keywords are clear, by a
//! one-of-N choice otherwise) → fill one section per call → assemble.

use serde_json::Value;

use super::{step, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::objective::Inputs;
use crate::run::{Phase, ProgressKind};
use crate::strategy::{self, Strategy};
use crate::tools::Cap;
use crate::util::clip;

/// (name, trigger words, sections)
pub const TEMPLATES: &[(&str, &[&str], &[&str])] = &[
    ("build-log", &["build", "log", "built", "progress", "today", "session"], &["Goal", "What I did", "Results", "Next steps"]),
    ("how-to", &["how", "guide", "howto", "steps", "tutorial", "setup", "install"], &["Purpose", "You need", "Steps", "Troubleshooting"]),
    ("meeting", &["meeting", "call", "sync", "standup", "discussion"], &["Attendees", "Decisions", "Action items"]),
    ("part-summary", &["datasheet", "part", "chip", "sensor", "module", "pinout", "ic"], &["What it is", "Key specs", "Pinout and wiring", "Gotchas"]),
    ("idea", &["idea", "concept", "maybe", "brainstorm"], &["Idea", "Why", "Open questions"]),
];

fn pick_by_keywords(topic: &str) -> Option<usize> {
    let lower = topic.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    let scores: Vec<usize> = TEMPLATES.iter().map(|(_, kw, _)| words.iter().filter(|w| kw.contains(w)).count()).collect();
    let best = *scores.iter().max()?;
    (best > 0 && scores.iter().filter(|s| **s == best).count() == 1).then(|| scores.iter().position(|s| *s == best).unwrap_or(0))
}

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, topic: &str, path: Option<&str>) -> Result<Finish, Halt> {
    k.enter(Phase::Plan);
    let ti = match pick_by_keywords(topic) {
        Some(i) => {
            k.decide(format!("template \"{}\" picked by keywords", TEMPLATES[i].0));
            i
        }
        None => {
            let names: Vec<&str> = TEMPLATES.iter().map(|t| t.0).collect();
            let v = k.solve(&step(job, "pick_template"), &Inputs::new().with("goal", format!("a note about: {topic}")).with("options", names.join("\n")), &SolveOpts::label("write_note"))?;
            names.iter().position(|n| Some(*n) == v.as_str()).unwrap_or(0)
        }
    };
    let (tname, _, sections) = TEMPLATES[ti];
    let mut corrections = String::new();
    if k.uses(|s| matches!(s, Strategy::RubberDuck)) {
        if let Some(c) = strategy::rubber_duck(k, topic)? {
            corrections = c;
        }
    }
    let mut parts: Vec<(String, String)> = Vec::new();
    for sec in sections {
        k.enter(Phase::Act);
        let earlier: Vec<String> = parts.iter().map(|(h, t)| format!("{h}: {}", clip(t, 160))).collect();
        let inputs = Inputs::new().with("topic", topic).with("template", tname).with("section", *sec).with("earlier", earlier.join("\n")).with("corrections", &corrections);
        let v = k.solve(&step(job, "section"), &inputs, &SolveOpts::label("write_note"))?;
        parts.push((sec.to_string(), v.as_str().unwrap_or("").trim().to_string()));
        k.progress(ProgressKind::PlanStepDone, sec.to_string());
    }
    let mut title = topic.trim().to_string();
    if let Some(f) = title.get(..1) {
        title = f.to_uppercase() + &title[1..];
    }
    let md = format!("# {title}\n\n{}\n", parts.iter().map(|(h, t)| format!("## {h}\n\n{t}")).collect::<Vec<_>>().join("\n\n"));
    k.out.answer = Some(md.clone());
    if let Some(p) = path {
        if k.map.has(Cap::Write) {
            k.enter(Phase::Check);
            let out = k.tool(Cap::Write, &[("path", Value::String(p.to_string())), ("content", Value::String(md.clone()))])?;
            if out.ok {
                k.out.files_changed.push(p.to_string());
            } else {
                k.decide(format!("could not write {p}: {}", clip(&out.output, 120)));
            }
        } else {
            k.decide("no write tool; the note is returned as text");
        }
    }
    Ok(Finish::done(format!("{tname} note with {} sections", parts.len())))
}
