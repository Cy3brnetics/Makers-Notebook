//! Kanban, mind-map and whiteboard views over one plan. Views are pure data for
//! the UI; edits come back as [`Op`]s, which go through [`Plan::apply`] with the
//! same permission checks as every other change (the AI cannot drag a human
//! card to Done in any view).

use crate::model::*;
use crate::ops::{Op, StateArg};
use crate::rules::{readiness, strip_chips, Readiness};
use crate::WorkflowError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, WorkflowError>;

// ---------------------------------------------------------------- kanban

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    State,
    Owner,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// `s3`
    pub id: String,
    pub n: u32,
    pub title: String,
    pub who: Owner,
    pub state: String,
    pub tags: Vec<String>,
    /// Prerequisites are finished.
    pub ready: bool,
    /// "waits for step 2" when not ready.
    pub waiting: Option<String>,
    pub blocked_reason: Option<String>,
    pub risk: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub id: String,
    pub title: String,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub group_by: GroupBy,
    pub columns: Vec<Column>,
}

fn card(plan: &Plan, s: &Step) -> Card {
    let r = readiness(plan, s, Actor::Human);
    let waiting = match &r {
        Some(Readiness::WaitingOnSteps { steps, .. }) => Some(format!("waits for step {}", steps.iter().map(u32::to_string).collect::<Vec<_>>().join(", "))),
        _ => None,
    };
    Card {
        id: NodeId::Step(s.n).to_string(),
        n: s.n,
        title: strip_chips(&s.title),
        who: s.who,
        state: s.state.name().into(),
        tags: s.tags(),
        ready: waiting.is_none(),
        waiting,
        blocked_reason: if let State::Blocked { reason } = &s.state { Some(reason.clone()) } else { None },
        risk: s.risk.as_ref().map(|r| r.as_str().to_string()),
    }
}

const UNTAGGED: &str = "untagged";

/// Columns: by state (todo, doing, blocked, done, skipped), by owner (human, both, ai),
/// or one per tag plus `untagged` (a card with two tags shows in both). Cards keep plan order.
pub fn kanban(plan: &Plan, group_by: GroupBy) -> Board {
    let cols: Vec<(String, String)> = match group_by {
        GroupBy::State => ["todo", "doing", "blocked", "done", "skipped"].iter().map(|s| (s.to_string(), title_case(s))).collect(),
        GroupBy::Owner => [("human", "Human"), ("both", "Together"), ("ai", "AI")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        GroupBy::Tag => {
            let mut tags: Vec<String> = plan.steps.iter().flat_map(|s| s.tags()).collect();
            tags.sort();
            tags.dedup();
            tags.into_iter().map(|t| (t.clone(), format!("#{t}"))).chain([(UNTAGGED.to_string(), "Untagged".to_string())]).collect()
        }
    };
    let columns = cols
        .into_iter()
        .map(|(id, title)| {
            let cards = plan.steps.iter().filter(|s| in_column(s, group_by, &id)).map(|s| card(plan, s)).collect();
            Column { id, title, cards }
        })
        .collect();
    Board { group_by, columns }
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn in_column(s: &Step, g: GroupBy, col: &str) -> bool {
    match g {
        GroupBy::State => s.state.name() == col,
        GroupBy::Owner => s.who.as_str() == col,
        GroupBy::Tag => {
            let tags = s.tags();
            if col == UNTAGGED {
                tags.is_empty()
            } else {
                tags.iter().any(|t| t == col)
            }
        }
    }
}

/// A drag on the board: card `n` from column `from` (needed only for tags) to `to` at `index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardMove {
    pub n: u32,
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    #[serde(default)]
    pub index: usize,
}

/// The ops for a card drag: a state change, reassignment or tag swap, then a reorder.
pub fn move_card(plan: &Plan, group_by: GroupBy, mv: &CardMove) -> Result<Vec<Op>> {
    let s = plan.step(mv.n).ok_or(WorkflowError::NoSuchStep(mv.n))?;
    let mut ops = Vec::new();
    if !in_column(s, group_by, &mv.to) {
        match group_by {
            GroupBy::State => {
                let st = StateArg::parse(&mv.to).ok_or_else(|| WorkflowError::Invalid(format!("no column `{}`", mv.to)))?;
                let reason = (st == StateArg::Blocked).then(|| "moved to Blocked on the board".to_string());
                ops.push(Op::SetState { n: mv.n, state: st, reason, result: None });
            }
            GroupBy::Owner => {
                let to = Owner::parse(&mv.to).ok_or_else(|| WorkflowError::Invalid(format!("no column `{}`", mv.to)))?;
                ops.push(Op::Assign { n: mv.n, to, reason: Some("moved on the board".into()) });
            }
            GroupBy::Tag => {
                let from = mv.from.clone().or_else(|| s.tags().into_iter().next()).filter(|f| f != UNTAGGED);
                let mut words: Vec<String> = s.title.split_whitespace().map(str::to_string).collect();
                if let Some(f) = &from {
                    let tag = format!("#{f}");
                    words.retain(|w| w.trim_end_matches([',', '.', ';']) != tag);
                }
                if mv.to != UNTAGGED {
                    words.push(format!("#{}", mv.to));
                }
                ops.push(Op::EditStep { n: mv.n, title: Some(words.join(" ")), after: None, tools: None, check: None, risk: None, done_when: None, needs: None, note: None });
            }
        }
    }
    // Reorder relative to the cards in the target column.
    let others: Vec<u32> = plan.steps.iter().filter(|x| x.n != mv.n && in_column(x, group_by, &mv.to)).map(|x| x.n).collect();
    let without: Vec<u32> = plan.steps.iter().map(|x| x.n).filter(|n| *n != mv.n).collect();
    let target = if let Some(anchor) = others.get(mv.index) {
        without.iter().position(|n| n == anchor)
    } else {
        others.last().and_then(|last| without.iter().position(|n| n == last)).map(|p| p + 1)
    };
    if let Some(to_index) = target {
        let current = plan.steps.iter().position(|x| x.n == mv.n).expect("exists");
        if current != to_index {
            ops.push(Op::Reorder { n: mv.n, to_index });
        }
    }
    Ok(ops)
}

// ---------------------------------------------------------------- mind map

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MindNode {
    /// `goal` or `s3`.
    pub id: String,
    pub title: String,
    pub who: Option<Owner>,
    pub state: Option<String>,
    /// Layout hint for first-level branches: alternate right/left.
    pub side: Option<Side>,
    pub depth: u32,
    /// Position among siblings.
    pub order: u32,
    /// Hint: every step in this branch is finished.
    pub collapsed: bool,
    pub children: Vec<MindNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub root: MindNode,
}

fn mind_children(plan: &Plan, parent: Option<u32>, depth: u32) -> Vec<MindNode> {
    plan.steps
        .iter()
        .filter(|s| s.parent == parent || (parent.is_none() && s.parent.is_some_and(|p| plan.step(p).is_none())))
        .enumerate()
        .map(|(i, s)| {
            let children = mind_children(plan, Some(s.n), depth + 1);
            let collapsed = s.state.is_finished() && children.iter().all(|c| c.collapsed);
            MindNode {
                id: NodeId::Step(s.n).to_string(),
                title: strip_chips(&s.title),
                who: Some(s.who),
                state: Some(s.state.name().into()),
                side: (depth == 1).then_some(if i % 2 == 0 { Side::Right } else { Side::Left }),
                depth,
                order: i as u32,
                collapsed,
                children,
            }
        })
        .collect()
}

/// The goal at the root, steps under it, sub-steps under their `@parent`.
pub fn mindmap(plan: &Plan) -> Tree {
    let children = mind_children(plan, None, 1);
    Tree { root: MindNode { id: "goal".into(), title: if plan.goal.is_empty() { plan.display_title().to_string() } else { plan.goal.clone() }, who: None, state: None, side: None, depth: 0, order: 0, collapsed: false, children } }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum MindEdit {
    AddChild { parent: String, title: String },
    Rename { id: String, title: String },
    /// Move under `parent` (`goal` for top level) at `index` among its children.
    Move { id: String, parent: String, index: usize },
    Remove { id: String },
}

fn node(id: &str) -> Result<NodeId> {
    NodeId::parse(id).ok_or_else(|| WorkflowError::Invalid(format!("`{id}` is not a node id")))
}

fn step_node(id: &str) -> Result<u32> {
    match node(id)? {
        NodeId::Step(n) => Ok(n),
        other => Err(WorkflowError::Invalid(format!("`{other}` is not a step"))),
    }
}

pub fn mindmap_ops(plan: &Plan, edit: &MindEdit) -> Result<Vec<Op>> {
    Ok(match edit {
        MindEdit::AddChild { parent, title } => {
            let parent = match node(parent)? {
                NodeId::Goal => None,
                NodeId::Step(n) => Some(plan.step(n).ok_or(WorkflowError::NoSuchStep(n))?.n),
                NodeId::Board(_) => return Err(WorkflowError::Invalid("board items have no children".into())),
            };
            let mut op = Op::add(title);
            if let Op::AddStep { parent: p, .. } = &mut op {
                *p = parent;
            }
            vec![op]
        }
        MindEdit::Rename { id, title } => match node(id)? {
            NodeId::Goal => vec![Op::SetPlan { title: None, goal: Some(title.clone()), status: None }],
            NodeId::Step(n) => vec![Op::EditStep { n, title: Some(title.clone()), after: None, tools: None, check: None, risk: None, done_when: None, needs: None, note: None }],
            NodeId::Board(_) => return Err(WorkflowError::Invalid("not a mind-map node".into())),
        },
        MindEdit::Move { id, parent, index } => {
            let n = step_node(id)?;
            let s = plan.step(n).ok_or(WorkflowError::NoSuchStep(n))?;
            let to = node(parent)?;
            let new_parent = match to {
                NodeId::Step(p) => Some(p),
                _ => None,
            };
            let mut ops = Vec::new();
            if s.parent != new_parent {
                ops.push(match new_parent {
                    Some(p) => Op::Link { from: NodeId::Step(n), to: NodeId::Step(p), kind: EdgeKind::Parent, label: String::new() },
                    None => Op::Unlink { from: NodeId::Step(n), to: NodeId::Goal, kind: EdgeKind::Parent },
                });
            }
            let siblings: Vec<u32> = plan.steps.iter().filter(|x| x.n != n && x.parent == new_parent).map(|x| x.n).collect();
            let without: Vec<u32> = plan.steps.iter().map(|x| x.n).filter(|x| *x != n).collect();
            let target = match siblings.get(*index) {
                Some(a) => without.iter().position(|x| x == a),
                None => siblings.last().and_then(|l| without.iter().position(|x| x == l)).map(|p| p + 1),
            };
            if let Some(t) = target {
                if plan.steps.iter().position(|x| x.n == n) != Some(t) {
                    ops.push(Op::Reorder { n, to_index: t });
                }
            }
            ops
        }
        MindEdit::Remove { id } => vec![Op::RemoveStep { n: step_node(id)? }],
    })
}

// ---------------------------------------------------------------- whiteboard

pub const STEP_W: f64 = 220.0;
pub const STEP_H: f64 = 90.0;
pub const GAP_X: f64 = 80.0;
pub const GAP_Y: f64 = 40.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasNode {
    pub id: NodeId,
    /// `step`, `sticky`, `text`, `stroke`, `image`, `link`, `frame`.
    pub kind: String,
    pub text: String,
    pub rect: Rect,
    pub z: i32,
    pub color: Option<String>,
    pub group: Option<NodeId>,
    /// Position came from auto-layout (not stored yet).
    pub auto: bool,
    pub who: Option<Owner>,
    pub state: Option<String>,
    pub data: serde_json::Value,
}

/// `depends_on`: `from` waits for `to` (draw the arrow from `to` to `from`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasEdge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub nodes: Vec<CanvasNode>,
    pub edges: Vec<CanvasEdge>,
}

/// Layered DAG layout for steps without a stored position: column = longest
/// chain of prerequisites, row = plan order within the column. Deterministic.
/// Placed below everything that already has a position.
pub fn auto_layout(plan: &Plan) -> BTreeMap<u32, Rect> {
    let mut layer: BTreeMap<u32, u32> = BTreeMap::new();
    let order = crate::rules::topo_order(plan).unwrap_or_else(|_| plan.steps.iter().map(|s| s.n).collect());
    for n in &order {
        let s = plan.step(*n).expect("exists");
        let l = s.after.iter().filter_map(|a| layer.get(a)).map(|l| l + 1).max().unwrap_or(0);
        layer.insert(*n, l);
    }
    let placed_bottom = plan.steps.iter().filter_map(|s| s.pos).chain(plan.board.iter().map(|b| b.rect)).map(|r| r.y + r.h).fold(None, |acc: Option<f64>, y| Some(acc.map_or(y, |a| a.max(y))));
    let y0 = placed_bottom.map_or(0.0, |b| b + GAP_Y * 2.0);
    let mut rows: BTreeMap<u32, u32> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in plan.steps.iter().filter(|s| s.pos.is_none()) {
        let l = layer.get(&s.n).copied().unwrap_or(0);
        let row = rows.entry(l).or_default();
        out.insert(s.n, Rect::new(l as f64 * (STEP_W + GAP_X), y0 + *row as f64 * (STEP_H + GAP_Y), STEP_W, STEP_H));
        *row += 1;
    }
    out
}

pub fn whiteboard(plan: &Plan) -> Canvas {
    let auto = auto_layout(plan);
    let mut nodes = Vec::new();
    for s in &plan.steps {
        let (rect, is_auto) = match s.pos {
            Some(r) => (r, false),
            None => (auto[&s.n], true),
        };
        nodes.push(CanvasNode { id: NodeId::Step(s.n), kind: "step".into(), text: strip_chips(&s.title), rect, z: 0, color: None, group: None, auto: is_auto, who: Some(s.who), state: Some(s.state.name().into()), data: serde_json::Value::Null });
    }
    for b in &plan.board {
        nodes.push(CanvasNode { id: NodeId::Board(b.id), kind: b.kind.as_str().into(), text: b.text.clone(), rect: b.rect, z: b.z, color: b.color.clone(), group: b.group.map(NodeId::Board), auto: false, who: None, state: None, data: b.data.clone() });
    }
    let mut edges = Vec::new();
    for s in &plan.steps {
        for a in &s.after {
            edges.push(CanvasEdge { from: NodeId::Step(s.n), to: NodeId::Step(*a), kind: EdgeKind::DependsOn, label: String::new() });
        }
        if let Some(p) = s.parent {
            edges.push(CanvasEdge { from: NodeId::Step(s.n), to: NodeId::Step(p), kind: EdgeKind::Parent, label: String::new() });
        }
    }
    for l in &plan.links {
        edges.push(CanvasEdge { from: l.from, to: l.to, kind: EdgeKind::Relates, label: l.label.clone() });
    }
    Canvas { nodes, edges }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum CanvasEdit {
    Move { id: NodeId, x: f64, y: f64 },
    Resize { id: NodeId, w: f64, h: f64 },
    /// Step → step defaults to `depends_on` (`from` waits for `to`); anything with a board item is `relates`.
    Connect {
        from: NodeId,
        to: NodeId,
        #[serde(default)]
        kind: Option<EdgeKind>,
        #[serde(default)]
        label: String,
    },
    Disconnect { from: NodeId, to: NodeId },
    AddSticky {
        x: f64,
        y: f64,
        text: String,
        #[serde(default)]
        color: Option<String>,
    },
    Draw {
        points: Vec<[f64; 2]>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        width: Option<f64>,
    },
    AddLink { x: f64, y: f64, url: String },
    AddImage { x: f64, y: f64, w: f64, h: f64, src: String },
    /// Put a frame around these nodes; board items join the frame.
    Group { ids: Vec<NodeId>, title: String },
    EditText { id: NodeId, text: String },
    Delete { id: NodeId },
}

fn rect_of(plan: &Plan, id: NodeId) -> Result<Rect> {
    match id {
        NodeId::Step(n) => {
            let s = plan.step(n).ok_or(WorkflowError::NoSuchStep(n))?;
            Ok(s.pos.unwrap_or_else(|| auto_layout(plan)[&n]))
        }
        NodeId::Board(b) => plan.board_item(b).map(|b| b.rect).ok_or_else(|| WorkflowError::NotFound(format!("board item b{b}"))),
        NodeId::Goal => Err(WorkflowError::Invalid("the goal is not on the whiteboard".into())),
    }
}

fn next_z(plan: &Plan) -> i32 {
    plan.board.iter().map(|b| b.z).max().unwrap_or(0) + 1
}

pub fn canvas_ops(plan: &Plan, edit: &CanvasEdit) -> Result<Vec<Op>> {
    let item = |kind: BoardKind, text: &str, data: serde_json::Value, rect: Rect, color: Option<String>| Op::AddBoardItem { item: BoardItem { id: 0, kind, text: text.to_string(), data, rect, z: next_z(plan), color, group: None } };
    Ok(match edit {
        CanvasEdit::Move { id, x, y } => {
            let r = rect_of(plan, *id)?;
            vec![Op::Place { node: *id, rect: Rect::new(*x, *y, r.w, r.h) }]
        }
        CanvasEdit::Resize { id, w, h } => {
            let r = rect_of(plan, *id)?;
            vec![Op::Place { node: *id, rect: Rect::new(r.x, r.y, w.max(10.0), h.max(10.0)) }]
        }
        CanvasEdit::Connect { from, to, kind, label } => {
            let both_steps = matches!((from, to), (NodeId::Step(_), NodeId::Step(_)));
            let kind = kind.unwrap_or(if both_steps { EdgeKind::DependsOn } else { EdgeKind::Relates });
            vec![Op::Link { from: *from, to: *to, kind, label: label.clone() }]
        }
        CanvasEdit::Disconnect { from, to } => {
            let dep = matches!((from, to), (NodeId::Step(a), NodeId::Step(b)) if plan.step(*a).is_some_and(|s| s.after.contains(b)));
            let par = matches!((from, to), (NodeId::Step(a), NodeId::Step(b)) if plan.step(*a).is_some_and(|s| s.parent == Some(*b)));
            let kind = if dep {
                EdgeKind::DependsOn
            } else if par {
                EdgeKind::Parent
            } else {
                EdgeKind::Relates
            };
            vec![Op::Unlink { from: *from, to: *to, kind }]
        }
        CanvasEdit::AddSticky { x, y, text, color } => vec![item(BoardKind::Sticky, text, serde_json::Value::Null, Rect::new(*x, *y, 160.0, 120.0), color.clone().or(Some("yellow".into())))],
        CanvasEdit::Draw { points, color, width } => {
            if points.len() < 2 {
                return Err(WorkflowError::Invalid("a stroke needs at least two points".into()));
            }
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for [x, y] in points {
                x0 = x0.min(*x);
                y0 = y0.min(*y);
                x1 = x1.max(*x);
                y1 = y1.max(*y);
            }
            let data = serde_json::json!({"points": points, "width": width.unwrap_or(2.0)});
            vec![item(BoardKind::Stroke, "", data, Rect::new(x0, y0, x1 - x0, y1 - y0), color.clone())]
        }
        CanvasEdit::AddLink { x, y, url } => vec![item(BoardKind::Link, url, serde_json::json!({"url": url}), Rect::new(*x, *y, 200.0, 48.0), None)],
        CanvasEdit::AddImage { x, y, w, h, src } => vec![item(BoardKind::Image, "", serde_json::json!({"src": src}), Rect::new(*x, *y, *w, *h), None)],
        CanvasEdit::Group { ids, title } => {
            if ids.is_empty() {
                return Err(WorkflowError::Invalid("nothing to group".into()));
            }
            let rects: Vec<Rect> = ids.iter().map(|i| rect_of(plan, *i)).collect::<Result<_>>()?;
            let pad = 24.0;
            let x0 = rects.iter().map(|r| r.x).fold(f64::MAX, f64::min) - pad;
            let y0 = rects.iter().map(|r| r.y).fold(f64::MAX, f64::min) - pad * 2.0;
            let x1 = rects.iter().map(|r| r.x + r.w).fold(f64::MIN, f64::max) + pad;
            let y1 = rects.iter().map(|r| r.y + r.h).fold(f64::MIN, f64::max) + pad;
            let frame_id = plan.board.iter().map(|b| b.id).max().unwrap_or(0) + 1;
            let mut frame = item(BoardKind::Frame, title, serde_json::Value::Null, Rect::new(x0, y0, x1 - x0, y1 - y0), None);
            if let Op::AddBoardItem { item } = &mut frame {
                item.z = plan.board.iter().map(|b| b.z).min().unwrap_or(0) - 1;
            }
            let mut ops = vec![frame];
            for id in ids {
                if let NodeId::Board(b) = id {
                    ops.push(Op::EditBoardItem { id: *b, text: None, color: None, data: None, z: None, group: Some(frame_id) });
                }
            }
            ops
        }
        CanvasEdit::EditText { id, text } => match id {
            NodeId::Step(n) => vec![Op::EditStep { n: *n, title: Some(text.clone()), after: None, tools: None, check: None, risk: None, done_when: None, needs: None, note: None }],
            NodeId::Board(b) => vec![Op::EditBoardItem { id: *b, text: Some(text.clone()), color: None, data: None, z: None, group: None }],
            NodeId::Goal => vec![Op::SetPlan { title: None, goal: Some(text.clone()), status: None }],
        },
        CanvasEdit::Delete { id } => match id {
            NodeId::Step(n) => vec![Op::RemoveStep { n: *n }],
            NodeId::Board(b) => vec![Op::RemoveBoardItem { id: *b }],
            NodeId::Goal => return Err(WorkflowError::Invalid("the goal cannot be deleted".into())),
        },
    })
}
