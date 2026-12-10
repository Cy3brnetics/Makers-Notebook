//! Append-only, hash-chained JSONL audit log of everything the assistant
//! saw, suggested, decided and did, with the constitution verdict and the
//! user's response.
//!
//! Each line carries `prev` (the previous line's hash) and `hash` =
//! SHA-256 of the line's canonical JSON without `hash`. [`verify_chain`]
//! detects edited, reordered, inserted or removed lines; truncating the tail
//! is detected by also checking the head hash the caller kept elsewhere
//! ([`verify_chain_with_head`]).
//!
//! The assistant has no API to edit or delete this file; the constitution
//! refuses any tool call that targets it.

use crate::ambient::Observation;
use crate::constitution::{Verdict, CONSTITUTION_VERSION};
use crate::proactive::{Decision, Delivery};
use crate::Now;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Observation,
    Suggestion,
    Decision,
    Action,
    UserResponse,
    Refusal,
    Memory,
    Setting,
}

/// What the caller records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub stage: Stage,
    /// `assistant` or `user`.
    pub actor: String,
    /// Kind key, e.g. `build.failed`, `tool:serial.monitor`.
    pub kind: String,
    pub summary: String,
    pub why: String,
    pub verdict: Option<Verdict>,
    /// The assistant acted without a per-action click.
    pub autonomous: bool,
    pub user_response: Option<String>,
    /// Links entries for one flow (suggestion id, plan id, …).
    pub ref_id: Option<String>,
}

impl Record {
    pub fn new(stage: Stage, actor: &str, kind: &str, summary: &str) -> Self {
        Self {
            stage,
            actor: actor.into(),
            kind: kind.into(),
            summary: summary.into(),
            why: String::new(),
            verdict: None,
            autonomous: false,
            user_response: None,
            ref_id: None,
        }
    }

    pub fn why(mut self, why: &str) -> Self {
        self.why = why.into();
        self
    }

    pub fn verdict(mut self, v: Verdict) -> Self {
        self.verdict = Some(v);
        self
    }

    pub fn autonomous(mut self, yes: bool) -> Self {
        self.autonomous = yes;
        self
    }

    pub fn ref_id(mut self, id: &str) -> Self {
        self.ref_id = Some(id.into());
        self
    }

    pub fn observation(o: &Observation) -> Self {
        Record::new(Stage::Observation, "assistant", o.key(), &o.summary)
            .ref_id(&format!("obs:{}", o.id))
    }

    /// One record for a gated suggestion, including where it went.
    pub fn decision(d: &Decision) -> Self {
        let delivery = match &d.delivery {
            Delivery::Interrupt => "interrupt".to_string(),
            Delivery::Inbox => "inbox".to_string(),
            Delivery::Digest => "digest".to_string(),
            Delivery::Suppressed { reason } => format!("suppressed: {reason}"),
        };
        let s = &d.suggestion;
        Record::new(
            Stage::Decision,
            "assistant",
            &s.kind,
            &format!("{} [{delivery}]", s.title),
        )
        .why(&s.why)
        .verdict(d.notify_verdict.clone())
        .ref_id(&s.id)
    }

    pub fn user_response(ref_id: &str, kind: &str, response: &str) -> Self {
        let mut r = Record::new(Stage::UserResponse, "user", kind, response).ref_id(ref_id);
        r.user_response = Some(response.into());
        r
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub at: u64,
    pub constitution: String,
    #[serde(flatten)]
    pub record: Record,
    pub prev: String,
    #[serde(default)]
    pub hash: String,
}

impl Entry {
    fn compute_hash(&self) -> String {
        let mut e = self.clone();
        e.hash = String::new();
        crate::sha256_hex(serde_json::to_string(&e).unwrap_or_default().as_bytes())
    }
}

/// Build the next entry (pure).
pub fn chain(prev_hash: &str, seq: u64, record: Record, now: Now) -> Entry {
    let mut e = Entry {
        seq,
        at: now.unix,
        constitution: CONSTITUTION_VERSION.into(),
        record,
        prev: prev_hash.into(),
        hash: String::new(),
    };
    e.hash = e.compute_hash();
    e
}

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("line {line}: {problem}")]
    Tampered { line: usize, problem: String },
    #[error("log head is {found}, expected {expected} (lines removed from the end?)")]
    HeadMismatch { expected: String, found: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Verify JSONL lines. Returns `(count, head_hash)`.
pub fn verify_lines<'a>(
    lines: impl IntoIterator<Item = &'a str>,
) -> Result<(usize, String), AuditError> {
    let mut prev = GENESIS.to_string();
    let mut n = 0usize;
    for (i, line) in lines.into_iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let lineno = i + 1;
        let e: Entry = serde_json::from_str(line).map_err(|err| AuditError::Tampered {
            line: lineno,
            problem: format!("not a valid entry ({err})"),
        })?;
        if e.prev != prev {
            return Err(AuditError::Tampered {
                line: lineno,
                problem: "chain broken (prev hash does not match)".into(),
            });
        }
        if e.seq != n as u64 + 1 {
            return Err(AuditError::Tampered {
                line: lineno,
                problem: format!("sequence {} where {} expected", e.seq, n + 1),
            });
        }
        if e.compute_hash() != e.hash {
            return Err(AuditError::Tampered {
                line: lineno,
                problem: "content does not match its hash".into(),
            });
        }
        prev = e.hash;
        n += 1;
    }
    Ok((n, prev))
}

pub fn verify_chain(path: &Path) -> Result<(usize, String), AuditError> {
    if !path.exists() {
        return Ok((0, GENESIS.into()));
    }
    let text = std::fs::read_to_string(path)?;
    verify_lines(text.lines())
}

/// Also checks the head hash the caller stored after its last append.
pub fn verify_chain_with_head(path: &Path, expected_head: &str) -> Result<usize, AuditError> {
    let (n, head) = verify_chain(path)?;
    if head != expected_head {
        return Err(AuditError::HeadMismatch {
            expected: expected_head.into(),
            found: head,
        });
    }
    Ok(n)
}

pub fn read_entries(path: &Path) -> Result<Vec<Entry>, AuditError> {
    if !path.exists() {
        return Ok(vec![]);
    }
    let f = std::fs::File::open(path)?;
    let mut out = Vec::new();
    for line in BufReader::new(f).lines() {
        let line = line?;
        if !line.trim().is_empty() {
            out.push(serde_json::from_str(&line)?);
        }
    }
    Ok(out)
}

/// The log file. Opening verifies the existing chain and resumes from its head.
pub struct AuditLog {
    path: PathBuf,
    head: String,
    seq: u64,
}

impl AuditLog {
    pub fn open(path: &Path) -> Result<Self, AuditError> {
        let (n, head) = verify_chain(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            head,
            seq: n as u64,
        })
    }

    /// Hash of the last entry; store it outside the log to detect truncation.
    pub fn head(&self) -> &str {
        &self.head
    }

    pub fn len(&self) -> u64 {
        self.seq
    }

    pub fn is_empty(&self) -> bool {
        self.seq == 0
    }

    pub fn append(&mut self, record: Record, now: Now) -> Result<Entry, AuditError> {
        let e = chain(&self.head, self.seq + 1, record, now);
        let mut line = serde_json::to_string(&e)?;
        line.push('\n');
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        f.write_all(line.as_bytes())?;
        f.flush()?;
        self.head = e.hash.clone();
        self.seq = e.seq;
        Ok(e)
    }

    pub fn entries(&self) -> Result<Vec<Entry>, AuditError> {
        read_entries(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constitution::PrincipleId;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("mn-assistant-audit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("audit.jsonl");
        let _ = std::fs::remove_file(&p);
        p
    }

    fn fill(path: &Path) -> AuditLog {
        let mut log = AuditLog::open(path).unwrap();
        let now = Now::new(1000, 0);
        log.append(
            Record::new(
                Stage::Observation,
                "assistant",
                "build.failed",
                "Build failed with 2 error(s)",
            ),
            now,
        )
        .unwrap();
        log.append(
            Record::new(
                Stage::Action,
                "assistant",
                "tool:diagnostics.open",
                "opened diagnostics",
            )
            .verdict(Verdict::Allow)
            .autonomous(true)
            .why("Delegate mode, read-only"),
            now.plus(1),
        )
        .unwrap();
        log.append(
            Record::new(Stage::Refusal, "assistant", "permission", "raise tool mode").verdict(
                Verdict::Refuse {
                    principle: PrincipleId::NoSelfEscalation,
                    why: "no".into(),
                },
            ),
            now.plus(2),
        )
        .unwrap();
        log
    }

    #[test]
    fn chain_verifies_and_resumes() {
        let p = tmp("ok");
        let log = fill(&p);
        let head = log.head().to_string();
        assert_eq!(verify_chain(&p).unwrap(), (3, head.clone()));
        let mut log = AuditLog::open(&p).unwrap();
        assert_eq!(log.len(), 3);
        log.append(
            Record::user_response("s#1", "build.failed", "dismissed"),
            Now::new(2000, 0),
        )
        .unwrap();
        assert_eq!(verify_chain(&p).unwrap().0, 4);
        assert!(verify_chain_with_head(&p, log.head()).is_ok());
        let es = log.entries().unwrap();
        assert_eq!(es[3].record.user_response.as_deref(), Some("dismissed"));
        assert_eq!(es[0].constitution, CONSTITUTION_VERSION);
    }

    #[test]
    fn tampering_detected() {
        let p = tmp("tamper");
        let log = fill(&p);
        let head = log.head().to_string();
        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.lines().collect();

        // Edit content.
        let edited = lines[1].replace("opened diagnostics", "did nothing");
        let v = [lines[0], edited.as_str(), lines[2]];
        assert!(matches!(
            verify_lines(v),
            Err(AuditError::Tampered { line: 2, .. })
        ));
        // Flip the verdict.
        let edited = lines[2].replace("\"refuse\"", "\"allow\"");
        assert!(verify_lines([lines[0], lines[1], edited.as_str()]).is_err());
        // Remove a middle line.
        assert!(verify_lines([lines[0], lines[2]]).is_err());
        // Reorder.
        assert!(verify_lines([lines[1], lines[0], lines[2]]).is_err());
        // Re-hash an edited line: the next line's prev no longer matches.
        let mut e: Entry = serde_json::from_str(lines[1]).unwrap();
        e.record.summary = "forged".into();
        e.hash = e.compute_hash();
        let forged = serde_json::to_string(&e).unwrap();
        assert!(matches!(
            verify_lines([lines[0], forged.as_str(), lines[2]]),
            Err(AuditError::Tampered { line: 3, .. })
        ));
        // Truncate the tail: chain still valid, head check catches it.
        std::fs::write(&p, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
        assert!(verify_chain(&p).is_ok());
        assert!(matches!(
            verify_chain_with_head(&p, &head),
            Err(AuditError::HeadMismatch { .. })
        ));
        // Garbage line.
        std::fs::write(&p, format!("{}\nnot json\n", lines[0])).unwrap();
        assert!(AuditLog::open(&p).is_err());
    }
}
