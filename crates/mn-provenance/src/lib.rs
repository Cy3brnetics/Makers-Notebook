//! BLADE agent provenance: models and agents sign what they do, so each one
//! knows, by cryptography rather than anything written in the code, which
//! agent did what.
//!
//! * [`identity`]: one Ed25519 key per agent (local engine models, cluster
//!   models, cloud models, Claude Code, Antigravity, Codex, the assistant
//!   persona, flows, and the human using the app). Private keys stay in the
//!   app's data folder, encrypted with `mn-keyvault`; public cards are
//!   published to `<project>/.maker/agents/allowed_signers` (OpenSSH format,
//!   namespace `mn-agent`).
//! * [`ledger`]: chat replies, tool actions, file edits, plan operations and
//!   run summaries become canonical-JSON records, SSHSIG-signed by the agent
//!   and hash-chained in `<project>/.maker/provenance/ledger.jsonl`, with the
//!   head saved in the app's data folder to catch truncation. Records hold
//!   hashes, ranges and ids, never the text or code itself, and **nothing is
//!   ever written into source files**.
//! * [`attr`] + [`Provenance::who_changed`]: git blame combined with the
//!   ledger answers "who changed these lines", including uncommitted edits;
//!   [`Provenance::attribution_context`] renders it compactly for a model.
//! * [`Provenance::commit_as`] / [`Provenance::verify_commit`]: agent commits
//!   are SSH-signed with the agent's key and carry `Agent-Id`/`Model`/`Run`
//!   trailers; verification checks the signature and that every changed hunk
//!   is covered by the claimed agent's (or the human's) signed edit records.
//!
//! See `docs/provenance.md` for formats and the integration guide.

pub mod attr;
mod blame;
pub mod canonical;
mod commit;
pub mod identity;
pub mod ledger;

pub use attr::{BlobRef, HunkRec};
pub use blame::{Attribution, How, Span};
pub use canonical::{canonical, hash_value, sha256_hex};
pub use commit::{agent_email, trailers, CommitReport, CommitSig, FileCheck, HunkCheck, HunkStatus, Issue, IssueCode, RangeReport, Severity, SigState};
pub use identity::{
    card_block, load_registry, parse_cards, upsert_card, AgentKind, AgentSpec, Agents, IdentityCard, KeySource, Signer, TrustSet, TrustedKey, AGENTS_FILE, NAMESPACE,
};
pub use ledger::{Entry, LedgerCheck, LedgerIssue, LedgerProblem, LedgerReport, GENESIS, LEDGER_FILE};

use attr::EditRec;
use git2::Repository;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ProvError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("git: {0}")]
    Git(#[from] git2::Error),
    #[error("agent keyring: {0}")]
    Vault(#[from] mn_keyvault::VaultError),
    #[error("{0}")]
    Key(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the provenance ledger failed its integrity check: {0}")]
    Damaged(String),
    #[error("nothing changed")]
    NoChange,
    #[error("{0} not found")]
    NotFound(String),
}

pub type Result<T> = std::result::Result<T, ProvError>;

/// Project paths that belong to provenance. Tools and agents must never
/// write them: the app's own tools already refuse `.maker/**`; external agent
/// CLIs need a deny rule (see `docs/provenance.md`).
pub const PROTECTED_PATHS: [&str; 2] = [".maker/provenance", ".maker/agents"];

/// `rel` (project-relative, `/` separators) is inside [`PROTECTED_PATHS`].
pub fn is_protected_path(rel: &str) -> bool {
    let r = rel.trim_start_matches("./").to_ascii_lowercase();
    PROTECTED_PATHS.iter().any(|p| r == *p || r.starts_with(&format!("{p}/")))
}

/// A finished run, for [`Provenance::sign_run`]. Only a hash of `summary` is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub ok: bool,
    pub summary: String,
    pub files: Vec<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_microusd: Option<u64>,
}

/// One record's signed bytes and signature, for checking with `ssh-keygen -Y verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedExport {
    pub seq: u64,
    pub agent_id: String,
    /// Canonical JSON of the record without `hash` and `sig`.
    pub payload: Vec<u8>,
    /// SSHSIG, PEM armour.
    pub sig: String,
}

/// Result of [`Provenance::verify_message`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MessageCheck {
    Valid { agent_id: String, display_name: String, source: KeySource },
    UnknownKey { fingerprint: String },
    Invalid { reason: String },
}

/// Verified edit records by path, and the edit records that failed checks.
pub(crate) struct Records {
    pub by_path: HashMap<String, Vec<EditRec>>,
    /// `(seq, path, why)`.
    pub invalid: Vec<(u64, Option<String>, String)>,
}

/// Provenance for one project.
#[derive(Debug)]
pub struct Provenance {
    root: PathBuf,
    state: PathBuf,
    key: String,
    ledger: ledger::Ledger,
    startup: LedgerCheck,
    store_blobs: bool,
}

impl Provenance {
    /// Open the project's ledger. `state_dir` is the app-data folder holding
    /// the agent registry and the saved ledger heads (the same folder given
    /// to [`Agents::open`]). A damaged or truncated ledger is reported in
    /// [`Provenance::startup`] and blocks appends until [`Provenance::quarantine`].
    pub fn open(root: &Path, state_dir: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let key = root.to_string_lossy().into_owned();
        let path = root.join(LEDGER_FILE);
        let saved = ledger::saved_head(state_dir, &key)?;
        let (ledger, startup) = match ledger::Ledger::open(&path) {
            Err(problem) => (ledger::Ledger::empty(&path), LedgerCheck { ok: false, entries: 0, head: GENESIS.into(), error: Some(problem) }),
            Ok(l) => {
                let text = ledger::read_text(&path)?;
                let (error, note) = match &saved {
                    // Records past the saved head (a write interrupted before the
                    // head was saved) are fine: they still need valid signatures.
                    Some(s) if !ledger::contains_head(&text, s.seq, &s.head) => (
                        Some(format!(
                            "the ledger ({} records) no longer contains the head saved in app data (record {}): records were removed from the end or the file was replaced",
                            l.seq, s.seq
                        )),
                        None,
                    ),
                    Some(s) if s.seq < l.seq => (None, Some(format!("{} record(s) after the last saved head were accepted", l.seq - s.seq))),
                    Some(_) => (None, None),
                    None if l.seq > 0 => (None, Some("no head saved on this machine yet; the ledger is trusted as found".to_string())),
                    None => (None, None),
                };
                let check = LedgerCheck { ok: error.is_none(), entries: l.seq as usize, head: l.head.clone(), error: error.or(note) };
                (l, check)
            }
        };
        let p = Provenance { root, state: state_dir.to_path_buf(), key, ledger, startup, store_blobs: true };
        if p.startup.ok && p.ledger.seq > 0 && saved.as_ref().is_none_or(|s| s.head != p.ledger.head) {
            ledger::save_head(&p.state, &p.key, p.ledger.seq, &p.ledger.head)?;
        }
        Ok(p)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The integrity check made by [`Provenance::open`].
    pub fn startup(&self) -> &LedgerCheck {
        &self.startup
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.root.join(LEDGER_FILE)
    }

    /// Keep the before/after contents of signed edits as loose blobs in the
    /// project's git object store (default on). They make tampering checks
    /// line-exact until `git gc` prunes them; nothing enters the working tree
    /// or any ref.
    pub fn set_store_blobs(&mut self, on: bool) {
        self.store_blobs = on;
    }

    /// Keys that count here: this machine's registry, the project's published
    /// agents and the project's people (`.maker/allowed_signers`).
    pub fn trust(&self) -> Result<TrustSet> {
        let mut t = TrustSet::from_registry(&load_registry(&self.state)?);
        t.add_published(&ledger::read_text(&self.root.join(AGENTS_FILE))?);
        t.add_humans(&ledger::read_text(&self.root.join(mn_keys::ALLOWED_SIGNERS))?);
        Ok(t)
    }

    /// Publish a card to `.maker/agents/allowed_signers` (no write when it is
    /// already there). Refuses a key this machine's registry does not have
    /// for that agent.
    pub fn publish(&self, card: &IdentityCard) -> Result<bool> {
        if let Some(reg) = load_registry(&self.state)?.into_iter().find(|c| c.agent_id == card.agent_id) {
            if reg.pubkey != card.pubkey {
                return Err(ProvError::Key(format!("{} has a different key on this machine; refusing to publish {}", card.agent_id, card.fingerprint)));
            }
        }
        let path = self.root.join(AGENTS_FILE);
        match upsert_card(&ledger::read_text(&path)?, card) {
            None => Ok(false),
            Some(text) => {
                write_atomic(&path, text.as_bytes())?;
                Ok(true)
            }
        }
    }

    fn append(&mut self, s: &Signer, run: Option<&str>, kind: &str, body: Value) -> Result<Entry> {
        if !self.startup.ok {
            return Err(ProvError::Damaged(self.startup.error.clone().unwrap_or_default()));
        }
        self.publish(s.card())?;
        let e = match self.ledger.append(s, run, kind, body, now_ms()) {
            Ok(e) => e,
            Err(ProvError::Damaged(why)) => {
                self.startup = LedgerCheck { ok: false, entries: self.ledger.seq as usize, head: self.ledger.head.clone(), error: Some(why.clone()) };
                return Err(ProvError::Damaged(why));
            }
            Err(e) => return Err(e),
        };
        ledger::save_head(&self.state, &self.key, e.seq, &e.hash)?;
        self.startup.entries = e.seq as usize;
        self.startup.head = e.hash.clone();
        Ok(e)
    }

    /// A chat reply: the hash of the message text (the text is not kept).
    pub fn sign_chat(&mut self, s: &Signer, run: Option<&str>, thread: &str, message_id: &str, text: &str) -> Result<Entry> {
        let body = json!({ "thread": thread, "message": message_id, "sha256": sha256_hex(text.as_bytes()), "chars": text.chars().count() });
        self.append(s, run, "chat", body)
    }

    /// A tool call: tool name, hash of the canonical arguments, hash of the
    /// result as returned, and the gate's verdict (`allowed`, `approved`, `refused`, …).
    pub fn sign_action(&mut self, s: &Signer, run: Option<&str>, tool: &str, args: &Value, result: Option<&[u8]>, verdict: &str) -> Result<Entry> {
        let body = json!({ "tool": tool, "args_sha256": hash_value(args), "result_sha256": result.map(sha256_hex), "verdict": verdict });
        self.append(s, run, "action", body)
    }

    /// A file edit (`None` = the file did not exist / was deleted): blob ids
    /// (git SHA-1 and SHA-256) before and after, and the zero-context hunks
    /// with hashes of the removed and added lines. Errors with
    /// [`ProvError::NoChange`] when before and after are identical.
    pub fn sign_edit(&mut self, s: &Signer, run: Option<&str>, path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> Result<Entry> {
        let rel = normalize_rel(path)?;
        if is_protected_path(&rel) {
            return Err(ProvError::Invalid(format!("{rel} belongs to provenance and is not an edit to sign")));
        }
        let (b, a) = (before.map(BlobRef::of), after.map(BlobRef::of));
        if b == a {
            return Err(ProvError::NoChange);
        }
        let d = attr::diff_bytes(before.unwrap_or(&[]), after.unwrap_or(&[]))?;
        if self.store_blobs {
            if let Ok(repo) = Repository::open(&self.root) {
                for content in [before, after].into_iter().flatten() {
                    let _ = repo.blob(content);
                }
            }
        }
        let body = json!({ "path": rel, "before": b, "after": a, "binary": d.binary, "hunks": d.hunks });
        self.append(s, run, "edit", body)
    }

    /// A plan operation: plan id, the op's name (`op` field) and the hash of the canonical op.
    pub fn sign_plan(&mut self, s: &Signer, run: Option<&str>, plan: &str, op: &Value) -> Result<Entry> {
        let body = json!({ "plan": plan, "op": op.get("op").and_then(Value::as_str), "op_sha256": hash_value(op) });
        self.append(s, run, "plan", body)
    }

    /// A run summary (hash of the summary text, the files changed, token counts).
    pub fn sign_run(&mut self, s: &Signer, run: &str, summary: &RunSummary) -> Result<Entry> {
        let body = json!({
            "ok": summary.ok,
            "summary_sha256": sha256_hex(summary.summary.as_bytes()),
            "files": summary.files,
            "tokens_in": summary.tokens_in,
            "tokens_out": summary.tokens_out,
            "cost_microusd": summary.cost_microusd,
        });
        self.append(s, Some(run), "run", body)
    }

    /// All records as stored (unchecked; see [`Provenance::verify_ledger`]).
    pub fn entries(&self) -> Result<Vec<Entry>> {
        ledger::parse_entries(&ledger::read_text(&self.ledger_path())?)
    }

    /// Chain, hashes, every signature against the trusted keys, and the saved head.
    pub fn verify_ledger(&self) -> Result<LedgerReport> {
        let text = ledger::read_text(&self.ledger_path())?;
        let mut rep = ledger::verify_text(&text, &self.trust()?);
        if let Some(s) = ledger::saved_head(&self.state, &self.key)? {
            if !ledger::contains_head(&text, s.seq, &s.head) {
                rep.problems.push(LedgerProblem {
                    seq: None,
                    line: None,
                    code: LedgerIssue::HeadMismatch,
                    message: format!("the ledger has {} records and no longer contains record {} saved as its head in app data", rep.entries, s.seq),
                });
                rep.ok = false;
            }
        }
        Ok(rep)
    }

    /// The exact signed bytes and signature of record `seq`.
    pub fn export_signed(&self, seq: u64) -> Result<SignedExport> {
        let text = ledger::read_text(&self.ledger_path())?;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line)?;
            if v.get("seq").and_then(Value::as_u64) == Some(seq) {
                let e: Entry = serde_json::from_value(v.clone())?;
                return Ok(SignedExport { seq, agent_id: e.agent, payload: ledger::signed_payload(&v)?.into_bytes(), sig: e.sig });
            }
        }
        Err(ProvError::NotFound(format!("ledger record {seq}")))
    }

    /// Move a damaged ledger aside (kept as evidence) and start a new one.
    pub fn quarantine(&mut self) -> Result<PathBuf> {
        let path = self.ledger_path();
        let stamp = mn_keys::stamp(now_secs());
        let mut kept = path.with_file_name(format!("ledger.{stamp}.quarantined.jsonl"));
        let mut n = 1;
        while kept.exists() {
            kept = path.with_file_name(format!("ledger.{stamp}-{n}.quarantined.jsonl"));
            n += 1;
        }
        if path.exists() {
            std::fs::rename(&path, &kept)?;
        } else {
            write_atomic(&kept, b"")?;
        }
        self.ledger = ledger::Ledger::empty(&path);
        ledger::save_head(&self.state, &self.key, 0, GENESIS)?;
        self.startup = LedgerCheck { ok: true, entries: 0, head: GENESIS.into(), error: Some(format!("the previous ledger was kept at {}", kept.display())) };
        Ok(kept)
    }

    /// Check a message signed with [`Signer::sign_message`].
    pub fn verify_message(&self, sig: &str, data: &[u8]) -> MessageCheck {
        use mn_keys::ssh_key::{PublicKey, SshSig};
        let trust = match self.trust() {
            Ok(t) => t,
            Err(e) => return MessageCheck::Invalid { reason: e.to_string() },
        };
        let Ok(s) = SshSig::from_pem(sig.trim()) else {
            return MessageCheck::Invalid { reason: "not an SSH signature".into() };
        };
        if s.namespace() != NAMESPACE {
            return MessageCheck::Invalid { reason: format!("signed for namespace \"{}\"", s.namespace()) };
        }
        let key = PublicKey::from(s.public_key().clone());
        if key.verify(NAMESPACE, data, &s).is_err() {
            return MessageCheck::Invalid { reason: "the signature does not match the message".into() };
        }
        match trust.agent_for_key(&key) {
            Some(k) => MessageCheck::Valid { agent_id: k.agent_id.clone(), display_name: trust.display_name(&k.agent_id), source: k.source },
            None => MessageCheck::UnknownKey { fingerprint: mn_keys::sign::fingerprint(&key) },
        }
    }

    /// Valid edit records (signature, key, and hunks matching the stored
    /// contents when those are available), grouped by path.
    pub(crate) fn edit_records(&self, trust: &TrustSet, repo: Option<&Repository>) -> Result<Records> {
        let text = ledger::read_text(&self.ledger_path())?;
        let fetch = fetcher(repo);
        let mut out = Records { by_path: HashMap::new(), invalid: Vec::new() };
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if v.get("kind").and_then(Value::as_str) != Some("edit") {
                continue;
            }
            let seq = v.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let path = v.pointer("/body/path").and_then(Value::as_str).map(str::to_string);
            let e = match ledger::check_entry(&v, trust) {
                Ok(e) => e,
                Err((_, why)) => {
                    out.invalid.push((seq, path, why));
                    continue;
                }
            };
            let Some(r) = edit_rec(&e) else {
                out.invalid.push((seq, path, "malformed edit record".into()));
                continue;
            };
            if validate_hunks(&r, &fetch) == Some(false) {
                out.invalid.push((seq, path, "its hunks or hashes do not match the recorded contents".into()));
                continue;
            }
            out.by_path.entry(r.path.clone()).or_default().push(r);
        }
        Ok(out)
    }
}

fn edit_rec(e: &Entry) -> Option<EditRec> {
    let b = &e.body;
    let blob = |k: &str| -> Option<Option<BlobRef>> {
        match b.get(k) {
            None | Some(Value::Null) => Some(None),
            Some(v) => serde_json::from_value(v.clone()).ok().map(Some),
        }
    };
    Some(EditRec {
        seq: e.seq,
        agent: e.agent.clone(),
        run: e.run.clone(),
        path: normalize_rel(b.get("path")?.as_str()?).ok()?,
        before: blob("before")?,
        after: blob("after")?,
        binary: b.get("binary").and_then(Value::as_bool).unwrap_or(false),
        hunks: serde_json::from_value(b.get("hunks").cloned().unwrap_or(Value::Array(vec![]))).ok()?,
    })
}

/// `Some(false)` when stored contents contradict the record; `None` when they are not available.
fn validate_hunks(r: &EditRec, fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<bool> {
    let content = |b: &Option<BlobRef>| -> Option<Vec<u8>> {
        match b {
            None => Some(Vec::new()),
            Some(b) => fetch(&b.git),
        }
    };
    let (before, after) = (content(&r.before)?, content(&r.after)?);
    for (blob, bytes) in [(&r.before, &before), (&r.after, &after)] {
        if let Some(b) = blob {
            if b.sha256 != sha256_hex(bytes) || b.size != bytes.len() as u64 {
                return Some(false);
            }
        }
    }
    let d = attr::diff_bytes(&before, &after).ok()?;
    Some(d.binary == r.binary && d.hunks == r.hunks)
}

/// Blob contents from the project's git object store, checked against their id.
pub(crate) fn fetcher(repo: Option<&Repository>) -> impl Fn(&str) -> Option<Vec<u8>> + '_ {
    move |id: &str| {
        let repo = repo?;
        let blob = repo.find_blob(git2::Oid::from_str(id).ok()?).ok()?;
        let c = blob.content();
        (attr::git_blob_id(c) == id).then(|| c.to_vec())
    }
}

/// A clean project-relative path with `/` separators.
pub(crate) fn normalize_rel(path: &str) -> Result<String> {
    let p = path.trim().replace('\\', "/");
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    if p.starts_with('/') || parts.is_empty() || parts.iter().any(|s| *s == ".." || s.contains('\0')) || p.contains(':') && p.chars().nth(1) == Some(':') {
        return Err(ProvError::Invalid(format!("{path:?} is not a project-relative path")));
    }
    Ok(parts.join("/"))
}

/// Write a file through a temporary sibling and a rename.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) fn now_secs() -> u64 {
    now_ms() / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(normalize_rel("./src//a.c").unwrap(), "src/a.c");
        assert_eq!(normalize_rel("src\\b.c").unwrap(), "src/b.c");
        for bad in ["/etc/passwd", "../x", "a/../../b", "", "C:/x"] {
            assert!(normalize_rel(bad).is_err(), "{bad}");
        }
        assert!(is_protected_path(".maker/provenance/ledger.jsonl"));
        assert!(is_protected_path(".maker/agents/allowed_signers"));
        assert!(!is_protected_path(".maker/config.json"));
        assert!(!is_protected_path("src/.maker/agents.c"));
    }
}
