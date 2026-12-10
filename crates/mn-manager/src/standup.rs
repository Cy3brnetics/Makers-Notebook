//! The daily standup: what got done, what is blocked, what waits on the
//! human, and what the manager plans next. Built from plan history (the log
//! every plan keeps) and the manager's queue. Deterministic; no model.

use crate::manager::QueueItem;
use chrono::NaiveDateTime;
use mn_workflow::{Actor, Owner, Plan, PlanStatus, Readiness, State};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Standup {
    pub done: Vec<String>,
    pub blocked: Vec<String>,
    pub waiting_on_you: Vec<String>,
    pub next: Vec<String>,
}

/// Lines per section before "and N more".
pub const MAX_LINES: usize = 5;

fn step_done_n(text: &str) -> Option<u32> {
    let t = text.to_ascii_lowercase();
    let rest = t.strip_prefix("step ")?;
    let (n, tail) = rest.split_once(' ')?;
    (tail.starts_with("done")).then(|| n.parse().ok()).flatten()
}

/// `since`: local time (plan logs are local, minute precision).
pub fn build(plans: &[Plan], queue: &[QueueItem], since: NaiveDateTime) -> Standup {
    let mut s = Standup::default();
    let mut active: Vec<&Plan> = plans.iter().filter(|p| matches!(p.status, PlanStatus::Active | PlanStatus::Done)).collect();
    active.sort_by(|a, b| a.id.cmp(&b.id));
    for p in &active {
        let name = p.display_title();
        let mut seen = Vec::new();
        for e in p.log.iter().filter(|e| e.at >= since) {
            if let Some(n) = step_done_n(&e.text) {
                if let Some(st) = p.step(n).filter(|st| st.state == State::Done && !seen.contains(&n)) {
                    seen.push(n);
                    let by = if e.actor == Actor::Human { "you" } else { "the AI" };
                    s.done.push(format!("{name}: step {n}, {} (by {by})", st.plain_title()));
                }
            }
        }
        if p.status != PlanStatus::Active {
            continue;
        }
        for st in &p.steps {
            if let State::Blocked { reason } = &st.state {
                s.blocked.push(if reason.is_empty() { format!("{name}: step {}, {}", st.n, st.plain_title()) } else { format!("{name}: step {}, {} ({reason})", st.n, st.plain_title()) });
            }
        }
        for r in mn_workflow::next_actions(p, Actor::Human).unwrap_or_default() {
            if matches!(r.readiness, Readiness::Ready | Readiness::InProgress) && r.who != Owner::Ai {
                s.waiting_on_you.push(format!("{name}: step {}, {}", r.n, mn_workflow::rules::strip_chips(&r.title)));
            }
        }
        for q in p.open_questions(Actor::Human) {
            s.waiting_on_you.push(format!("{name}: question, {}", q.text));
        }
    }
    for q in queue.iter().filter(|q| q.state != "running") {
        s.next.push(match &q.worker {
            Some(w) => format!("{}: step {}, {} (on {w})", q.plan, q.step, q.title),
            None => format!("{}: step {}, {} (for you)", q.plan, q.step, q.title),
        });
    }
    for q in queue.iter().filter(|q| q.state == "running") {
        s.next.insert(0, format!("{}: step {}, {} (running on {})", q.plan, q.step, q.title, q.worker.as_deref().unwrap_or("a worker")));
    }
    s
}

fn section(out: &mut String, heading: &str, items: &[String], empty: &str, md: bool) {
    if md {
        out.push_str(&format!("\n**{heading}**\n"));
    } else {
        out.push_str(&format!("{heading}: "));
    }
    if items.is_empty() {
        out.push_str(if md { "- " } else { "" });
        out.push_str(empty);
        out.push('\n');
        return;
    }
    let shown: Vec<&String> = items.iter().take(MAX_LINES).collect();
    if md {
        for i in &shown {
            out.push_str(&format!("- {i}\n"));
        }
        if items.len() > MAX_LINES {
            out.push_str(&format!("- and {} more\n", items.len() - MAX_LINES));
        }
    } else {
        out.push_str(&shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; "));
        if items.len() > MAX_LINES {
            out.push_str(&format!("; and {} more", items.len() - MAX_LINES));
        }
        out.push_str(".\n");
    }
}

impl Standup {
    /// Plain text, short enough to read aloud.
    pub fn render_text(&self) -> String {
        let mut s = String::from("Standup.\n");
        section(&mut s, "Done", &self.done, "Nothing finished since yesterday.", false);
        section(&mut s, "Blocked", &self.blocked, "Nothing is blocked.", false);
        section(&mut s, "Waiting on you", &self.waiting_on_you, "Nothing waits on you.", false);
        section(&mut s, "Next", &self.next, "Nothing is queued.", false);
        s
    }

    pub fn render_markdown(&self) -> String {
        let mut s = String::from("## Standup\n");
        section(&mut s, "Done", &self.done, "Nothing finished since yesterday.", true);
        section(&mut s, "Blocked", &self.blocked, "Nothing is blocked.", true);
        section(&mut s, "Waiting on you", &self.waiting_on_you, "Nothing waits on you.", true);
        section(&mut s, "Next", &self.next, "Nothing is queued.", true);
        s
    }

    pub fn is_empty(&self) -> bool {
        self.done.is_empty() && self.blocked.is_empty() && self.waiting_on_you.is_empty() && self.next.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_workflow::{Op, StateArg};

    fn t(h: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    #[test]
    fn standup_from_plan_history_and_queue() {
        let mut p = Plan::new("CoreXY board", t(0).date());
        p.apply_all(vec![Op::add("Pick drivers"), Op::add("Solder the board"), Op::add("Write the config"), Op::add("Draw the schematic")], Actor::Human, t(1)).unwrap();
        p.apply(Op::Assign { n: 1, to: Owner::Ai, reason: None }, Actor::Human, t(1)).unwrap();
        p.apply(Op::Assign { n: 3, to: Owner::Ai, reason: None }, Actor::Human, t(1)).unwrap();
        p.apply(Op::Assign { n: 4, to: Owner::Ai, reason: None }, Actor::Human, t(1)).unwrap();
        // Done yesterday (before `since`) does not count; done today does.
        p.apply(Op::SetState { n: 1, state: StateArg::Done, reason: None, result: Some("TMC2209".into()) }, Actor::Ai, t(9)).unwrap();
        p.apply(Op::SetState { n: 4, state: StateArg::Blocked, reason: Some("no footprint for the connector".into()), result: None }, Actor::Ai, t(9)).unwrap();
        p.apply(Op::AskQuestion { to: Actor::Human, text: "Which PSU voltage?".into(), step: Some(3) }, Actor::Ai, t(9)).unwrap();
        let queue = vec![QueueItem { plan: p.id.clone(), step: 3, title: "Write the config".into(), worker: Some("Qwen3 4B".into()), why: "cheapest".into(), state: "ready".into() }];
        let s = build(&[p.clone()], &queue, t(8));
        assert_eq!(s.done, vec!["CoreXY board: step 1, Pick drivers (by the AI)"]);
        assert_eq!(s.blocked, vec!["CoreXY board: step 4, Draw the schematic (no footprint for the connector)"]);
        assert!(s.waiting_on_you.iter().any(|w| w.contains("Solder the board")), "{:?}", s.waiting_on_you);
        assert!(s.waiting_on_you.iter().any(|w| w.contains("Which PSU voltage?")));
        assert_eq!(s.next, vec![format!("{}: step 3, Write the config (on Qwen3 4B)", p.id)]);
        let text = s.render_text();
        assert!(text.starts_with("Standup.\nDone: "), "{text}");
        assert_eq!(build(&[p.clone()], &queue, t(8)), s, "deterministic");
        let later = build(&[p], &[], t(10));
        assert!(later.done.is_empty());
        assert!(later.render_text().contains("Nothing finished since yesterday."));
        assert!(later.render_markdown().contains("**Next**\n- Nothing is queued."));
    }
}
