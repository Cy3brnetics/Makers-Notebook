//! Project symbol index and hybrid (keyword + embedding) search.
//!
//! Goal: let a small local model answer "where is `setServo` defined" or
//! "which pin is the LED on" from a 20-token lookup instead of reading a
//! 2,000-token file, and find notes even when the wording differs.
//!
//! - Pure library, no network: embeddings come through [`Embedder`], which
//!   the caller implements (e.g. over llama-server `/v1/embeddings`).
//! - Storage: one SQLite file (WAL), a rebuildable cache such as
//!   `<project>/.maker/cache/index.db` ([`default_index_path`]).
//! - Privacy: paths the [`Policy`] denies are never read or stored (and are
//!   purged when the policy starts denying them); `#encrypted` notes are never
//!   indexed; local-only files are flagged on every hit.
//! - Vector search is a brute-force dot product over an in-memory matrix
//!   cached per [`Index`] and invalidated by a generation counter stored in the
//!   database. Fine up to roughly 50k chunks (384 dims ≈ 77 MB of f32).

pub mod answer;
pub mod chunk;
pub mod extract;
pub mod lex;
#[cfg(test)]
mod tests;

pub use extract::{is_pin, Lang};
pub use mn_privacy::Policy;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("embedding model mismatch: index holds {stored} ({stored_dims} dims), embedder is {got} ({got_dims} dims); call clear_vectors() first")]
    ModelMismatch { stored: String, stored_dims: usize, got: String, got_dims: usize },
    #[error("vector has {got} dims, index expects {expected}")]
    Dims { expected: usize, got: usize },
    #[error("embedder: {0}")]
    Embed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Supplies embeddings. Implementations should batch (one HTTP request per call).
pub trait Embedder {
    /// Stable identifier of the model (file name or hash); stored in the index.
    fn model_id(&self) -> String;
    fn dims(&self) -> usize;
    /// One vector per input text, in order.
    fn embed(&self, texts: &[String]) -> std::result::Result<Vec<Vec<f32>>, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Macro,
    Const,
    Var,
    Module,
    Heading,
    Pin,
    Param,
    Task,
    /// Markdown `#tag` or front-matter tag (addition).
    Tag,
    /// KiCad schematic part reference such as `R1` (addition).
    Part,
}

impl SymKind {
    pub const ALL: [SymKind; 15] = [
        SymKind::Function, SymKind::Method, SymKind::Class, SymKind::Struct, SymKind::Enum, SymKind::Macro,
        SymKind::Const, SymKind::Var, SymKind::Module, SymKind::Heading, SymKind::Pin, SymKind::Param,
        SymKind::Task, SymKind::Tag, SymKind::Part,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            SymKind::Function => "function",
            SymKind::Method => "method",
            SymKind::Class => "class",
            SymKind::Struct => "struct",
            SymKind::Enum => "enum",
            SymKind::Macro => "macro",
            SymKind::Const => "const",
            SymKind::Var => "var",
            SymKind::Module => "module",
            SymKind::Heading => "heading",
            SymKind::Pin => "pin",
            SymKind::Param => "param",
            SymKind::Task => "task",
            SymKind::Tag => "tag",
            SymKind::Part => "part",
        }
    }
    pub fn parse(s: &str) -> Option<SymKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
    /// Sort preference when several symbols match equally well.
    fn rank(self) -> u8 {
        match self {
            SymKind::Function | SymKind::Method | SymKind::Class | SymKind::Struct | SymKind::Module => 0,
            SymKind::Pin | SymKind::Const | SymKind::Macro | SymKind::Enum | SymKind::Param => 1,
            SymKind::Var | SymKind::Part => 2,
            SymKind::Heading => 3,
            SymKind::Task | SymKind::Tag => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymKind,
    /// Project-relative path with `/` separators.
    pub file: String,
    /// 1-based.
    pub line: u32,
    pub end_line: u32,
    /// Declaration line(s), trimmed.
    pub signature: String,
    /// First line of the preceding comment (or Python docstring).
    pub doc: String,
    /// Enclosing class/namespace/impl, or the Markdown heading path.
    pub container: Option<String>,
    /// Value of constants, pins, parameters and config keys (addition).
    pub value: Option<String>,
    /// A prototype / forward declaration rather than a definition (addition).
    pub decl_only: bool,
    /// The file may only be sent to local models (addition).
    pub local_only: bool,
}

/// A word-boundary occurrence of a name outside its definitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ref {
    pub file: String,
    pub line: u32,
    /// The source line, trimmed.
    pub text: String,
    /// Enclosing function/method/heading, when known.
    pub container: Option<String>,
    pub local_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkHit {
    pub file: String,
    pub start_line: u32,
    pub end_line: u32,
    /// Heading path (Markdown) or enclosing symbol (code) or file name.
    pub title: String,
    pub text: String,
    /// Cosine similarity for [`Index::semantic`], fused RRF score for
    /// [`Index::hybrid`]; higher is better.
    pub score: f32,
    pub local_only: bool,
}

/// Restricts search results.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    /// Only files under this project-relative prefix (e.g. `"notes/"`).
    pub path_prefix: Option<String>,
    /// Only these languages ([`Lang::as_str`] names); empty = all.
    pub langs: Vec<String>,
    /// Drop chunks from local-only files (set when the answer goes to a cloud model).
    pub exclude_local_only: bool,
}

impl Filter {
    fn accepts(&self, path: &str, lang: &str, local_only: bool) -> bool {
        !(self.exclude_local_only && local_only)
            && self.path_prefix.as_deref().is_none_or(|p| path.starts_with(p))
            && (self.langs.is_empty() || self.langs.iter().any(|l| l == lang))
    }
}

/// Limits one [`Index::update`] call so it can run incrementally in the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateBudget {
    /// Changed files to (re)read and parse in this call.
    pub max_files: usize,
    /// Wall-clock budget, checked between files and between embedding batches.
    pub max_ms: u64,
    /// Chunks to embed in this call.
    pub max_embed: usize,
    /// Texts per [`Embedder::embed`] call.
    pub embed_batch: usize,
}

impl Default for UpdateBudget {
    fn default() -> Self {
        Self::unlimited()
    }
}

impl UpdateBudget {
    pub const fn unlimited() -> Self {
        UpdateBudget { max_files: usize::MAX, max_ms: u64::MAX, max_embed: usize::MAX, embed_batch: 32 }
    }
    /// A background slice, e.g. `slice(200, 150, 64)`.
    pub const fn slice(max_files: usize, max_ms: u64, max_embed: usize) -> Self {
        UpdateBudget { max_files, max_ms, max_embed, embed_batch: 32 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStats {
    /// Candidate files seen by the walk (known extensions).
    pub scanned: usize,
    /// Refused by the policy (never read).
    pub denied: usize,
    /// Same mtime and size: not read.
    pub unchanged: usize,
    /// Read, but the content hash matched: not re-parsed.
    pub rehashed: usize,
    /// Parsed and (re)indexed.
    pub indexed: usize,
    /// Binary, too large, or `#encrypted`: recorded but not indexed.
    pub skipped: usize,
    pub removed: usize,
    pub embedded: usize,
    /// Changed files left for a later call (budget).
    pub pending_files: usize,
    /// Chunks without a vector.
    pub pending_embed: usize,
    /// Last embedder failure; indexing still succeeded.
    pub embed_error: Option<String>,
    /// Nothing left to do (for the embedder given, if any).
    pub complete: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStats {
    /// Files with indexed content.
    pub files: usize,
    pub symbols: usize,
    pub chunks: usize,
    pub embedded_chunks: usize,
    pub model_id: Option<String>,
    pub dims: Option<usize>,
    pub db_bytes: u64,
}

/// Directories never indexed (same list as `mn-search`, plus `.maker` at the root).
pub const SKIP_DIRS: &[&str] = &[
    ".git", ".jj", ".fossil", ".svn", "node_modules", "target", "build", "dist", ".cache", ".pio", "__pycache__",
];
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Characters of a chunk sent to the embedder.
pub const EMBED_TEXT_CHARS: usize = 2000;
const SCHEMA_VERSION: &str = "1";

/// Default index location for a project: `.maker/cache/index.db`.
pub fn default_index_path(root: &Path) -> PathBuf {
    root.join(".maker").join("cache").join("index.db")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files(
  id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL,
  hash TEXT NOT NULL, lang TEXT NOT NULL, local_only INTEGER NOT NULL DEFAULT 0, content TEXT);
CREATE TABLE IF NOT EXISTS symbols(
  id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL, name TEXT NOT NULL, name_lc TEXT NOT NULL,
  norm TEXT NOT NULL, kind TEXT NOT NULL, line INTEGER NOT NULL, end_line INTEGER NOT NULL,
  signature TEXT NOT NULL, doc TEXT NOT NULL, container TEXT, value TEXT, decl_only INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name_lc);
CREATE INDEX IF NOT EXISTS symbols_file ON symbols(file_id, line);
CREATE TABLE IF NOT EXISTS chunks(
  id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL,
  title TEXT NOT NULL, text TEXT NOT NULL, hash TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS chunks_file ON chunks(file_id);
CREATE INDEX IF NOT EXISTS chunks_hash ON chunks(hash);
CREATE TABLE IF NOT EXISTS vectors(hash TEXT PRIMARY KEY, vec BLOB NOT NULL);
";

const SYM_COLS: &str = "s.name, s.kind, f.path, s.line, s.end_line, s.signature, s.doc, s.container, s.value, s.decl_only, f.local_only";

fn row_symbol(r: &rusqlite::Row) -> rusqlite::Result<Symbol> {
    Ok(Symbol {
        name: r.get(0)?,
        kind: SymKind::parse(&r.get::<_, String>(1)?).unwrap_or(SymKind::Var),
        file: r.get(2)?,
        line: r.get(3)?,
        end_line: r.get(4)?,
        signature: r.get(5)?,
        doc: r.get(6)?,
        container: r.get(7)?,
        value: r.get(8)?,
        decl_only: r.get(9)?,
        local_only: r.get(10)?,
    })
}

fn like_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn normalise(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

fn vec_to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn blob_into(b: &[u8], out: &mut Vec<f32>) {
    let (words, _) = b.as_chunks::<4>();
    out.extend(words.iter().map(|w| f32::from_le_bytes(*w)));
}

fn chunk_hash(title: &str, text: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(title.as_bytes());
    h.update(&[0]);
    h.update(text.as_bytes());
    h.finalize().to_hex()[..32].to_string()
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "of", "to", "in", "on", "for", "and", "or", "what", "which", "where", "how",
    "does", "do", "it", "my", "with", "why", "when", "at", "by", "be", "this", "that", "from", "can", "i", "me", "we",
    "you", "as", "if", "not", "no", "so", "into", "about",
];

/// Identifier parts for the FTS `terms` column: `setServo` → `set servo`.
fn split_terms(text: &str) -> String {
    let mut seen = HashSet::new();
    let mut out = String::new();
    for tok in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if tok.len() < 3 {
            continue;
        }
        let parts = lex::split_ident(tok);
        if parts.len() > 1 {
            for p in parts {
                if seen.insert(p.clone()) {
                    out.push_str(&p);
                    out.push(' ');
                }
            }
        }
    }
    out
}

/// FTS5 MATCH expression for a free-text query (OR of quoted terms, prefix for longer words).
fn fts_query(q: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut add = |t: String| {
        if t.len() >= 2 && !STOPWORDS.contains(&t.as_str()) && !terms.contains(&t) {
            terms.push(t);
        }
    };
    for tok in q.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if tok.is_empty() {
            continue;
        }
        add(tok.to_lowercase());
        let parts = lex::split_ident(tok);
        if parts.len() > 1 {
            parts.into_iter().for_each(&mut add);
        }
    }
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|t| if t.chars().count() >= 4 { format!("\"{t}\"*") } else { format!("\"{t}\"") })
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

struct VecCache {
    gen: i64,
    dims: usize,
    ids: Vec<i64>,
    /// Index into `paths` per row.
    file_ix: Vec<u32>,
    paths: Vec<(String, String, bool)>, // (path, lang, local_only)
    data: Vec<f32>,
}

struct Candidate {
    rel: String,
    full: PathBuf,
    mtime: i64,
    size: i64,
    lang: Lang,
    local_only: bool,
}

enum Outcome {
    Indexed,
    Rehashed,
    Skipped,
}

/// The project index. Not `Sync`: open one per thread (WAL allows concurrent readers).
pub struct Index {
    conn: Connection,
    path: PathBuf,
    cache: RefCell<Option<VecCache>>,
}

impl Index {
    /// Open (or create) the index database. The parent directory is created.
    pub fn open(db: &Path) -> Result<Self> {
        if let Some(dir) = db.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        let conn = Connection::open(db)?;
        mn_sqlite::tune(&conn)?;
        let version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='schema'", [], |r| r.get(0))
            .optional()
            .unwrap_or(None);
        if version.as_deref().is_some_and(|v| v != SCHEMA_VERSION) {
            // a cache: drop and rebuild on format change
            conn.execute_batch(
                "DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS symbols;
                 DROP TABLE IF EXISTS chunks; DROP TABLE IF EXISTS vectors; DROP TABLE IF EXISTS chunks_fts;",
            )?;
        }
        conn.execute_batch(SCHEMA)?;
        let fts_ok = conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(title, text, terms,
               tokenize = \"unicode61 tokenchars '_'\", content='', contentless_delete=1);",
        );
        if fts_ok.is_err() {
            conn.execute_batch(
                "CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(title, text, terms,
                   tokenize = \"unicode61 tokenchars '_'\");",
            )?;
        }
        conn.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('schema', ?1)", [SCHEMA_VERSION])?;
        conn.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('gen', '0')", [])?;
        Ok(Index { conn, path: db.to_path_buf(), cache: RefCell::new(None) })
    }

    fn gen(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key='gen'", [], |r| r.get(0))?)
    }

    fn bump_gen(&self) -> Result<()> {
        self.conn.execute("UPDATE meta SET value = CAST(value AS INTEGER) + 1 WHERE key='gen'", [])?;
        Ok(())
    }

    /// Stored embedding model id and dims, if any vectors were ever written.
    pub fn model(&self) -> Result<Option<(String, usize)>> {
        let m: Option<String> =
            self.conn.query_row("SELECT value FROM meta WHERE key='model_id'", [], |r| r.get(0)).optional()?;
        let d: Option<String> =
            self.conn.query_row("SELECT value FROM meta WHERE key='dims'", [], |r| r.get(0)).optional()?;
        Ok(match (m, d.and_then(|d| d.parse().ok())) {
            (Some(m), Some(d)) => Some((m, d)),
            _ => None,
        })
    }

    fn check_model(&self, e: &dyn Embedder) -> Result<()> {
        if let Some((stored, stored_dims)) = self.model()? {
            let (got, got_dims) = (e.model_id(), e.dims());
            if stored != got || stored_dims != got_dims {
                return Err(Error::ModelMismatch { stored, stored_dims, got, got_dims });
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ writing

    fn upsert_file(&self, c: &Candidate, hash: &str, content: Option<&str>) -> Result<i64> {
        Ok(self.conn.query_row(
            "INSERT INTO files(path, mtime_ns, size, hash, lang, local_only, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET mtime_ns=excluded.mtime_ns, size=excluded.size, hash=excluded.hash,
               lang=excluded.lang, local_only=excluded.local_only, content=excluded.content
             RETURNING id",
            params![c.rel, c.mtime, c.size, hash, c.lang.as_str(), c.local_only, content],
            |r| r.get(0),
        )?)
    }

    fn clear_file_rows(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM chunks_fts WHERE rowid IN (SELECT id FROM chunks WHERE file_id = ?1)", [id])?;
        self.conn.execute("DELETE FROM chunks WHERE file_id = ?1", [id])?;
        self.conn.execute("DELETE FROM symbols WHERE file_id = ?1", [id])?;
        Ok(())
    }

    fn remove_path(&self, rel: &str) -> Result<bool> {
        let id: Option<i64> = self.conn.query_row("SELECT id FROM files WHERE path = ?1", [rel], |r| r.get(0)).optional()?;
        if let Some(id) = id {
            self.clear_file_rows(id)?;
            self.conn.execute("DELETE FROM files WHERE id = ?1", [id])?;
        }
        Ok(id.is_some())
    }

    fn index_text(&self, c: &Candidate, hash: &str, text: &str) -> Result<i64> {
        let id = self.upsert_file(c, hash, Some(text))?;
        self.clear_file_rows(id)?;
        let syms = extract::extract(c.lang, text);
        {
            let mut st = self.conn.prepare_cached(
                "INSERT INTO symbols(file_id, name, name_lc, norm, kind, line, end_line, signature, doc, container, value, decl_only)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for s in &syms {
                st.execute(params![
                    id,
                    s.name,
                    s.name.to_lowercase(),
                    lex::split_ident(&s.name).join(""),
                    s.kind.as_str(),
                    s.line,
                    s.end_line,
                    s.signature,
                    s.doc,
                    s.container,
                    s.value,
                    s.decl_only
                ])?;
            }
        }
        let drafts = chunk::chunk(c.lang, &c.rel, text, &syms);
        let mut ins = self.conn.prepare_cached(
            "INSERT INTO chunks(file_id, start_line, end_line, title, text, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut fts = self.conn.prepare_cached("INSERT INTO chunks_fts(rowid, title, text, terms) VALUES (?1, ?2, ?3, ?4)")?;
        for d in drafts {
            let h = chunk_hash(&d.title, &d.text);
            ins.execute(params![id, d.start_line, d.end_line, d.title, d.text, h])?;
            let cid = self.conn.last_insert_rowid();
            let terms = split_terms(&format!("{} {}", d.title, d.text));
            fts.execute(params![cid, d.title, d.text, terms])?;
        }
        Ok(id)
    }

    fn process(&self, c: &Candidate, known_hash: Option<&str>) -> Result<Outcome> {
        if c.size as u64 > MAX_FILE_BYTES {
            let id = self.upsert_file(c, "", None)?;
            self.clear_file_rows(id)?;
            return Ok(Outcome::Skipped);
        }
        let bytes = match fs::read(&c.full) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.remove_path(&c.rel)?;
                return Ok(Outcome::Skipped);
            }
            Err(e) => return Err(e.into()),
        };
        let hash = blake3::hash(&bytes).to_hex()[..32].to_string();
        if known_hash == Some(hash.as_str()) {
            self.conn.execute(
                "UPDATE files SET mtime_ns = ?2, size = ?3, local_only = ?4 WHERE path = ?1",
                params![c.rel, c.mtime, c.size, c.local_only],
            )?;
            return Ok(Outcome::Rehashed);
        }
        let text = String::from_utf8_lossy(&bytes);
        if bytes.contains(&0) || mn_privacy::has_encrypted_tag(&text) {
            let id = self.upsert_file(c, &hash, None)?;
            self.clear_file_rows(id)?;
            return Ok(Outcome::Skipped);
        }
        self.index_text(c, &hash, &text)?;
        Ok(Outcome::Indexed)
    }

    fn candidate(root: &Path, rel: &str, full: PathBuf, meta: &fs::Metadata, policy: &Policy) -> Option<Candidate> {
        let lang = Lang::detect(rel)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        let _ = root;
        Some(Candidate {
            rel: rel.to_string(),
            full,
            mtime,
            size: meta.len() as i64,
            lang,
            local_only: policy.is_local_only(rel),
        })
    }

    /// Incrementally index `root`: files are re-read only when mtime or size
    /// changed and re-parsed only when the content hash changed; files that
    /// disappeared, or that the policy now denies, are removed. Then embeds
    /// chunks that have no vector yet (if `embedder` is given), within `budget`.
    pub fn update(
        &self,
        root: &Path,
        policy: &Policy,
        embedder: Option<&dyn Embedder>,
        budget: UpdateBudget,
    ) -> Result<UpdateStats> {
        let t0 = Instant::now();
        let over = |t0: &Instant| t0.elapsed().as_millis() as u64 >= budget.max_ms;
        if let Some(e) = embedder {
            self.check_model(e)?;
        }
        let mut stats = UpdateStats::default();
        let mut known: HashMap<String, (i64, i64, String, bool)> = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT path, mtime_ns, size, hash, local_only FROM files")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?;
            for row in rows {
                let (p, v) = row?;
                known.insert(p, v);
            }
        }
        let mut seen = HashSet::new();
        let mut cands = Vec::new();
        let mut flag_updates = Vec::new();
        let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|e| {
            if e.depth() == 0 || !e.file_type().is_dir() {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            !(SKIP_DIRS.contains(&name.as_ref()) || (name == ".maker" && e.depth() == 1))
        });
        for entry in walker {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(relp) = entry.path().strip_prefix(root) else { continue };
            let rel = relp.to_string_lossy().replace('\\', "/");
            if Lang::detect(&rel).is_none() {
                continue;
            }
            stats.scanned += 1;
            if !policy.permits(&rel) {
                stats.denied += 1;
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let Some(c) = Self::candidate(root, &rel, entry.path().to_path_buf(), &meta, policy) else { continue };
            seen.insert(rel.clone());
            match known.get(&rel) {
                Some(k) if k.0 == c.mtime && k.1 == c.size => {
                    stats.unchanged += 1;
                    if k.3 != c.local_only {
                        flag_updates.push((rel, c.local_only));
                    }
                }
                _ => cands.push(c),
            }
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = false;
        for (rel, lo) in &flag_updates {
            self.conn.execute("UPDATE files SET local_only = ?2 WHERE path = ?1", params![rel, lo])?;
            changed = true;
        }
        for rel in known.keys().filter(|k| !seen.contains(*k)) {
            if self.remove_path(rel)? {
                stats.removed += 1;
                changed = true;
            }
        }
        for (n, c) in cands.iter().enumerate() {
            if n >= budget.max_files || over(&t0) {
                stats.pending_files = cands.len() - n;
                break;
            }
            match self.process(c, known.get(&c.rel).map(|k| k.2.as_str()))? {
                Outcome::Indexed => {
                    stats.indexed += 1;
                    changed = true;
                }
                Outcome::Rehashed => stats.rehashed += 1,
                Outcome::Skipped => {
                    stats.skipped += 1;
                    changed = true;
                }
            }
        }
        if changed {
            self.bump_gen()?;
        }
        tx.commit()?;
        if let Some(e) = embedder {
            self.embed_pending(e, None, &budget, &t0, &mut stats)?;
        }
        stats.pending_embed = self.count_unembedded(None)?;
        if stats.pending_files == 0 {
            self.gc_vectors()?;
        }
        stats.complete = stats.pending_files == 0 && (embedder.is_none() || stats.pending_embed == 0);
        stats.elapsed_ms = t0.elapsed().as_millis() as u64;
        Ok(stats)
    }

    /// Re-index one file now (e.g. on save). A path the policy denies, that
    /// no longer exists, or that is in a skipped directory is removed instead.
    /// Embeds that file's new chunks when `embedder` is given.
    pub fn update_file(&self, root: &Path, rel: &str, policy: &Policy, embedder: Option<&dyn Embedder>) -> Result<()> {
        if let Some(e) = embedder {
            self.check_model(e)?;
        }
        let raw = rel.replace('\\', "/");
        let Ok(norm) = policy.check_rel(&raw) else {
            if self.remove_path(raw.trim_start_matches("./"))? {
                self.bump_gen()?;
            }
            return Ok(());
        };
        let skipped_dir = {
            let parts: Vec<&str> = norm.split('/').collect();
            parts[..parts.len() - 1].iter().any(|p| SKIP_DIRS.contains(p)) || parts.first() == Some(&".maker")
        };
        let full = root.join(&norm);
        let meta = fs::symlink_metadata(&full).ok().filter(|m| m.is_file());
        let cand = meta.as_ref().filter(|_| !skipped_dir).and_then(|m| Self::candidate(root, &norm, full.clone(), m, policy));
        let Some(c) = cand else {
            if self.remove_path(&norm)? {
                self.bump_gen()?;
            }
            return Ok(());
        };
        let known: Option<String> =
            self.conn.query_row("SELECT hash FROM files WHERE path = ?1", [&norm], |r| r.get(0)).optional()?;
        let tx = self.conn.unchecked_transaction()?;
        let out = self.process(&c, known.as_deref())?;
        if !matches!(out, Outcome::Rehashed) {
            self.bump_gen()?;
        }
        tx.commit()?;
        if let Some(e) = embedder {
            let fid: Option<i64> = self.conn.query_row("SELECT id FROM files WHERE path = ?1", [&norm], |r| r.get(0)).optional()?;
            if let Some(fid) = fid {
                let mut stats = UpdateStats::default();
                self.embed_pending(e, Some(fid), &UpdateBudget::unlimited(), &Instant::now(), &mut stats)?;
                if let Some(err) = stats.embed_error {
                    return Err(Error::Embed(err));
                }
            }
        }
        Ok(())
    }

    fn count_unembedded(&self, file_id: Option<i64>) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT c.hash) FROM chunks c
             WHERE (?1 IS NULL OR c.file_id = ?1) AND NOT EXISTS (SELECT 1 FROM vectors v WHERE v.hash = c.hash)",
            [file_id],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    fn gc_vectors(&self) -> Result<()> {
        let n = self.conn.execute("DELETE FROM vectors WHERE hash NOT IN (SELECT hash FROM chunks)", [])?;
        if n > 0 {
            self.bump_gen()?;
        }
        Ok(())
    }

    fn embed_pending(
        &self,
        e: &dyn Embedder,
        file_id: Option<i64>,
        budget: &UpdateBudget,
        t0: &Instant,
        stats: &mut UpdateStats,
    ) -> Result<()> {
        let dims = e.dims();
        let model = e.model_id();
        let mut skip: HashSet<String> = HashSet::new();
        loop {
            if stats.embedded >= budget.max_embed || t0.elapsed().as_millis() as u64 >= budget.max_ms {
                break;
            }
            let want = budget.embed_batch.max(1).min(budget.max_embed - stats.embedded);
            let rows: Vec<(String, String)> = {
                let mut st = self.conn.prepare_cached(
                    "SELECT c.hash, c.title, c.text FROM chunks c
                     WHERE (?1 IS NULL OR c.file_id = ?1) AND NOT EXISTS (SELECT 1 FROM vectors v WHERE v.hash = c.hash)
                     GROUP BY c.hash ORDER BY MIN(c.id) LIMIT ?2",
                )?;
                let rows = st.query_map(params![file_id, (want + skip.len()) as i64], |r| {
                    let title: String = r.get(1)?;
                    let text: String = r.get(2)?;
                    let mut t = format!("{title}\n\n{text}");
                    if t.len() > EMBED_TEXT_CHARS {
                        t = t.chars().take(EMBED_TEXT_CHARS).collect();
                    }
                    Ok((r.get::<_, String>(0)?, t))
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().filter(|(h, _)| !skip.contains(h)).take(want).collect()
            };
            if rows.is_empty() {
                break;
            }
            let texts: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();
            let vecs = match e.embed(&texts) {
                Ok(v) => v,
                Err(msg) => {
                    stats.embed_error = Some(msg);
                    break;
                }
            };
            if vecs.len() != rows.len() {
                stats.embed_error = Some(format!("embedder returned {} vectors for {} texts", vecs.len(), rows.len()));
                break;
            }
            if let Some(bad) = vecs.iter().find(|v| v.len() != dims) {
                stats.embed_error = Some(Error::Dims { expected: dims, got: bad.len() }.to_string());
                break;
            }
            let tx = self.conn.unchecked_transaction()?;
            self.conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('model_id', ?1)", [&model])?;
            self.conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('dims', ?1)", [dims.to_string()])?;
            {
                let mut ins = self.conn.prepare_cached("INSERT OR REPLACE INTO vectors(hash, vec) VALUES (?1, ?2)")?;
                for ((h, _), mut v) in rows.iter().zip(vecs) {
                    if v.iter().any(|x| !x.is_finite()) {
                        skip.insert(h.clone());
                        continue;
                    }
                    normalise(&mut v);
                    ins.execute(params![h, vec_to_blob(&v)])?;
                    stats.embedded += 1;
                }
            }
            self.bump_gen()?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Drop all vectors and the stored model id/dims (call when the embedding
    /// model changes; the next `update` with an embedder re-embeds everything).
    pub fn clear_vectors(&self) -> Result<()> {
        self.conn.execute_batch("DELETE FROM vectors; DELETE FROM meta WHERE key IN ('model_id', 'dims');")?;
        self.bump_gen()?;
        *self.cache.borrow_mut() = None;
        Ok(())
    }

    // ------------------------------------------------------------ symbols

    /// Find symbols by name: exact > case-insensitive > same identifier parts
    /// > prefix > camel/snake part prefixes > substring > fuzzy (edit distance).
    pub fn symbols(&self, query: &str, kind: Option<SymKind>, limit: usize) -> Result<Vec<Symbol>> {
        let q = query.trim().trim_matches('`').trim_end_matches("()");
        if q.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let q_lc = q.to_lowercase();
        let qparts = lex::split_ident(q);
        let qnorm = qparts.join("");
        let mut sql = format!(
            "SELECT {SYM_COLS} FROM symbols s JOIN files f ON f.id = s.file_id
             WHERE (s.name_lc LIKE ?1 ESCAPE '\\' OR s.norm LIKE ?2 ESCAPE '\\'"
        );
        let mut args: Vec<String> = vec![format!("%{}%", like_escape(&q_lc)), format!("%{}%", like_escape(&qnorm))];
        if qparts.len() > 1 {
            let conds: Vec<String> = qparts
                .iter()
                .map(|p| {
                    args.push(format!("%{}%", like_escape(p)));
                    format!("s.norm LIKE ?{} ESCAPE '\\'", args.len())
                })
                .collect();
            sql.push_str(&format!(" OR ({})", conds.join(" AND ")));
        }
        sql.push(')');
        if let Some(k) = kind {
            args.push(k.as_str().to_string());
            sql.push_str(&format!(" AND s.kind = ?{}", args.len()));
        }
        sql.push_str(" LIMIT 5000");
        let mut found: Vec<(u8, usize, Symbol)> = Vec::new();
        {
            let mut st = self.conn.prepare(&sql)?;
            let rows = st.query_map(params_from_iter(args.iter()), row_symbol)?;
            for s in rows {
                let s = s?;
                if let Some(t) = name_tier(&s.name, q, &q_lc, &qparts, &qnorm) {
                    found.push((t, 0, s));
                }
            }
        }
        if found.len() < limit {
            let max_d = (q_lc.chars().count() / 4).clamp(1, 3);
            let len = q_lc.chars().count() as i64;
            let mut names: Vec<(String, usize)> = Vec::new();
            {
                let mut st = self.conn.prepare_cached(
                    "SELECT DISTINCT name_lc FROM symbols WHERE length(name_lc) BETWEEN ?1 AND ?2 AND (?3 IS NULL OR kind = ?3)",
                )?;
                let rows = st.query_map(params![len - max_d as i64, len + max_d as i64, kind.map(|k| k.as_str())], |r| r.get::<_, String>(0))?;
                for n in rows {
                    let n = n?;
                    let d = lex::edit_distance(&n, &q_lc, max_d);
                    if d <= max_d && !found.iter().any(|f| f.2.name.to_lowercase() == n) {
                        names.push((n, d));
                    }
                }
            }
            names.sort_by_key(|n| n.1);
            names.truncate(limit * 2);
            let mut st = self.conn.prepare_cached(&format!(
                "SELECT {SYM_COLS} FROM symbols s JOIN files f ON f.id = s.file_id WHERE s.name_lc = ?1 AND (?2 IS NULL OR s.kind = ?2)"
            ))?;
            for (n, d) in names {
                let rows = st.query_map(params![n, kind.map(|k| k.as_str())], row_symbol)?;
                for s in rows {
                    found.push((7, d, s?));
                }
            }
        }
        found.sort_by(|a, b| {
            (a.0, a.1, a.2.decl_only, a.2.kind.rank(), a.2.name.len(), &a.2.file, a.2.line)
                .cmp(&(b.0, b.1, b.2.decl_only, b.2.kind.rank(), b.2.name.len(), &b.2.file, b.2.line))
        });
        Ok(found.into_iter().take(limit).map(|f| f.2).collect())
    }

    /// Definitions of `name` (`Class::method` / `Class.method` narrows by
    /// container). Prototypes are returned only when no definition exists.
    pub fn definition(&self, name: &str) -> Result<Vec<Symbol>> {
        let name = name.trim().trim_matches('`').trim_end_matches("()");
        let (container, base) = match name.rsplit_once("::").or_else(|| name.rsplit_once('.')) {
            Some((c, b)) if !c.is_empty() && !b.is_empty() && !c.contains(' ') => (Some(c), b),
            _ => (None, name),
        };
        let fetch = |col: &str, val: String| -> Result<Vec<Symbol>> {
            let mut st = self.conn.prepare_cached(&format!(
                "SELECT {SYM_COLS} FROM symbols s JOIN files f ON f.id = s.file_id
                 WHERE s.{col} = ?1 AND s.kind NOT IN ('tag', 'task')
                   AND (?2 IS NULL OR s.container = ?2 OR s.container LIKE '%' || ?2)
                 ORDER BY s.decl_only, f.path, s.line"
            ))?;
            let rows = st.query_map(params![val, container], row_symbol)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let mut v = fetch("name", base.to_string())?;
        if v.is_empty() {
            v = fetch("name_lc", base.to_lowercase())?;
        }
        v.sort_by_key(|s| (s.decl_only, s.kind.rank(), s.file.clone(), s.line));
        if v.iter().any(|s| !s.decl_only) {
            v.retain(|s| !s.decl_only);
        }
        Ok(v)
    }

    /// Word-boundary occurrences of `name` (comments and strings ignored in
    /// code), excluding the lines where it is defined or declared.
    pub fn references(&self, name: &str, limit: usize) -> Result<Vec<Ref>> {
        let name = name.trim().trim_matches('`').trim_end_matches("()");
        if name.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let word = regex::Regex::new(&format!(r"(?:^|[^\w$]){}(?:$|[^\w$])", regex::escape(name)))
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        let files: Vec<(i64, String, String, String, bool)> = {
            let mut st = self.conn.prepare_cached(
                "SELECT id, path, content, lang, local_only FROM files
                 WHERE content IS NOT NULL AND instr(content, ?1) > 0 ORDER BY path",
            )?;
            let rows = st.query_map([name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::new();
        for (fid, path, content, lang, local_only) in files {
            let lang = Lang::parse(&lang).unwrap_or(Lang::Text);
            let scan = lex::strip(&content, lang.family());
            let def_lines: HashSet<u32> = {
                let mut st = self.conn.prepare_cached("SELECT line FROM symbols WHERE file_id = ?1 AND name = ?2")?;
                let rows = st.query_map(params![fid, name], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let scopes: Vec<(u32, u32, String, u8)> = {
                let mut st = self.conn.prepare_cached(
                    "SELECT line, end_line, name, container, kind FROM symbols
                     WHERE file_id = ?1 AND end_line > line AND kind IN ('function','method','module','class','struct','heading')",
                )?;
                let rows = st.query_map([fid], |r| {
                    let kind: String = r.get(4)?;
                    let name: String = r.get(2)?;
                    let container: Option<String> = r.get(3)?;
                    let q = match (kind.as_str(), container) {
                        ("method", Some(c)) => format!("{c}::{name}"),
                        _ => name,
                    };
                    let pri = match kind.as_str() {
                        "function" | "method" => 0,
                        "module" | "heading" => 1,
                        _ => 2,
                    };
                    Ok((r.get(0)?, r.get(1)?, q, pri))
                })?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let src_lines: Vec<&str> = content.split('\n').collect();
            for (k, sl) in scan.split('\n').enumerate() {
                let line = k as u32 + 1;
                if !sl.contains(name) || def_lines.contains(&line) || !word.is_match(sl) {
                    continue;
                }
                let container = scopes
                    .iter()
                    .filter(|s| s.0 <= line && line <= s.1)
                    .min_by_key(|s| (s.3, s.1 - s.0))
                    .map(|s| s.2.clone());
                let text: String = src_lines.get(k).unwrap_or(&"").trim().chars().take(200).collect();
                out.push(Ref { file: path.clone(), line, text, container, local_only });
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// All symbols of one file, in line order.
    pub fn outline(&self, rel: &str) -> Result<Vec<Symbol>> {
        let rel = rel.replace('\\', "/");
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {SYM_COLS} FROM symbols s JOIN files f ON f.id = s.file_id WHERE f.path = ?1 ORDER BY s.line, s.id"
        ))?;
        let rows = st.query_map([rel.trim_start_matches("./")], row_symbol)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ------------------------------------------------------------ search

    fn ensure_cache(&self) -> Result<()> {
        let gen = self.gen()?;
        if self.cache.borrow().as_ref().is_some_and(|c| c.gen == gen) {
            return Ok(());
        }
        let dims = self.model()?.map_or(0, |m| m.1);
        let mut c = VecCache { gen, dims, ids: Vec::new(), file_ix: Vec::new(), paths: Vec::new(), data: Vec::new() };
        let mut st = self.conn.prepare(
            "SELECT c.id, f.path, f.lang, f.local_only, v.vec FROM chunks c
             JOIN files f ON f.id = c.file_id JOIN vectors v ON v.hash = c.hash ORDER BY f.path, c.id",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let Ok(blob) = r.get_ref(4)?.as_blob() else { continue };
            if dims == 0 || blob.len() != dims * 4 {
                continue;
            }
            let path: String = r.get(1)?;
            if c.paths.last().is_none_or(|p| p.0 != path) {
                c.paths.push((path, r.get(2)?, r.get(3)?));
            }
            c.ids.push(r.get(0)?);
            c.file_ix.push((c.paths.len() - 1) as u32);
            blob_into(blob, &mut c.data);
        }
        *self.cache.borrow_mut() = Some(c);
        Ok(())
    }

    fn semantic_ids(&self, query_vec: &[f32], k: usize, filter: &Filter) -> Result<Vec<(i64, f32)>> {
        let Some((_, dims)) = self.model()? else { return Ok(Vec::new()) };
        if query_vec.len() != dims {
            return Err(Error::Dims { expected: dims, got: query_vec.len() });
        }
        let mut q = query_vec.to_vec();
        normalise(&mut q);
        self.ensure_cache()?;
        let cache = self.cache.borrow();
        let Some(c) = cache.as_ref().filter(|c| c.dims == dims) else { return Ok(Vec::new()) };
        let ok_file: Vec<bool> = c.paths.iter().map(|(p, l, lo)| filter.accepts(p, l, *lo)).collect();
        let mut scored: Vec<(f32, u32)> = Vec::with_capacity(c.ids.len());
        for (row, v) in c.data.chunks_exact(dims).enumerate() {
            if !ok_file[c.file_ix[row] as usize] {
                continue;
            }
            let s: f32 = v.iter().zip(&q).map(|(a, b)| a * b).sum();
            scored.push((s, row as u32));
        }
        let by_score = |a: &(f32, u32), b: &(f32, u32)| b.0.total_cmp(&a.0);
        if scored.len() > k && k > 0 {
            scored.select_nth_unstable_by(k - 1, by_score);
            scored.truncate(k);
        }
        scored.sort_by(by_score);
        Ok(scored.into_iter().take(k).map(|(s, row)| (c.ids[row as usize], s)).collect())
    }

    fn hits(&self, scored: &[(i64, f32)]) -> Result<Vec<ChunkHit>> {
        let mut st = self.conn.prepare_cached(
            "SELECT f.path, c.start_line, c.end_line, c.title, c.text, f.local_only
             FROM chunks c JOIN files f ON f.id = c.file_id WHERE c.id = ?1",
        )?;
        let mut out = Vec::with_capacity(scored.len());
        for &(id, score) in scored {
            let h = st
                .query_row([id], |r| {
                    Ok(ChunkHit {
                        file: r.get(0)?,
                        start_line: r.get(1)?,
                        end_line: r.get(2)?,
                        title: r.get(3)?,
                        text: r.get(4)?,
                        score,
                        local_only: r.get(5)?,
                    })
                })
                .optional()?;
            out.extend(h);
        }
        Ok(out)
    }

    /// Cosine similarity over stored vectors (brute force; see crate docs for limits).
    /// Returns nothing when no vectors exist; errors when dims differ from the index.
    pub fn semantic(&self, query_vec: &[f32], limit: usize, filter: Filter) -> Result<Vec<ChunkHit>> {
        let ids = self.semantic_ids(query_vec, limit, &filter)?;
        self.hits(&ids)
    }

    fn keyword_ids(&self, query: &str, k: usize, filter: &Filter) -> Result<Vec<(i64, f32)>> {
        let Some(m) = fts_query(query) else { return Ok(Vec::new()) };
        let mut sql = String::from(
            "SELECT c.id, bm25(chunks_fts, 4.0, 1.0, 0.5) AS r FROM chunks_fts
             JOIN chunks c ON c.id = chunks_fts.rowid JOIN files f ON f.id = c.file_id
             WHERE chunks_fts MATCH ?1",
        );
        let mut args: Vec<String> = vec![m];
        if let Some(p) = &filter.path_prefix {
            args.push(format!("{}%", like_escape(p)));
            sql.push_str(&format!(" AND f.path LIKE ?{} ESCAPE '\\'", args.len()));
        }
        if filter.exclude_local_only {
            sql.push_str(" AND f.local_only = 0");
        }
        if !filter.langs.is_empty() {
            let ph: Vec<String> = filter
                .langs
                .iter()
                .map(|l| {
                    args.push(l.clone());
                    format!("?{}", args.len())
                })
                .collect();
            sql.push_str(&format!(" AND f.lang IN ({})", ph.join(",")));
        }
        sql.push_str(&format!(" ORDER BY r LIMIT {k}"));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args.iter()), |r| Ok((r.get::<_, i64>(0)?, -(r.get::<_, f64>(1)? as f32))))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Keyword-only search (SQLite FTS5, BM25); `score` is the negated BM25 rank.
    pub fn keyword(&self, query: &str, limit: usize, filter: Filter) -> Result<Vec<ChunkHit>> {
        let ids = self.keyword_ids(query, limit, &filter)?;
        self.hits(&ids)
    }

    /// Keyword (BM25) and semantic results fused by reciprocal rank fusion
    /// (k = 60). Without `query_vec`, or with no stored vectors, it is
    /// keyword-only.
    pub fn hybrid(&self, query: &str, query_vec: Option<&[f32]>, limit: usize, filter: Filter) -> Result<Vec<ChunkHit>> {
        const RRF_K: f32 = 60.0;
        let depth = (limit * 4).max(40);
        let kw = self.keyword_ids(query, depth, &filter)?;
        let sem = match query_vec {
            Some(v) => self.semantic_ids(v, depth, &filter)?,
            None => Vec::new(),
        };
        let mut fused: HashMap<i64, f32> = HashMap::new();
        for list in [&kw, &sem] {
            for (rank, (id, _)) in list.iter().enumerate() {
                *fused.entry(*id).or_default() += 1.0 / (RRF_K + rank as f32 + 1.0);
            }
        }
        let mut v: Vec<(i64, f32)> = fused.into_iter().collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(limit);
        self.hits(&v)
    }

    pub fn stats(&self) -> Result<IndexStats> {
        let count = |sql: &str| -> Result<usize> { Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize) };
        let model = self.model()?;
        let size = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut wal = self.path.clone().into_os_string();
        wal.push("-wal");
        Ok(IndexStats {
            files: count("SELECT COUNT(*) FROM files WHERE content IS NOT NULL")?,
            symbols: count("SELECT COUNT(*) FROM symbols")?,
            chunks: count("SELECT COUNT(*) FROM chunks")?,
            embedded_chunks: count("SELECT COUNT(*) FROM chunks c WHERE EXISTS (SELECT 1 FROM vectors v WHERE v.hash = c.hash)")?,
            model_id: model.as_ref().map(|m| m.0.clone()),
            dims: model.map(|m| m.1),
            db_bytes: size(&self.path) + size(Path::new(&wal)),
        })
    }
}

/// Match tier of `name` for `q` (lower is better), or `None`.
fn name_tier(name: &str, q: &str, q_lc: &str, qparts: &[String], qnorm: &str) -> Option<u8> {
    if name == q {
        return Some(0);
    }
    let n_lc = name.to_lowercase();
    if n_lc == q_lc {
        return Some(1);
    }
    let nparts = lex::split_ident(name);
    let nnorm = nparts.join("");
    if !qnorm.is_empty() && nnorm == qnorm {
        return Some(2);
    }
    if name.starts_with(q) {
        return Some(3);
    }
    if n_lc.starts_with(q_lc) || (!qnorm.is_empty() && nnorm.starts_with(qnorm)) {
        return Some(4);
    }
    if !qparts.is_empty() && qparts.iter().all(|qp| nparts.iter().any(|np| np.starts_with(qp.as_str()))) {
        return Some(5);
    }
    if n_lc.contains(q_lc) || (!qnorm.is_empty() && nnorm.contains(qnorm)) {
        return Some(6);
    }
    None
}
