//! Every change to a plan is an [`Op`] applied by an [`Actor`]. [`Plan::apply`]
//! checks permissions, changes the plan, logs the change, and reports [`Event`]s.
//! The kanban, mind-map and whiteboard views produce the same ops, so the same
//! rules hold in every view.

use crate::format::one_line;
use crate::model::*;
use crate::rules::{classify_owner, would_cycle, Toolbox};
use crate::WorkflowError;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

/// A state as an op argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateArg {
    Todo,
    Doing,
    Blocked,
    Done,
    Skipped,
}

impl StateArg {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "todo" | "to_do" | "open" | "pending" | "reopen" | "new" => StateArg::Todo,
            "doing" | "in_progress" | "started" | "start" | "wip" | "active" | "working" => StateArg::Doing,
            "blocked" | "stuck" | "waiting" | "on_hold" => StateArg::Blocked,
            "done" | "complete" | "completed" | "finished" | "ok" | "closed" => StateArg::Done,
            "skipped" | "skip" | "cancelled" | "canceled" | "dropped" | "wontfix" => StateArg::Skipped,
            _ => return None,
        })
    }
}

/// A change to a plan. JSON form: `{"op": "set_state", "n": 2, "state": "done"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// `who` omitted = classified from the title. `after` omitted = no prerequisites.
    AddStep {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<Owner>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tools: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ctx: Vec<CtxRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<Risk>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_when: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<u32>,
        /// Insert before this step in display order (default: at the end).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u32>,
    },
    /// Fields left out are unchanged; an empty string clears `check`, `risk`, `done_when`.
    EditStep {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Vec<u32>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_when: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        needs: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    SetState {
        n: u32,
        state: StateArg,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
    },
    Assign {
        n: u32,
        to: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    AddLog {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<u32>,
    },
    AskQuestion {
        to: Actor,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<u32>,
    },
    Answer {
        id: u32,
        text: String,
    },
    AttachCtx {
        n: u32,
        ctx: Vec<CtxRef>,
    },
    /// Move step `n` to position `to_index` in display order (0-based).
    Reorder {
        n: u32,
        to_index: usize,
    },
    /// Step `n` keeps the first title; the others become new steps chained after it,
    /// and steps that depended on `n` now depend on the last part.
    SplitStep {
        n: u32,
        titles: Vec<String>,
    },
    RemoveStep {
        n: u32,
    },
    SetPlan {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<PlanStatus>,
    },
    /// `depends_on`: `from` waits for `to`. `blocks`: `to` waits for `from`.
    /// `parent`: `from` becomes a sub-step of `to`. `relates`: a free edge.
    Link {
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
    },
    Unlink {
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    },
    /// Set a node's position on the whiteboard (layout only, not logged).
    Place {
        node: NodeId,
        rect: Rect,
    },
    /// `item.id` is ignored; the next free id is used.
    AddBoardItem {
        item: BoardItem,
    },
    EditBoardItem {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z: Option<i32>,
        /// `Some(0)` removes the item from its frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
    RemoveBoardItem {
        id: u32,
    },
    /// Replace the plan with an edited Markdown file (human only); board items,
    /// links and positions are kept, and log entries missing from the file are merged back.
    ImportMarkdown {
        markdown: String,
    },
}

impl Op {
    pub fn name(&self) -> &'static str {
        match self {
            Op::AddStep { .. } => "add_step",
            Op::EditStep { .. } => "edit_step",
            Op::SetState { .. } => "set_state",
            Op::Assign { .. } => "assign",
            Op::AddLog { .. } => "add_log",
            Op::AskQuestion { .. } => "ask_question",
            Op::Answer { .. } => "answer",
            Op::AttachCtx { .. } => "attach_ctx",
            Op::Reorder { .. } => "reorder",
            Op::SplitStep { .. } => "split_step",
            Op::RemoveStep { .. } => "remove_step",
            Op::SetPlan { .. } => "set_plan",
            Op::Link { .. } => "link",
            Op::Unlink { .. } => "unlink",
            Op::Place { .. } => "place",
            Op::AddBoardItem { .. } => "add_board_item",
            Op::EditBoardItem { .. } => "edit_board_item",
            Op::RemoveBoardItem { .. } => "remove_board_item",
            Op::ImportMarkdown { .. } => "import_markdown",
        }
    }

    /// A plain `add_step` with only a title.
    pub fn add(title: &str) -> Op {
        Op::AddStep { title: title.into(), who: None, after: vec![], tools: vec![], ctx: vec![], check: None, risk: None, done_when: None, needs: vec![], parent: None, before: None }
    }

    pub fn set_state(n: u32, state: StateArg) -> Op {
        Op::SetState { n, state, reason: None, result: None }
    }
}

/// What an applied op did, for the UI and the chat loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    StepAdded { n: u32, who: Owner },
    StepChanged { n: u32, what: String },
    StateChanged { n: u32, from: String, to: String },
    Assigned { n: u32, from: Owner, to: Owner, reason: String },
    StepRemoved { n: u32 },
    Split { n: u32, into: Vec<u32> },
    Reordered { n: u32 },
    Logged { text: String },
    QuestionAsked { id: u32, to: Actor },
    Answered { id: u32 },
    PlanChanged { what: String },
    Linked { from: NodeId, to: NodeId, kind: EdgeKind },
    Unlinked { from: NodeId, to: NodeId, kind: EdgeKind },
    Placed { node: NodeId },
    BoardChanged { id: u32 },
    Imported,
}

fn deny(msg: impl Into<String>) -> WorkflowError {
    WorkflowError::Permission(msg.into())
}

fn step_or_err(plan: &Plan, n: u32) -> Result<&Step, WorkflowError> {
    plan.step(n).ok_or(WorkflowError::NoSuchStep(n))
}

fn opt_text(s: Option<String>) -> Option<String> {
    s.map(|s| one_line(&s)).filter(|s| !s.is_empty())
}

impl Plan {
    /// Apply one op as `actor` at time `now`. On error the plan is unchanged.
    ///
    /// AI limits (the human may do anything):
    /// - may not mark a human or shared step done or skipped, nor change a human step's state;
    /// - may not reassign a step to itself if it carries a risk or looks like human work;
    /// - may not remove or lower a `@risk`, edit a finished human step, split or remove
    ///   human steps, answer questions meant for the human, or import Markdown.
    ///
    /// Every change except pure layout (`place`, `reorder`, board geometry) is logged.
    pub fn apply(&mut self, op: Op, actor: Actor, now: NaiveDateTime) -> Result<Vec<Event>, WorkflowError> {
        let mut next = self.clone();
        let events = next.apply_inner(op, actor, now)?;
        *self = next;
        Ok(events)
    }

    /// Apply ops all-or-nothing.
    pub fn apply_all(&mut self, ops: Vec<Op>, actor: Actor, now: NaiveDateTime) -> Result<Vec<Event>, WorkflowError> {
        let mut next = self.clone();
        let mut events = Vec::new();
        for (i, op) in ops.into_iter().enumerate() {
            let name = op.name();
            events.extend(next.apply_inner(op, actor, now).map_err(|e| e.context(&format!("op #{} ({name})", i + 1)))?);
        }
        *self = next;
        Ok(events)
    }

    fn log_change(&mut self, actor: Actor, now: NaiveDateTime, text: String) {
        self.log.push(LogEntry { at: now, actor, text, src: Src::default() });
    }

    fn apply_inner(&mut self, op: Op, actor: Actor, now: NaiveDateTime) -> Result<Vec<Event>, WorkflowError> {
        let ai = actor == Actor::Ai;
        let mut ev = Vec::new();
        match op {
            Op::AddStep { title, who, after, tools, ctx, check, risk, done_when, needs, parent, before } => {
                let title = one_line(&title);
                if title.is_empty() {
                    return Err(WorkflowError::Invalid("a step needs a title".into()));
                }
                for a in &after {
                    step_or_err(self, *a)?;
                }
                if let Some(p) = parent {
                    step_or_err(self, p)?;
                }
                let (guess, why) = classify_owner(&title, risk.as_ref(), &Toolbox::standard());
                let mut who = who.unwrap_or(guess);
                let mut note = String::new();
                if ai && who == Owner::Ai && guess == Owner::Human {
                    who = Owner::Human;
                    note = format!(" (given to human: {why})");
                }
                let n = self.next_n();
                let step = Step { n, title, who, after, tools, ctx, check: opt_text(check), risk, done_when: opt_text(done_when), needs, parent, ..Default::default() };
                let at = before.and_then(|b| self.steps.iter().position(|s| s.n == b)).unwrap_or(self.steps.len());
                self.steps.insert(at, step);
                self.log_change(actor, now, format!("added step {n} @who({who}){note}"));
                ev.push(Event::StepAdded { n, who });
            }
            Op::EditStep { n, title, after, tools, check, risk, done_when, needs, note } => {
                let s = step_or_err(self, n)?.clone();
                if ai && s.who == Owner::Human && s.state.is_finished() {
                    return Err(deny(format!("step {n} is a finished human step; only the human can edit it")));
                }
                if ai {
                    if let Some(r) = &risk {
                        let lowering = s.risk.is_some() && Risk::parse(r) != *s.risk.as_ref().expect("checked");
                        if lowering || (r.trim().is_empty() && s.risk.is_some()) {
                            return Err(deny(format!("step {n} is @risk({}); only the human can change or remove a risk", s.risk.as_ref().map(Risk::as_str).unwrap_or(""))));
                        }
                    }
                }
                if let Some(after) = &after {
                    for a in after {
                        step_or_err(self, *a)?;
                    }
                    let mut probe = self.clone();
                    probe.step_mut(n).expect("exists").after.clear();
                    if let Some(a) = after.iter().find(|a| would_cycle(&probe, n, **a)) {
                        return Err(WorkflowError::Cycle(vec![n, *a]));
                    }
                }
                let mut what = Vec::new();
                let st = self.step_mut(n).expect("exists");
                if let Some(t) = title.map(|t| one_line(&t)).filter(|t| !t.is_empty() && *t != st.title) {
                    st.title = t;
                    what.push("title");
                }
                if let Some(a) = after {
                    st.after = a;
                    what.push("after");
                }
                if let Some(t) = tools {
                    st.tools = t;
                    what.push("tools");
                }
                if let Some(c) = check {
                    st.check = opt_text(Some(c));
                    what.push("check");
                }
                if let Some(r) = risk {
                    st.risk = Some(r).filter(|r| !r.trim().is_empty()).map(|r| Risk::parse(&r));
                    what.push("risk");
                }
                if let Some(d) = done_when {
                    st.done_when = opt_text(Some(d));
                    what.push("done-when");
                }
                if let Some(nd) = needs {
                    st.needs = nd;
                    what.push("needs");
                }
                if let Some(nt) = opt_text(note) {
                    st.notes.push(nt);
                    what.push("note");
                }
                if what.is_empty() {
                    return Ok(ev);
                }
                let what = what.join(", ");
                self.log_change(actor, now, format!("step {n}: edited {what}"));
                ev.push(Event::StepChanged { n, what });
            }
            Op::SetState { n, state, reason, result } => {
                let s = step_or_err(self, n)?.clone();
                if ai {
                    if s.who == Owner::Human {
                        return Err(deny(format!("step {n} is the human's; the AI cannot change its state (log a note or ask a question instead)")));
                    }
                    if s.who == Owner::Both && matches!(state, StateArg::Done | StateArg::Skipped) {
                        return Err(deny(format!("step {n} is shared; the human closes it. Log your part and ask the human to confirm")));
                    }
                    if s.risk.is_some() && matches!(state, StateArg::Done | StateArg::Skipped) {
                        return Err(deny(format!("step {n} is @risk; the human closes it")));
                    }
                }
                if matches!(state, StateArg::Doing | StateArg::Done) {
                    let open: Vec<u32> = s.after.iter().copied().filter(|a| self.step(*a).is_some_and(|d| !d.state.is_finished())).collect();
                    if !open.is_empty() && ai {
                        let list = open.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
                        return Err(WorkflowError::Invalid(format!("step {n} waits for step {list}; finish those first")));
                    }
                }
                let new = match state {
                    StateArg::Todo => State::Todo,
                    StateArg::Doing => State::Doing,
                    StateArg::Blocked => State::Blocked { reason: reason.clone().map(|r| one_line(&r)).unwrap_or_default() },
                    StateArg::Done => State::Done,
                    StateArg::Skipped => State::Skipped,
                };
                let result = opt_text(result);
                let st = self.step_mut(n).expect("exists");
                let from = st.state.name().to_string();
                st.state = new.clone();
                if result.is_some() {
                    st.result = result.clone();
                }
                let mut text = format!("step {n} {}", new.name());
                if let Some(r) = result.or(reason.filter(|_| state != StateArg::Blocked)).map(|r| one_line(&r)).filter(|r| !r.is_empty()) {
                    text.push_str(&format!(" — {r}"));
                } else if let State::Blocked { reason } = &new {
                    if !reason.is_empty() {
                        text.push_str(&format!(" — {reason}"));
                    }
                }
                self.log_change(actor, now, text);
                ev.push(Event::StateChanged { n, from, to: new.name().into() });
            }
            Op::Assign { n, to, reason } => {
                let s = step_or_err(self, n)?.clone();
                if s.who == to {
                    return Ok(ev);
                }
                if ai && to == Owner::Ai {
                    if let Some(r) = &s.risk {
                        return Err(deny(format!("step {n} is @risk({}); the AI cannot take it over", r.as_str())));
                    }
                    let (o, why) = classify_owner(&s.title, None, &Toolbox::standard());
                    if o == Owner::Human {
                        return Err(deny(format!("step {n} looks like human work ({why}); only the human can give it to the AI")));
                    }
                    if s.who == Owner::Human && s.state.is_finished() {
                        return Err(deny(format!("step {n} is a finished human step")));
                    }
                }
                let reason = reason.map(|r| one_line(&r)).unwrap_or_default();
                self.step_mut(n).expect("exists").who = to;
                let tail = if reason.is_empty() { String::new() } else { format!(" — {reason}") };
                self.log_change(actor, now, format!("step {n} assigned {} → {to}{tail}", s.who));
                ev.push(Event::Assigned { n, from: s.who, to, reason });
            }
            Op::AddLog { text, step } => {
                let text = one_line(&text);
                if text.is_empty() {
                    return Err(WorkflowError::Invalid("empty log entry".into()));
                }
                if let Some(n) = step {
                    step_or_err(self, n)?;
                }
                let text = match step {
                    Some(n) if !text.to_lowercase().starts_with(&format!("step {n}")) => format!("step {n}: {text}"),
                    _ => text,
                };
                self.log_change(actor, now, text.clone());
                ev.push(Event::Logged { text });
            }
            Op::AskQuestion { to, text, step } => {
                let text = one_line(&text);
                if text.is_empty() {
                    return Err(WorkflowError::Invalid("empty question".into()));
                }
                if let Some(n) = step {
                    step_or_err(self, n)?;
                }
                let id = self.questions.iter().map(|q| q.id).max().unwrap_or(0) + 1;
                self.questions.push(Question { id, from: actor, to, step, text: text.clone(), answer: None, src: Src::default() });
                self.log_change(actor, now, format!("question Q{id} for {to}: {text}"));
                ev.push(Event::QuestionAsked { id, to });
            }
            Op::Answer { id, text } => {
                let q = self.question(id).ok_or_else(|| WorkflowError::NotFound(format!("question Q{id}")))?;
                if ai && q.to == Actor::Human {
                    return Err(deny(format!("Q{id} is for the human")));
                }
                let text = one_line(&text);
                let q = self.questions.iter_mut().find(|q| q.id == id).expect("exists");
                q.answer = Some(text.clone());
                self.log_change(actor, now, format!("answered Q{id}: {text}"));
                ev.push(Event::Answered { id });
            }
            Op::AttachCtx { n, ctx } => {
                step_or_err(self, n)?;
                let st = self.step_mut(n).expect("exists");
                let mut added = Vec::new();
                for c in ctx {
                    if !st.ctx.contains(&c) {
                        added.push(c.to_string());
                        st.ctx.push(c);
                    }
                }
                if added.is_empty() {
                    return Ok(ev);
                }
                self.log_change(actor, now, format!("step {n}: context + {}", added.join(", ")));
                ev.push(Event::StepChanged { n, what: "ctx".into() });
            }
            Op::Reorder { n, to_index } => {
                let from = self.steps.iter().position(|s| s.n == n).ok_or(WorkflowError::NoSuchStep(n))?;
                let s = self.steps.remove(from);
                let at = to_index.min(self.steps.len());
                self.steps.insert(at, s);
                ev.push(Event::Reordered { n });
            }
            Op::SplitStep { n, titles } => {
                let s = step_or_err(self, n)?.clone();
                if ai && s.who != Owner::Ai {
                    return Err(deny(format!("step {n} is not the AI's; only the human can split it")));
                }
                let titles: Vec<String> = titles.iter().map(|t| one_line(t)).filter(|t| !t.is_empty()).collect();
                if titles.len() < 2 {
                    return Err(WorkflowError::Invalid("split needs at least two titles".into()));
                }
                let pos = self.steps.iter().position(|x| x.n == n).expect("exists");
                self.step_mut(n).expect("exists").title = titles[0].clone();
                let mut prev = n;
                let mut into = Vec::new();
                for (i, t) in titles[1..].iter().enumerate() {
                    let k = self.next_n();
                    let who = if s.who == Owner::Ai { classify_owner(t, None, &Toolbox::standard()).0.max_human(Owner::Ai) } else { s.who };
                    let part = Step { n: k, title: t.clone(), who, after: vec![prev], tools: s.tools.clone(), ctx: s.ctx.clone(), risk: s.risk.clone(), parent: s.parent, ..Default::default() };
                    self.steps.insert(pos + 1 + i, part);
                    into.push(k);
                    prev = k;
                }
                // Dependants of n now wait for the last part.
                let new_set: Vec<u32> = into.clone();
                for st in self.steps.iter_mut().filter(|x| x.n != n && !new_set.contains(&x.n)) {
                    for a in st.after.iter_mut().filter(|a| **a == n) {
                        *a = prev;
                    }
                }
                // done-when belongs to the last part.
                let dw = self.step_mut(n).expect("exists").done_when.take();
                self.step_mut(prev).expect("exists").done_when = dw;
                let list = into.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
                self.log_change(actor, now, format!("split step {n} into {n}, {list}"));
                ev.push(Event::Split { n, into });
            }
            Op::RemoveStep { n } => {
                let s = step_or_err(self, n)?.clone();
                if ai && (s.who != Owner::Ai || s.state.is_finished()) {
                    return Err(deny(format!("step {n}: the AI may only remove its own unfinished steps")));
                }
                self.steps.retain(|x| x.n != n);
                for st in &mut self.steps {
                    if st.after.contains(&n) {
                        // Keep the chain: dependants inherit the removed step's prerequisites.
                        st.after.retain(|a| *a != n);
                        for a in &s.after {
                            if !st.after.contains(a) {
                                st.after.push(*a);
                            }
                        }
                    }
                    if st.parent == Some(n) {
                        st.parent = s.parent;
                    }
                    st.ctx.retain(|c| *c != CtxRef::Step(n));
                }
                self.links.retain(|l| l.from != NodeId::Step(n) && l.to != NodeId::Step(n));
                self.log_change(actor, now, format!("removed step {n}: {}", s.title));
                ev.push(Event::StepRemoved { n });
            }
            Op::SetPlan { title, goal, status } => {
                if ai && status == Some(PlanStatus::Done) && self.steps.iter().any(|s| !s.state.is_finished()) {
                    return Err(deny("the AI can mark the plan done only when every step is finished"));
                }
                if ai && status == Some(PlanStatus::Abandoned) {
                    return Err(deny("only the human can abandon a plan"));
                }
                let mut what = Vec::new();
                if let Some(t) = title.map(|t| one_line(&t)).filter(|t| *t != self.title) {
                    self.title = t;
                    what.push("title".to_string());
                }
                if let Some(g) = goal.map(|g| one_line(&g)).filter(|g| *g != self.goal) {
                    self.goal = g;
                    what.push("goal".to_string());
                }
                if let Some(s) = status.filter(|s| *s != self.status) {
                    self.status = s;
                    what.push(format!("status {s}"));
                }
                if what.is_empty() {
                    return Ok(ev);
                }
                let what = what.join(", ");
                self.log_change(actor, now, format!("plan: {what}"));
                ev.push(Event::PlanChanged { what });
            }
            Op::Link { from, to, kind, label } => {
                self.check_node(from)?;
                self.check_node(to)?;
                match (kind, from, to) {
                    (EdgeKind::DependsOn | EdgeKind::Blocks, NodeId::Step(a), NodeId::Step(b)) => {
                        let (n, dep) = if kind == EdgeKind::DependsOn { (a, b) } else { (b, a) };
                        if self.step(n).is_some_and(|s| s.after.contains(&dep)) {
                            return Ok(ev);
                        }
                        if would_cycle(self, n, dep) {
                            return Err(WorkflowError::Cycle(vec![n, dep]));
                        }
                        if ai && self.step(n).is_some_and(|s| s.who == Owner::Human && s.state.is_finished()) {
                            return Err(deny(format!("step {n} is a finished human step")));
                        }
                        self.step_mut(n).expect("checked").after.push(dep);
                        self.log_change(actor, now, format!("step {n} now waits for step {dep}"));
                        ev.push(Event::Linked { from: NodeId::Step(n), to: NodeId::Step(dep), kind: EdgeKind::DependsOn });
                    }
                    (EdgeKind::Parent, NodeId::Step(a), NodeId::Step(b)) => {
                        let mut p = Some(b);
                        while let Some(c) = p {
                            if c == a {
                                return Err(WorkflowError::Invalid(format!("step {b} is inside step {a}; that would make a loop")));
                            }
                            p = self.step(c).and_then(|s| s.parent);
                        }
                        self.step_mut(a).expect("checked").parent = Some(b);
                        self.log_change(actor, now, format!("step {a} is now under step {b}"));
                        ev.push(Event::Linked { from, to, kind });
                    }
                    (EdgeKind::Parent, NodeId::Step(a), NodeId::Goal) => {
                        self.step_mut(a).expect("checked").parent = None;
                        ev.push(Event::Linked { from, to, kind });
                    }
                    (EdgeKind::Relates, _, _) => {
                        if from == to || self.links.iter().any(|l| l.from == from && l.to == to) {
                            return Ok(ev);
                        }
                        self.links.push(Link { from, to, label: one_line(&label) });
                        ev.push(Event::Linked { from, to, kind });
                    }
                    _ => return Err(WorkflowError::Invalid(format!("a {} edge must join two steps", kind.as_str()))),
                }
            }
            Op::Unlink { from, to, kind } => match (kind, from, to) {
                (EdgeKind::DependsOn | EdgeKind::Blocks, NodeId::Step(a), NodeId::Step(b)) => {
                    let (n, dep) = if kind == EdgeKind::DependsOn { (a, b) } else { (b, a) };
                    let s = step_or_err(self, n)?.clone();
                    if ai && s.who == Owner::Human {
                        return Err(deny(format!("step {n} is the human's; only the human can drop its prerequisites")));
                    }
                    if !s.after.contains(&dep) {
                        return Ok(ev);
                    }
                    self.step_mut(n).expect("exists").after.retain(|x| *x != dep);
                    self.log_change(actor, now, format!("step {n} no longer waits for step {dep}"));
                    ev.push(Event::Unlinked { from: NodeId::Step(n), to: NodeId::Step(dep), kind: EdgeKind::DependsOn });
                }
                (EdgeKind::Parent, NodeId::Step(a), _) => {
                    step_or_err(self, a)?;
                    self.step_mut(a).expect("exists").parent = None;
                    ev.push(Event::Unlinked { from, to, kind });
                }
                _ => {
                    self.links.retain(|l| !(l.from == from && l.to == to) && !(l.from == to && l.to == from));
                    ev.push(Event::Unlinked { from, to, kind });
                }
            },
            Op::Place { node, rect } => {
                match node {
                    NodeId::Step(n) => {
                        step_or_err(self, n)?;
                        self.step_mut(n).expect("exists").pos = Some(rect);
                    }
                    NodeId::Board(id) => {
                        let b = self.board.iter_mut().find(|b| b.id == id).ok_or_else(|| WorkflowError::NotFound(format!("board item b{id}")))?;
                        b.rect = rect;
                    }
                    NodeId::Goal => return Err(WorkflowError::Invalid("the goal has no position".into())),
                }
                ev.push(Event::Placed { node });
            }
            Op::AddBoardItem { mut item } => {
                item.id = self.board.iter().map(|b| b.id).max().unwrap_or(0) + 1;
                if let Some(g) = item.group {
                    if self.board_item(g).is_none_or(|f| f.kind != BoardKind::Frame) {
                        return Err(WorkflowError::NotFound(format!("frame b{g}")));
                    }
                }
                let id = item.id;
                let kind = item.kind;
                self.board.push(item);
                if kind == BoardKind::Sticky || kind == BoardKind::Frame {
                    self.log_change(actor, now, format!("board: added {} b{id}", kind.as_str()));
                }
                ev.push(Event::BoardChanged { id });
            }
            Op::EditBoardItem { id, text, color, data, z, group } => {
                if let Some(g) = group.filter(|g| *g != 0) {
                    if g == id || self.board_item(g).is_none_or(|f| f.kind != BoardKind::Frame) {
                        return Err(WorkflowError::NotFound(format!("frame b{g}")));
                    }
                }
                let b = self.board.iter_mut().find(|b| b.id == id).ok_or_else(|| WorkflowError::NotFound(format!("board item b{id}")))?;
                if let Some(t) = text {
                    b.text = t;
                }
                if let Some(c) = color {
                    b.color = Some(c).filter(|c| !c.is_empty());
                }
                if let Some(d) = data {
                    b.data = d;
                }
                if let Some(z) = z {
                    b.z = z;
                }
                if let Some(g) = group {
                    b.group = Some(g).filter(|g| *g != 0);
                }
                ev.push(Event::BoardChanged { id });
            }
            Op::RemoveBoardItem { id } => {
                if self.board_item(id).is_none() {
                    return Err(WorkflowError::NotFound(format!("board item b{id}")));
                }
                self.board.retain(|b| b.id != id);
                for b in &mut self.board {
                    if b.group == Some(id) {
                        b.group = None;
                    }
                }
                self.links.retain(|l| l.from != NodeId::Board(id) && l.to != NodeId::Board(id));
                ev.push(Event::BoardChanged { id });
            }
            Op::ImportMarkdown { markdown } => {
                if ai {
                    return Err(deny("only the human can replace a plan from Markdown"));
                }
                let mut new = crate::format::import_markdown(&markdown)?;
                if new.id.is_empty() {
                    new.id = self.id.clone();
                }
                if new.id != self.id {
                    return Err(WorkflowError::Invalid(format!("the file is plan `{}`, not `{}`", new.id, self.id)));
                }
                // Merge logs: keep entries the file lost (e.g. written while it was being edited).
                for e in &self.log {
                    if !new.log.iter().any(|x| x.at == e.at && x.actor == e.actor && x.text == e.text) {
                        new.log.push(e.clone());
                    }
                }
                new.log.sort_by_key(|e| e.at);
                for s in &mut new.steps {
                    s.pos = self.step(s.n).and_then(|o| o.pos);
                }
                new.board = std::mem::take(&mut self.board);
                new.links = std::mem::take(&mut self.links);
                let links = std::mem::take(&mut new.links);
                new.links = links.into_iter().filter(|l| new.has_node(l.from) && new.has_node(l.to)).collect();
                *self = new;
                self.log_change(actor, now, "edited the plan file by hand".into());
                ev.push(Event::Imported);
            }
        }
        Ok(ev)
    }

    fn has_node(&self, n: NodeId) -> bool {
        match n {
            NodeId::Goal => true,
            NodeId::Step(s) => self.step(s).is_some(),
            NodeId::Board(b) => self.board_item(b).is_some(),
        }
    }

    fn check_node(&self, n: NodeId) -> Result<(), WorkflowError> {
        if self.has_node(n) {
            Ok(())
        } else {
            Err(WorkflowError::NotFound(format!("node {n}")))
        }
    }
}

impl Owner {
    /// The more human-involved of two owners.
    pub(crate) fn max_human(self, other: Owner) -> Owner {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }
}
