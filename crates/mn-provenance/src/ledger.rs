//! The append-only, hash-chained, signed ledger:
//! `<project>/.maker/provenance/ledger.jsonl`, one record per line.
//!
//! ```json
//! {"v":1,"seq":7,"prev":"<hash of record 6>","at":1795050301123,
//!  "agent":"local/Qwen3.5-2B:UD-Q4_K_XL","key":"SHA256:…","run":"r12",
//!  "kind":"edit","body":{…},"hash":"<sha256>","sig":"-----BEGIN SSH SIGNATURE-----…"}
//! ```
//!
//! `hash` is the SHA-256 of the record's canonical JSON without `hash` and
//! `sig` ([`crate::canonical`]); `sig` is an OpenSSH SSHSIG over those same
//! bytes in namespace `mn-agent`, made with the agent's key. Every record
//! names the previous record's hash, so edits, insertions, removals and
//! reordering break the chain; removing records from the end is caught by
//! comparing with the head saved in the app's data folder (`heads.json`).

use crate::canonical::{canonical, sha256_hex};
use crate::identity::{Signer, TrustSet, NAMESPACE};
use crate::{ProvError, Result};
use mn_keys::ssh_key::{PublicKey, SshSig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Project-relative ledger location.
pub const LEDGER_FILE: &str = ".maker/provenance/ledger.jsonl";
/// `prev` of the first record.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// Record format version.
pub const LEDGER_VERSION: u32 = 1;
/// Saved ledger heads, in the app's data folder.
pub const HEADS_FILE: &str = "heads.json";

/// One ledger record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub v: u32,
    pub seq: u64,
    pub prev: String,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub agent: String,
    /// Fingerprint of the signing key.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// `chat` | `action` | `edit` | `plan` | `run`.
    pub kind: String,
    pub body: Value,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub sig: String,
}

impl Entry {
    /// The canonical bytes `hash` digests and `sig` signs.
    pub fn signed_payload(&self) -> Result<String> {
        signed_payload(&serde_json::to_value(self)?)
    }
}

/// Canonical JSON of a record object without its `hash` and `sig` fields.
pub fn signed_payload(v: &Value) -> Result<String> {
    let mut m = v.as_object().cloned().ok_or_else(|| ProvError::Invalid("a ledger record must be a JSON object".into()))?;
    m.remove("hash");
    m.remove("sig");
    Ok(canonical(&Value::Object(m)))
}

/// What is wrong with a ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerIssue {
    Unparseable,
    BrokenChain,
    BadHash,
    BadSignature,
    UnknownAgent,
    WrongKey,
    HeadMismatch,
    KeyConflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerProblem {
    pub seq: Option<u64>,
    /// 1-based line in the ledger file.
    pub line: Option<usize>,
    pub code: LedgerIssue,
    pub message: String,
}

/// Full check of the ledger: chain, hashes, signatures, keys and the saved head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerReport {
    pub ok: bool,
    pub entries: usize,
    pub head: String,
    pub problems: Vec<LedgerProblem>,
    /// Valid records per agent.
    pub per_agent: BTreeMap<String, usize>,
}

/// The quick check done when a project is opened (chain and saved head; no signatures).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerCheck {
    pub ok: bool,
    pub entries: usize,
    pub head: String,
    /// Why `ok` is false, or a note (e.g. no saved head yet).
    pub error: Option<String>,
}

/// Check one parsed line: hash, signature, and that the key is the agent's.
pub(crate) fn check_entry(v: &Value, trust: &TrustSet) -> std::result::Result<Entry, (LedgerIssue, String)> {
    let e: Entry = serde_json::from_value(v.clone()).map_err(|err| (LedgerIssue::Unparseable, format!("not a ledger record ({err})")))?;
    let payload = signed_payload(v).map_err(|err| (LedgerIssue::Unparseable, err.to_string()))?;
    if sha256_hex(payload.as_bytes()) != e.hash {
        return Err((LedgerIssue::BadHash, "the record's content does not match its hash".into()));
    }
    let sig = SshSig::from_pem(e.sig.trim()).map_err(|err| (LedgerIssue::BadSignature, format!("not an SSH signature ({err})")))?;
    if sig.namespace() != NAMESPACE {
        return Err((LedgerIssue::BadSignature, format!("signed for namespace \"{}\", not \"{NAMESPACE}\"", sig.namespace())));
    }
    let key = PublicKey::from(sig.public_key().clone());
    if key.verify(NAMESPACE, payload.as_bytes(), &sig).is_err() {
        return Err((LedgerIssue::BadSignature, "the signature does not match the record".into()));
    }
    let fp = mn_keys::sign::fingerprint(&key);
    match trust.agent_for_key(&key) {
        Some(k) if k.agent_id == e.agent => {}
        Some(k) => return Err((LedgerIssue::WrongKey, format!("record claims {} but was signed with the key of {}", e.agent, k.agent_id))),
        None if trust.knows(&e.agent) => return Err((LedgerIssue::WrongKey, format!("record claims {} but was signed with key {fp}, which is not theirs", e.agent))),
        None => return Err((LedgerIssue::UnknownAgent, format!("{} is not a known agent (key {fp})", e.agent))),
    }
    if e.key != fp {
        return Err((LedgerIssue::WrongKey, format!("record names key {} but was signed with {fp}", e.key)));
    }
    Ok(e)
}

/// Linkage of the chain only (prev, seq, hash). Returns `(records, head)`;
/// with `expect = (seq, hash)`, also requires that record to be unchanged.
pub(crate) fn scan_chain(text: &str, expect: Option<(u64, &str)>) -> std::result::Result<(usize, String), String> {
    let mut prev = GENESIS.to_string();
    let mut n = 0usize;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| format!("line {}: not JSON ({e})", i + 1))?;
        let e: Entry = serde_json::from_value(v.clone()).map_err(|e| format!("line {}: not a ledger record ({e})", i + 1))?;
        if e.prev != prev {
            return Err(format!("line {}: chain broken (prev does not match the previous record)", i + 1));
        }
        if e.seq != n as u64 + 1 {
            return Err(format!("line {}: sequence {} where {} was expected", i + 1, e.seq, n + 1));
        }
        let payload = signed_payload(&v).map_err(|e| format!("line {}: {e}", i + 1))?;
        if sha256_hex(payload.as_bytes()) != e.hash {
            return Err(format!("line {}: content does not match its hash", i + 1));
        }
        if let Some((s, h)) = expect {
            if e.seq == s && e.hash != h {
                return Err(format!("record {s} was replaced"));
            }
        }
        prev = e.hash;
        n += 1;
    }
    if let Some((s, _)) = expect {
        if (n as u64) < s {
            return Err(format!("the ledger has {n} records; {s} were written"));
        }
    }
    Ok((n, prev))
}

/// The ledger still holds record `seq` with hash `head` (it may have grown since).
pub(crate) fn contains_head(text: &str, seq: u64, head: &str) -> bool {
    scan_chain(text, Some((seq, head))).is_ok()
}

/// Verify every line (continues past problems so all of them are listed).
pub(crate) fn verify_text(text: &str, trust: &TrustSet) -> LedgerReport {
    let mut problems = Vec::new();
    let mut per_agent = BTreeMap::new();
    let mut prev = GENESIS.to_string();
    let mut n = 0usize;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let lineno = Some(i + 1);
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                problems.push(LedgerProblem { seq: None, line: lineno, code: LedgerIssue::Unparseable, message: format!("not JSON ({e})") });
                continue;
            }
        };
        n += 1;
        let seq = v.get("seq").and_then(Value::as_u64);
        let stored_prev = v.get("prev").and_then(Value::as_str).unwrap_or_default().to_string();
        let stored_hash = v.get("hash").and_then(Value::as_str).unwrap_or_default().to_string();
        if stored_prev != prev {
            problems.push(LedgerProblem { seq, line: lineno, code: LedgerIssue::BrokenChain, message: "prev does not match the previous record's hash (records removed, inserted or reordered)".into() });
        }
        if seq != Some(n as u64) {
            problems.push(LedgerProblem { seq, line: lineno, code: LedgerIssue::BrokenChain, message: format!("sequence {seq:?} where {n} was expected") });
        }
        match check_entry(&v, trust) {
            Ok(e) => *per_agent.entry(e.agent).or_insert(0) += 1,
            Err((code, message)) => problems.push(LedgerProblem { seq, line: lineno, code, message }),
        }
        prev = stored_hash;
    }
    for (agent, why) in &trust.conflicts {
        problems.push(LedgerProblem { seq: None, line: None, code: LedgerIssue::KeyConflict, message: format!("{agent}: {why}") });
    }
    let ok = problems.iter().all(|p| p.code == LedgerIssue::KeyConflict);
    LedgerReport { ok, entries: n, head: prev, problems, per_agent }
}

/// Parsed records (no checks).
pub(crate) fn parse_entries(text: &str) -> Result<Vec<Entry>> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| Ok(serde_json::from_str(l)?)).collect()
}

pub(crate) fn read_text(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

/// The writer side of the ledger.
#[derive(Debug)]
pub(crate) struct Ledger {
    pub path: PathBuf,
    pub head: String,
    pub seq: u64,
    len: u64,
}

impl Ledger {
    /// Scan the chain; `Err` describes the damage.
    pub fn open(path: &Path) -> std::result::Result<Self, String> {
        let text = read_text(path).map_err(|e| e.to_string())?;
        let (n, head) = scan_chain(&text, None)?;
        Ok(Ledger { path: path.to_path_buf(), head, seq: n as u64, len: text.len() as u64 })
    }

    pub fn empty(path: &Path) -> Self {
        Ledger { path: path.to_path_buf(), head: GENESIS.into(), seq: 0, len: 0 }
    }

    /// Sign and append one record. The file is locked while the tail is
    /// checked and the line written, so two writers cannot fork the chain.
    pub fn append(&mut self, signer: &Signer, run: Option<&str>, kind: &str, body: Value, at_ms: u64) -> Result<Entry> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let f = std::fs::OpenOptions::new().create(true).append(true).read(true).open(&self.path)?;
        f.lock()?;
        let len = f.metadata()?.len();
        if len != self.len {
            // Another writer appended since we last looked: follow it, but only
            // if what we knew is still there.
            let text = read_text(&self.path)?;
            let expect = (self.seq > 0).then_some((self.seq, self.head.as_str()));
            let (n, head) = scan_chain(&text, expect).map_err(ProvError::Damaged)?;
            self.seq = n as u64;
            self.head = head;
        }
        let mut e = Entry {
            v: LEDGER_VERSION,
            seq: self.seq + 1,
            prev: self.head.clone(),
            at: at_ms,
            agent: signer.agent_id().to_string(),
            key: signer.card().fingerprint.clone(),
            run: run.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()),
            kind: kind.to_string(),
            body,
            hash: String::new(),
            sig: String::new(),
        };
        let payload = e.signed_payload()?;
        e.hash = sha256_hex(payload.as_bytes());
        e.sig = signer.sign(NAMESPACE, payload.as_bytes())?;
        let mut line = serde_json::to_string(&e)?;
        line.push('\n');
        (&f).write_all(line.as_bytes())?;
        f.sync_data()?;
        self.len = len + line.len() as u64;
        self.seq = e.seq;
        self.head = e.hash.clone();
        Ok(e)
    }
}

// ------------------------------------------------------------------ saved heads

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedHead {
    pub seq: u64,
    pub head: String,
    pub updated_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HeadsFile {
    version: u32,
    projects: BTreeMap<String, SavedHead>,
}

fn with_heads<T>(state: &Path, f: impl FnOnce(&mut BTreeMap<String, SavedHead>) -> (T, bool)) -> Result<T> {
    crate::identity::ensure_private_dir(state)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(state.join("heads.lock"))?;
    lock.lock()?;
    let path = state.join(HEADS_FILE);
    let mut file: HeadsFile = match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HeadsFile { version: 1, ..Default::default() },
        Err(e) => return Err(e.into()),
    };
    let (out, changed) = f(&mut file.projects);
    if changed {
        file.version = 1;
        crate::write_atomic(&path, serde_json::to_string_pretty(&file)?.as_bytes())?;
    }
    Ok(out)
}

pub(crate) fn saved_head(state: &Path, key: &str) -> Result<Option<SavedHead>> {
    with_heads(state, |m| (m.get(key).cloned(), false))
}

pub(crate) fn save_head(state: &Path, key: &str, seq: u64, head: &str) -> Result<()> {
    let h = SavedHead { seq, head: head.to_string(), updated_ms: crate::now_ms() };
    with_heads(state, |m| {
        m.insert(key.to_string(), h);
        ((), true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(seq: u64, prev: &str, body: Value) -> (String, String) {
        let mut e = Entry { v: 1, seq, prev: prev.into(), at: 1, agent: "a".into(), key: "k".into(), run: None, kind: "chat".into(), body, hash: String::new(), sig: String::new() };
        e.hash = sha256_hex(e.signed_payload().unwrap().as_bytes());
        (serde_json::to_string(&e).unwrap(), e.hash)
    }

    #[test]
    fn chain_linkage() {
        let (l1, h1) = line(1, GENESIS, serde_json::json!({"x": 1}));
        let (l2, h2) = line(2, &h1, serde_json::json!({"x": 2}));
        let text = format!("{l1}\n{l2}\n");
        assert_eq!(scan_chain(&text, None).unwrap(), (2, h2.clone()));
        assert_eq!(scan_chain(&text, Some((1, &h1))).unwrap().0, 2);
        assert!(scan_chain(&text, Some((1, &h2))).is_err(), "record 1 replaced");
        assert!(scan_chain(&format!("{l1}\n"), Some((2, &h2))).is_err(), "truncated below what we wrote");
        assert!(scan_chain(&format!("{l2}\n{l1}\n"), None).is_err(), "reordered");
        assert!(scan_chain(&format!("{l1}\n{}\n", l2.replace("\"x\":2", "\"x\":3")), None).is_err(), "edited");
        assert_eq!(scan_chain("", None).unwrap(), (0, GENESIS.to_string()));
    }
}
