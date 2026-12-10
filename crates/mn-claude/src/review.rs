//! Reviewing one run's changes: the diff of every changed file against the
//! run's baseline (`baseline.rs`), and rejecting it per hunk or per file.
//!
//! A hunk is one run of changed lines in the diff between a file's content
//! before the run and after it; hunks are numbered in file order and the
//! numbering never changes, because both contents are in the baseline store.
//!
//! Rejecting writes into the project, so it is strict about what is there:
//!
//! * The file is expected to hold what the review last left in it (the
//!   run's result with the already rejected hunks put back). If it does, the
//!   result of the rejection is written exactly.
//! * If it was edited since, the pre-run lines are merged in only when no
//!   later edit touches the lines being rejected; the later edits are kept.
//!   Otherwise the rejection is refused and nothing is written.
//! * Rejecting every hunk of a file the run created removes the file;
//!   rejecting a deletion puts the file back. A file that is binary or too
//!   large to diff can only be rejected whole, and only while it is still
//!   exactly as the run left it.
//! * A file whose pre-run content was not saved cannot be rejected at all.
//!
//! Accepting changes nothing on disk; it records that a hunk was reviewed.

use crate::baseline::{self, Change, Decision, Entry, Kind};
use serde::Serialize;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;

/// Largest content (per side) shown as a line diff.
pub const MAX_TEXT: u64 = 1 << 20;
/// A current file beyond this is not read for comparison; it counts as edited.
const MAX_CURRENT: u64 = 16 << 20;
const CONTEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The run's change is in the file.
    Applied,
    /// Some hunks were rejected.
    Partial,
    /// The pre-run content was put back.
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HunkState {
    Applied,
    Rejected,
    /// The lines were edited after the run ended; rejecting would be refused.
    Edited,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileSummary {
    pub path: String,
    pub kind: Kind,
    pub binary: bool,
    /// Text, but too large to show as a diff.
    pub too_large: bool,
    /// The pre-run state can be put back.
    pub restorable: bool,
    /// Why the file is not shown as a diff or cannot be restored.
    pub problem: Option<String>,
    pub added: usize,
    pub removed: usize,
    pub hunks: usize,
    /// Hunks rejected so far.
    pub rejected: usize,
    pub state: State,
    /// The file no longer holds what the review left in it.
    pub edited: bool,
    pub accepted: bool,
}

/// Same shape as the version-control diff lines the UI already renders.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub kind: &'static str,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HunkView {
    pub index: usize,
    pub header: String,
    pub lines: Vec<Line>,
    pub state: HunkState,
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileDetail {
    #[serde(flatten)]
    pub summary: FileSummary,
    /// Text before and after the run; `None` when absent, binary, too large or not saved.
    pub before: Option<String>,
    pub after: Option<String>,
    pub diff: Vec<HunkView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunDiff {
    pub run: String,
    pub finished_ms: u64,
    pub files: Vec<FileSummary>,
    /// More files changed than are listed.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Refusal {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RejectAll {
    /// Files put back to their pre-run state by this call.
    pub rejected: Vec<String>,
    pub refused: Vec<Refusal>,
}

// --------------------------------------------------------------------- sides

/// One side (before or after the run) of a changed file.
enum Side {
    Absent,
    /// The content is not in the store.
    Unsaved,
    /// Stored, but not shown as lines.
    Opaque { binary: bool },
    Text(String),
}

fn side(root: &Path, entry: Option<&Entry>) -> Side {
    let Some(e) = entry else { return Side::Absent };
    let Some(hash) = e.hash.as_deref().filter(|_| e.saved) else { return Side::Unsaved };
    if e.size > MAX_TEXT {
        return Side::Opaque { binary: false };
    }
    match baseline::read_object(root, hash) {
        Err(_) => Side::Unsaved,
        Ok(bytes) if bytes.contains(&0) => Side::Opaque { binary: true },
        Ok(bytes) => String::from_utf8(bytes).map(Side::Text).unwrap_or(Side::Opaque { binary: true }),
    }
}

/// `Some(text)` when the side can take part in a line diff.
fn as_text(s: &Side) -> Option<Option<&str>> {
    match s {
        Side::Absent => Some(None),
        Side::Text(t) => Some(Some(t)),
        _ => None,
    }
}

/// What is at a path right now.
enum Current {
    Absent,
    Bytes(Vec<u8>),
    /// A folder, a link, unreadable or huge.
    Other,
}

fn current(root: &Path, rel: &str) -> Current {
    let path = root.join(rel);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Current::Absent,
        Ok(md) if md.is_file() && md.len() <= MAX_CURRENT => std::fs::read(&path).map(Current::Bytes).unwrap_or(Current::Other),
        _ => Current::Other,
    }
}

/// Does the path hold exactly what `entry` describes?
fn matches(root: &Path, rel: &str, entry: Option<&Entry>) -> bool {
    let path = root.join(rel);
    match (entry, std::fs::symlink_metadata(&path)) {
        (None, Err(e)) => e.kind() == std::io::ErrorKind::NotFound,
        (Some(e), Ok(md)) if md.is_file() && md.len() == e.size => match &e.hash {
            Some(h) => baseline::hash_file(&path).is_ok_and(|x| x == *h),
            None => md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_nanos() as i64 == e.mtime),
        },
        _ => false,
    }
}

// --------------------------------------------------------------------- hunks

/// One run of changed lines: `old` in the lines before, `new` in the lines after.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    old: Range<usize>,
    new: Range<usize>,
}

/// Lines with their terminators, so joining them gives back the exact bytes.
fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn blocks(a: &[&str], b: &[&str]) -> Vec<Block> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut out: Vec<Block> = Vec::new();
    for op in similar::capture_diff_slices_deadline(similar::Algorithm::Myers, a, b, Some(deadline)) {
        if matches!(op, similar::DiffOp::Equal { .. }) {
            continue;
        }
        let (o, n) = (op.old_range(), op.new_range());
        match out.last_mut() {
            Some(last) if last.old.end == o.start && last.new.end == n.start => {
                last.old.end = o.end;
                last.new.end = n.end;
            }
            _ => out.push(Block { old: o, new: n }),
        }
    }
    out
}

/// `after` with the rejected blocks put back, and where each block sits in the result.
fn rebuilt<'a>(before: &[&'a str], after: &[&'a str], blocks: &[Block], rejected: &BTreeSet<usize>) -> (Vec<&'a str>, Vec<Range<usize>>) {
    let (mut out, mut at, mut pos) = (Vec::new(), Vec::new(), 0);
    for (i, b) in blocks.iter().enumerate() {
        out.extend_from_slice(&after[pos..b.new.start]);
        let start = out.len();
        out.extend_from_slice(if rejected.contains(&i) { &before[b.old.clone()] } else { &after[b.new.clone()] });
        at.push(start..out.len());
        pos = b.new.end;
    }
    out.extend_from_slice(&after[pos..]);
    (out, at)
}

fn all_rejected(dec: &Decision, hunks: usize) -> bool {
    dec.whole || (hunks > 0 && (0..hunks).all(|i| dec.rejected.contains(&i)))
}

/// The line diff of one file and what the review expects on disk.
struct TextDiff<'a> {
    before: Option<&'a str>,
    after: Option<&'a str>,
    b: Vec<&'a str>,
    a: Vec<&'a str>,
    blocks: Vec<Block>,
}

impl<'a> TextDiff<'a> {
    fn new(before: Option<&'a str>, after: Option<&'a str>) -> Self {
        let (b, a) = (split(before.unwrap_or("")), split(after.unwrap_or("")));
        let blocks = blocks(&b, &a);
        Self { before, after, b, a, blocks }
    }

    /// The content the file should have under `dec`; `None` is "no file".
    fn expected(&self, dec: &Decision) -> Option<String> {
        if all_rejected(dec, self.blocks.len()) {
            self.before.map(str::to_string)
        } else if dec.rejected.is_empty() {
            self.after.map(str::to_string)
        } else {
            Some(rebuilt(&self.b, &self.a, &self.blocks, &dec.rejected).0.concat())
        }
    }
}

fn holds(cur: &Current, expected: &Option<String>) -> bool {
    match (cur, expected) {
        (Current::Absent, None) => true,
        (Current::Bytes(b), Some(t)) => b == t.as_bytes(),
        _ => false,
    }
}

/// Ranges that share a line or a boundary: an insertion right at the edge
/// of a rejected hunk counts, since its place after the merge is ambiguous.
fn touches(x: &Range<usize>, y: &Range<usize>) -> bool {
    x.start <= y.end && y.start <= x.end
}

// ---------------------------------------------------------------------- view

fn shown(line: &str) -> String {
    let l = line.strip_suffix('\n').unwrap_or(line);
    l.strip_suffix('\r').unwrap_or(l).to_string()
}

fn hunk_lines(d: &TextDiff, blk: &Block) -> Vec<Line> {
    let mut lines = Vec::new();
    let lead = blk.old.start.min(CONTEXT);
    for k in 0..lead {
        let (o, n) = (blk.old.start - lead + k, blk.new.start - lead + k);
        lines.push(Line { kind: "context", old: Some(o + 1), new: Some(n + 1), text: shown(d.b[o]) });
    }
    lines.extend(blk.old.clone().map(|o| Line { kind: "remove", old: Some(o + 1), new: None, text: shown(d.b[o]) }));
    lines.extend(blk.new.clone().map(|n| Line { kind: "add", old: None, new: Some(n + 1), text: shown(d.a[n]) }));
    for k in 0..CONTEXT.min(d.b.len() - blk.old.end) {
        lines.push(Line { kind: "context", old: Some(blk.old.end + k + 1), new: Some(blk.new.end + k + 1), text: shown(d.b[blk.old.end + k]) });
    }
    lines
}

fn unsaved_reason(change: &Change) -> String {
    let why = if change.before.as_ref().is_some_and(|e| e.hash.is_none()) {
        "it is larger than the size limit for baselines"
    } else {
        "the baseline's storage budget was used up, or its store was cleared"
    };
    format!("The content of {} from before the run was not saved ({why}), so the change cannot be shown or undone here.", change.path)
}

fn inspect(root: &Path, change: &Change, dec: &Decision, with_lines: bool) -> FileDetail {
    let (before, after) = (side(root, change.before.as_ref()), side(root, change.after.as_ref()));
    let restorable = !matches!(before, Side::Unsaved);
    let mut s = FileSummary {
        path: change.path.clone(),
        kind: change.kind,
        binary: matches!(before, Side::Opaque { binary: true }) || matches!(after, Side::Opaque { binary: true }),
        too_large: false,
        restorable,
        problem: None,
        added: 0,
        removed: 0,
        hunks: 0,
        rejected: 0,
        state: State::Applied,
        edited: false,
        accepted: dec.accepted_file,
    };
    let (Some(bt), Some(at)) = (as_text(&before), as_text(&after)) else {
        s.too_large = !s.binary;
        s.state = if dec.whole { State::Rejected } else { State::Applied };
        let expected = if dec.whole { change.before.as_ref() } else { change.after.as_ref() };
        s.edited = !matches(root, &change.path, expected);
        s.problem = Some(if !restorable {
            unsaved_reason(change)
        } else if s.binary {
            "Binary file: it can be rejected only as a whole.".into()
        } else {
            "Too large to show as a diff: it can be rejected only as a whole.".into()
        });
        return FileDetail { summary: s, before: None, after: None, diff: Vec::new() };
    };

    let d = TextDiff::new(bt, at);
    let n = d.blocks.len();
    let all = all_rejected(dec, n);
    let expected = d.expected(dec);
    let cur = current(root, &change.path);
    s.edited = !holds(&cur, &expected);
    s.hunks = n;
    s.added = d.blocks.iter().map(|b| b.new.len()).sum();
    s.removed = d.blocks.iter().map(|b| b.old.len()).sum();
    s.rejected = if all { n } else { dec.rejected.iter().filter(|i| **i < n).count() };
    s.state = if all { State::Rejected } else if s.rejected > 0 { State::Partial } else { State::Applied };
    s.accepted = dec.accepted_file || (n > 0 && (0..n).all(|i| dec.accepted.contains(&i)));

    // Which applied hunks did a later edit reach?
    let mut reached = vec![s.edited; n];
    if let (true, Some(exp), Current::Bytes(bytes)) = (s.edited && !all, &expected, &cur) {
        if let Ok(now) = std::str::from_utf8(bytes) {
            let later = blocks(&split(exp), &split(now));
            let at = rebuilt(&d.b, &d.a, &d.blocks, &dec.rejected).1;
            reached = at.iter().map(|r| later.iter().any(|x| touches(&x.old, r))).collect();
        }
    }
    let diff = d
        .blocks
        .iter()
        .enumerate()
        .map(|(i, blk)| HunkView {
            index: i,
            header: format!("@@ -{},{} +{},{} @@", blk.old.start + 1, blk.old.len(), blk.new.start + 1, blk.new.len()),
            lines: if with_lines { hunk_lines(&d, blk) } else { Vec::new() },
            state: if all || dec.rejected.contains(&i) {
                HunkState::Rejected
            } else if reached[i] {
                HunkState::Edited
            } else {
                HunkState::Applied
            },
            accepted: dec.accepted_file || dec.accepted.contains(&i),
        })
        .collect();
    FileDetail { summary: s, before: bt.map(str::to_string), after: at.map(str::to_string), diff }
}

fn load(root: &Path, id: &str) -> Result<baseline::RunChanges, String> {
    baseline::load_changes(root, id).ok_or_else(|| format!("The baseline of this run is no longer kept (the newest {} runs are).", baseline::KEEP_RUNS))
}

/// The files run `id` changed, with counts and review state.
pub fn run_diff(root: &Path, id: &str) -> Result<RunDiff, String> {
    let run = load(root, id)?;
    let none = Decision::default();
    let files = run.changes.iter().map(|c| inspect(root, c, run.decisions.get(&c.path).unwrap_or(&none), false).summary).collect();
    Ok(RunDiff { run: run.run, finished_ms: run.finished_ms, files, truncated: run.truncated })
}

/// One changed file: text before and after, and its hunks.
pub fn file_detail(root: &Path, id: &str, path: &str) -> Result<FileDetail, String> {
    let run = load(root, id)?;
    let change = run.changes.iter().find(|c| c.path == path).ok_or("That file is not among this run's changes.")?;
    Ok(inspect(root, change, run.decisions.get(path).unwrap_or(&Decision::default()), true))
}

// -------------------------------------------------------------------- reject

/// Replace (or with `None` remove) a project file. Through a temp file in
/// the same folder, keeping the permissions of the file being replaced.
fn write_file(root: &Path, rel: &str, content: Option<&[u8]>, mode: Option<u32>) -> Result<(), String> {
    if rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") || Path::new(rel).is_absolute() {
        return Err(format!("{rel} is not a path inside the project."));
    }
    let path = root.join(rel);
    let parent = path.parent().ok_or("not a file path")?;
    let fail = |e: std::io::Error| format!("Cannot write {rel}: {e}");
    if content.is_some() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    // A folder that became a link out of the project is not followed.
    if let (Ok(p), Ok(r)) = (parent.canonicalize(), root.canonicalize()) {
        if !p.starts_with(&r) {
            return Err(format!("{rel} is no longer inside the project folder."));
        }
    }
    let existing = std::fs::symlink_metadata(&path).ok();
    if existing.as_ref().is_some_and(|md| !md.is_file()) {
        return Err(format!("{rel} is no longer a regular file."));
    }
    let Some(bytes) = content else {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(fail(e)),
            _ => Ok(()),
        };
    };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = parent.join(format!(".{name}.mn-reject-{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        std::fs::write(&tmp, bytes)?;
        if let Some(md) = &existing {
            std::fs::set_permissions(&tmp, md.permissions())?;
        } else if let Some(mode) = mode.filter(|m| *m != 0) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
            }
            let _ = mode;
        }
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    })
}

fn edited_message(path: &str) -> String {
    format!("{path} was edited after the run ended, and the edit overlaps what would be put back. Nothing was changed; undo that part by hand, or keep the run's change.")
}

fn reject_text(root: &Path, change: &Change, dec: &mut Decision, d: &TextDiff, hunks: Option<&[usize]>) -> Result<(), String> {
    let path = change.path.as_str();
    let n = d.blocks.len();
    let mut next = dec.clone();
    match hunks {
        Some(h) if h.is_empty() || h.iter().any(|i| *i >= n) => return Err("That change is not part of this run's diff.".into()),
        Some(h) => next.rejected.extend(h),
        None => {
            next.whole = true;
            next.rejected.extend(0..n);
        }
    }
    let (old, new) = (d.expected(dec), d.expected(&next));
    let mode = change.before.as_ref().map(|e| e.mode);
    let cur = current(root, path);
    if holds(&cur, &new) {
        *dec = next;
        return Ok(());
    }
    if holds(&cur, &old) {
        write_file(root, path, new.as_deref().map(str::as_bytes), mode)?;
        *dec = next;
        return Ok(());
    }

    // The file was edited since: merge, unless the edit reaches these lines.
    let todo: Vec<usize> = next.rejected.difference(&dec.rejected).copied().collect();
    let (old_text, bytes) = match (&old, &cur) {
        (Some(t), Current::Bytes(b)) => (t, b),
        (_, Current::Absent) => return Err(format!("{path} was deleted after the run ended, so there is nothing to put the earlier lines back into. Nothing was changed.")),
        (None, _) => return Err(format!("{path} exists again: it was created after the run ended. Nothing was changed.")),
        _ => return Err(edited_message(path)),
    };
    if todo.is_empty() || all_rejected(dec, n) {
        // Already put back earlier; what was edited since is not ours to undo.
        *dec = next;
        return Ok(());
    }
    let now = std::str::from_utf8(bytes).map_err(|_| edited_message(path))?;
    let (base, mine) = (split(old_text), split(now));
    let later = blocks(&base, &mine);
    let at = rebuilt(&d.b, &d.a, &d.blocks, &dec.rejected).1;
    if todo.iter().any(|i| later.iter().any(|x| touches(&x.old, &at[*i]))) {
        return Err(edited_message(path));
    }
    let mut edits: Vec<(Range<usize>, &[&str])> = later.iter().map(|x| (x.old.clone(), &mine[x.new.clone()])).collect();
    edits.extend(todo.iter().map(|i| (at[*i].clone(), &d.b[d.blocks[*i].old.clone()])));
    edits.sort_by_key(|(r, _)| r.start);
    let (mut out, mut pos) = (String::with_capacity(now.len()), 0);
    for (range, lines) in edits {
        out.extend(base[pos..range.start].iter().copied());
        out.extend(lines.iter().copied());
        pos = range.end;
    }
    out.extend(base[pos..].iter().copied());
    write_file(root, path, Some(out.as_bytes()), mode)?;
    *dec = next;
    Ok(())
}

fn reject_whole(root: &Path, change: &Change, dec: &mut Decision, hunks: Option<&[usize]>) -> Result<(), String> {
    let path = change.path.as_str();
    if hunks.is_some() {
        return Err(format!("{path} is not shown as lines; it can only be rejected as a whole file."));
    }
    if dec.whole || matches(root, path, change.before.as_ref()) {
        dec.whole = true;
        return Ok(());
    }
    if !matches(root, path, change.after.as_ref()) {
        return Err(format!("{path} was changed after the run ended. Nothing was changed; it can only be put back while it is exactly as the run left it."));
    }
    let content = match &change.before {
        None => None,
        Some(e) => Some(baseline::read_object(root, e.hash.as_deref().unwrap_or_default()).map_err(|e| format!("Cannot restore {path}: {e}."))?),
    };
    write_file(root, path, content.as_deref(), change.before.as_ref().map(|e| e.mode))?;
    dec.whole = true;
    Ok(())
}

fn reject_change(root: &Path, change: &Change, dec: &mut Decision, hunks: Option<&[usize]>) -> Result<(), String> {
    let (before, after) = (side(root, change.before.as_ref()), side(root, change.after.as_ref()));
    if matches!(before, Side::Unsaved) {
        return Err(unsaved_reason(change));
    }
    match (as_text(&before), as_text(&after)) {
        (Some(b), Some(a)) => reject_text(root, change, dec, &TextDiff::new(b, a), hunks),
        _ => reject_whole(root, change, dec, hunks),
    }
}

/// Put back the pre-run lines of the given hunks of `path`, or with `None`
/// the whole file (removing a file the run created, restoring one it
/// deleted). Refused, with nothing written, when a later edit is in the way.
pub fn reject(root: &Path, id: &str, path: &str, hunks: Option<&[usize]>) -> Result<(), String> {
    let mut run = load(root, id)?;
    let change = run.changes.iter().find(|c| c.path == path).ok_or("That file is not among this run's changes.")?.clone();
    let mut dec = run.decisions.get(path).cloned().unwrap_or_default();
    reject_change(root, &change, &mut dec, hunks)?;
    run.decisions.insert(path.to_string(), dec);
    baseline::save_changes(root, &run)
}

/// Reject every file of the run that can be. Files in the way are reported, not forced.
pub fn reject_all(root: &Path, id: &str) -> Result<RejectAll, String> {
    let mut run = load(root, id)?;
    let mut out = RejectAll { rejected: Vec::new(), refused: Vec::new() };
    for change in run.changes.clone() {
        let mut dec = run.decisions.get(&change.path).cloned().unwrap_or_default();
        if dec.whole {
            continue;
        }
        match reject_change(root, &change, &mut dec, None) {
            Ok(()) => {
                run.decisions.insert(change.path.clone(), dec);
                out.rejected.push(change.path);
            }
            Err(reason) => out.refused.push(Refusal { path: change.path, reason }),
        }
    }
    baseline::save_changes(root, &run)?;
    Ok(out)
}

/// Mark hunks (or with `hunks: None` the file, or with `path: None` every
/// file) as reviewed and kept, or take the mark back. Nothing on disk changes.
pub fn accept(root: &Path, id: &str, path: Option<&str>, hunks: Option<&[usize]>, on: bool) -> Result<(), String> {
    let mut run = load(root, id)?;
    let paths: Vec<String> = match path {
        Some(p) if run.changes.iter().any(|c| c.path == p) => vec![p.to_string()],
        Some(_) => return Err("That file is not among this run's changes.".into()),
        None => run.changes.iter().map(|c| c.path.clone()).collect(),
    };
    for p in paths {
        let dec = run.decisions.entry(p).or_default();
        match hunks {
            Some(h) if on => dec.accepted.extend(h.iter().filter(|i| **i < 100_000)),
            Some(h) => {
                dec.accepted.retain(|i| !h.contains(i));
                dec.accepted_file = false;
            }
            None => {
                dec.accepted_file = on;
                if !on {
                    dec.accepted.clear();
                }
            }
        }
    }
    baseline::save_changes(root, &run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::testing::*;
    use crate::baseline::Limits;

    const OLD: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";
    /// Two hunks: line 2 replaced, a line added after 9.
    const NEW: &str = "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\nnine and a half\nten\n";

    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.txt", OLD);
        write(d.path(), "other.txt", "untouched by the run\n");
        d
    }

    fn summary(root: &Path, id: &str, path: &str) -> FileSummary {
        run_diff(root, id).unwrap().files.into_iter().find(|f| f.path == path).unwrap()
    }

    #[test]
    fn the_diff_lists_files_with_counts_text_and_hunks() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || {
            write(root, "a.txt", NEW);
            write(root, "new.txt", "hello\nworld\n");
            std::fs::remove_file(root.join("other.txt")).unwrap();
        });
        let diff = run_diff(root, "run-1").unwrap();
        let rows: Vec<_> = diff.files.iter().map(|f| (f.path.as_str(), f.kind, f.added, f.removed, f.hunks, f.state, f.edited)).collect();
        assert_eq!(
            rows,
            [("a.txt", Kind::Modified, 2, 1, 2, State::Applied, false), ("new.txt", Kind::Added, 2, 0, 1, State::Applied, false), ("other.txt", Kind::Deleted, 0, 1, 1, State::Applied, false)]
        );
        assert!(diff.files.iter().all(|f| f.restorable && !f.binary && f.problem.is_none()));

        let f = file_detail(root, "run-1", "a.txt").unwrap();
        assert_eq!((f.before.as_deref(), f.after.as_deref()), (Some(OLD), Some(NEW)));
        assert_eq!(f.diff.iter().map(|h| h.header.as_str()).collect::<Vec<_>>(), ["@@ -2,1 +2,1 @@", "@@ -10,0 +10,1 @@"]);
        let first: Vec<_> = f.diff[0].lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            first,
            [
                ("context", Some(1), Some(1), "one"),
                ("remove", Some(2), None, "two"),
                ("add", None, Some(2), "TWO"),
                ("context", Some(3), Some(3), "three"),
                ("context", Some(4), Some(4), "four"),
                ("context", Some(5), Some(5), "five")
            ]
        );
        let second: Vec<_> = f.diff[1].lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(second.last().unwrap(), &("context", Some(10), Some(11), "ten"));
        assert_eq!(second[3], ("add", None, Some(10), "nine and a half"));

        let added = file_detail(root, "run-1", "new.txt").unwrap();
        assert_eq!((added.before, added.after.as_deref()), (None, Some("hello\nworld\n")));
        assert!(file_detail(root, "run-1", "nope.txt").is_err());
        assert!(run_diff(root, "run-9").unwrap_err().contains("no longer kept"));
    }

    #[test]
    fn rejecting_hunks_one_at_a_time_puts_back_only_those_lines() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || write(root, "a.txt", NEW));
        reject(root, "run-1", "a.txt", Some(&[1])).unwrap();
        assert_eq!(read(root, "a.txt"), OLD.replace("two", "TWO"));
        let s = summary(root, "run-1", "a.txt");
        assert_eq!((s.state, s.rejected, s.edited), (State::Partial, 1, false));
        let f = file_detail(root, "run-1", "a.txt").unwrap();
        assert_eq!(f.diff.iter().map(|h| h.state).collect::<Vec<_>>(), [HunkState::Applied, HunkState::Rejected]);
        // Rejecting it again is harmless; the other hunk completes the file.
        reject(root, "run-1", "a.txt", Some(&[1])).unwrap();
        reject(root, "run-1", "a.txt", Some(&[0])).unwrap();
        assert_eq!(read(root, "a.txt"), OLD);
        assert_eq!(summary(root, "run-1", "a.txt").state, State::Rejected);
        assert!(reject(root, "run-1", "a.txt", Some(&[2])).unwrap_err().contains("not part of"));
        assert!(reject(root, "run-1", "other.txt", None).unwrap_err().contains("not among"));
        // Nothing else in the tree was touched.
        assert_eq!(read(root, "other.txt"), "untouched by the run\n");
    }

    #[test]
    fn rejecting_a_new_file_removes_it_and_rejecting_a_deletion_restores_it() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || {
            write(root, "sub/new.txt", "hello\n");
            write(root, "empty.txt", "");
            std::fs::remove_file(root.join("a.txt")).unwrap();
        });
        // Per hunk or per file, a new file with nothing left of it is removed.
        reject(root, "run-1", "sub/new.txt", Some(&[0])).unwrap();
        assert!(!root.join("sub/new.txt").exists());
        reject(root, "run-1", "empty.txt", None).unwrap();
        assert!(!root.join("empty.txt").exists());
        reject(root, "run-1", "a.txt", None).unwrap();
        assert_eq!(read(root, "a.txt"), OLD);
        let states: Vec<_> = run_diff(root, "run-1").unwrap().files.iter().map(|f| (f.state, f.edited)).collect();
        assert_eq!(states, [(State::Rejected, false); 3]);
    }

    #[cfg(unix)]
    #[test]
    fn a_restored_file_gets_its_permissions_back() {
        use std::os::unix::fs::PermissionsExt;
        let d = project();
        let root = d.path();
        write(root, "tool.sh", "#!/bin/sh\necho hi\n");
        std::fs::set_permissions(root.join("tool.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        run(root, "run-1", &Limits::default(), || std::fs::remove_file(root.join("tool.sh")).unwrap());
        reject(root, "run-1", "tool.sh", None).unwrap();
        assert_eq!(std::fs::metadata(root.join("tool.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn a_later_edit_elsewhere_in_the_file_is_kept() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || write(root, "a.txt", NEW));
        // The user edits line 6 after the run; hunk 0 (line 2) is rejected.
        write(root, "a.txt", NEW.replace("six", "SIX (mine)"));
        let f = file_detail(root, "run-1", "a.txt").unwrap();
        assert!(f.summary.edited);
        assert_eq!(f.diff.iter().map(|h| h.state).collect::<Vec<_>>(), [HunkState::Applied, HunkState::Applied]);
        reject(root, "run-1", "a.txt", Some(&[0])).unwrap();
        assert_eq!(read(root, "a.txt"), NEW.replace("TWO", "two").replace("six", "SIX (mine)"));
        // And the second hunk still goes back around the user's edit.
        reject(root, "run-1", "a.txt", Some(&[1])).unwrap();
        assert_eq!(read(root, "a.txt"), OLD.replace("six", "SIX (mine)"));
    }

    #[test]
    fn a_conflicting_later_edit_refuses_the_rejection_and_writes_nothing() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || write(root, "a.txt", NEW));
        let mine = NEW.replace("TWO", "TWO, improved by hand");
        write(root, "a.txt", &mine);
        let f = file_detail(root, "run-1", "a.txt").unwrap();
        assert_eq!(f.diff.iter().map(|h| h.state).collect::<Vec<_>>(), [HunkState::Edited, HunkState::Applied]);
        let err = reject(root, "run-1", "a.txt", Some(&[0])).unwrap_err();
        assert!(err.contains("edited after the run ended"), "{err}");
        assert_eq!(read(root, "a.txt"), mine);
        // The whole file is refused too, as one of its hunks is in the way.
        assert!(reject(root, "run-1", "a.txt", None).is_err());
        assert_eq!(read(root, "a.txt"), mine);
        assert_eq!(summary(root, "run-1", "a.txt").state, State::Applied);
        // The hunk the edit did not reach can still be rejected.
        reject(root, "run-1", "a.txt", Some(&[1])).unwrap();
        assert_eq!(read(root, "a.txt"), mine.replace("nine and a half\n", ""));

        // An insertion right at the edge of a hunk is in the way as well.
        write(root, "b.txt", OLD);
        run(root, "run-2", &Limits::default(), || write(root, "b.txt", NEW));
        write(root, "b.txt", NEW.replace("TWO\n", "TWO\ninserted\n"));
        assert!(reject(root, "run-2", "b.txt", Some(&[0])).is_err());
    }

    #[test]
    fn files_deleted_or_recreated_after_the_run_are_not_overwritten() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || {
            write(root, "a.txt", NEW);
            write(root, "new.txt", "from the run\n");
            std::fs::remove_file(root.join("other.txt")).unwrap();
        });
        std::fs::remove_file(root.join("a.txt")).unwrap();
        write(root, "new.txt", "from the run\nand from me\n");
        write(root, "other.txt", "written again by hand\n");
        assert!(reject(root, "run-1", "a.txt", None).unwrap_err().contains("deleted after the run"));
        assert!(reject(root, "run-1", "new.txt", None).unwrap_err().contains("edited after the run"));
        assert!(reject(root, "run-1", "other.txt", None).unwrap_err().contains("exists again"));
        assert!(!root.join("a.txt").exists());
        assert_eq!(read(root, "new.txt"), "from the run\nand from me\n");
        assert_eq!(read(root, "other.txt"), "written again by hand\n");
        let all = reject_all(root, "run-1").unwrap();
        assert!(all.rejected.is_empty());
        assert_eq!(all.refused.len(), 3);
    }

    #[test]
    fn a_binary_file_is_flagged_and_rejected_only_whole_and_untouched() {
        let d = project();
        let root = d.path();
        let (old, new) = (vec![0u8, 1, 2, 255, 0, 7], vec![0u8, 9, 9, 255, 0, 7, 7]);
        write(root, "img.bin", &old);
        run(root, "run-1", &Limits::default(), || write(root, "img.bin", &new));
        let f = file_detail(root, "run-1", "img.bin").unwrap();
        assert!(f.summary.binary && f.summary.restorable && !f.summary.too_large);
        assert_eq!((f.before, f.after, f.diff.len(), f.summary.hunks), (None, None, 0, 0));
        assert!(f.summary.problem.unwrap().contains("Binary"));
        assert!(reject(root, "run-1", "img.bin", Some(&[0])).unwrap_err().contains("whole file"));
        // Changed since: refused.
        write(root, "img.bin", [1u8, 2, 3]);
        assert!(summary(root, "run-1", "img.bin").edited);
        assert!(reject(root, "run-1", "img.bin", None).unwrap_err().contains("changed after the run"));
        assert_eq!(std::fs::read(root.join("img.bin")).unwrap(), [1u8, 2, 3]);
        // Exactly as the run left it: restored byte for byte.
        write(root, "img.bin", &new);
        reject(root, "run-1", "img.bin", None).unwrap();
        assert_eq!(std::fs::read(root.join("img.bin")).unwrap(), old);
        let s = summary(root, "run-1", "img.bin");
        assert_eq!((s.state, s.edited), (State::Rejected, false));
    }

    #[test]
    fn a_file_without_saved_content_says_so_and_is_never_touched() {
        let d = project();
        let root = d.path();
        let limits = Limits { max_saved: 64, budget: 1 << 20 };
        write(root, "big.txt", "x".repeat(100));
        run(root, "run-1", &limits, || {
            write(root, "big.txt", "y".repeat(120));
            write(root, "big-new.txt", "z".repeat(200));
        });
        let s = summary(root, "run-1", "big.txt");
        assert!(!s.restorable && s.problem.as_ref().unwrap().contains("was not saved"), "{s:?}");
        assert!(reject(root, "run-1", "big.txt", None).unwrap_err().contains("was not saved"));
        assert_eq!(read(root, "big.txt"), "y".repeat(120));
        // A large file the run created has no "before" to lose: it can be removed.
        let n = summary(root, "run-1", "big-new.txt");
        assert!(n.restorable && n.too_large && !n.edited);
        let all = reject_all(root, "run-1").unwrap();
        assert_eq!(all.rejected, ["big-new.txt"]);
        assert_eq!(all.refused.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["big.txt"]);
        assert!(!root.join("big-new.txt").exists());
    }

    #[test]
    fn reject_all_restores_the_tree_and_leaves_everything_else_alone() {
        let d = project();
        let root = d.path();
        write(root, "gone.txt", "bye\n");
        run(root, "run-1", &Limits::default(), || {
            write(root, "a.txt", NEW);
            write(root, "new/deep/file.txt", "x\n");
            std::fs::remove_file(root.join("gone.txt")).unwrap();
        });
        // Work done after the run, in a file the run did not touch.
        write(root, "other.txt", "edited later\n");
        let all = reject_all(root, "run-1").unwrap();
        assert_eq!(all.rejected, ["a.txt", "gone.txt", "new/deep/file.txt"]);
        assert!(all.refused.is_empty());
        assert_eq!((read(root, "a.txt").as_str(), read(root, "gone.txt").as_str()), (OLD, "bye\n"));
        assert!(!root.join("new/deep/file.txt").exists());
        assert_eq!(read(root, "other.txt"), "edited later\n");
        // A second call has nothing left to do.
        assert_eq!(reject_all(root, "run-1").unwrap(), RejectAll { rejected: vec![], refused: vec![] });
    }

    #[test]
    fn line_endings_and_a_missing_final_newline_survive_exactly() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let old = "a\r\nb\r\nc";
        write(root, "w.txt", old);
        run(root, "run-1", &Limits::default(), || write(root, "w.txt", "a\r\nB\r\nc\r\nd\r\n"));
        let f = file_detail(root, "run-1", "w.txt").unwrap();
        assert!(f.diff.iter().flat_map(|h| &h.lines).all(|l| !l.text.ends_with('\r')));
        reject(root, "run-1", "w.txt", None).unwrap();
        assert_eq!(read(root, "w.txt"), old);
    }

    #[test]
    fn accepting_is_remembered_and_changes_nothing_on_disk() {
        let d = project();
        let root = d.path();
        run(root, "run-1", &Limits::default(), || {
            write(root, "a.txt", NEW);
            write(root, "new.txt", "x\n");
        });
        accept(root, "run-1", Some("a.txt"), Some(&[0]), true).unwrap();
        let f = file_detail(root, "run-1", "a.txt").unwrap();
        assert_eq!((f.diff[0].accepted, f.diff[1].accepted, f.summary.accepted), (true, false, false));
        accept(root, "run-1", Some("a.txt"), Some(&[1]), true).unwrap();
        assert!(summary(root, "run-1", "a.txt").accepted);
        accept(root, "run-1", Some("a.txt"), Some(&[1]), false).unwrap();
        assert!(!summary(root, "run-1", "a.txt").accepted);
        accept(root, "run-1", None, None, true).unwrap();
        assert!(run_diff(root, "run-1").unwrap().files.iter().all(|f| f.accepted && f.state == State::Applied));
        assert_eq!(read(root, "a.txt"), NEW);
        assert!(accept(root, "run-1", Some("zzz"), None, true).is_err());
    }
}
