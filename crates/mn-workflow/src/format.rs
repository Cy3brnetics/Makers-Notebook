//! The plan file: Markdown a human can read and edit by hand.
//!
//! [`import_markdown`] never throws content away: lines it does not understand are kept
//! and written back where they were. [`export_markdown`] writes an item's original
//! lines when its meaning has not changed, so loading and saving an untouched
//! file reproduces it byte for byte, and one changed step rewrites one step.

use crate::model::*;
use crate::WorkflowError;
use chrono::{NaiveDate, NaiveDateTime};

const STEP_CHIPS: &[&str] = &["who", "after", "tools", "ctx", "check", "risk", "needs", "state", "parent"];
pub(crate) const TIME: &str = "%Y-%m-%d %H:%M";

/// Collapse to a single trimmed line.
pub(crate) fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pull `@name(args)` chips with a known name out of `text`.
/// Returns the remaining text (whitespace collapsed) and the chips in order.
pub(crate) fn take_chips(text: &str, known: &[&str]) -> (String, Vec<(String, String)>) {
    let mut rest = String::with_capacity(text.len());
    let mut chips = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        let at_word_start = rest.chars().next_back().is_none_or(char::is_whitespace);
        if at_word_start && tail.starts_with('@') {
            let name_len = tail[1..].find(|c: char| !(c.is_ascii_alphabetic() || c == '-' || c == '_')).unwrap_or(tail.len() - 1);
            let name = tail[1..1 + name_len].to_ascii_lowercase();
            let after = &tail[1 + name_len..];
            if after.starts_with('(') && known.contains(&name.as_str()) {
                if let Some(close) = after.find(')') {
                    chips.push((name, after[1..close].trim().to_string()));
                    i += 1 + name_len + close + 1;
                    continue;
                }
            }
        }
        let c = tail.chars().next().unwrap_or(' ');
        rest.push(c);
        i += c.len_utf8();
    }
    (one_line(&rest), chips)
}

fn list(args: &str) -> Vec<String> {
    args.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

pub(crate) fn numbers(args: &str) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for n in args.split(|c: char| !c.is_ascii_digit()).filter_map(|t| t.parse().ok()) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// `- `, `* `, `+ ` or `3. ` / `3) `: the text after the marker, and the ordinal if any.
pub(crate) fn bullet(line: &str) -> Option<(&str, Option<u32>)> {
    if let Some(r) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("+ ")) {
        return Some((r, None));
    }
    let (n, r) = ordinal(line)?;
    Some((r, Some(n)))
}

/// A leading `3. ` or `3) `.
pub(crate) fn ordinal(text: &str) -> Option<(u32, &str)> {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    let r = &text[digits..];
    let r = r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")).or_else(|| (r == ".").then_some(""))?;
    Some((text[..digits].parse().ok()?, r))
}

/// A leading `[c]` checkbox: its mark and the text after it.
pub(crate) fn checkbox(text: &str) -> Option<(char, &str)> {
    let mut cs = text.chars();
    if cs.next() != Some('[') {
        return None;
    }
    let mark = cs.next()?;
    if cs.next() != Some(']') {
        return None;
    }
    let rest = cs.as_str();
    (rest.is_empty() || rest.starts_with(' ')).then(|| (mark, rest.trim_start()))
}

/// `key: value` of a `> key: value` detail line; the key is lower-cased.
fn detail(content: &str) -> Option<(String, &str)> {
    let (k, v) = content.split_once(':')?;
    let k = k.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    Some((k, v.trim()))
}

/// Parse a step: its head line and the indented lines under it.
/// The flag says whether the head is in the full `- [ ] 1. …` form.
pub(crate) fn parse_step_block(block: &[String]) -> Option<(Step, bool)> {
    let (rest, ord) = bullet(block.first()?)?;
    let (mark, rest) = match checkbox(rest) {
        Some((m, r)) if " xX/!-~".contains(m) => (Some(m), r),
        _ => (None, rest),
    };
    let (n, rest) = match ordinal(rest) {
        Some((n, r)) => (Some(n), r),
        None => (None, rest),
    };
    let (title, chips) = take_chips(rest, STEP_CHIPS);
    let mut step = Step { n: n.or(ord).unwrap_or(0), title, ..Default::default() };
    let mut state_chip = String::new();
    for (name, args) in chips {
        match name.as_str() {
            "who" => match Owner::parse(&args) {
                Some(o) => step.who = o,
                None => step.title = one_line(&format!("{} @who({args})", step.title)),
            },
            "after" => {
                for n in numbers(&args) {
                    if !step.after.contains(&n) {
                        step.after.push(n);
                    }
                }
            }
            "tools" => step.tools.extend(list(&args)),
            "ctx" => step.ctx.extend(list(&args).iter().map(|c| CtxRef::parse(c))),
            "needs" => step.needs.extend(list(&args)),
            "check" => step.check = Some(args).filter(|a| !a.is_empty()),
            "risk" => step.risk = Some(args).filter(|a| !a.is_empty()).map(|a| Risk::parse(&a)),
            "parent" => step.parent = numbers(&args).first().copied(),
            _ => state_chip = args.to_ascii_lowercase(),
        }
    }
    let mut blocked: Option<String> = None;
    for line in &block[1..] {
        let Some(content) = line.trim_start().strip_prefix('>') else {
            step.src.other.push(line.clone());
            continue;
        };
        let content = content.trim();
        match detail(content) {
            Some((k, v)) if k == "done-when" => step.done_when = Some(v.to_string()),
            Some((k, v)) if k == "result" => step.result = Some(v.to_string()),
            Some((k, v)) if k == "blocked" => blocked = Some(v.to_string()),
            Some((k, v)) if k == "note" => step.notes.push(v.to_string()),
            _ => step.notes.push(content.to_string()),
        }
    }
    step.state = match mark.unwrap_or(' ') {
        'x' | 'X' if state_chip == "skipped" => State::Skipped,
        'x' | 'X' => State::Done,
        '/' => State::Doing,
        '-' | '~' => State::Skipped,
        '!' => State::Blocked { reason: blocked.unwrap_or_default() },
        _ if state_chip == "doing" => State::Doing,
        _ if state_chip == "blocked" || blocked.is_some() => State::Blocked { reason: blocked.unwrap_or_default() },
        _ => State::Todo,
    };
    Some((step, mark.is_some() && n.is_some()))
}

fn step_lines(s: &Step) -> Vec<String> {
    if let Some(raw) = &s.src.raw {
        if let Some((mut p, true)) = parse_step_block(raw) {
            p.pos = s.pos;
            if p == *s {
                return raw.clone();
            }
        }
    }
    let mark = if matches!(s.state, State::Done | State::Skipped) { 'x' } else { ' ' };
    let mut head = format!("- [{mark}] {}. {}", s.n, one_line(&s.title));
    let mut chip = |name: &str, args: String| {
        head.push_str(&format!(" @{name}({args})"));
    };
    chip("who", s.who.to_string());
    if !s.after.is_empty() {
        chip("after", s.after.iter().map(u32::to_string).collect::<Vec<_>>().join(", "));
    }
    if !s.needs.is_empty() {
        chip("needs", s.needs.join(", "));
    }
    if !s.tools.is_empty() {
        chip("tools", s.tools.join(", "));
    }
    if !s.ctx.is_empty() {
        chip("ctx", s.ctx.iter().map(CtxRef::to_string).collect::<Vec<_>>().join(", "));
    }
    if let Some(c) = &s.check {
        chip("check", one_line(c));
    }
    if let Some(r) = &s.risk {
        chip("risk", r.as_str().to_string());
    }
    if let Some(p) = s.parent {
        chip("parent", p.to_string());
    }
    match s.state {
        State::Doing | State::Blocked { .. } | State::Skipped => chip("state", s.state.name().to_string()),
        State::Todo | State::Done => {}
    }
    let mut out = vec![head];
    if let Some(d) = &s.done_when {
        out.push(format!("  > done-when: {}", one_line(d)));
    }
    if let State::Blocked { reason } = &s.state {
        if !reason.trim().is_empty() {
            out.push(format!("  > blocked: {}", one_line(reason)));
        }
    }
    if let Some(r) = &s.result {
        out.push(format!("  > result: {}", one_line(r)));
    }
    out.extend(s.notes.iter().map(|n| format!("  > note: {}", one_line(n))));
    out.extend(s.src.other.iter().cloned());
    out
}

pub(crate) fn parse_log_line(line: &str) -> Option<LogEntry> {
    let (rest, _) = bullet(line)?;
    if rest.len() < 16 || !rest.is_char_boundary(16) {
        return None;
    }
    let at = NaiveDateTime::parse_from_str(&rest[..16], TIME).ok()?;
    let (actor, text) = rest[16..].split_once(':')?;
    Some(LogEntry { at, actor: Actor::parse(actor)?, text: text.trim().to_string(), src: Src::default() })
}

fn log_line(e: &LogEntry) -> String {
    if let Some([raw]) = e.src.raw.as_deref() {
        if parse_log_line(raw).as_ref() == Some(e) {
            return raw.clone();
        }
    }
    format!("- {} {}: {}", e.at.format(TIME), e.actor, one_line(&e.text))
}

/// `- [ ] Q1 human->ai: text @step(3)` with an optional `  > answer: …` line.
pub(crate) fn parse_question_block(block: &[String]) -> Option<Question> {
    let (rest, _) = bullet(block.first()?)?;
    let (mark, rest) = checkbox(rest).unwrap_or((' ', rest));
    let rest = rest.strip_prefix(['Q', 'q'])?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let id = rest[..digits].parse().ok()?;
    let (route, text) = rest[digits..].split_once(':')?;
    let route = route.replace('→', "->");
    let (from, to) = route.split_once("->")?;
    let (text, chips) = take_chips(text, &["step"]);
    let mut q = Question { id, from: Actor::parse(from)?, to: Actor::parse(to)?, step: chips.first().and_then(|(_, a)| numbers(a).first().copied()), text, answer: None, src: Src::default() };
    for line in &block[1..] {
        match line.trim_start().strip_prefix('>').and_then(|c| detail(c.trim())) {
            Some((k, v)) if k == "answer" || k == "a" => q.answer = Some(v.to_string()),
            _ => q.src.other.push(line.clone()),
        }
    }
    if q.answer.is_none() && matches!(mark, 'x' | 'X') {
        q.answer = Some(String::new());
    }
    Some(q)
}

fn question_lines(q: &Question) -> Vec<String> {
    if let Some(raw) = &q.src.raw {
        if parse_question_block(raw).as_ref() == Some(q) {
            return raw.clone();
        }
    }
    let mark = if q.answer.is_some() { 'x' } else { ' ' };
    let mut head = format!("- [{mark}] Q{} {}->{}: {}", q.id, q.from, q.to, one_line(&q.text));
    if let Some(n) = q.step {
        head.push_str(&format!(" @step({n})"));
    }
    let mut out = vec![head];
    if let Some(a) = q.answer.as_deref().filter(|a| !a.trim().is_empty()) {
        out.push(format!("  > answer: {}", one_line(a)));
    }
    out.extend(q.src.other.iter().cloned());
    out
}

fn front_kv(line: &str) -> Option<(String, String)> {
    if line.starts_with([' ', '\t', '#']) {
        return None;
    }
    let (k, v) = line.split_once(':')?;
    let v = v.trim();
    let v = v.strip_prefix('"').and_then(|r| r.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|r| r.strip_suffix('\''))).unwrap_or(v);
    let k = k.trim().to_ascii_lowercase();
    Some((if k == "id" { "plan".to_string() } else { k }, v.to_string()))
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '))).then(|| (level, rest.trim()))
}

#[derive(Clone, Copy, PartialEq)]
enum Sec {
    None,
    Steps,
    Log,
    Questions,
}

struct Parser {
    plan: Plan,
    sec: Sec,
    /// The section's item placeholder is in the layout.
    placed: bool,
    pending: Vec<String>,
    block: Vec<String>,
    step_lines: Vec<usize>,
    block_line: usize,
}

impl Parser {
    fn seg(&self) -> Seg {
        match self.sec {
            Sec::Steps => Seg::Steps,
            Sec::Log => Seg::Log,
            _ => Seg::Questions,
        }
    }

    fn trailing(&mut self) -> Option<&mut Vec<String>> {
        match self.sec {
            Sec::Steps => self.plan.steps.last_mut().map(|s| &mut s.src.trailing),
            Sec::Log => self.plan.log.last_mut().map(|s| &mut s.src.trailing),
            Sec::Questions => self.plan.questions.last_mut().map(|s| &mut s.src.trailing),
            Sec::None => None,
        }
    }

    /// Unknown lines seen since the last item go to that item, or before the first one.
    fn before_item(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        if self.placed {
            if let Some(t) = self.trailing() {
                t.extend(pending);
            }
        } else {
            self.plan.src.layout.extend(pending.into_iter().map(Seg::Raw));
            let seg = self.seg();
            self.plan.src.layout.push(seg);
            self.placed = true;
        }
    }

    fn close_block(&mut self) {
        if self.block.is_empty() {
            return;
        }
        let block = std::mem::take(&mut self.block);
        match self.sec {
            Sec::Steps => {
                if let Some((mut step, full)) = parse_step_block(&block) {
                    step.src.raw = full.then_some(block);
                    self.plan.steps.push(step);
                    self.step_lines.push(self.block_line);
                }
            }
            Sec::Questions => {
                if let Some(mut q) = parse_question_block(&block) {
                    q.src.raw = Some(block);
                    self.plan.questions.push(q);
                }
            }
            _ => {}
        }
    }

    fn end_section(&mut self) {
        self.close_block();
        let mut pending = std::mem::take(&mut self.pending);
        if self.sec != Sec::None && !self.placed {
            // No items: new ones go right under the section's text, before trailing blank lines.
            let keep = pending.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
            let blanks = pending.split_off(keep);
            self.plan.src.layout.extend(pending.into_iter().map(Seg::Raw));
            let seg = self.seg();
            self.plan.src.layout.push(seg);
            self.plan.src.layout.extend(blanks.into_iter().map(Seg::Raw));
        } else {
            self.plan.src.layout.extend(pending.into_iter().map(Seg::Raw));
        }
        self.sec = Sec::None;
        self.placed = false;
    }
}

/// Parse a plan file. Fails only on an unclosed front matter or duplicate step numbers.
pub fn import_markdown(text: &str) -> Result<Plan, WorkflowError> {
    let crlf = text.contains("\r\n");
    let lines: Vec<&str> = text.split('\n').map(|l| if crlf { l.strip_suffix('\r').unwrap_or(l) } else { l }).collect();
    let mut p = Parser { plan: Plan::default(), sec: Sec::None, placed: false, pending: Vec::new(), block: Vec::new(), step_lines: Vec::new(), block_line: 0 };
    p.plan.src.crlf = crlf;
    let mut start = 0;
    if lines[0].trim_end() == "---" {
        let end = lines.iter().skip(1).position(|l| l.trim_end() == "---").ok_or(WorkflowError::Parse { line: 1, message: "front matter opened with `---` is never closed".into() })? + 1;
        for line in &lines[1..end] {
            if let Some((k, v)) = front_kv(line) {
                match k.as_str() {
                    "plan" => p.plan.id = v,
                    "goal" => p.plan.goal = v,
                    "status" => p.plan.status = PlanStatus::parse(&v).unwrap_or_default(),
                    "created" => p.plan.created = NaiveDate::parse_from_str(&v, "%Y-%m-%d").ok(),
                    _ => {}
                }
            }
            p.plan.src.front.push(line.to_string());
        }
        p.plan.src.layout.push(Seg::Front);
        start = end + 1;
    }
    let (mut fence, mut seen, mut has_title) = (false, [false; 3], false);
    for (i, line) in lines.iter().enumerate().skip(start) {
        let indented = line.starts_with([' ', '\t']);
        if indented && !line.trim().is_empty() && !p.block.is_empty() {
            p.block.push(line.to_string());
            continue;
        }
        p.close_block();
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            p.pending.push(line.to_string());
            continue;
        }
        if fence || indented {
            p.pending.push(line.to_string());
            continue;
        }
        if let Some((level, name)) = heading(line) {
            p.end_section();
            if level == 1 && !has_title && !seen.contains(&true) {
                has_title = true;
                p.plan.title = name.to_string();
                p.plan.src.title_raw = Some(line.to_string());
                p.plan.src.layout.push(Seg::Title);
                continue;
            }
            p.plan.src.layout.push(Seg::Raw(line.to_string()));
            let lower = name.to_ascii_lowercase();
            let (sec, ix) = match lower.as_str() {
                "steps" | "plan" | "tasks" => (Sec::Steps, 0),
                "log" | "progress log" => (Sec::Log, 1),
                l if l.contains("question") => (Sec::Questions, 2),
                _ => (Sec::None, 0),
            };
            if sec != Sec::None && !seen[ix] {
                seen[ix] = true;
                p.sec = sec;
            }
            continue;
        }
        match p.sec {
            Sec::Steps if bullet(line).is_some() => {
                p.before_item();
                p.block.push(line.to_string());
                p.block_line = i + 1;
            }
            Sec::Questions if parse_question_block(&[line.to_string()]).is_some() => {
                p.before_item();
                p.block.push(line.to_string());
            }
            Sec::Log => match parse_log_line(line) {
                Some(mut e) => {
                    p.before_item();
                    e.src.raw = Some(vec![line.to_string()]);
                    p.plan.log.push(e);
                }
                None => p.pending.push(line.to_string()),
            },
            _ => p.pending.push(line.to_string()),
        }
    }
    p.end_section();
    let Parser { mut plan, step_lines, .. } = p;
    // Number the steps a human added without a number; they are rewritten with it.
    for i in 0..plan.steps.len() {
        if plan.steps[i].n == 0 {
            plan.steps[i].n = plan.next_n();
            plan.steps[i].src.raw = None;
        } else if let Some(first) = plan.steps[..i].iter().position(|s| s.n == plan.steps[i].n) {
            return Err(WorkflowError::Parse { line: step_lines[i], message: format!("step number {} is used twice (first on line {})", plan.steps[i].n, step_lines[first]) });
        }
    }
    Ok(plan)
}

fn front_lines(p: &Plan) -> Vec<String> {
    let want = [("plan", p.id.clone()), ("goal", one_line(&p.goal)), ("status", p.status.to_string()), ("created", p.created.map(|d| d.to_string()).unwrap_or_default())];
    let mut seen = [false; 4];
    let mut out = vec!["---".to_string()];
    for raw in &p.src.front {
        let known = front_kv(raw).and_then(|(k, v)| want.iter().position(|(key, _)| *key == k).map(|ix| (ix, v)));
        let Some((ix, v)) = known else {
            out.push(raw.clone());
            continue;
        };
        let same = v == want[ix].1 || (ix == 2 && PlanStatus::parse(&v) == Some(p.status));
        if same || want[ix].1.is_empty() || seen[ix] {
            out.push(raw.clone());
        } else {
            out.push(format!("{}: {}", want[ix].0, want[ix].1));
        }
        seen[ix] = true;
    }
    for (ix, (k, v)) in want.iter().enumerate() {
        if !seen[ix] && !v.is_empty() {
            out.push(format!("{k}: {v}"));
        }
    }
    out.push("---".to_string());
    out
}

const DEFAULT_LAYOUT: &[(&str, Seg)] = &[("## Steps", Seg::Steps), ("## Log", Seg::Log), ("## Decisions / Open questions", Seg::Questions)];

/// The layout to write: the file's own, completed with whatever the plan now needs.
fn layout(p: &Plan) -> Vec<Seg> {
    let mut l = p.src.layout.clone();
    let fresh = l.is_empty();
    if !l.contains(&Seg::Front) {
        l.insert(0, Seg::Front);
    }
    if fresh {
        l.push(Seg::Title);
    }
    for (head, seg) in DEFAULT_LAYOUT {
        let empty = match seg {
            Seg::Steps => p.steps.is_empty(),
            Seg::Log => p.log.is_empty(),
            _ => p.questions.is_empty(),
        };
        if l.contains(seg) || (empty && !fresh) {
            continue;
        }
        let ends_with_newline = !fresh && l.last() == Some(&Seg::Raw(String::new()));
        if ends_with_newline {
            l.pop();
        }
        if !matches!(l.last(), Some(Seg::Raw(s)) if s.trim().is_empty()) {
            l.push(Seg::Raw(String::new()));
        }
        l.push(Seg::Raw(head.to_string()));
        l.push(seg.clone());
        if ends_with_newline {
            l.push(Seg::Raw(String::new()));
        }
    }
    if fresh {
        l.push(Seg::Raw(String::new()));
    }
    l
}

/// Write the plan as Markdown. `import_markdown(export_markdown(p)) == p` (minus board items, links and positions, which live only in the database), and an unchanged plan renders to the text it was read from.
pub fn export_markdown(p: &Plan) -> String {
    let mut out: Vec<String> = Vec::new();
    for seg in layout(p) {
        match seg {
            Seg::Raw(s) => out.push(s),
            Seg::Front => out.extend(front_lines(p)),
            Seg::Title => match &p.src.title_raw {
                Some(raw) if heading(raw).map(|(_, t)| t) == Some(p.title.trim()) => out.push(raw.clone()),
                _ => out.push(format!("# {}", one_line(p.display_title()))),
            },
            Seg::Steps => {
                for s in &p.steps {
                    out.extend(step_lines(s));
                    out.extend(s.src.trailing.iter().cloned());
                }
            }
            Seg::Log => {
                for e in &p.log {
                    out.push(log_line(e));
                    out.extend(e.src.trailing.iter().cloned());
                }
            }
            Seg::Questions => {
                for q in &p.questions {
                    out.extend(question_lines(q));
                    out.extend(q.src.trailing.iter().cloned());
                }
            }
        }
    }
    out.join(if p.src.crlf { "\r\n" } else { "\n" })
}
