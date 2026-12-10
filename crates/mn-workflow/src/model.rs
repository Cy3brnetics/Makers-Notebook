//! The plan model. Everything here maps one-to-one onto the Markdown file
//! (see [`crate::format`]); the `src` fields carry the original text so an
//! untouched item is written back byte for byte.

use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Who performs an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Ai,
    Human,
}

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Actor::Ai => "ai",
            Actor::Human => "human",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ai" | "assistant" | "model" | "agent" => Some(Actor::Ai),
            "human" | "user" | "person" | "maker" => Some(Actor::Human),
            _ => None,
        }
    }
    pub fn other(self) -> Self {
        match self {
            Actor::Ai => Actor::Human,
            Actor::Human => Actor::Ai,
        }
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Who a step belongs to. `Both` means the AI may work on it but the human closes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    Ai,
    /// The default for a step without `@who(…)`: the AI cannot close what nobody gave it.
    #[default]
    Human,
    Both,
}

impl Owner {
    pub fn as_str(self) -> &'static str {
        match self {
            Owner::Ai => "ai",
            Owner::Human => "human",
            Owner::Both => "both",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "both" | "together" | "shared" | "pair" => Some(Owner::Both),
            other => Actor::parse(other).map(Owner::from),
        }
    }
    /// True when `actor` has work to do on a step with this owner.
    pub fn includes(self, actor: Actor) -> bool {
        self == Owner::Both || self == Owner::from(actor)
    }
    /// How much the human is involved: ai 0, both 1, human 2.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Owner::Ai => 0,
            Owner::Both => 1,
            Owner::Human => 2,
        }
    }
}

impl From<Actor> for Owner {
    fn from(a: Actor) -> Self {
        match a {
            Actor::Ai => Owner::Ai,
            Actor::Human => Owner::Human,
        }
    }
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Draft,
    #[default]
    Active,
    Paused,
    Done,
    Abandoned,
}

impl PlanStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanStatus::Draft => "draft",
            PlanStatus::Active => "active",
            PlanStatus::Paused => "paused",
            PlanStatus::Done => "done",
            PlanStatus::Abandoned => "abandoned",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "draft" | "proposed" => Some(PlanStatus::Draft),
            "active" | "wip" | "in-progress" | "in progress" | "open" => Some(PlanStatus::Active),
            "paused" | "on-hold" | "on hold" | "waiting" => Some(PlanStatus::Paused),
            "done" | "complete" | "completed" | "finished" | "closed" => Some(PlanStatus::Done),
            "abandoned" | "cancelled" | "canceled" | "dropped" => Some(PlanStatus::Abandoned),
            _ => None,
        }
    }
}

impl fmt::Display for PlanStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Todo,
    Doing,
    Blocked {
        reason: String,
    },
    Done,
    Skipped,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Todo => "todo",
            State::Doing => "doing",
            State::Blocked { .. } => "blocked",
            State::Done => "done",
            State::Skipped => "skipped",
        }
    }
    /// Done or skipped: dependants may start.
    pub fn is_finished(&self) -> bool {
        matches!(self, State::Done | State::Skipped)
    }
}

/// Why a step must not be closed by the AI on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Risk {
    Hardware,
    Money,
    Irreversible,
    Safety,
    /// Any other word a human wrote in `@risk(…)`; treated as a risk all the same.
    Other(String),
}

impl Risk {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "hardware" | "hw" => Risk::Hardware,
            "money" | "cost" | "purchase" => Risk::Money,
            "irreversible" | "destructive" | "permanent" => Risk::Irreversible,
            "safety" | "danger" | "mains" => Risk::Safety,
            other => Risk::Other(other.to_string()),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Risk::Hardware => "hardware",
            Risk::Money => "money",
            Risk::Irreversible => "irreversible",
            Risk::Safety => "safety",
            Risk::Other(s) => s,
        }
    }
}

impl From<String> for Risk {
    fn from(s: String) -> Self {
        Risk::parse(&s)
    }
}

impl From<Risk> for String {
    fn from(r: Risk) -> Self {
        r.as_str().to_string()
    }
}

/// A pointer to context a step needs. Written as one token in `@ctx(…)`:
/// `src/main.cpp#L10-60`, `note:servo` / `[[servo]]`, `inventory:SG90`,
/// `https://…`, `step:2` (the result of step 2), `stash:id`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum CtxRef {
    File { path: String, lines: Option<(u32, u32)> },
    Note(String),
    Inventory(String),
    Url(String),
    Step(u32),
    Stash(String),
}

fn line_range(frag: &str) -> Option<(u32, u32)> {
    let frag = frag.strip_prefix('L').or_else(|| frag.strip_prefix('l'))?;
    match frag.split_once('-') {
        Some((a, b)) => {
            let a = a.parse().ok()?;
            let b = b.trim_start_matches(['L', 'l']).parse().ok()?;
            (a <= b).then_some((a, b))
        }
        None => frag.parse().ok().map(|a| (a, a)),
    }
}

impl CtxRef {
    /// Never fails: anything unrecognised is a file path.
    pub fn parse(s: &str) -> Self {
        let s = s.trim();
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return CtxRef::Url(s.to_string());
        }
        if let Some(inner) = s.strip_prefix("[[").and_then(|r| r.strip_suffix("]]")) {
            return CtxRef::Note(inner.trim().to_string());
        }
        if let Some((k, v)) = s.split_once(':') {
            let v = v.trim();
            match k.trim().to_ascii_lowercase().as_str() {
                "inventory" | "inv" => return CtxRef::Inventory(v.to_string()),
                "stash" => return CtxRef::Stash(v.to_string()),
                "note" => return CtxRef::Note(v.to_string()),
                "step" => {
                    if let Ok(n) = v.trim_start_matches('#').parse() {
                        return CtxRef::Step(n);
                    }
                }
                _ => {}
            }
        }
        if let Some((path, frag)) = s.rsplit_once('#') {
            if let Some(lines) = line_range(frag) {
                return CtxRef::File { path: path.to_string(), lines: Some(lines) };
            }
        }
        CtxRef::File { path: s.to_string(), lines: None }
    }
}

impl fmt::Display for CtxRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CtxRef::File { path, lines: None } => f.write_str(path),
            CtxRef::File { path, lines: Some((a, b)) } if a == b => write!(f, "{path}#L{a}"),
            CtxRef::File { path, lines: Some((a, b)) } => write!(f, "{path}#L{a}-{b}"),
            CtxRef::Note(n) => write!(f, "note:{n}"),
            CtxRef::Inventory(i) => write!(f, "inventory:{i}"),
            CtxRef::Url(u) => f.write_str(u),
            CtxRef::Step(n) => write!(f, "step:{n}"),
            CtxRef::Stash(s) => write!(f, "stash:{s}"),
        }
    }
}

impl From<String> for CtxRef {
    fn from(s: String) -> Self {
        CtxRef::parse(&s)
    }
}

impl From<CtxRef> for String {
    fn from(c: CtxRef) -> Self {
        c.to_string()
    }
}

/// The original text of an item, kept so an unchanged item is written back
/// verbatim. Opaque, and always equal: two items compare by meaning only.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Src {
    /// The item's own lines as read.
    pub(crate) raw: Option<Vec<String>>,
    /// Indented lines inside the item that are not understood.
    pub(crate) other: Vec<String>,
    /// Unknown lines between this item and the next.
    pub(crate) trailing: Vec<String>,
}

impl PartialEq for Src {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    /// Stable number: never reused or renumbered, so "step 3" in the log stays true.
    pub n: u32,
    /// The title, including chips this crate does not own (`#tag`, `@2026-11-30`, `!high`, `@due(…)`).
    pub title: String,
    pub who: Owner,
    pub state: State,
    /// Steps that must be done or skipped first.
    pub after: Vec<u32>,
    /// Tools the AI may use for this step; empty = no restriction.
    pub tools: Vec<String>,
    pub ctx: Vec<CtxRef>,
    /// A check to run before the step counts as done (`build`, `test`, …).
    pub check: Option<String>,
    pub risk: Option<Risk>,
    /// Things or information that must be at hand (`datasheet`, `5V supply`).
    pub needs: Vec<String>,
    pub done_when: Option<String>,
    pub notes: Vec<String>,
    pub result: Option<String>,
    /// Mind-map parent (`@parent(n)`): this step is a sub-step of `n`.
    pub parent: Option<u32>,
    /// Whiteboard position; `None` = auto-layout. Not written to Markdown.
    pub pos: Option<Rect>,
    #[serde(skip)]
    pub src: Src,
}

impl Step {
    pub fn new(n: u32, title: impl Into<String>, who: Owner) -> Self {
        Step { n, title: title.into(), who, ..Default::default() }
    }

    fn words(&self) -> impl Iterator<Item = &str> {
        self.title.split_whitespace().map(|w| w.trim_end_matches([',', '.', ';']))
    }

    /// Due date in any form mn-markdown or mn-planner understands, or `@due(…)`.
    pub fn due(&self) -> Option<NaiveDate> {
        let mut words = self.words().peekable();
        while let Some(w) = words.next() {
            let cand = if w == "📅" {
                words.peek().copied()
            } else {
                w.strip_prefix("@due(").and_then(|r| r.strip_suffix(')')).or_else(|| w.strip_prefix("due:")).or_else(|| w.strip_prefix('@'))
            };
            if let Some(d) = cand.and_then(|c| NaiveDate::parse_from_str(c, "%Y-%m-%d").ok()) {
                return Some(d);
            }
        }
        None
    }

    /// 1 = high, 2 = medium, 3 = low (`!high`, `!!`, `@priority(low)`).
    pub fn priority(&self) -> Option<u8> {
        self.words().find_map(|w| match w.strip_prefix("@priority(").and_then(|r| r.strip_suffix(')')).unwrap_or(w) {
            "!high" | "!!!" | "!1" | "high" | "1" if w != "high" && w != "1" => Some(1),
            "!medium" | "!!" | "!2" | "medium" | "2" if w != "medium" && w != "2" => Some(2),
            "!low" | "!" | "!3" | "low" | "3" if w != "low" && w != "3" => Some(3),
            _ => None,
        })
    }

    pub fn tags(&self) -> Vec<String> {
        self.words().filter_map(|w| w.strip_prefix('#')).filter(|t| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || "-_/".contains(c))).map(str::to_string).collect()
    }

    /// The title without tags, dates and priority chips.
    pub fn plain_title(&self) -> String {
        crate::rules::strip_chips(&self.title)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Local time, minute precision.
    pub at: NaiveDateTime,
    pub actor: Actor,
    pub text: String,
    #[serde(skip)]
    pub src: Src,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: u32,
    pub from: Actor,
    pub to: Actor,
    pub step: Option<u32>,
    pub text: String,
    /// `Some` once answered (possibly empty when a human only ticked the box).
    pub answer: Option<String>,
    #[serde(skip)]
    pub src: Src,
}

impl Question {
    pub fn is_open(&self) -> bool {
        self.answer.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Seg {
    Raw(String),
    Front,
    Title,
    Steps,
    Log,
    Questions,
}

/// Layout of the file a plan was read from. Opaque and always equal, like [`Src`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanSrc {
    pub(crate) layout: Vec<Seg>,
    pub(crate) front: Vec<String>,
    pub(crate) title_raw: Option<String>,
    pub(crate) crlf: bool,
}

impl PartialEq for PlanSrc {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Slug; the file is `plans/<id>.md`.
    pub id: String,
    pub title: String,
    pub goal: String,
    pub status: PlanStatus,
    pub created: Option<NaiveDate>,
    /// In file order (which is display order, not necessarily dependency order).
    pub steps: Vec<Step>,
    pub log: Vec<LogEntry>,
    pub questions: Vec<Question>,
    /// Free edges drawn on the whiteboard (`relates`); dependencies and parents live on the steps.
    pub links: Vec<Link>,
    /// Whiteboard-only items: stickies, strokes, images, links, frames.
    pub board: Vec<BoardItem>,
    #[serde(skip)]
    pub src: PlanSrc,
}

/// A node on the whiteboard: `s3` is step 3, `b7` board item 7, `goal` the plan's goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum NodeId {
    Goal,
    Step(u32),
    Board(u32),
}

impl NodeId {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s == "goal" || s == "root" {
            return Some(NodeId::Goal);
        }
        if let Ok(n) = s.parse() {
            return Some(NodeId::Step(n));
        }
        let (k, n) = s.split_at(1.min(s.len()));
        let n = n.parse().ok()?;
        match k {
            "s" | "S" => Some(NodeId::Step(n)),
            "b" | "B" => Some(NodeId::Board(n)),
            _ => None,
        }
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeId::Goal => f.write_str("goal"),
            NodeId::Step(n) => write!(f, "s{n}"),
            NodeId::Board(n) => write!(f, "b{n}"),
        }
    }
}

impl TryFrom<String> for NodeId {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        NodeId::parse(&s).ok_or_else(|| format!("`{s}` is not a node id (use s3 for step 3, b7 for board item 7, or goal)"))
    }
}

impl From<NodeId> for String {
    fn from(n: NodeId) -> Self {
        n.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }
}

/// Typed edges. `depends_on` and `parent` are stored on [`Step`]; `blocks` is
/// accepted as input and normalised to the reverse `depends_on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    DependsOn,
    Blocks,
    Relates,
    Parent,
}

impl EdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::DependsOn => "depends_on",
            EdgeKind::Blocks => "blocks",
            EdgeKind::Relates => "relates",
            EdgeKind::Parent => "parent",
        }
    }
}

/// A free `relates` edge between any two nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub from: NodeId,
    pub to: NodeId,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardKind {
    #[default]
    Sticky,
    Text,
    /// Freehand stroke; `data` holds `{"points": [[x, y], …], "width": 2}`.
    Stroke,
    /// `data` holds `{"src": "…"}`.
    Image,
    /// `data` holds `{"url": "…"}`.
    Link,
    /// A frame/group; members point at it with `group`.
    Frame,
}

impl BoardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BoardKind::Sticky => "sticky",
            BoardKind::Text => "text",
            BoardKind::Stroke => "stroke",
            BoardKind::Image => "image",
            BoardKind::Link => "link",
            BoardKind::Frame => "frame",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardItem {
    pub id: u32,
    pub kind: BoardKind,
    pub text: String,
    pub data: serde_json::Value,
    pub rect: Rect,
    pub z: i32,
    pub color: Option<String>,
    /// The frame this item belongs to.
    pub group: Option<u32>,
}

impl Plan {
    /// An empty active plan; the id is the slug of the goal.
    pub fn new(goal: &str, created: NaiveDate) -> Self {
        Plan { id: crate::store::slugify(goal), title: goal.trim().to_string(), goal: goal.trim().to_string(), created: Some(created), ..Default::default() }
    }

    pub fn step(&self, n: u32) -> Option<&Step> {
        self.steps.iter().find(|s| s.n == n)
    }

    pub fn step_mut(&mut self, n: u32) -> Option<&mut Step> {
        self.steps.iter_mut().find(|s| s.n == n)
    }

    pub fn board_item(&self, id: u32) -> Option<&BoardItem> {
        self.board.iter().find(|b| b.id == id)
    }

    pub fn question(&self, id: u32) -> Option<&Question> {
        self.questions.iter().find(|q| q.id == id)
    }

    /// The next free step number.
    pub fn next_n(&self) -> u32 {
        self.steps.iter().map(|s| s.n).max().unwrap_or(0) + 1
    }

    /// Title, or goal, or id: whatever there is to show.
    pub fn display_title(&self) -> &str {
        [&self.title, &self.goal, &self.id].into_iter().find(|s| !s.trim().is_empty()).map(|s| s.as_str()).unwrap_or("plan")
    }

    /// Unanswered questions addressed to `to`.
    pub fn open_questions(&self, to: Actor) -> Vec<&Question> {
        self.questions.iter().filter(|q| q.is_open() && q.to == to).collect()
    }
}
