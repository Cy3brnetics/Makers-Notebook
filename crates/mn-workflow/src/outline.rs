//! Turn a bullet outline (from a small model or a person) into a plan.

use crate::format::{bullet, checkbox, numbers, ordinal, take_chips};
use crate::model::*;
use crate::rules::{classify_owner, Toolbox};
use chrono::NaiveDate;
use std::collections::BTreeMap;

struct Line {
    depth: usize,
    /// The number the outline gave the line, if any.
    label: Option<u32>,
    title: String,
    explicit_after: Option<Vec<u32>>,
    parallel: bool,
}

fn depth_of(line: &str) -> usize {
    let mut w = 0;
    for c in line.chars() {
        match c {
            ' ' => w += 1,
            '\t' => w += 4,
            _ => break,
        }
    }
    w / 2
}

/// `after step 2:` / `(after 2)` / `(after 1, 3)` in plain words.
fn worded_after(title: &str) -> Option<(String, Vec<u32>)> {
    let lower = title.to_lowercase();
    for pat in ["(after step ", "(after steps ", "(after "] {
        if let Some(i) = lower.find(pat) {
            let end = lower[i..].find(')')? + i;
            let ns = numbers(&lower[i + pat.len()..end]);
            if ns.is_empty() {
                return None;
            }
            let rest = format!("{} {}", &title[..i], &title[end + 1..]);
            return Some((crate::format::one_line(&rest), ns));
        }
    }
    for pat in ["after step ", "after steps "] {
        if lower.starts_with(pat) {
            let colon = lower.find(':')?;
            let ns = numbers(&lower[pat.len()..colon]);
            if ns.is_empty() {
                return None;
            }
            return Some((title[colon + 1..].trim().to_string(), ns));
        }
    }
    None
}

fn parse_line(raw: &str) -> Option<Line> {
    if raw.trim().is_empty() {
        return None;
    }
    let depth = depth_of(raw);
    let mut t = raw.trim();
    if t.starts_with('#') || t.starts_with("```") || t.starts_with('>') {
        return None;
    }
    let mut label = None;
    if let Some((rest, ord)) = bullet(t) {
        t = rest;
        label = ord;
    } else if let Some(r) = t.strip_prefix("•").or_else(|| t.strip_prefix("–")) {
        t = r.trim_start();
    }
    if let Some((_, rest)) = checkbox(t) {
        t = rest;
    }
    if let Some((n, rest)) = ordinal(t) {
        label = Some(n);
        t = rest;
    }
    let mut t = t.trim().to_string();
    let lower = t.to_lowercase();
    if let Some(r) = lower.strip_prefix("step ") {
        let digits = r.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && r[digits..].starts_with([':', '.', ')']) {
            label = r[..digits].parse().ok();
            t = t[5 + digits + 1..].trim().to_string();
        }
    }
    let (rest, chips) = take_chips(&t, &["after"]);
    let mut explicit_after = chips.first().map(|(_, a)| numbers(a));
    let mut title = rest;
    if explicit_after.is_none() {
        if let Some((rest, ns)) = worded_after(&title) {
            title = rest;
            explicit_after = Some(ns);
        }
    }
    let lower = title.to_lowercase();
    let mut parallel = false;
    for p in ["(in parallel)", "(parallel)", "in parallel:", "meanwhile:", "meanwhile,"] {
        if let Some(i) = lower.find(p) {
            title = crate::format::one_line(&format!("{}{}", &title[..i], &title[i + p.len()..]));
            parallel = true;
            break;
        }
    }
    let title = title.trim_end_matches(['.', ';']).trim().to_string();
    if title.is_empty() {
        return None;
    }
    Some(Line { depth, label, title, explicit_after, parallel })
}

/// Build a plan from an outline. Each bullet or numbered line is a step;
/// `@who(…)`, `@risk(…)`, `@tools(…)` and the other chips are honoured; owners
/// are classified when not given; dependencies follow the order unless stated
/// (`@after(2)`, `(after 2)`, `after step 2:` — numbers refer to the outline's own
/// numbering), `(in parallel)` shares the previous step's prerequisites, and
/// indented lines become sub-steps (the parent then waits for its last child).
pub fn draft_from_outline(goal: &str, lines: &[String], tools: &Toolbox, today: NaiveDate) -> Plan {
    let mut plan = Plan::new(goal, today);
    let parsed: Vec<Line> = lines.iter().flat_map(|l| l.split('\n')).filter_map(parse_line).collect();
    let mut label_to_n: BTreeMap<u32, u32> = BTreeMap::new();
    for (i, l) in parsed.iter().enumerate() {
        if let Some(lb) = l.label {
            label_to_n.entry(lb).or_insert(i as u32 + 1);
        }
    }
    // Stack of (depth, n) for parents; per depth the last sibling.
    let mut stack: Vec<(usize, u32)> = Vec::new();
    let mut last_at_depth: BTreeMap<usize, u32> = BTreeMap::new();
    let mut prev_deps: Vec<u32> = Vec::new();
    for (i, l) in parsed.iter().enumerate() {
        let n = i as u32 + 1;
        while stack.last().is_some_and(|(d, _)| *d >= l.depth) {
            stack.pop();
        }
        let parent = stack.last().map(|(_, p)| *p);
        last_at_depth.retain(|d, _| *d <= l.depth);
        let block = crate::format::parse_step_block(&[format!("- [ ] {n}. {}", l.title)]).map(|(s, _)| s).unwrap_or_default();
        let mut step = Step { n, ..block };
        let given_who = l.title.contains("@who(");
        if !given_who {
            let (who, _why) = classify_owner(&step.title, step.risk.as_ref(), tools);
            step.who = who;
        }
        step.parent = parent;
        let deps: Vec<u32> = if let Some(ex) = &l.explicit_after {
            ex.iter().filter_map(|lb| label_to_n.get(lb).copied().or_else(|| (*lb >= 1 && (*lb as usize) <= parsed.len()).then_some(*lb))).filter(|d| *d != n).collect()
        } else if l.parallel {
            last_at_depth.get(&l.depth).and_then(|sib| plan.step(*sib)).map(|s| s.after.clone()).unwrap_or_else(|| prev_deps.clone())
        } else if let Some(sib) = last_at_depth.get(&l.depth) {
            vec![*sib]
        } else if let Some(p) = parent {
            // First child: inherits the parent's prerequisites.
            plan.step(p).map(|ps| ps.after.clone()).unwrap_or_default()
        } else {
            vec![]
        };
        step.after = deps.clone();
        prev_deps = deps;
        plan.steps.push(step);
        last_at_depth.insert(l.depth, n);
        stack.push((l.depth, n));
    }
    // A parent waits for its last child, and does not itself block its children.
    let parents: Vec<u32> = plan.steps.iter().filter_map(|s| s.parent).collect();
    for p in parents {
        let last_child = plan.steps.iter().filter(|s| s.parent == Some(p)).map(|s| s.n).max();
        if let Some(c) = last_child {
            let st = plan.step_mut(p).expect("exists");
            if !st.after.contains(&c) {
                st.after = vec![c];
            }
        }
    }
    // Drop any cycle explicit numbering created by keeping only backward edges.
    if crate::rules::topo_order(&plan).is_err() {
        for s in &mut plan.steps {
            let n = s.n;
            s.after.retain(|a| *a < n);
        }
    }
    plan
}
