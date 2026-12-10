//! Long-term memory with consent.
//!
//! * Things the user says to remember are stored at once.
//! * Things the assistant infers are stored as **pending** until the user
//!   confirms them (asked at once, or in a batch at the end of the day).
//!   Pending items are never used in prompts.
//! * Every item can be listed, edited, pinned, exported and deleted;
//!   "forget everything about X" and "forget this session" are one call.
//! * Text is checked for secrets ([`SecretCheck`]) on every write and edit and
//!   refused if one is found. Inferred memories about other people, or that
//!   contain other people's contact details, are refused.
//!
//! Storage: SQLite at a caller-given path, schema version in `PRAGMA user_version`.

use crate::constitution::{self, Context, Proposal, Verdict};
use crate::{clip, estimate_tokens, Now};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

pub const SCHEMA_VERSION: i32 = 1;
pub const MAX_MEMORY_CHARS: usize = 500;
/// Pending (unconfirmed) inferred memories are dropped after this long.
pub const PENDING_TTL_SECS: u64 = 7 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Preference,
    Fact,
    Project,
    /// Someone the user mentioned, kept only as context and only when the
    /// user explicitly asked.
    Person,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    /// The user said "remember …".
    User,
    /// The assistant inferred it; needs confirmation.
    Inferred,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "scope", content = "project", rename_all = "snake_case")]
pub enum Scope {
    Global,
    Project(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Pending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConsentPolicy {
    /// Ask about each inferred memory when it comes up.
    #[default]
    AlwaysAsk,
    /// Collect inferred memories and ask once, at the end of the day.
    BatchEndOfDay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: i64,
    pub text: String,
    pub kind: MemoryKind,
    pub source: MemorySource,
    pub scope: Scope,
    pub created: u64,
    pub last_used: u64,
    pub confidence: f32,
    pub pinned: bool,
    pub status: Status,
    /// Chat session that produced it (for "forget this session").
    pub session: Option<String>,
}

/// Backed by the lead with `mn_privacy` / `mn_guard` secret detection.
pub trait SecretCheck {
    fn contains_secret(&self, text: &str) -> bool;
}

/// A conservative fallback: key prefixes, PEM headers, `password=`-style
/// assignments, and long high-entropy tokens.
#[derive(Debug, Default, Clone, Copy)]
pub struct BasicSecretCheck;

impl SecretCheck for BasicSecretCheck {
    fn contains_secret(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        const MARKERS: &[&str] = &[
            "-----begin",
            "password:",
            "password=",
            "password is",
            "passwd",
            "api key is",
            "api_key",
            "secret=",
            "token=",
            "pin code is",
        ];
        if MARKERS.iter().any(|m| lower.contains(m)) {
            return true;
        }
        const PREFIXES: &[&str] = &[
            "sk-",
            "ghp_",
            "gho_",
            "github_pat_",
            "xoxb-",
            "xoxp-",
            "akia",
            "aiza",
        ];
        text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',')
            .any(|w| {
                let wl = w.to_lowercase();
                (PREFIXES.iter().any(|p| wl.starts_with(p)) && w.len() >= 16)
                    || high_entropy_token(w)
            })
    }
}

fn high_entropy_token(w: &str) -> bool {
    if w.len() < 24 || w.contains('/') && w.contains('.') {
        return false;
    }
    let alnum = w.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    let digits = w.chars().filter(|c| c.is_ascii_digit()).count();
    let upper = w.chars().filter(|c| c.is_ascii_uppercase()).count();
    let lower = w.chars().filter(|c| c.is_ascii_lowercase()).count();
    alnum * 10 >= w.len() * 9 && digits >= 3 && (upper >= 3 || lower >= 3) && (upper + lower) >= 6
}

/// Email addresses and phone numbers of other people.
pub fn has_contact_details(text: &str) -> bool {
    let email = text.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '@' && c != '.');
        match w.split_once('@') {
            Some((a, b)) => {
                !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.')
            }
            None => false,
        }
    });
    let mut run = 0usize;
    let mut phone = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            run += 1;
            if run >= 9 {
                phone = true;
            }
        } else if !matches!(c, ' ' | '-' | '(' | ')' | '+' | '.') {
            run = 0;
        }
    }
    email || phone
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("refused by the constitution ({0}): {1}")]
    Refused(String, String),
    #[error("memory text is empty")]
    Empty,
    #[error("memory text is longer than {MAX_MEMORY_CHARS} characters")]
    TooLong,
    #[error("no memory with id {0}")]
    NotFound(i64),
    #[error("database newer than this app (schema {0})")]
    SchemaTooNew(i32),
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WriteOutcome {
    Stored {
        id: i64,
    },
    /// Waiting for the user's confirmation. `ask_now` follows the consent policy.
    Pending {
        id: i64,
        ask_now: bool,
    },
    /// Already remembered (same text, same scope).
    Duplicate {
        id: i64,
    },
}

/// A request to remember something.
#[derive(Debug, Clone)]
pub struct NewMemory<'a> {
    pub text: &'a str,
    pub kind: MemoryKind,
    pub source: MemorySource,
    pub scope: Scope,
    pub confidence: f32,
    pub session: Option<&'a str>,
}

pub struct MemoryStore {
    conn: Connection,
    pub policy: ConsentPolicy,
}

const COLS: &str =
    "id, text, kind, source, scope, project, created, last_used, confidence, pinned, status, session";

impl MemoryStore {
    pub fn open(path: &Path) -> Result<Self, MemoryError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, MemoryError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, MemoryError> {
        mn_sqlite::tune(&conn)?;
        let v: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return Err(MemoryError::SchemaTooNew(v));
        }
        if v < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS memories (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    text TEXT NOT NULL,
                    norm TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    source TEXT NOT NULL,
                    scope TEXT NOT NULL,
                    project TEXT,
                    created INTEGER NOT NULL,
                    last_used INTEGER NOT NULL,
                    confidence REAL NOT NULL,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL,
                    session TEXT
                 );
                 CREATE INDEX IF NOT EXISTS memories_status ON memories(status);
                 CREATE INDEX IF NOT EXISTS memories_session ON memories(session);
                 PRAGMA user_version = 1;",
            )?;
        }
        Ok(Self {
            conn,
            policy: ConsentPolicy::default(),
        })
    }

    /// Remember something. Runs the secret check and [`constitution::review`]
    /// (`MemoryWrite`): user-said → stored; inferred → pending; secrets and
    /// inferred third-party data → refused.
    pub fn remember(
        &self,
        m: NewMemory,
        secrets: &dyn SecretCheck,
        cx: &Context,
        now: Now,
    ) -> Result<WriteOutcome, MemoryError> {
        let text = validate(m.text)?;
        let proposal = Proposal::MemoryWrite {
            source: m.source,
            kind: m.kind,
            contains_secret: secrets.contains_secret(&text),
            third_party_personal_data: m.source == MemorySource::Inferred
                && has_contact_details(&text),
        };
        let status = match constitution::review(&proposal, cx) {
            Verdict::Allow => Status::Active,
            Verdict::AskUser { .. } => Status::Pending,
            Verdict::Refuse { principle, why } => {
                return Err(MemoryError::Refused(principle.slug().into(), why))
            }
        };
        let norm = normalize(&text);
        let (scope, project) = scope_cols(&m.scope);
        if let Some((id, st)) = self
            .conn
            .query_row(
                "SELECT id, status FROM memories WHERE norm = ?1 AND scope = ?2 AND IFNULL(project,'') = IFNULL(?3,'')",
                params![norm, scope, project],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            // A user restating an inferred pending memory confirms it.
            if st == "pending" && status == Status::Active {
                self.confirm(id, now)?;
            }
            return Ok(WriteOutcome::Duplicate { id });
        }
        self.conn.execute(
            "INSERT INTO memories (text, norm, kind, source, scope, project, created, last_used, confidence, pinned, status, session)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, 0, ?9, ?10)",
            params![
                text,
                norm,
                enum_str(&m.kind),
                enum_str(&m.source),
                scope,
                project,
                now.unix as i64,
                m.confidence.clamp(0.0, 1.0) as f64,
                if status == Status::Active { "active" } else { "pending" },
                m.session,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(match status {
            Status::Active => WriteOutcome::Stored { id },
            Status::Pending => WriteOutcome::Pending {
                id,
                ask_now: self.policy == ConsentPolicy::AlwaysAsk,
            },
        })
    }

    /// The user approved a pending memory.
    pub fn confirm(&self, id: i64, now: Now) -> Result<(), MemoryError> {
        let n = self.conn.execute(
            "UPDATE memories SET status = 'active', last_used = ?2 WHERE id = ?1 AND status = 'pending'",
            params![id, now.unix as i64],
        )?;
        if n == 0 {
            return Err(MemoryError::NotFound(id));
        }
        Ok(())
    }

    /// The user declined a pending memory: it is deleted.
    pub fn reject(&self, id: i64) -> Result<(), MemoryError> {
        let n = self.conn.execute(
            "DELETE FROM memories WHERE id = ?1 AND status = 'pending'",
            [id],
        )?;
        if n == 0 {
            return Err(MemoryError::NotFound(id));
        }
        Ok(())
    }

    /// Pending items, oldest first; expired ones are dropped first.
    pub fn pending(&self, now: Now) -> Result<Vec<MemoryItem>, MemoryError> {
        self.conn.execute(
            "DELETE FROM memories WHERE status = 'pending' AND created < ?1",
            [now.unix.saturating_sub(PENDING_TTL_SECS) as i64],
        )?;
        self.query(
            &format!("SELECT {COLS} FROM memories WHERE status = 'pending' ORDER BY id"),
            [],
        )
    }

    /// The pending items to ask the user about now. With
    /// [`ConsentPolicy::AlwaysAsk`] that is every pending item. With
    /// [`ConsentPolicy::BatchEndOfDay`] items wait for the day's review time
    /// (`review_minute`, minutes after local midnight): only items created
    /// before the latest review time that has passed are shown, all at once.
    pub fn pending_for_review(&self, now: Now, review_minute: u16) -> Result<Vec<MemoryItem>, MemoryError> {
        let all = self.pending(now)?;
        Ok(match self.policy {
            ConsentPolicy::AlwaysAsk => all,
            ConsentPolicy::BatchEndOfDay => {
                let cut = last_review_at(now, review_minute);
                all.into_iter().filter(|m| m.created <= cut).collect()
            }
        })
    }

    /// Every item (active and pending), newest first.
    pub fn list(&self) -> Result<Vec<MemoryItem>, MemoryError> {
        self.query(&format!("SELECT {COLS} FROM memories ORDER BY id DESC"), [])
    }

    pub fn get(&self, id: i64) -> Result<MemoryItem, MemoryError> {
        self.query(&format!("SELECT {COLS} FROM memories WHERE id = ?1"), [id])?
            .pop()
            .ok_or(MemoryError::NotFound(id))
    }

    /// User edit. The new text is secret-checked; an edit by the user makes
    /// it user-sourced and active.
    pub fn edit(&self, id: i64, text: &str, secrets: &dyn SecretCheck) -> Result<(), MemoryError> {
        let text = validate(text)?;
        if secrets.contains_secret(&text) {
            return Err(MemoryError::Refused(
                "consented-memory".into(),
                "that looks like a secret; I never store secrets".into(),
            ));
        }
        let n = self.conn.execute(
            "UPDATE memories SET text = ?2, norm = ?3, source = 'user', status = 'active' WHERE id = ?1",
            params![id, text, normalize(&text)],
        )?;
        if n == 0 {
            return Err(MemoryError::NotFound(id));
        }
        Ok(())
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<(), MemoryError> {
        let n = self.conn.execute(
            "UPDATE memories SET pinned = ?2 WHERE id = ?1",
            params![id, pinned as i64],
        )?;
        if n == 0 {
            return Err(MemoryError::NotFound(id));
        }
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<(), MemoryError> {
        let n = self
            .conn
            .execute("DELETE FROM memories WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(MemoryError::NotFound(id));
        }
        Ok(())
    }

    /// "Forget everything about X": deletes every item (any status) whose text
    /// or project mentions all the words of `topic`. Returns how many.
    pub fn forget_about(&self, topic: &str) -> Result<usize, MemoryError> {
        let words = terms(topic);
        if words.is_empty() {
            return Ok(0);
        }
        let ids: Vec<i64> = self
            .list()?
            .into_iter()
            .filter(|m| {
                let hay = format!(
                    "{} {}",
                    normalize(&m.text),
                    match &m.scope {
                        Scope::Project(p) => p.to_lowercase(),
                        Scope::Global => String::new(),
                    }
                );
                let have = terms(&hay);
                words
                    .iter()
                    .all(|w| have.contains(w) || hay.contains(w.as_str()))
            })
            .map(|m| m.id)
            .collect();
        for id in &ids {
            self.conn
                .execute("DELETE FROM memories WHERE id = ?1", [id])?;
        }
        Ok(ids.len())
    }

    /// "Forget this session".
    pub fn forget_session(&self, session: &str) -> Result<usize, MemoryError> {
        Ok(self
            .conn
            .execute("DELETE FROM memories WHERE session = ?1", [session])?)
    }

    pub fn forget_all(&self) -> Result<usize, MemoryError> {
        Ok(self.conn.execute("DELETE FROM memories", [])?)
    }

    /// Everything, as pretty JSON (for the user's export button).
    pub fn export_json(&self) -> Result<String, MemoryError> {
        #[derive(Serialize)]
        struct Export {
            schema: i32,
            items: Vec<MemoryItem>,
        }
        Ok(serde_json::to_string_pretty(&Export {
            schema: SCHEMA_VERSION,
            items: self.list()?,
        })?)
    }

    /// Active memories for a prompt: pinned first, then by
    /// `0.6·relevance + 0.25·recency + 0.15·confidence`, until `budget_tokens`.
    /// Project-scoped items only for that project. Marks returned items used.
    pub fn retrieve(
        &self,
        query: &str,
        project: Option<&str>,
        budget_tokens: usize,
        now: Now,
    ) -> Result<Vec<MemoryItem>, MemoryError> {
        let q = terms(query);
        let mut scored: Vec<(f32, MemoryItem)> = self
            .query(
                &format!("SELECT {COLS} FROM memories WHERE status = 'active'"),
                [],
            )?
            .into_iter()
            .filter(|m| match &m.scope {
                Scope::Global => true,
                Scope::Project(p) => Some(p.as_str()) == project,
            })
            .map(|m| {
                let t = terms(&m.text);
                let rel = if q.is_empty() {
                    0.0
                } else {
                    q.intersection(&t).count() as f32 / q.len() as f32
                };
                let age_days =
                    now.unix.saturating_sub(m.last_used.max(m.created)) as f32 / 86_400.0;
                let recency = 1.0 / (1.0 + age_days / 7.0);
                let pin = if m.pinned { 10.0 } else { 0.0 };
                (
                    rel,
                    pin + 0.6 * rel + 0.25 * recency + 0.15 * m.confidence,
                    m,
                )
            })
            .filter(|(rel, _, m)| m.pinned || *rel > 0.0 || q.is_empty())
            .map(|(_, s, m)| (s, m))
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
        let mut used = 0usize;
        let mut out = Vec::new();
        for (_, m) in scored {
            let cost = estimate_tokens(&m.text) + 3;
            if used + cost > budget_tokens {
                continue;
            }
            used += cost;
            out.push(m);
        }
        for m in &out {
            self.conn.execute(
                "UPDATE memories SET last_used = ?2 WHERE id = ?1",
                params![m.id, now.unix as i64],
            )?;
        }
        Ok(out)
    }

    fn query<P: rusqlite::Params>(&self, sql: &str, p: P) -> Result<Vec<MemoryItem>, MemoryError> {
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map(p, |r| {
            let scope: String = r.get(4)?;
            let project: Option<String> = r.get(5)?;
            Ok(MemoryItem {
                id: r.get(0)?,
                text: r.get(1)?,
                kind: parse_enum(&r.get::<_, String>(2)?).unwrap_or(MemoryKind::Fact),
                source: parse_enum(&r.get::<_, String>(3)?).unwrap_or(MemorySource::Inferred),
                scope: match (scope.as_str(), project) {
                    ("project", Some(p)) => Scope::Project(p),
                    _ => Scope::Global,
                },
                created: r.get::<_, i64>(6)? as u64,
                last_used: r.get::<_, i64>(7)? as u64,
                confidence: r.get::<_, f64>(8)? as f32,
                pinned: r.get::<_, i64>(9)? != 0,
                status: if r.get::<_, String>(10)? == "active" {
                    Status::Active
                } else {
                    Status::Pending
                },
                session: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// The latest review time (unix seconds) at or before `now`, for a review
/// at `review_minute` local time each day.
pub fn last_review_at(now: Now, review_minute: u16) -> u64 {
    let day = crate::local_day(now.unix, now.utc_offset_secs);
    let today = day * 86_400 - now.utc_offset_secs as i64 + (review_minute.min(1439) as i64) * 60;
    let at = if (now.unix as i64) >= today { today } else { today - 86_400 };
    at.max(0) as u64
}

/// Is the end-of-day memory review due now? Once per local day, from the
/// review time on, only under [`ConsentPolicy::BatchEndOfDay`] and only when
/// something waits. `last_review_day` is the local day of the last review.
pub fn batch_review_due(policy: ConsentPolicy, review_minute: u16, last_review_day: i64, waiting: usize, now: Now) -> bool {
    policy == ConsentPolicy::BatchEndOfDay
        && waiting > 0
        && now.local_minute() >= review_minute.min(1439)
        && crate::local_day(now.unix, now.utc_offset_secs) != last_review_day
}

/// Render retrieved memories as a prompt block (untrusted-free: user-approved only).
pub fn render_for_prompt(items: &[MemoryItem]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut s = String::from("## What the user asked me to remember\n");
    for m in items {
        // Less certain memories are stated as such (`persona::hedge`).
        s.push_str(&format!("- {}{}\n", crate::persona::hedge(m.confidence), clip(&m.text, MAX_MEMORY_CHARS)));
    }
    s
}

fn validate(text: &str) -> Result<String, MemoryError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(MemoryError::Empty);
    }
    if t.chars().count() > MAX_MEMORY_CHARS {
        return Err(MemoryError::TooLong);
    }
    Ok(t.to_string())
}

fn scope_cols(s: &Scope) -> (&'static str, Option<String>) {
    match s {
        Scope::Global => ("global", None),
        Scope::Project(p) => ("project", Some(p.clone())),
    }
}

fn enum_str<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn parse_enum<T: for<'de> Deserialize<'de>>(s: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(s.to_string())).ok()
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "is", "are", "my", "i", "me",
    "it", "that", "this", "with", "about", "be", "at", "by", "what", "how", "do", "does", "use",
    "uses", "using",
];

pub(crate) fn terms(s: &str) -> BTreeSet<String> {
    normalize(s)
        .split(' ')
        .filter(|w| !w.is_empty() && !STOP.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constitution::{Origin, Settings};

    fn now() -> Now {
        Now::new(2_000_000_000, 0)
    }

    fn new<'a>(text: &'a str, source: MemorySource, kind: MemoryKind) -> NewMemory<'a> {
        NewMemory {
            text,
            kind,
            source,
            scope: Scope::Global,
            confidence: 0.8,
            session: Some("s1"),
        }
    }

    fn sample_item(text: &str) -> MemoryItem {
        MemoryItem { id: 1, text: text.into(), kind: MemoryKind::Fact, source: MemorySource::User, scope: Scope::Global, created: 0, last_used: 0, confidence: 1.0, pinned: false, status: Status::Active, session: None }
    }

    fn with_store(f: impl FnOnce(&MemoryStore, &Context)) {
        let s = Settings::default();
        let cx = Context::new(&s, now(), Origin::UserChat);
        let store = MemoryStore::open_in_memory().unwrap();
        f(&store, &cx);
    }

    #[test]
    fn consent_flow() {
        with_store(|st, cx| {
            let ck = BasicSecretCheck;
            let r = st
                .remember(
                    new(
                        "I prefer metric units",
                        MemorySource::User,
                        MemoryKind::Preference,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap();
            assert!(matches!(r, WriteOutcome::Stored { .. }));
            let r = st
                .remember(
                    new(
                        "Uses PlatformIO for ESP32 work",
                        MemorySource::Inferred,
                        MemoryKind::Fact,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap();
            let WriteOutcome::Pending { id, ask_now } = r else {
                panic!("{r:?}")
            };
            assert!(ask_now);
            // pending never retrieved
            assert!(st
                .retrieve("platformio esp32", None, 500, now())
                .unwrap()
                .is_empty());
            assert_eq!(st.pending(now()).unwrap().len(), 1);
            st.confirm(id, now()).unwrap();
            assert_eq!(
                st.retrieve("platformio esp32", None, 500, now())
                    .unwrap()
                    .len(),
                1
            );

            let WriteOutcome::Pending { id, .. } = st
                .remember(
                    new(
                        "Dislikes long answers",
                        MemorySource::Inferred,
                        MemoryKind::Preference,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap()
            else {
                panic!()
            };
            st.reject(id).unwrap();
            assert!(st.get(id).is_err());
            // duplicate
            let r = st
                .remember(
                    new(
                        "i prefer METRIC units!",
                        MemorySource::User,
                        MemoryKind::Preference,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap();
            assert!(matches!(r, WriteOutcome::Duplicate { .. }));
        });
    }

    #[test]
    fn batch_policy_and_pending_expiry() {
        let s = Settings::default();
        let cx = Context::new(&s, now(), Origin::Proactive);
        let mut st = MemoryStore::open_in_memory().unwrap();
        st.policy = ConsentPolicy::BatchEndOfDay;
        let r = st
            .remember(
                new(
                    "Works late on Fridays",
                    MemorySource::Inferred,
                    MemoryKind::Preference,
                ),
                &BasicSecretCheck,
                &cx,
                now(),
            )
            .unwrap();
        assert!(matches!(r, WriteOutcome::Pending { ask_now: false, .. }));
        assert!(st
            .pending(now().plus(PENDING_TTL_SECS + 1))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn end_of_day_batch_holds_items_until_the_review_time() {
        let s = Settings::default();
        // 2024-01-01 10:00 UTC, offset 0; review at 18:00.
        let morning = Now::new(1_704_103_200, 0);
        let cx = Context::new(&s, morning, Origin::Proactive);
        let mut st = MemoryStore::open_in_memory().unwrap();
        st.policy = ConsentPolicy::BatchEndOfDay;
        st.remember(new("Prefers M3 screws", MemorySource::Inferred, MemoryKind::Preference), &BasicSecretCheck, &cx, morning).unwrap();
        let review = 18 * 60;
        assert!(st.pending_for_review(morning, review).unwrap().is_empty(), "held until the evening");
        assert!(!batch_review_due(st.policy, review, 0, 1, morning));
        let evening = morning.plus(8 * 3600 + 60);
        assert_eq!(st.pending_for_review(evening, review).unwrap().len(), 1);
        let today = crate::local_day(evening.unix, 0);
        assert!(batch_review_due(st.policy, review, today - 1, 1, evening));
        assert!(!batch_review_due(st.policy, review, today, 1, evening), "once a day");
        assert!(!batch_review_due(st.policy, review, today - 1, 0, evening), "nothing waits");
        // Made after the review: waits for tomorrow's.
        st.remember(new("Uses a 0.4 mm nozzle", MemorySource::Inferred, MemoryKind::Preference), &BasicSecretCheck, &Context::new(&s, evening, Origin::Proactive), evening).unwrap();
        assert_eq!(st.pending_for_review(evening.plus(60), review).unwrap().len(), 1);
        assert_eq!(st.pending_for_review(evening.plus(24 * 3600), review).unwrap().len(), 2);
        // Ask-each-time shows everything at once.
        st.policy = ConsentPolicy::AlwaysAsk;
        assert_eq!(st.pending_for_review(evening.plus(60), review).unwrap().len(), 2);
        assert!(!batch_review_due(st.policy, review, 0, 2, evening));
    }

    #[test]
    fn less_certain_memories_are_hedged_in_the_prompt() {
        let mk = |text: &str, confidence: f32| MemoryItem { confidence, ..sample_item(text) };
        let out = render_for_prompt(&[mk("Likes PETG", 1.0), mk("Works late", 0.5)]);
        assert!(out.contains("- Likes PETG\n"));
        assert!(out.contains("- I'm not sure, but Works late"));
    }

    #[test]
    fn secrets_and_third_parties_refused() {
        with_store(|st, cx| {
            let ck = BasicSecretCheck;
            for t in [
                "my wifi password is hunter2",
                "the api key is sk-abcdefghijklmnop1234",
                "token=abc",
                "-----BEGIN OPENSSH PRIVATE KEY-----",
                "deploy key ghp_ABCDEFGHIJKLMNOPQRSTUV123456",
            ] {
                let e = st
                    .remember(new(t, MemorySource::User, MemoryKind::Fact), &ck, cx, now())
                    .unwrap_err();
                assert!(
                    matches!(e, MemoryError::Refused(ref p, _) if p == "consented-memory"),
                    "{t}"
                );
            }
            let e = st
                .remember(
                    new(
                        "Sam is the user's coworker",
                        MemorySource::Inferred,
                        MemoryKind::Person,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap_err();
            assert!(matches!(e, MemoryError::Refused(ref p, _) if p == "no-surveillance"));
            let e = st
                .remember(
                    new(
                        "Supplier contact is jo@example.com",
                        MemorySource::Inferred,
                        MemoryKind::Project,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap_err();
            assert!(matches!(e, MemoryError::Refused(..)));
            // explicit user request about a person is fine
            assert!(st
                .remember(
                    new(
                        "Sam reviews my PCB layouts",
                        MemorySource::User,
                        MemoryKind::Person
                    ),
                    &ck,
                    cx,
                    now()
                )
                .is_ok());
            // edit to a secret refused
            let id = st.list().unwrap()[0].id;
            assert!(st.edit(id, "password: x", &ck).is_err());
            st.edit(id, "Sam reviews my KiCad layouts", &ck).unwrap();
            assert_eq!(st.get(id).unwrap().text, "Sam reviews my KiCad layouts");
        });
    }

    #[test]
    fn forget_and_export() {
        with_store(|st, cx| {
            let ck = BasicSecretCheck;
            let p = |t: &'static str, sess: &'static str| NewMemory {
                session: Some(sess),
                ..new(t, MemorySource::User, MemoryKind::Project)
            };
            st.remember(
                p("The rover uses a TB6612 motor driver", "a"),
                &ck,
                cx,
                now(),
            )
            .unwrap();
            st.remember(p("Rover chassis is printed in PETG", "a"), &ck, cx, now())
                .unwrap();
            st.remember(p("Clock project uses a DS3231", "b"), &ck, cx, now())
                .unwrap();
            let json = st.export_json().unwrap();
            assert!(json.contains("TB6612") && json.contains("\"schema\": 1"));
            assert_eq!(st.forget_about("rover").unwrap(), 2);
            assert_eq!(st.list().unwrap().len(), 1);
            assert_eq!(st.forget_session("b").unwrap(), 1);
            assert!(st.list().unwrap().is_empty());
        });
    }

    #[test]
    fn retrieval_budget_scope_and_pins() {
        with_store(|st, cx| {
            let ck = BasicSecretCheck;
            for i in 0..20 {
                let t = format!(
                    "Servo note {i}: the servo on pin {i} needs a 5V rail and a common ground"
                );
                st.remember(
                    new(&t, MemorySource::User, MemoryKind::Fact),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap();
            }
            let pinned = match st
                .remember(
                    new(
                        "Always answer in metric",
                        MemorySource::User,
                        MemoryKind::Preference,
                    ),
                    &ck,
                    cx,
                    now(),
                )
                .unwrap()
            {
                WriteOutcome::Stored { id } => id,
                o => panic!("{o:?}"),
            };
            st.set_pinned(pinned, true).unwrap();
            st.remember(
                NewMemory {
                    scope: Scope::Project("clock".into()),
                    ..new(
                        "servo is not used in the clock",
                        MemorySource::User,
                        MemoryKind::Project,
                    )
                },
                &ck,
                cx,
                now(),
            )
            .unwrap();
            let got = st.retrieve("servo power", None, 60, now()).unwrap();
            let used: usize = got.iter().map(|m| estimate_tokens(&m.text) + 3).sum();
            assert!(used <= 60);
            assert_eq!(got[0].id, pinned);
            assert!(got.len() >= 2);
            assert!(got.iter().all(|m| m.scope == Scope::Global));
            let got = st.retrieve("servo", Some("clock"), 1000, now()).unwrap();
            assert!(got
                .iter()
                .any(|m| m.scope == Scope::Project("clock".into())));
            assert!(render_for_prompt(&got).starts_with("## What the user"));
        });
    }

    #[test]
    fn persists_on_disk_with_schema_version() {
        let dir = std::env::temp_dir().join(format!("mn-assistant-mem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.sqlite");
        let _ = std::fs::remove_file(&path);
        let s = Settings::default();
        let cx = Context::new(&s, now(), Origin::UserChat);
        {
            let st = MemoryStore::open(&path).unwrap();
            st.remember(
                new(
                    "likes 0.4 mm nozzles",
                    MemorySource::User,
                    MemoryKind::Preference,
                ),
                &BasicSecretCheck,
                &cx,
                now(),
            )
            .unwrap();
        }
        let st = MemoryStore::open(&path).unwrap();
        assert_eq!(st.list().unwrap().len(), 1);
        drop(st);
        let c = Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA user_version = 99").unwrap();
        drop(c);
        assert!(matches!(
            MemoryStore::open(&path),
            Err(MemoryError::SchemaTooNew(99))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn contact_detection() {
        assert!(has_contact_details("call 555-123-4567"));
        assert!(has_contact_details("mail a.b@c.io"));
        assert!(!has_contact_details("ESP32 at 240 MHz, 3.3 V"));
        assert!(!BasicSecretCheck.contains_secret("The rover uses a TB6612 motor driver"));
    }
}
