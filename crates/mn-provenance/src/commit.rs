//! Agent commits and their verification against git.
//!
//! [`Provenance::commit_as`] writes a commit whose author and committer are
//! the agent, with `Agent-Id:`, `Model:` and `Run:` trailers (commit
//! metadata, never code) and an SSH signature (`gpgsig`, namespace `git`)
//! made in-process with the agent's key, the same object `git commit -S`
//! with `gpg.format=ssh` writes, so stock git can check it.
//!
//! [`Provenance::verify_commit`] checks:
//! 1. **the signature**: valid SSHSIG over the commit, by a key this machine's
//!    registry or the *parent's* `.maker/agents/allowed_signers` knows (a
//!    commit cannot vouch for a key it adds itself), or by a person in
//!    `.maker/allowed_signers`;
//! 2. **the claim**: an `Agent-Id` trailer must match the signing key, and a
//!    commit signed by an agent key must carry one;
//! 3. **every changed hunk**: explained by valid signed edit records
//!    (see [`crate::attr`]); in an agent commit only by the claimed agent or
//!    the human. Unexplained lines are `unattributed`, lines from another
//!    agent are `other_agent`.

use crate::attr::{self, EditRec, Explained, Origin, Version};
use crate::identity::{IdentityCard, TrustSet, AGENTS_FILE, GIT_NAMESPACE};
use crate::{is_protected_path, ProvError, Provenance, Records, Result};
use git2::{ErrorCode, Oid, Repository, Signature};
use mn_keys::ssh_key::{PublicKey, SshSig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SigState {
    /// Valid, from a key the project trusts.
    Trusted,
    /// Valid, but from a key nobody here trusts.
    Unknown,
    Invalid,
    Unsigned,
}

impl SigState {
    pub fn describe(self) -> &'static str {
        match self {
            SigState::Trusted => "signature valid",
            SigState::Unknown => "signature from an unknown key",
            SigState::Invalid => "signature invalid",
            SigState::Unsigned => "unsigned",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitSig {
    pub state: SigState,
    /// Agent id, or the person's principal from `.maker/allowed_signers`.
    pub signer: Option<String>,
    /// The signer is the human (a registry `human` identity or a project signer).
    pub human: bool,
    pub fingerprint: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HunkStatus {
    /// Every line is explained by valid signed records of acceptable signers.
    Attributed,
    /// Explained, but (partly) by an agent other than the one the commit claims.
    OtherAgent,
    /// Some lines are not explained by any valid signed record.
    Unattributed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkCheck {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub status: HunkStatus,
    /// Signers whose records explain the hunk, sorted.
    pub agents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCheck {
    pub path: String,
    /// Provenance metadata (`.maker/provenance/**`, `.maker/agents/**`): not checked.
    pub exempt: bool,
    pub binary: bool,
    pub hunks: Vec<HunkCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    Unsigned,
    BadSignature,
    UnknownKey,
    SelfAuthorizedKey,
    SignerMismatch,
    MissingAgentTrailer,
    UnattributedChange,
    OtherAgentChange,
    InvalidRecord,
    KeyConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: IssueCode,
    pub message: String,
    pub path: Option<String>,
    /// 1-based inclusive line range in the commit's version of `path`.
    pub lines: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitReport {
    pub id: String,
    pub short: String,
    pub summary: String,
    /// `Agent-Id` trailer.
    pub agent: Option<String>,
    /// `Model` trailer.
    pub model: Option<String>,
    /// `Run` trailer.
    pub run: Option<String>,
    pub signature: CommitSig,
    pub files: Vec<FileCheck>,
    pub issues: Vec<Issue>,
    /// No issue of severity `error`.
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeReport {
    /// Newest first.
    pub commits: Vec<CommitReport>,
    pub ok: bool,
    pub errors: usize,
    pub warnings: usize,
}

/// `Agent-Id`, `Model` and `Run` from a commit message's trailer block.
pub fn trailers(message: &str) -> (Option<String>, Option<String>, Option<String>) {
    let (mut agent, mut model, mut run) = (None, None, None);
    if let Ok(t) = git2::message_trailers_strs(message) {
        for (k, v) in t.iter() {
            let v = Some(v.trim().to_string()).filter(|v| !v.is_empty());
            match k.trim().to_ascii_lowercase().as_str() {
                "agent-id" => agent = v,
                "model" => model = v,
                "run" => run = v,
                _ => {}
            }
        }
    }
    (agent, model, run)
}

fn one_line(s: &str) -> String {
    s.split(['\n', '\r']).next().unwrap_or("").trim().to_string()
}

fn with_trailers(message: &str, card: &IdentityCard, run: Option<&str>) -> String {
    let mut out = format!("{}\n\nAgent-Id: {}\n", message.trim_end(), card.agent_id);
    let model = one_line(&card.model);
    if !model.is_empty() {
        out.push_str(&format!("Model: {model}\n"));
    }
    if let Some(r) = run.map(one_line).filter(|r| !r.is_empty()) {
        out.push_str(&format!("Run: {r}\n"));
    }
    out
}

/// A non-routable address for the agent (`local.Qwen3.5-2B.UD-Q4_K_XL@agents.makers-notebook.invalid`).
pub fn agent_email(agent_id: &str) -> String {
    let local: String = agent_id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+') { c } else { '.' }).collect();
    format!("{local}@agents.makers-notebook.invalid")
}

/// Point HEAD (or the branch it names, even an unborn one) at `oid`.
fn advance_head(repo: &Repository, oid: Oid, message: &str) -> Result<()> {
    let head = repo.find_reference("HEAD")?;
    let log = format!("commit: {}", message.lines().next().unwrap_or(""));
    match head.symbolic_target()? {
        Some(target) => {
            let target = target.to_string();
            repo.reference(&target, oid, true, &log)?;
        }
        None => repo.set_head_detached(oid)?,
    }
    Ok(())
}

fn blob_text(repo: &Repository, tree: &git2::Tree, path: &str) -> Option<String> {
    let e = tree.get_path(Path::new(path)).ok()?;
    let b = repo.find_blob(e.id()).ok()?;
    Some(String::from_utf8_lossy(b.content()).into_owned())
}

/// Check a commit's signature against `trust`.
pub(crate) fn commit_signature(repo: &Repository, id: Oid, trust: &TrustSet) -> Result<(CommitSig, Option<PublicKey>)> {
    let (sig, data) = match repo.extract_signature(&id, None) {
        Ok(x) => x,
        Err(e) if e.code() == ErrorCode::NotFound => {
            return Ok((CommitSig { state: SigState::Unsigned, signer: None, human: false, fingerprint: None, reason: None }, None))
        }
        Err(e) => return Err(e.into()),
    };
    let invalid = |why: &str| CommitSig { state: SigState::Invalid, signer: None, human: false, fingerprint: None, reason: Some(why.to_string()) };
    let pem = String::from_utf8_lossy(&sig).into_owned();
    let Ok(s) = SshSig::from_pem(pem.trim()) else {
        // GPG / X.509: valid or not, it cannot be checked here.
        let reason = Some("not an SSH signature; only SSH signatures are checked".to_string());
        return Ok((CommitSig { state: SigState::Unknown, signer: None, human: false, fingerprint: None, reason }, None));
    };
    if s.namespace() != GIT_NAMESPACE {
        return Ok((invalid(&format!("signed for namespace \"{}\", not \"git\"", s.namespace())), None));
    }
    let key = PublicKey::from(s.public_key().clone());
    let fp = Some(mn_keys::sign::fingerprint(&key));
    if key.verify(GIT_NAMESPACE, &data, &s).is_err() {
        return Ok((CommitSig { fingerprint: fp, ..invalid("the signature does not match the commit") }, Some(key)));
    }
    let out = if let Some(k) = trust.agent_for_key(&key) {
        CommitSig { state: SigState::Trusted, signer: Some(k.agent_id.clone()), human: trust.is_human(&k.agent_id), fingerprint: fp, reason: None }
    } else if let Some(h) = trust.human_for_key(&key, GIT_NAMESPACE) {
        CommitSig { state: SigState::Trusted, signer: Some(h.name.clone()), human: true, fingerprint: fp, reason: None }
    } else {
        CommitSig { state: SigState::Unknown, signer: None, human: false, fingerprint: fp, reason: Some("valid signature from a key that is not trusted here".into()) }
    };
    Ok((out, Some(key)))
}

struct Change {
    path: String,
    old: Option<Oid>,
    new: Option<Oid>,
}

fn nonzero(o: Oid) -> Option<Oid> {
    (!o.is_zero()).then_some(o)
}

impl Provenance {
    /// Commit as `signer`: stage `paths` (or use the index as it is), write a
    /// commit with the agent as author and committer plus `Agent-Id`/`Model`/`Run`
    /// trailers, sign it with the agent's key and move HEAD. Returns the commit id.
    pub fn commit_as(&self, signer: &crate::Signer, message: &str, run: Option<&str>, paths: Option<&[String]>) -> Result<String> {
        if message.trim().is_empty() {
            return Err(ProvError::Invalid("empty commit message".into()));
        }
        let repo = Repository::open(&self.root)?;
        let mut idx = repo.index()?;
        if let Some(ps) = paths {
            for p in ps {
                let rel = crate::normalize_rel(p)?;
                if self.root.join(&rel).exists() {
                    idx.add_path(Path::new(&rel))?;
                } else {
                    idx.remove_path(Path::new(&rel))?;
                }
            }
            idx.write()?;
        }
        if idx.has_conflicts() {
            return Err(ProvError::Invalid("resolve the merge conflicts first".into()));
        }
        let tree = repo.find_tree(idx.write_tree()?)?;
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        match &parent {
            Some(p) if p.tree_id() == tree.id() => return Err(ProvError::Invalid("nothing to commit".into())),
            None if tree.is_empty() => return Err(ProvError::Invalid("nothing to commit".into())),
            _ => {}
        }
        let card = signer.card();
        let msg = with_trailers(message, card, run);
        let who = Signature::now(&card.display_name, &agent_email(&card.agent_id))?;
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        let buf = repo.commit_create_buffer(&who, &who, &msg, &tree, &parents)?;
        let text = buf.as_str().map_err(|_| ProvError::Invalid("commit is not UTF-8".into()))?.to_string();
        // Stock git verifies with the published keys (and an impostor key is refused here).
        self.publish(card)?;
        let pem = signer.sign(GIT_NAMESPACE, text.as_bytes())?;
        let oid = repo.commit_signed(&text, &pem, None)?;
        advance_head(&repo, oid, &msg)?;
        Ok(oid.to_string())
    }

    /// Verify one commit (see the module docs).
    pub fn verify_commit(&self, rev: &str) -> Result<CommitReport> {
        let repo = Repository::open(&self.root)?;
        let trust = self.trust()?;
        let records = self.edit_records(&trust, Some(&repo))?;
        let commit = repo.revparse_single(rev)?.peel_to_commit()?;
        self.verify_with(&repo, &commit, &trust, &records)
    }

    /// Verify `a..b` (commits reachable from `b` but not `a`, newest first), or
    /// every commit reachable from a single revision.
    pub fn verify_range(&self, range: &str) -> Result<RangeReport> {
        let repo = Repository::open(&self.root)?;
        let trust = self.trust()?;
        let records = self.edit_records(&trust, Some(&repo))?;
        let mut walk = repo.revwalk()?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        match range.split_once("..") {
            Some((a, b)) => {
                let b = if b.is_empty() { "HEAD" } else { b };
                walk.push(repo.revparse_single(b)?.peel_to_commit()?.id())?;
                if !a.is_empty() {
                    walk.hide(repo.revparse_single(a)?.peel_to_commit()?.id())?;
                }
            }
            None => walk.push(repo.revparse_single(range)?.peel_to_commit()?.id())?,
        }
        let mut commits = Vec::new();
        for oid in walk.take(10_000) {
            let c = repo.find_commit(oid?)?;
            commits.push(self.verify_with(&repo, &c, &trust, &records)?);
        }
        let count = |s: Severity| commits.iter().flat_map(|c| &c.issues).filter(|i| i.severity == s).count();
        let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
        Ok(RangeReport { ok: commits.iter().all(|c| c.ok), commits, errors, warnings })
    }

    fn verify_with(&self, repo: &Repository, commit: &git2::Commit, ledger_trust: &TrustSet, records: &Records) -> Result<CommitReport> {
        let message = String::from_utf8_lossy(commit.message_bytes()).into_owned();
        let (agent, model, run) = trailers(&message);
        let id = commit.id().to_string();
        let mut issues = Vec::new();
        let mut issue = |severity, code, message: String, path: Option<String>, lines: Option<(u32, u32)>| issues.push(Issue { severity, code, message, path, lines });

        // Keys: this machine's registry, the parent's published agents, the project's people.
        let registry = crate::load_registry(&self.state)?;
        let mut trust = TrustSet::from_registry(&registry);
        let parent = commit.parents().next();
        if let Some(text) = parent.as_ref().and_then(|p| p.tree().ok()).and_then(|t| blob_text(repo, &t, AGENTS_FILE)) {
            trust.add_published(&text);
        }
        trust.humans = ledger_trust.humans.clone();
        for (_, why) in &trust.conflicts {
            issue(Severity::Warning, IssueCode::KeyConflict, why.clone(), Some(AGENTS_FILE.into()), None);
        }
        let tree = commit.tree()?;
        let (sig, key) = commit_signature(repo, commit.id(), &trust)?;
        if sig.state == SigState::Unknown {
            // A key only the commit itself publishes cannot vouch for the commit.
            let own = blob_text(repo, &tree, AGENTS_FILE).unwrap_or_default();
            let mut self_trust = TrustSet::default();
            self_trust.add_published(&own);
            if let Some(k) = key.as_ref().and_then(|k| self_trust.agent_for_key(k)) {
                issue(
                    Severity::Error,
                    IssueCode::SelfAuthorizedKey,
                    format!("signed with a key for {} that is published only by this same commit", k.agent_id),
                    Some(AGENTS_FILE.into()),
                    None,
                );
            }
        }
        let claimed = agent.clone();
        match (&claimed, sig.state) {
            (Some(a), SigState::Unsigned) => issue(Severity::Error, IssueCode::Unsigned, format!("claims to be {a}'s commit but is not signed"), None, None),
            (None, SigState::Unsigned) => issue(Severity::Warning, IssueCode::Unsigned, "commit is not signed".into(), None, None),
            (_, SigState::Invalid) => issue(Severity::Error, IssueCode::BadSignature, sig.reason.clone().unwrap_or_else(|| "invalid signature".into()), None, None),
            (Some(a), SigState::Unknown) => issue(Severity::Error, IssueCode::UnknownKey, format!("claims to be {a}'s commit but the key {} is not {a}'s", sig.fingerprint.clone().unwrap_or_default()), None, None),
            (None, SigState::Unknown) => issue(
                Severity::Warning,
                IssueCode::UnknownKey,
                match &sig.fingerprint {
                    Some(fp) => format!("signed by an unknown key {fp}"),
                    None => sig.reason.clone().unwrap_or_default(),
                },
                None,
                None,
            ),
            (Some(a), SigState::Trusted) if sig.signer.as_deref() != Some(a.as_str()) => issue(
                Severity::Error,
                IssueCode::SignerMismatch,
                format!("claims to be {a}'s commit but was signed by {}", sig.signer.clone().unwrap_or_default()),
                None,
                None,
            ),
            (None, SigState::Trusted) if !sig.human => issue(
                Severity::Error,
                IssueCode::MissingAgentTrailer,
                format!("signed by agent {} without an Agent-Id trailer", sig.signer.clone().unwrap_or_default()),
                None,
                None,
            ),
            _ => {}
        }

        // Changes against the first parent (merged-in blobs are skipped).
        let parent_tree = parent.as_ref().map(|p| p.tree()).transpose()?;
        let other_trees: Vec<git2::Tree> = commit.parents().skip(1).filter_map(|p| p.tree().ok()).collect();
        let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
        let mut changes = Vec::new();
        for d in diff.deltas() {
            let path = d.new_file().path().or_else(|| d.old_file().path()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if d.new_file().mode() == git2::FileMode::Commit || d.old_file().mode() == git2::FileMode::Commit {
                continue; // submodules
            }
            let new = nonzero(d.new_file().id());
            if other_trees.iter().any(|t| t.get_path(Path::new(&path)).ok().map(|e| e.id()) == new) {
                continue;
            }
            let old = nonzero(d.old_file().id());
            if old == new {
                continue; // mode-only change: no content to attribute
            }
            changes.push(Change { path, old, new });
        }
        let fetch = crate::fetcher(Some(repo));
        let empty: Vec<EditRec> = Vec::new();
        let mut files = Vec::new();
        for ch in changes {
            if is_protected_path(&ch.path) {
                files.push(FileCheck { path: ch.path, exempt: true, binary: false, hunks: Vec::new() });
                continue;
            }
            let read = |o: Option<Oid>| -> Result<Vec<u8>> { Ok(match o { Some(o) => repo.find_blob(o)?.content().to_vec(), None => Vec::new() }) };
            let (old, new) = (read(ch.old)?, read(ch.new)?);
            let (old_id, new_id) = (ch.old.map(|o| o.to_string()), ch.new.map(|o| o.to_string()));
            let recs = records.by_path.get(&ch.path).unwrap_or(&empty);
            for (seq, why) in records.invalid.iter().filter(|r| r.1.as_deref() == Some(ch.path.as_str())).map(|r| (r.0, &r.2)) {
                issue(Severity::Warning, IssueCode::InvalidRecord, format!("ledger record {seq} for this file was ignored: {why}"), Some(ch.path.clone()), None);
            }
            let ex = attr::explain(
                recs,
                Some(Version { node: old_id.as_deref(), bytes: Some(&old) }),
                Version { node: new_id.as_deref(), bytes: Some(&new) },
                &fetch,
            );
            let d = attr::diff_bytes(&old, &new)?;
            let mut check = FileCheck { path: ch.path.clone(), exempt: false, binary: d.binary, hunks: Vec::new() };
            let units: Vec<attr::HunkRec> = if d.binary || d.hunks.is_empty() {
                vec![attr::HunkRec { old_start: 0, old_lines: 0, new_start: 0, new_lines: 0, added_sha256: String::new(), removed_sha256: String::new() }]
            } else {
                d.hunks.clone()
            };
            for h in units {
                let (agents, unexplained) = if d.binary || d.hunks.is_empty() { whole_file(&ex, recs) } else { hunk_origins(&ex, recs, &h) };
                let acceptable = |a: &String| claimed.as_deref() == Some(a.as_str()) || trust.is_human(a) || ledger_trust.is_human(a);
                let status = if unexplained || agents.is_empty() {
                    HunkStatus::Unattributed
                } else if claimed.is_some() && !agents.iter().all(acceptable) {
                    HunkStatus::OtherAgent
                } else {
                    HunkStatus::Attributed
                };
                let lines = Some((h.new_range().0, h.new_range().1.saturating_sub(1).max(h.new_range().0)));
                match (status, &claimed) {
                    (HunkStatus::Unattributed, Some(a)) => issue(
                        Severity::Error,
                        IssueCode::UnattributedChange,
                        format!("change not covered by a signed ledger record from {a}"),
                        Some(ch.path.clone()),
                        lines,
                    ),
                    (HunkStatus::OtherAgent, Some(a)) => issue(
                        Severity::Error,
                        IssueCode::OtherAgentChange,
                        format!("change signed by {} in a commit that claims {a}", agents.iter().filter(|x| !acceptable(x)).cloned().collect::<Vec<_>>().join(", ")),
                        Some(ch.path.clone()),
                        lines,
                    ),
                    _ => {}
                }
                check.hunks.push(HunkCheck { old_start: h.old_start, old_lines: h.old_lines, new_start: h.new_start, new_lines: h.new_lines, status, agents: agents.into_iter().collect() });
            }
            files.push(check);
        }
        let ok = issues.iter().all(|i| i.severity != Severity::Error);
        let summary = message.lines().next().unwrap_or("").to_string();
        Ok(CommitReport { short: id.chars().take(7).collect(), id, summary, agent, model, run, signature: sig, files, issues, ok })
    }
}

/// Signers of the lines a hunk adds and removes; `true` when some line is unexplained.
fn hunk_origins(ex: &Explained, recs: &[EditRec], h: &attr::HunkRec) -> (BTreeSet<String>, bool) {
    let mut agents = BTreeSet::new();
    let mut unexplained = false;
    let mut note = |o: Origin| match o {
        Origin::Step(i) => {
            agents.insert(recs[i].agent.clone());
        }
        Origin::Unexplained => unexplained = true,
        Origin::Base(_) => {}
    };
    let (lo, hi) = h.new_range();
    for y in lo..hi {
        note(ex.origin_of(y));
    }
    let (lo, hi) = h.old_range();
    for x in lo..hi {
        note(ex.removed_origin(x));
    }
    if agents.is_empty() && !unexplained && ex.complete() {
        // The chain explains the file but aligns these lines differently
        // from this diff: credit the chain's last step.
        if let Some(&last) = ex.steps().last() {
            agents.insert(recs[last].agent.clone());
        }
    }
    (agents, unexplained)
}

/// A binary (or line-less) change: covered only by a complete chain.
fn whole_file(ex: &Explained, recs: &[EditRec]) -> (BTreeSet<String>, bool) {
    if !ex.complete() {
        return (BTreeSet::new(), true);
    }
    let agents: BTreeSet<String> = ex.steps().into_iter().map(|i| recs[i].agent.clone()).collect();
    let empty = agents.is_empty();
    (agents, empty)
}
