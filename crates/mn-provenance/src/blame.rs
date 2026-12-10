//! "Who changed this?": git blame combined with the signed ledger.
//!
//! For a working-tree file, uncommitted lines are explained against HEAD's
//! blob with the ledger's edit records (signed agent edits, or "no signed
//! record"). Committed lines go through libgit2 blame to the commit that last
//! changed them, and that commit's change is explained with the ledger too;
//! without a matching record the commit's `Agent-Id` trailer (checked against
//! its signature) or its author is reported.

use crate::attr::{self, EditRec, Explained, Origin, Version};
use crate::commit::{commit_signature, trailers, SigState};
use crate::identity::{AgentKind, TrustSet};
use crate::{ProvError, Provenance, Records, Result};
use git2::{BlameOptions, Oid, Repository};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// How an attribution was established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// A valid signed edit record in the ledger.
    Ledger,
    /// The commit's `Agent-Id` trailer (no matching ledger record).
    Trailer,
    /// The commit's author (no trailer, no record).
    Author,
    /// Nothing is known (an uncommitted change without a record, or history
    /// older than the records in a project without version control).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub agent_id: Option<String>,
    /// Card display name, the commit author, or a short description.
    pub display_name: String,
    pub kind: Option<AgentKind>,
    pub model: Option<String>,
    pub run: Option<String>,
    /// Of the ledger record, or of the commit for trailer/author attributions.
    pub signature: SigState,
    /// Short id of the commit that holds the line (`None` while uncommitted).
    pub commit: Option<String>,
    pub summary: Option<String>,
    pub uncommitted: bool,
    /// Ledger record of the line (first line of a merged span).
    pub seq: Option<u64>,
    pub how: How,
}

impl Attribution {
    fn same_source(&self, o: &Attribution) -> bool {
        (&self.agent_id, &self.display_name, &self.run, &self.commit, self.uncommitted, self.signature, self.how)
            == (&o.agent_id, &o.display_name, &o.run, &o.commit, o.uncommitted, o.signature, o.how)
    }

    fn unsigned_uncommitted() -> Self {
        Attribution {
            agent_id: None,
            display_name: "uncommitted change".into(),
            kind: None,
            model: None,
            run: None,
            signature: SigState::Unsigned,
            commit: None,
            summary: None,
            uncommitted: true,
            seq: None,
            how: How::Unknown,
        }
    }

    fn unknown_history() -> Self {
        Attribution { display_name: "no record".into(), uncommitted: false, ..Self::unsigned_uncommitted() }
    }
}

/// A run of lines (1-based, inclusive) with one attribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub by: Attribution,
}

struct CommitInfo {
    short: String,
    summary: String,
    author: String,
    agent: Option<String>,
    model: Option<String>,
    run: Option<String>,
    sig: SigState,
    signer: Option<String>,
}

struct Ctx<'a> {
    trust: &'a TrustSet,
    records: &'a Records,
    commits: HashMap<Oid, CommitInfo>,
    explained: HashMap<(Oid, String), Explained>,
}

impl Ctx<'_> {
    fn recs(&self, path: &str) -> &[EditRec] {
        self.records.by_path.get(path).map(Vec::as_slice).unwrap_or(&[])
    }

    fn by_record(&self, r: &EditRec, commit: Option<&CommitInfo>) -> Attribution {
        let card = self.trust.card(&r.agent);
        Attribution {
            agent_id: Some(r.agent.clone()),
            display_name: self.trust.display_name(&r.agent),
            kind: card.map(|c| c.kind),
            model: card.map(|c| c.model.clone()).filter(|m| !m.is_empty()),
            run: r.run.clone(),
            signature: SigState::Trusted,
            commit: commit.map(|c| c.short.clone()),
            summary: commit.map(|c| c.summary.clone()),
            uncommitted: commit.is_none(),
            seq: Some(r.seq),
            how: How::Ledger,
        }
    }

    fn by_commit(&self, c: &CommitInfo) -> Attribution {
        match &c.agent {
            Some(a) => {
                let card = self.trust.card(a);
                let signature = match c.sig {
                    SigState::Trusted if c.signer.as_deref() == Some(a.as_str()) => SigState::Trusted,
                    SigState::Trusted => SigState::Invalid,
                    s => s,
                };
                Attribution {
                    agent_id: Some(a.clone()),
                    display_name: self.trust.display_name(a),
                    kind: card.map(|c| c.kind),
                    model: c.model.clone().or_else(|| card.map(|k| k.model.clone()).filter(|m| !m.is_empty())),
                    run: c.run.clone(),
                    signature,
                    commit: Some(c.short.clone()),
                    summary: Some(c.summary.clone()),
                    uncommitted: false,
                    seq: None,
                    how: How::Trailer,
                }
            }
            None => Attribution {
                agent_id: None,
                display_name: c.author.clone(),
                kind: None,
                model: None,
                run: None,
                signature: c.sig,
                commit: Some(c.short.clone()),
                summary: Some(c.summary.clone()),
                uncommitted: false,
                seq: None,
                how: How::Author,
            },
        }
    }

    fn commit_info(&mut self, repo: &Repository, id: Oid) -> Result<&CommitInfo> {
        if !self.commits.contains_key(&id) {
            let c = repo.find_commit(id)?;
            let msg = String::from_utf8_lossy(c.message_bytes()).into_owned();
            let (agent, model, run) = trailers(&msg);
            let (sig, _) = commit_signature(repo, id, self.trust)?;
            let info = CommitInfo {
                short: id.to_string().chars().take(7).collect(),
                summary: msg.lines().next().unwrap_or("").to_string(),
                author: c.author().name().unwrap_or("").to_string(),
                agent,
                model,
                run,
                sig: sig.state,
                signer: sig.signer,
            };
            self.commits.insert(id, info);
        }
        Ok(&self.commits[&id])
    }

    /// Attribution of line `line` of `path` as of commit `id` (the commit blame named).
    fn committed(&mut self, repo: &Repository, id: Oid, path: &str, line: u32) -> Result<Attribution> {
        let key = (id, path.to_string());
        if !self.explained.contains_key(&key) {
            let c = repo.find_commit(id)?;
            let blob_in = |t: Option<git2::Tree>| -> Option<(String, Vec<u8>)> {
                let e = t?.get_path(Path::new(path)).ok()?;
                let b = repo.find_blob(e.id()).ok()?;
                Some((e.id().to_string(), b.content().to_vec()))
            };
            let new = blob_in(c.tree().ok());
            let old = blob_in(c.parents().next().and_then(|p| p.tree().ok()));
            let fetch = crate::fetcher(Some(repo));
            let ex = attr::explain(
                self.recs(path),
                Some(Version { node: old.as_ref().map(|o| o.0.as_str()), bytes: Some(old.as_ref().map(|o| o.1.as_slice()).unwrap_or(&[])) }),
                Version { node: new.as_ref().map(|n| n.0.as_str()), bytes: Some(new.as_ref().map(|n| n.1.as_slice()).unwrap_or(&[])) },
                &fetch,
            );
            self.explained.insert(key.clone(), ex);
        }
        let origin = self.explained[&key].origin_of(line);
        let rec = match origin {
            Origin::Step(i) => Some(self.recs(path)[i].clone()),
            _ => None,
        };
        self.commit_info(repo, id)?;
        let info = &self.commits[&id];
        Ok(match rec {
            Some(r) => self.by_record(&r, Some(info)),
            None => self.by_commit(info),
        })
    }
}

impl Provenance {
    /// Who last changed each line of `path` (project-relative) in the working
    /// tree, optionally only `lines` (1-based, inclusive). Spans cover the
    /// requested lines in order.
    pub fn who_changed(&self, path: &str, lines: Option<(u32, u32)>) -> Result<Vec<Span>> {
        let rel = crate::normalize_rel(path)?;
        let work = std::fs::read(self.root.join(&rel)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ProvError::NotFound(rel.clone()),
            _ => e.into(),
        })?;
        let repo = Repository::open(&self.root).ok();
        let trust = self.trust()?;
        let records = self.edit_records(&trust, repo.as_ref())?;
        self.who_changed_with(&rel, &work, lines, repo.as_ref(), &trust, &records)
    }

    fn who_changed_with(&self, rel: &str, work: &[u8], lines: Option<(u32, u32)>, repo: Option<&Repository>, trust: &TrustSet, records: &Records) -> Result<Vec<Span>> {
        let mut cx = Ctx { trust, records, commits: HashMap::new(), explained: HashMap::new() };
        let head = repo.and_then(|r| r.head().ok()).and_then(|h| h.peel_to_commit().ok());
        let head_blob: Option<(Oid, Vec<u8>)> = match (repo, &head) {
            (Some(r), Some(c)) => c.tree().ok().and_then(|t| t.get_path(Path::new(rel)).ok()).and_then(|e| r.find_blob(e.id()).ok()).map(|b| (b.id(), b.content().to_vec())),
            _ => None,
        };
        let head_id = head_blob.as_ref().map(|(id, _)| id.to_string());
        let base = match (repo, &head_blob) {
            (Some(_), Some((_, bytes))) => Some(Version { node: head_id.as_deref(), bytes: Some(bytes) }),
            (Some(_), None) => Some(Version { node: None, bytes: Some(&[]) }),
            (None, _) => None,
        };
        let work_id = attr::git_blob_id(work);
        let fetch = crate::fetcher(repo);
        let ex = attr::explain(cx.recs(rel), base, Version { node: Some(&work_id), bytes: Some(work) }, &fetch);
        let n = attr::line_count(work);
        let (lo, hi) = match lines {
            Some((a, b)) => (a.max(1), b.min(n)),
            None => (1, n),
        };
        let mut blame: Option<git2::Blame> = None;
        let mut out: Vec<Span> = Vec::new();
        for y in lo..=hi {
            let by = match ex.origin_of(y) {
                Origin::Step(i) => {
                    let r = cx.recs(rel)[i].clone();
                    cx.by_record(&r, None)
                }
                Origin::Unexplained => Attribution::unsigned_uncommitted(),
                Origin::Base(l) => match (repo, &head, &head_blob) {
                    (Some(r), Some(h), Some(_)) => {
                        if blame.is_none() {
                            let mut o = BlameOptions::new();
                            o.newest_commit(h.id());
                            blame = Some(r.blame_file(Path::new(rel), Some(&mut o))?);
                        }
                        let hunk = blame.as_ref().and_then(|b| b.get_line(l as usize));
                        match hunk {
                            Some(hk) => {
                                let id = hk.final_commit_id();
                                let in_commit = (hk.orig_start_line() + (l as usize).saturating_sub(hk.final_start_line())) as u32;
                                let cpath = hk.path().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|| rel.to_string());
                                cx.committed(r, id, &cpath, in_commit)?
                            }
                            None => Attribution::unknown_history(),
                        }
                    }
                    _ => Attribution::unknown_history(),
                },
            };
            match out.last_mut() {
                Some(s) if s.by.same_source(&by) && s.end + 1 == y => s.end = y,
                _ => out.push(Span { start: y, end: y, by }),
            }
        }
        Ok(out)
    }

    /// Compact lines for a model's context, most useful first (uncommitted
    /// agent work, uncommitted unsigned changes, committed agent work, then
    /// commit authors), cut to `budget` characters:
    ///
    /// `src/motor.cpp L10–40: last changed by qwen3.5-2b in run r12 (commit 1a2b3c4), signature valid`
    pub fn attribution_context(&self, paths: &[&str], budget: usize) -> Result<String> {
        let repo = Repository::open(&self.root).ok();
        let trust = self.trust()?;
        let records = self.edit_records(&trust, repo.as_ref())?;
        let mut items: Vec<(u8, usize, String)> = Vec::new();
        for path in paths {
            let rel = crate::normalize_rel(path)?;
            let Ok(work) = std::fs::read(self.root.join(&rel)) else { continue };
            for s in self.who_changed_with(&rel, &work, None, repo.as_ref(), &trust, &records)? {
                let prio = match (s.by.uncommitted, s.by.agent_id.is_some()) {
                    (true, true) => 0,
                    (true, false) => 1,
                    (false, true) => 2,
                    (false, false) => 3,
                };
                let n = items.len();
                items.push((prio, n, describe(&rel, &s)));
            }
        }
        items.sort_by_key(|(p, n, _)| (*p, *n));
        let mut out = String::new();
        let mut used = 0usize;
        let mut shown = 0usize;
        for (_, _, line) in &items {
            let len = line.chars().count() + usize::from(!out.is_empty());
            if used + len > budget {
                break;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
            used += len;
            shown += 1;
        }
        let rest = items.len() - shown;
        if rest > 0 {
            let more = format!("{}… {rest} more span(s) not shown", if out.is_empty() { "" } else { "\n" });
            if used + more.chars().count() <= budget {
                out.push_str(&more);
            }
        }
        Ok(out)
    }
}

fn describe(path: &str, s: &Span) -> String {
    let range = if s.start == s.end { format!("L{}", s.start) } else { format!("L{}–{}", s.start, s.end) };
    let b = &s.by;
    match (b.how, &b.agent_id) {
        (How::Ledger | How::Trailer, Some(_)) => {
            let run = b.run.as_ref().map(|r| format!(" in run {r}")).unwrap_or_default();
            let place = if b.uncommitted { ", uncommitted".to_string() } else { b.commit.as_ref().map(|c| format!(" (commit {c})")).unwrap_or_default() };
            let via = if b.how == How::Trailer { ", by commit trailer only" } else { "" };
            format!("{path} {range}: last changed by {}{run}{place}{via}, {}", b.display_name, b.signature.describe())
        }
        (How::Author, _) => format!(
            "{path} {range}: last changed by {} (commit author) in commit {}, {}",
            b.display_name,
            b.commit.clone().unwrap_or_default(),
            if b.signature == SigState::Trusted { "signed" } else { b.signature.describe() }
        ),
        _ if b.uncommitted => format!("{path} {range}: uncommitted change with no signed record"),
        _ => format!("{path} {range}: older than the provenance records"),
    }
}
