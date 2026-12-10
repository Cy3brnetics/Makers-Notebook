//! SQLite storage at `<project>/.maker/plans.db`: the single source of truth.
//!
//! Every write goes through [`Plan::apply`] inside one transaction and leaves a
//! row in `changes` (actor, time, op JSON, snapshot before) so history, undo and
//! later sync are possible. Markdown is import/export; an optional mirror keeps
//! `plans/<id>.md` up to date and never overwrites a file someone edited.

use crate::model::*;
use crate::ops::{Event, Op};
use crate::WorkflowError;
use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, WorkflowError>;

const TS: &str = "%Y-%m-%d %H:%M:%S";

/// Migrations in order; `schema_version` holds how many have run.
const MIGRATIONS: &[&str] = &[
    // 1: plans, steps, edges, log, questions, ctx refs, change log.
    "CREATE TABLE plans(
        id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', goal TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'active', created TEXT, src TEXT NOT NULL DEFAULT '{}',
        updated_at TEXT);
    CREATE TABLE steps(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, n INTEGER NOT NULL, ord INTEGER NOT NULL,
        title TEXT NOT NULL, owner TEXT NOT NULL, state TEXT NOT NULL, blocked_reason TEXT,
        check_cmd TEXT, risk TEXT, done_when TEXT, result TEXT,
        tools TEXT NOT NULL DEFAULT '[]', needs TEXT NOT NULL DEFAULT '[]', notes TEXT NOT NULL DEFAULT '[]',
        src TEXT NOT NULL DEFAULT '{}', PRIMARY KEY(plan_id, n));
    CREATE TABLE edges(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, ord INTEGER NOT NULL,
        from_node TEXT NOT NULL, to_node TEXT NOT NULL, kind TEXT NOT NULL, label TEXT NOT NULL DEFAULT '');
    CREATE INDEX edges_plan ON edges(plan_id);
    CREATE TABLE log(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, seq INTEGER NOT NULL,
        at TEXT NOT NULL, actor TEXT NOT NULL, text TEXT NOT NULL, src TEXT NOT NULL DEFAULT '{}',
        PRIMARY KEY(plan_id, seq));
    CREATE TABLE questions(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, id INTEGER NOT NULL, ord INTEGER NOT NULL,
        from_actor TEXT NOT NULL, to_actor TEXT NOT NULL, step INTEGER, text TEXT NOT NULL, answer TEXT,
        src TEXT NOT NULL DEFAULT '{}', PRIMARY KEY(plan_id, id));
    CREATE TABLE ctx_refs(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, n INTEGER NOT NULL, ord INTEGER NOT NULL,
        kind TEXT NOT NULL, ref TEXT NOT NULL);
    CREATE INDEX ctx_plan ON ctx_refs(plan_id);
    CREATE TABLE changes(
        seq INTEGER PRIMARY KEY AUTOINCREMENT, plan_id TEXT NOT NULL, at TEXT NOT NULL, actor TEXT NOT NULL,
        op TEXT NOT NULL, before TEXT, undone INTEGER NOT NULL DEFAULT 0);
    CREATE INDEX changes_plan ON changes(plan_id, seq);",
    // 2: whiteboard positions and items, settings.
    "ALTER TABLE steps ADD COLUMN x REAL;
    ALTER TABLE steps ADD COLUMN y REAL;
    ALTER TABLE steps ADD COLUMN w REAL;
    ALTER TABLE steps ADD COLUMN h REAL;
    CREATE TABLE board_items(
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE, id INTEGER NOT NULL,
        kind TEXT NOT NULL, text TEXT NOT NULL DEFAULT '', data TEXT NOT NULL DEFAULT 'null',
        x REAL NOT NULL DEFAULT 0, y REAL NOT NULL DEFAULT 0, w REAL NOT NULL DEFAULT 0, h REAL NOT NULL DEFAULT 0,
        z INTEGER NOT NULL DEFAULT 0, color TEXT, grp INTEGER, PRIMARY KEY(plan_id, id));
    CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);",
];

/// The schema version this build writes.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

pub(crate) fn schema_version(conn: &Connection) -> Result<u32> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version(version INTEGER NOT NULL)")?;
    let v: Option<u32> = conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0)).optional()?;
    Ok(v.unwrap_or(0))
}

/// Run migrations up to `target`, each in its own transaction.
pub(crate) fn migrate_to(conn: &mut Connection, target: u32) -> Result<()> {
    let mut v = schema_version(conn)?;
    if v > SCHEMA_VERSION {
        return Err(WorkflowError::Db(format!("plans.db is schema {v}, newer than this app ({SCHEMA_VERSION}); update the app")));
    }
    while v < target.min(SCHEMA_VERSION) {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATIONS[v as usize])?;
        tx.execute("DELETE FROM schema_version", [])?;
        tx.execute("INSERT INTO schema_version(version) VALUES (?1)", [v + 1])?;
        tx.commit()?;
        v += 1;
    }
    Ok(())
}

/// A lower-case slug for ids and file names: `Servo gripper v2!` → `servo-gripper-v2`.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "plan".into()
    } else {
        out
    }
}

/// FNV-1a, stable across Rust versions (unlike `DefaultHasher`).
pub(crate) fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanSummary {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub status: PlanStatus,
    pub steps: u32,
    pub finished: u32,
    pub updated_at: Option<String>,
}

/// One row of the change log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub seq: i64,
    pub plan: String,
    pub at: NaiveDateTime,
    pub actor: Actor,
    /// The op as JSON; also `{"op":"create"}`, `{"op":"undo","of":seq}`.
    pub op: serde_json::Value,
    pub undone: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MirrorStatus {
    Off,
    Written { path: String },
    Unchanged,
    /// The file was edited outside the app since the last export; it was left alone.
    /// Call [`Store::import_mirror`] to take the edits in.
    Conflict { path: String },
    /// The mirror is on but the file is gone; the next change writes it again.
    Missing { path: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub events: Vec<Event>,
    /// `changes.seq` of this write.
    pub change: i64,
    pub mirror: MirrorStatus,
}

/// Plan plus the Markdown source info `serde` skips; used for undo snapshots.
#[derive(Serialize, Deserialize)]
struct Snapshot {
    plan: Plan,
    src: PlanSrc,
    steps: Vec<Src>,
    log: Vec<Src>,
    questions: Vec<Src>,
}

fn snapshot(p: &Plan) -> String {
    let s = Snapshot { plan: p.clone(), src: p.src.clone(), steps: p.steps.iter().map(|s| s.src.clone()).collect(), log: p.log.iter().map(|s| s.src.clone()).collect(), questions: p.questions.iter().map(|s| s.src.clone()).collect() };
    serde_json::to_string(&s).expect("plan serializes")
}

fn restore(text: &str) -> Result<Plan> {
    let s: Snapshot = serde_json::from_str(text).map_err(|e| WorkflowError::Db(format!("bad snapshot: {e}")))?;
    let mut p = s.plan;
    p.src = s.src;
    for (st, src) in p.steps.iter_mut().zip(s.steps) {
        st.src = src;
    }
    for (e, src) in p.log.iter_mut().zip(s.log) {
        e.src = src;
    }
    for (q, src) in p.questions.iter_mut().zip(s.questions) {
        q.src = src;
    }
    Ok(p)
}

fn js<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("serializable")
}

fn unjs<T: for<'de> Deserialize<'de> + Default>(s: &str) -> T {
    serde_json::from_str(s).unwrap_or_default()
}

fn ctx_kind(c: &CtxRef) -> &'static str {
    match c {
        CtxRef::File { .. } => "file",
        CtxRef::Note(_) => "note",
        CtxRef::Inventory(_) => "inventory",
        CtxRef::Url(_) => "url",
        CtxRef::Step(_) => "step",
        CtxRef::Stash(_) => "stash",
    }
}

fn write_plan(tx: &Transaction, p: &Plan, now: NaiveDateTime) -> Result<()> {
    let id = &p.id;
    tx.execute(
        "INSERT INTO plans(id, title, goal, status, created, src, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET title=excluded.title, goal=excluded.goal, status=excluded.status, created=excluded.created, src=excluded.src, updated_at=excluded.updated_at",
        params![id, p.title, p.goal, p.status.as_str(), p.created.map(|d| d.to_string()), js(&p.src), now.format(TS).to_string()],
    )?;
    for t in ["steps", "edges", "log", "questions", "ctx_refs", "board_items"] {
        tx.execute(&format!("DELETE FROM {t} WHERE plan_id = ?1"), [id])?;
    }
    let mut edge_ord = 0;
    for (ord, s) in p.steps.iter().enumerate() {
        let reason = if let State::Blocked { reason } = &s.state { Some(reason.clone()) } else { None };
        let (x, y, w, h) = s.pos.map(|r| (Some(r.x), Some(r.y), Some(r.w), Some(r.h))).unwrap_or_default();
        tx.execute(
            "INSERT INTO steps(plan_id, n, ord, title, owner, state, blocked_reason, check_cmd, risk, done_when, result, tools, needs, notes, src, x, y, w, h)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![id, s.n, ord as i64, s.title, s.who.as_str(), s.state.name(), reason, s.check, s.risk.as_ref().map(Risk::as_str), s.done_when, s.result, js(&s.tools), js(&s.needs), js(&s.notes), js(&s.src), x, y, w, h],
        )?;
        for a in &s.after {
            tx.execute("INSERT INTO edges(plan_id, ord, from_node, to_node, kind) VALUES (?1, ?2, ?3, ?4, 'depends_on')", params![id, edge_ord, NodeId::Step(s.n).to_string(), NodeId::Step(*a).to_string()])?;
            edge_ord += 1;
        }
        if let Some(par) = s.parent {
            tx.execute("INSERT INTO edges(plan_id, ord, from_node, to_node, kind) VALUES (?1, ?2, ?3, ?4, 'parent')", params![id, edge_ord, NodeId::Step(s.n).to_string(), NodeId::Step(par).to_string()])?;
            edge_ord += 1;
        }
        for (i, c) in s.ctx.iter().enumerate() {
            tx.execute("INSERT INTO ctx_refs(plan_id, n, ord, kind, ref) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, s.n, i as i64, ctx_kind(c), c.to_string()])?;
        }
    }
    for l in &p.links {
        tx.execute("INSERT INTO edges(plan_id, ord, from_node, to_node, kind, label) VALUES (?1, ?2, ?3, ?4, 'relates', ?5)", params![id, edge_ord, l.from.to_string(), l.to.to_string(), l.label])?;
        edge_ord += 1;
    }
    for (seq, e) in p.log.iter().enumerate() {
        tx.execute("INSERT INTO log(plan_id, seq, at, actor, text, src) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![id, seq as i64, e.at.format(TS).to_string(), e.actor.as_str(), e.text, js(&e.src)])?;
    }
    for (ord, q) in p.questions.iter().enumerate() {
        tx.execute(
            "INSERT INTO questions(plan_id, id, ord, from_actor, to_actor, step, text, answer, src) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, q.id, ord as i64, q.from.as_str(), q.to.as_str(), q.step, q.text, q.answer, js(&q.src)],
        )?;
    }
    for b in &p.board {
        tx.execute(
            "INSERT INTO board_items(plan_id, id, kind, text, data, x, y, w, h, z, color, grp) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![id, b.id, b.kind.as_str(), b.text, js(&b.data), b.rect.x, b.rect.y, b.rect.w, b.rect.h, b.z, b.color, b.group],
        )?;
    }
    Ok(())
}

fn ts(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, TS).or_else(|_| NaiveDateTime::parse_from_str(s, crate::format::TIME)).unwrap_or_default()
}

fn read_plan(conn: &Connection, id: &str) -> Result<Plan> {
    let row = conn
        .query_row("SELECT title, goal, status, created, src FROM plans WHERE id = ?1", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?))
        })
        .optional()?
        .ok_or_else(|| WorkflowError::NotFound(format!("plan `{id}`")))?;
    let mut p = Plan {
        id: id.to_string(),
        title: row.0,
        goal: row.1,
        status: PlanStatus::parse(&row.2).unwrap_or_default(),
        created: row.3.and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()),
        src: unjs(&row.4),
        ..Default::default()
    };
    let mut st = conn.prepare("SELECT n, title, owner, state, blocked_reason, check_cmd, risk, done_when, result, tools, needs, notes, src, x, y, w, h FROM steps WHERE plan_id = ?1 ORDER BY ord")?;
    let steps = st.query_map([id], |r| {
        let state = match r.get::<_, String>(3)?.as_str() {
            "doing" => State::Doing,
            "blocked" => State::Blocked { reason: r.get::<_, Option<String>>(4)?.unwrap_or_default() },
            "done" => State::Done,
            "skipped" => State::Skipped,
            _ => State::Todo,
        };
        let pos = match (r.get::<_, Option<f64>>(13)?, r.get::<_, Option<f64>>(14)?, r.get::<_, Option<f64>>(15)?, r.get::<_, Option<f64>>(16)?) {
            (Some(x), Some(y), Some(w), Some(h)) => Some(Rect { x, y, w, h }),
            _ => None,
        };
        Ok(Step {
            n: r.get(0)?,
            title: r.get(1)?,
            who: Owner::parse(&r.get::<_, String>(2)?).unwrap_or_default(),
            state,
            check: r.get(5)?,
            risk: r.get::<_, Option<String>>(6)?.map(|s| Risk::parse(&s)),
            done_when: r.get(7)?,
            result: r.get(8)?,
            tools: unjs(&r.get::<_, String>(9)?),
            needs: unjs(&r.get::<_, String>(10)?),
            notes: unjs(&r.get::<_, String>(11)?),
            src: unjs(&r.get::<_, String>(12)?),
            pos,
            ..Default::default()
        })
    })?;
    for s in steps {
        p.steps.push(s?);
    }
    let mut st = conn.prepare("SELECT from_node, to_node, kind, label FROM edges WHERE plan_id = ?1 ORDER BY ord")?;
    let edges: Vec<(String, String, String, String)> = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<std::result::Result<_, _>>()?;
    for (from, to, kind, label) in edges {
        let (Some(f), Some(t)) = (NodeId::parse(&from), NodeId::parse(&to)) else { continue };
        match (kind.as_str(), f, t) {
            ("depends_on", NodeId::Step(a), NodeId::Step(b)) => {
                if let Some(s) = p.step_mut(a) {
                    s.after.push(b);
                }
            }
            ("blocks", NodeId::Step(a), NodeId::Step(b)) => {
                if let Some(s) = p.step_mut(b) {
                    s.after.push(a);
                }
            }
            ("parent", NodeId::Step(a), NodeId::Step(b)) => {
                if let Some(s) = p.step_mut(a) {
                    s.parent = Some(b);
                }
            }
            _ => p.links.push(Link { from: f, to: t, label }),
        }
    }
    let mut st = conn.prepare("SELECT n, ref FROM ctx_refs WHERE plan_id = ?1 ORDER BY n, ord")?;
    let refs: Vec<(u32, String)> = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
    for (n, r) in refs {
        if let Some(s) = p.step_mut(n) {
            s.ctx.push(CtxRef::parse(&r));
        }
    }
    let mut st = conn.prepare("SELECT at, actor, text, src FROM log WHERE plan_id = ?1 ORDER BY seq")?;
    let log = st.query_map([id], |r| Ok(LogEntry { at: ts(&r.get::<_, String>(0)?), actor: Actor::parse(&r.get::<_, String>(1)?).unwrap_or(Actor::Human), text: r.get(2)?, src: unjs(&r.get::<_, String>(3)?) }))?;
    for e in log {
        p.log.push(e?);
    }
    let mut st = conn.prepare("SELECT id, from_actor, to_actor, step, text, answer, src FROM questions WHERE plan_id = ?1 ORDER BY ord")?;
    let qs = st.query_map([id], |r| {
        Ok(Question {
            id: r.get(0)?,
            from: Actor::parse(&r.get::<_, String>(1)?).unwrap_or(Actor::Human),
            to: Actor::parse(&r.get::<_, String>(2)?).unwrap_or(Actor::Human),
            step: r.get(3)?,
            text: r.get(4)?,
            answer: r.get(5)?,
            src: unjs(&r.get::<_, String>(6)?),
        })
    })?;
    for q in qs {
        p.questions.push(q?);
    }
    let mut st = conn.prepare("SELECT id, kind, text, data, x, y, w, h, z, color, grp FROM board_items WHERE plan_id = ?1 ORDER BY z, id")?;
    let items = st.query_map([id], |r| {
        Ok(BoardItem {
            id: r.get(0)?,
            kind: BoardKind::parse(&r.get::<_, String>(1)?).unwrap_or_default(),
            text: r.get(2)?,
            data: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
            rect: Rect { x: r.get(4)?, y: r.get(5)?, w: r.get(6)?, h: r.get(7)? },
            z: r.get(8)?,
            color: r.get(9)?,
            group: r.get(10)?,
        })
    })?;
    for b in items {
        p.board.push(b?);
    }
    p.board.sort_by_key(|b| b.id);
    Ok(p)
}

fn record_change(tx: &Transaction, plan: &str, now: NaiveDateTime, actor: Actor, op: &serde_json::Value, before: Option<&str>) -> Result<i64> {
    tx.execute("INSERT INTO changes(plan_id, at, actor, op, before) VALUES (?1, ?2, ?3, ?4, ?5)", params![plan, now.format(TS).to_string(), actor.as_str(), op.to_string(), before])?;
    Ok(tx.last_insert_rowid())
}

pub struct Store {
    conn: Connection,
    root: Option<PathBuf>,
}

impl Store {
    /// Open (or create) `<project>/.maker/plans.db`, in WAL mode, migrated to the latest schema.
    pub fn open(project_root: &Path) -> Result<Self> {
        let dir = project_root.join(".maker");
        std::fs::create_dir_all(&dir)?;
        let mut conn = Connection::open(dir.join("plans.db"))?;
        mn_sqlite::tune(&conn)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate_to(&mut conn, SCHEMA_VERSION)?;
        Ok(Store { conn, root: Some(project_root.to_path_buf()) })
    }

    /// A throwaway database (tests, previews). The Markdown mirror is unavailable.
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate_to(&mut conn, SCHEMA_VERSION)?;
        Ok(Store { conn, root: None })
    }

    pub fn schema_version(&self) -> Result<u32> {
        schema_version(&self.conn)
    }

    pub fn list(&self) -> Result<Vec<PlanSummary>> {
        let mut st = self.conn.prepare(
            "SELECT p.id, p.title, p.goal, p.status, p.updated_at,
                    (SELECT COUNT(*) FROM steps s WHERE s.plan_id = p.id),
                    (SELECT COUNT(*) FROM steps s WHERE s.plan_id = p.id AND s.state IN ('done', 'skipped'))
             FROM plans p ORDER BY p.updated_at DESC, p.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(PlanSummary { id: r.get(0)?, title: r.get(1)?, goal: r.get(2)?, status: PlanStatus::parse(&r.get::<_, String>(3)?).unwrap_or_default(), updated_at: r.get(4)?, steps: r.get(5)?, finished: r.get(6)? })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn load(&self, id: &str) -> Result<Plan> {
        read_plan(&self.conn, id)
    }

    /// Store a new plan. The id is its slug (from the goal when empty), made unique with `-2`, `-3`…
    /// Returns the id used.
    pub fn create(&mut self, plan: &Plan, actor: Actor, now: NaiveDateTime) -> Result<String> {
        let mut p = plan.clone();
        let base = slugify(if p.id.is_empty() { p.display_title() } else { &p.id });
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut id = base.clone();
        let mut k = 2;
        while tx.query_row("SELECT 1 FROM plans WHERE id = ?1", [&id], |_| Ok(())).optional()?.is_some() {
            id = format!("{base}-{k}");
            k += 1;
        }
        p.id = id.clone();
        write_plan(&tx, &p, now)?;
        record_change(&tx, &id, now, actor, &serde_json::json!({"op": "create"}), None)?;
        tx.commit()?;
        self.write_mirror(&p)?;
        Ok(id)
    }

    /// Import a Markdown plan as a new plan.
    pub fn import(&mut self, markdown: &str, actor: Actor, now: NaiveDateTime) -> Result<String> {
        let p = crate::format::import_markdown(markdown)?;
        self.create(&p, actor, now)
    }

    pub fn export(&self, id: &str) -> Result<String> {
        Ok(crate::format::export_markdown(&self.load(id)?))
    }

    /// Apply one op in one transaction, record it, and refresh the mirror.
    pub fn apply(&mut self, id: &str, op: Op, actor: Actor, now: NaiveDateTime) -> Result<Applied> {
        self.apply_all(id, vec![op], actor, now)
    }

    /// Apply ops all-or-nothing as one change.
    pub fn apply_all(&mut self, id: &str, ops: Vec<Op>, actor: Actor, now: NaiveDateTime) -> Result<Applied> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut plan = read_plan(&tx, id)?;
        let before = snapshot(&plan);
        let op_json = if ops.len() == 1 { serde_json::to_value(&ops[0]) } else { serde_json::to_value(serde_json::json!({"op": "batch", "ops": ops})) }.expect("ops serialize");
        let events = plan.apply_all(ops, actor, now)?;
        write_plan(&tx, &plan, now)?;
        let change = record_change(&tx, id, now, actor, &op_json, Some(&before))?;
        tx.commit()?;
        let mirror = self.write_mirror(&plan)?;
        Ok(Applied { events, change, mirror })
    }

    /// Changes to a plan with `seq > since`, oldest first.
    pub fn history(&self, id: &str, since: i64) -> Result<Vec<Change>> {
        let mut st = self.conn.prepare("SELECT seq, at, actor, op, undone FROM changes WHERE plan_id = ?1 AND seq > ?2 ORDER BY seq")?;
        let rows = st.query_map(params![id, since], |r| {
            Ok(Change { seq: r.get(0)?, plan: id.to_string(), at: ts(&r.get::<_, String>(1)?), actor: Actor::parse(&r.get::<_, String>(2)?).unwrap_or(Actor::Human), op: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(), undone: r.get::<_, i64>(4)? != 0 })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Undo `actor`'s latest change to the plan by restoring the snapshot taken before it.
    /// Refused when the latest live change is someone else's: an actor only undoes its
    /// own work, so the AI can never undo the human, and nobody's later work is lost.
    pub fn undo_last(&mut self, id: &str, actor: Actor, now: NaiveDateTime) -> Result<Change> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let last: Option<(i64, String, String, Option<String>)> = tx
            .query_row(
                "SELECT seq, actor, op, before FROM changes WHERE plan_id = ?1 AND undone = 0 AND json_extract(op, '$.op') NOT IN ('undo') ORDER BY seq DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((seq, who, op, before)) = last else {
            return Err(WorkflowError::NotFound(format!("nothing to undo in `{id}`")));
        };
        let who = Actor::parse(&who).unwrap_or(Actor::Human);
        if who != actor {
            return Err(WorkflowError::Permission(format!("the last change to `{id}` was made by the {who}; the {actor} can only undo its own changes")));
        }
        match before {
            None => {
                // Undoing the creation: remove the plan.
                tx.execute("DELETE FROM plans WHERE id = ?1", [id])?;
            }
            Some(snap) => {
                let p = restore(&snap)?;
                write_plan(&tx, &p, now)?;
            }
        }
        tx.execute("UPDATE changes SET undone = 1 WHERE seq = ?1", [seq])?;
        record_change(&tx, id, now, actor, &serde_json::json!({"op": "undo", "of": seq}), None)?;
        tx.commit()?;
        if let Ok(p) = self.load(id) {
            self.write_mirror(&p)?;
        }
        Ok(Change { seq, plan: id.to_string(), at: now, actor: who, op: serde_json::from_str(&op).unwrap_or_default(), undone: true })
    }

    /// Delete a plan (human only). History rows stay.
    pub fn delete(&mut self, id: &str, actor: Actor, now: NaiveDateTime) -> Result<()> {
        if actor == Actor::Ai {
            return Err(WorkflowError::Permission("only the human can delete a plan".into()));
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = snapshot(&read_plan(&tx, id)?);
        tx.execute("DELETE FROM plans WHERE id = ?1", [id])?;
        record_change(&tx, id, now, actor, &serde_json::json!({"op": "delete"}), Some(&before))?;
        tx.commit()?;
        Ok(())
    }

    fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }

    /// Turn the `plans/<id>.md` mirror on or off (off by default).
    pub fn set_mirror(&mut self, on: bool) -> Result<()> {
        self.set_setting("mirror_markdown", if on { "1" } else { "0" })
    }

    /// Switch the mirror on (writing every plan's file now) or off (files stay).
    /// Returns what happened to each plan's file.
    pub fn enable_mirror(&mut self, on: bool) -> Result<Vec<(String, MirrorStatus)>> {
        if on && self.root.is_none() {
            return Err(WorkflowError::Invalid("this store has no project folder to mirror into".into()));
        }
        self.set_mirror(on)?;
        if !on {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for p in self.list()? {
            let plan = self.load(&p.id)?;
            out.push((p.id, self.write_mirror(&plan)?));
        }
        Ok(out)
    }

    /// The mirror file's state for one plan, without writing anything.
    pub fn mirror_status(&self, id: &str) -> Result<MirrorStatus> {
        if !self.mirror_enabled()? {
            return Ok(MirrorStatus::Off);
        }
        let path = self.mirror_path(id).expect("mirror needs a root");
        let shown = path.display().to_string();
        let Ok(disk) = std::fs::read_to_string(&path) else { return Ok(MirrorStatus::Missing { path: shown }) };
        if self.setting(&format!("mirror_hash:{id}"))?.as_deref() == Some(hash(&disk).as_str()) || disk == crate::format::export_markdown(&self.load(id)?) {
            Ok(MirrorStatus::Unchanged)
        } else {
            Ok(MirrorStatus::Conflict { path: shown })
        }
    }

    pub fn mirror_enabled(&self) -> Result<bool> {
        Ok(self.root.is_some() && self.setting("mirror_markdown")?.as_deref() == Some("1"))
    }

    pub fn mirror_path(&self, id: &str) -> Option<PathBuf> {
        self.root.as_ref().map(|r| r.join("plans").join(format!("{}.md", slugify(id))))
    }

    /// Write the mirror file atomically, unless it was edited since the last export.
    pub fn write_mirror(&self, plan: &Plan) -> Result<MirrorStatus> {
        if !self.mirror_enabled()? {
            return Ok(MirrorStatus::Off);
        }
        let path = self.mirror_path(&plan.id).expect("mirror needs a root");
        let shown = path.display().to_string();
        let text = crate::format::export_markdown(plan);
        let key = format!("mirror_hash:{}", plan.id);
        let last = self.setting(&key)?;
        if let Ok(disk) = std::fs::read_to_string(&path) {
            if disk == text {
                self.set_setting(&key, &hash(&text))?;
                return Ok(MirrorStatus::Unchanged);
            }
            if last.as_deref() != Some(hash(&disk).as_str()) {
                return Ok(MirrorStatus::Conflict { path: shown });
            }
        }
        std::fs::create_dir_all(path.parent().expect("has parent"))?;
        let tmp = path.with_extension(format!("md.tmp-{}", std::process::id()));
        std::fs::write(&tmp, &text)?;
        std::fs::rename(&tmp, &path)?;
        self.set_setting(&key, &hash(&text))?;
        Ok(MirrorStatus::Written { path: shown })
    }

    /// Take in hand edits to the mirror file, as a human change. `Ok(None)` if the
    /// file is unchanged since the last export. A file that does not parse is
    /// reported and left untouched; the database is not changed.
    pub fn import_mirror(&mut self, id: &str, now: NaiveDateTime) -> Result<Option<Applied>> {
        let Some(path) = self.mirror_path(id) else { return Ok(None) };
        let Ok(disk) = std::fs::read_to_string(&path) else { return Ok(None) };
        if self.setting(&format!("mirror_hash:{id}"))?.as_deref() == Some(hash(&disk).as_str()) {
            return Ok(None);
        }
        let disk_hash = hash(&disk);
        let mut applied = self.apply(id, Op::ImportMarkdown { markdown: disk }, Actor::Human, now)?;
        // Accepted: the file is now the base, so the rewrite (with the log line just added) is not a conflict.
        self.set_setting(&format!("mirror_hash:{id}"), &disk_hash)?;
        applied.mirror = self.write_mirror(&self.load(id)?)?;
        Ok(Some(applied))
    }
}
