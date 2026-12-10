//! Line attribution from signed edit records.
//!
//! An edit record says "agent X turned blob A into blob B with these hunks".
//! To explain a version `target` of a file relative to `base` (the parent
//! commit's blob, or HEAD's blob for uncommitted work), [`explain`] looks for
//! a chain of signed edits from `base` to `target`:
//!
//! * **complete chain**: every line of `target` is either unchanged from
//!   `base` or was written by a step of the chain. Lines are traced back
//!   through each step's hunk ranges, so it is exact for any number of steps.
//! * **gap**: when no chain connects them (a change made behind the ledger's
//!   back, a missing record), the closest pair of versions the ledger can
//!   reach from both ends is diffed (contents come from git's object store,
//!   where [`crate::Provenance::sign_edit`] keeps them). Lines in that diff
//!   are *unexplained*; everything else is still attributed. A gap hunk that
//!   is identical (ranges and content hashes) to a signed hunk counts as that
//!   record's, which covers single edits whose blobs were pruned by `git gc`.
//!
//! Hunks are libgit2's with zero context lines, the same at signing and at
//! checking time.

use crate::canonical::hex;
use git2::{DiffOptions, Patch};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// One hunk with the hashes of its removed and added lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkRec {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// SHA-256 of the added lines' bytes, concatenated.
    pub added_sha256: String,
    /// SHA-256 of the removed lines' bytes, concatenated.
    pub removed_sha256: String,
}

impl HunkRec {
    /// Half-open, 1-based `[lo, hi)` in the old version. An empty range sits
    /// just after line `old_start` (unified-diff convention).
    pub fn old_range(&self) -> (u32, u32) {
        let lo = if self.old_lines == 0 { self.old_start + 1 } else { self.old_start };
        (lo, lo + self.old_lines)
    }

    pub fn new_range(&self) -> (u32, u32) {
        let lo = if self.new_lines == 0 { self.new_start + 1 } else { self.new_start };
        (lo, lo + self.new_lines)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineDiff {
    pub binary: bool,
    pub hunks: Vec<HunkRec>,
}

impl LineDiff {
    /// Lines touched on both sides (the size of the change).
    pub fn weight(&self) -> u64 {
        if self.binary {
            return u64::MAX / 4;
        }
        self.hunks.iter().map(|h| u64::from(h.old_lines) + u64::from(h.new_lines)).sum()
    }
}

/// Zero-context line diff (libgit2, Myers).
pub fn diff_bytes(old: &[u8], new: &[u8]) -> Result<LineDiff, git2::Error> {
    let mut o = DiffOptions::new();
    o.context_lines(0).interhunk_lines(0);
    let p = Patch::from_buffers(old, None, new, None, Some(&mut o))?;
    let binary = p.delta().flags().is_binary();
    let mut hunks = Vec::with_capacity(p.num_hunks());
    for h in 0..p.num_hunks() {
        let (hunk, n) = p.hunk(h)?;
        let (mut add, mut rem) = (Sha256::new(), Sha256::new());
        for l in 0..n {
            let line = p.line_in_hunk(h, l)?;
            match line.origin() {
                '+' => add.update(line.content()),
                '-' => rem.update(line.content()),
                _ => {}
            }
        }
        hunks.push(HunkRec {
            old_start: hunk.old_start(),
            old_lines: hunk.old_lines(),
            new_start: hunk.new_start(),
            new_lines: hunk.new_lines(),
            added_sha256: hex(&add.finalize()),
            removed_sha256: hex(&rem.finalize()),
        });
    }
    Ok(LineDiff { binary, hunks })
}

/// Number of lines as git counts them (a last line without `\n` counts).
pub fn line_count(b: &[u8]) -> u32 {
    match b.last() {
        None => 0,
        Some(&last) => (b.iter().filter(|&&c| c == b'\n').count() + usize::from(last != b'\n')) as u32,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    /// The line was written by this hunk.
    Introduced(usize),
    /// The same line in the older version.
    Line(u32),
}

/// Trace line `y` of the new version back through `hunks`.
pub fn map_back(hunks: &[HunkRec], y: u32) -> Back {
    let mut offset: i64 = 0;
    for (i, h) in hunks.iter().enumerate() {
        let (lo, hi) = h.new_range();
        if y >= lo && y < hi {
            return Back::Introduced(i);
        }
        if hi <= y {
            offset += i64::from(h.new_lines) - i64::from(h.old_lines);
        } else {
            break;
        }
    }
    Back::Line((i64::from(y) - offset).max(0) as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fwd {
    /// The line was removed by this hunk.
    Removed(usize),
    Line(u32),
}

/// Follow line `x` of the old version forward through `hunks`.
pub fn map_fwd(hunks: &[HunkRec], x: u32) -> Fwd {
    let mut offset: i64 = 0;
    for (i, h) in hunks.iter().enumerate() {
        let (lo, hi) = h.old_range();
        if x >= lo && x < hi {
            return Fwd::Removed(i);
        }
        if hi <= x {
            offset += i64::from(h.new_lines) - i64::from(h.old_lines);
        } else {
            break;
        }
    }
    Fwd::Line((i64::from(x) + offset).max(0) as u32)
}

/// A file version as the ledger names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    /// Git blob id (SHA-1 object format).
    pub git: String,
    pub sha256: String,
    pub size: u64,
}

impl BlobRef {
    pub fn of(bytes: &[u8]) -> Self {
        BlobRef { git: git_blob_id(bytes), sha256: crate::canonical::sha256_hex(bytes), size: bytes.len() as u64 }
    }
}

/// `git hash-object` of `bytes`.
pub fn git_blob_id(bytes: &[u8]) -> String {
    git2::Oid::hash_object(git2::ObjectType::Blob, bytes).map(|o| o.to_string()).unwrap_or_default()
}

/// A verified edit record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRec {
    pub seq: u64,
    pub agent: String,
    pub run: Option<String>,
    pub path: String,
    pub before: Option<BlobRef>,
    pub after: Option<BlobRef>,
    pub binary: bool,
    pub hunks: Vec<HunkRec>,
}

/// A version in the search: `None` = the file does not exist.
pub type Node = Option<String>;

fn node(b: &Option<BlobRef>) -> Node {
    b.as_ref().map(|b| b.git.clone())
}

/// A version to explain: its blob id (or absent) and, when known, its content.
#[derive(Debug, Clone, Copy)]
pub struct Version<'a> {
    pub node: Option<&'a str>,
    pub bytes: Option<&'a [u8]>,
}

/// Where a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Unchanged from the base version (this line number there).
    Base(u32),
    /// Written (or removed) by this record (index into the records given).
    Step(usize),
    /// Not covered by any signed record.
    Unexplained,
}

#[derive(Debug, Clone)]
struct Step {
    rec: usize,
    binary: bool,
    hunks: Vec<HunkRec>,
}

#[derive(Debug, Clone)]
struct Gap {
    diff: LineDiff,
    /// Per gap hunk: a record with the identical hunk.
    matched: Vec<Option<usize>>,
}

/// The result of [`explain`].
#[derive(Debug, Clone)]
pub struct Explained {
    prefix: Vec<Step>,
    gap: Option<Gap>,
    suffix: Vec<Step>,
}

impl Explained {
    /// Base and target are connected by signed records.
    pub fn complete(&self) -> bool {
        self.gap.is_none()
    }

    /// The records used, base to target.
    pub fn steps(&self) -> Vec<usize> {
        self.prefix.iter().chain(self.suffix.iter()).map(|s| s.rec).collect()
    }

    /// Origin of line `y` (1-based) of the target.
    pub fn origin_of(&self, y: u32) -> Origin {
        let mut y = y;
        for s in self.suffix.iter().rev() {
            if s.binary {
                return Origin::Step(s.rec);
            }
            match map_back(&s.hunks, y) {
                Back::Introduced(_) => return Origin::Step(s.rec),
                Back::Line(v) => y = v,
            }
        }
        if let Some(g) = &self.gap {
            if g.diff.binary {
                return Origin::Unexplained;
            }
            match map_back(&g.diff.hunks, y) {
                Back::Introduced(h) => return g.matched[h].map(Origin::Step).unwrap_or(Origin::Unexplained),
                Back::Line(v) => y = v,
            }
        }
        for s in self.prefix.iter().rev() {
            if s.binary {
                return Origin::Step(s.rec);
            }
            match map_back(&s.hunks, y) {
                Back::Introduced(_) => return Origin::Step(s.rec),
                Back::Line(v) => y = v,
            }
        }
        Origin::Base(y)
    }

    /// Who removed line `x` (1-based) of the base; `Base` = it survives.
    pub fn removed_origin(&self, x: u32) -> Origin {
        let mut x = x;
        for s in &self.prefix {
            if s.binary {
                return Origin::Step(s.rec);
            }
            match map_fwd(&s.hunks, x) {
                Fwd::Removed(_) => return Origin::Step(s.rec),
                Fwd::Line(v) => x = v,
            }
        }
        if let Some(g) = &self.gap {
            if g.diff.binary {
                return Origin::Unexplained;
            }
            match map_fwd(&g.diff.hunks, x) {
                Fwd::Removed(h) => return g.matched[h].map(Origin::Step).unwrap_or(Origin::Unexplained),
                Fwd::Line(v) => x = v,
            }
        }
        for s in &self.suffix {
            if s.binary {
                return Origin::Step(s.rec);
            }
            match map_fwd(&s.hunks, x) {
                Fwd::Removed(_) => return Origin::Step(s.rec),
                Fwd::Line(v) => x = v,
            }
        }
        Origin::Base(x)
    }
}

/// Most candidate versions tried from each end when looking for the smallest gap.
const MAX_GAP_CANDIDATES: usize = 24;

/// Explain `target` relative to `base` with `recs` (all for one path).
/// `base = None` means the history before the records is unknown (no VCS);
/// `fetch` returns a blob's content by git id when it is still stored.
pub fn explain(recs: &[EditRec], base: Option<Version<'_>>, target: Version<'_>, fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Explained {
    let steps = |idx: &[usize]| -> Vec<Step> { idx.iter().map(|&i| Step { rec: i, binary: recs[i].binary, hunks: recs[i].hunks.clone() }).collect() };
    let mut order: Vec<usize> = (0..recs.len()).collect();
    order.sort_by_key(|&i| recs[i].seq);
    let max_seq = |p: &[usize]| p.iter().map(|&i| recs[i].seq).max().unwrap_or(0);
    let target_node: Node = target.node.map(str::to_string);

    // Backward from the target: the most recent record producing each version.
    let mut back: HashMap<Node, Vec<usize>> = HashMap::new();
    back.insert(target_node.clone(), Vec::new());
    for &i in order.iter().rev() {
        let (from, to) = (node(&recs[i].before), node(&recs[i].after));
        if from == to || back.contains_key(&from) {
            continue;
        }
        if let Some(rest) = back.get(&to) {
            let mut v = vec![i];
            v.extend_from_slice(rest);
            back.insert(from, v);
        }
    }

    let Some(base) = base else {
        // No base to compare with: trace as far back as the records go.
        let best = back.values().max_by_key(|v| (v.len(), max_seq(v))).cloned().unwrap_or_default();
        return Explained { prefix: Vec::new(), gap: None, suffix: steps(&best) };
    };
    let base_node: Node = base.node.map(str::to_string);

    // Forward from the base: the most recent way to reach each version.
    let mut reach: HashMap<Node, Vec<usize>> = HashMap::new();
    reach.insert(base_node.clone(), Vec::new());
    for &i in &order {
        let (from, to) = (node(&recs[i].before), node(&recs[i].after));
        if from == to {
            continue;
        }
        if let Some(p) = reach.get(&from) {
            let mut p = p.clone();
            p.push(i);
            reach.insert(to, p);
        }
    }

    if let Some(p) = reach.get(&target_node) {
        return Explained { prefix: steps(p), gap: None, suffix: Vec::new() };
    }
    if let Some(s) = back.get(&base_node) {
        return Explained { prefix: Vec::new(), gap: None, suffix: steps(s) };
    }
    if let Some((p, s)) = reach
        .iter()
        .filter_map(|(n, p)| back.get(n).map(|s| (p, s)))
        .max_by_key(|(p, s)| max_seq(p).max(max_seq(s)))
    {
        return Explained { prefix: steps(p), gap: None, suffix: steps(s) };
    }

    // No chain: find the closest pair of versions reachable from both ends.
    let content = |n: &Node| -> Option<Vec<u8>> {
        match n {
            _ if *n == base_node => base.bytes.map(<[u8]>::to_vec),
            _ if *n == target_node => target.bytes.map(<[u8]>::to_vec),
            None => Some(Vec::new()),
            Some(id) => fetch(id),
        }
    };
    let mut froms: Vec<(&Node, &Vec<usize>)> = reach.iter().collect();
    froms.sort_by_key(|(_, p)| std::cmp::Reverse(max_seq(p)));
    let mut tos: Vec<(&Node, &Vec<usize>)> = back.iter().collect();
    tos.sort_by_key(|(_, s)| std::cmp::Reverse(max_seq(s)));
    let froms: Vec<_> = froms.into_iter().filter_map(|(n, p)| content(n).map(|c| (c, p))).take(MAX_GAP_CANDIDATES).collect();
    let tos: Vec<_> = tos.into_iter().filter_map(|(n, s)| content(n).map(|c| (c, s))).take(MAX_GAP_CANDIDATES).collect();
    // (weight, most recent record, gap diff, prefix, suffix)
    type Candidate<'r> = (u64, u64, LineDiff, &'r Vec<usize>, &'r Vec<usize>);
    let mut best: Option<Candidate> = None;
    for (fc, p) in &froms {
        for (tc, s) in &tos {
            let Ok(d) = diff_bytes(fc, tc) else { continue };
            let (w, recent) = (d.weight(), max_seq(p).max(max_seq(s)));
            if best.as_ref().is_none_or(|b| (w, std::cmp::Reverse(recent)) < (b.0, std::cmp::Reverse(b.1))) {
                best = Some((w, recent, d, p, s));
            }
        }
    }
    let Some((_, _, diff, p, s)) = best else {
        // Contents unknown on one side: nothing can be attributed.
        return Explained { prefix: Vec::new(), gap: Some(Gap { diff: LineDiff { binary: true, hunks: Vec::new() }, matched: Vec::new() }), suffix: Vec::new() };
    };
    let matched = diff
        .hunks
        .iter()
        .map(|h| order.iter().rev().copied().find(|&i| !recs[i].binary && recs[i].hunks.iter().any(|r| r == h)))
        .collect();
    Explained { prefix: steps(p), gap: Some(Gap { diff, matched }), suffix: steps(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[&str]) -> Vec<u8> {
        lines.iter().map(|l| format!("{l}\n")).collect::<String>().into_bytes()
    }

    fn lines(b: &[u8]) -> Vec<String> {
        String::from_utf8_lossy(b).lines().map(str::to_string).collect()
    }

    /// Tiny deterministic generator (no extra dependency).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    /// Unique lines so the true origin of every line is known.
    fn mutate(r: &mut Rng, old: &[String], tag: usize) -> Vec<String> {
        let mut v = old.to_vec();
        for k in 0..(1 + r.below(4)) {
            let at = r.below(v.len() as u64 + 1) as usize;
            match r.below(3) {
                0 => {
                    for j in 0..(1 + r.below(3)) {
                        v.insert(at.min(v.len()), format!("new {tag}.{k}.{j}"));
                    }
                }
                1 if !v.is_empty() => {
                    let n = (1 + r.below(3) as usize).min(v.len() - at.min(v.len() - 1));
                    let at = at.min(v.len() - 1);
                    v.drain(at..at + n);
                }
                _ if !v.is_empty() => {
                    let at = at.min(v.len() - 1);
                    v[at] = format!("changed {tag}.{k}");
                }
                _ => v.push(format!("tail {tag}.{k}")),
            }
        }
        v
    }

    #[test]
    fn mapping_matches_ground_truth_on_random_edits() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        for round in 0..300 {
            let n = r.below(30) as usize;
            let old: Vec<String> = (0..n).map(|i| format!("line {round}.{i}")).collect();
            let new = mutate(&mut r, &old, round);
            let ob = text(&old.iter().map(String::as_str).collect::<Vec<_>>());
            let nb = text(&new.iter().map(String::as_str).collect::<Vec<_>>());
            let d = diff_bytes(&ob, &nb).unwrap();
            for (y, l) in new.iter().enumerate() {
                let y = y as u32 + 1;
                match (old.iter().position(|o| o == l), map_back(&d.hunks, y)) {
                    (Some(x), Back::Line(m)) => assert_eq!(m, x as u32 + 1, "round {round}: {old:?} -> {new:?}, line {y}"),
                    (None, Back::Introduced(_)) => {}
                    (Some(_), Back::Introduced(_)) => {} // a moved line the diff shows as removed+added
                    (None, Back::Line(m)) => panic!("round {round}: new line {y} {l:?} mapped to old {m}: {old:?} -> {new:?} {:?}", d.hunks),
                }
            }
            for (x, l) in old.iter().enumerate() {
                let x = x as u32 + 1;
                match (new.iter().position(|o| o == l), map_fwd(&d.hunks, x)) {
                    (Some(y), Fwd::Line(m)) => assert_eq!(m, y as u32 + 1, "round {round}: forward {x}"),
                    (None, Fwd::Removed(_)) | (Some(_), Fwd::Removed(_)) => {}
                    (None, Fwd::Line(m)) => panic!("round {round}: removed line {x} {l:?} mapped to {m}"),
                }
            }
        }
    }

    fn rec(seq: u64, agent: &str, before: &[u8], after: &[u8]) -> EditRec {
        let d = diff_bytes(before, after).unwrap();
        EditRec { seq, agent: agent.into(), run: None, path: "f".into(), before: Some(BlobRef::of(before)), after: Some(BlobRef::of(after)), binary: d.binary, hunks: d.hunks }
    }

    #[test]
    fn chains_gaps_and_content_matches() {
        let v0 = text(&["a", "b", "c", "d", "e"]);
        let v1 = text(&["a", "B1", "c", "d", "e"]);
        let v2 = text(&["a", "B1", "c", "D2", "e", "f2"]);
        let v3 = text(&["a", "B1", "c", "D2", "E3", "f2"]);
        let recs = vec![rec(1, "x", &v0, &v1), rec(2, "y", &v1, &v2)];
        let none = |_: &str| -> Option<Vec<u8>> { None };
        let id0 = git_blob_id(&v0);
        let id2 = git_blob_id(&v2);
        let base = Version { node: Some(&id0), bytes: Some(&v0) };
        let ex = explain(&recs, Some(base), Version { node: Some(&id2), bytes: Some(&v2) }, &none);
        assert!(ex.complete());
        let o: Vec<Origin> = (1..=6).map(|y| ex.origin_of(y)).collect();
        assert_eq!(o, [Origin::Base(1), Origin::Step(0), Origin::Base(3), Origin::Step(1), Origin::Base(5), Origin::Step(1)]);
        assert_eq!(ex.removed_origin(2), Origin::Step(0));
        assert_eq!(ex.removed_origin(4), Origin::Step(1));
        assert_eq!(ex.removed_origin(5), Origin::Base(5), "e survives at line 5");

        // v3 has an unrecorded change after v2; v1/v2 contents come from the store.
        let store: HashMap<String, Vec<u8>> = [(git_blob_id(&v1), v1.clone()), (git_blob_id(&v2), v2.clone())].into_iter().collect();
        let fetch = |id: &str| store.get(id).cloned();
        let id3 = git_blob_id(&v3);
        let ex = explain(&recs, Some(base), Version { node: Some(&id3), bytes: Some(&v3) }, &fetch);
        assert!(!ex.complete());
        let o: Vec<Origin> = (1..=6).map(|y| ex.origin_of(y)).collect();
        assert_eq!(o, [Origin::Base(1), Origin::Step(0), Origin::Base(3), Origin::Step(1), Origin::Unexplained, Origin::Step(1)]);

        // Without the stored contents only an identical hunk can still be matched.
        let ex = explain(&recs[..1], Some(base), Version { node: Some(&id3), bytes: Some(&v3) }, &none);
        let o: Vec<Origin> = (1..=6).map(|y| ex.origin_of(y)).collect();
        assert_eq!(o[1], Origin::Step(0), "B1 hunk is identical to record 0's");
        assert_eq!(o[3], Origin::Unexplained);

        // An unrecorded change before the records: traced from the target end.
        let w0 = text(&["a", "b", "c", "d", "e", "W"]);
        let w1 = text(&["a", "B1", "c", "d", "e", "W"]);
        let recs2 = vec![rec(1, "x", &w0, &w1)];
        let store2: HashMap<String, Vec<u8>> = [(git_blob_id(&w0), w0.clone())].into_iter().collect();
        let fetch2 = |id: &str| store2.get(id).cloned();
        let idw1 = git_blob_id(&w1);
        let ex = explain(&recs2, Some(base), Version { node: Some(&idw1), bytes: Some(&w1) }, &fetch2);
        let o: Vec<Origin> = (1..=6).map(|y| ex.origin_of(y)).collect();
        assert_eq!(o, [Origin::Base(1), Origin::Step(0), Origin::Base(3), Origin::Base(4), Origin::Base(5), Origin::Unexplained]);
        assert_eq!(lines(&w1).len(), 6);
    }

    #[test]
    fn line_counts() {
        assert_eq!(line_count(b""), 0);
        assert_eq!(line_count(b"a"), 1);
        assert_eq!(line_count(b"a\n"), 1);
        assert_eq!(line_count(b"a\nb"), 2);
    }
}
