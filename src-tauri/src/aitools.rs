//! Project tools for AI models (local ones especially): search, paged reads,
//! outlines, notes and tasks, CAD, inventory, version control and guarded
//! file edits. Every tool goes through the `mn-mcp` gateway, so the user's
//! tool controls, approvals and the audit trail apply.
//!
//! Each tool is a plain function over a [`Ctx`] (project root, privacy
//! policy, tool controls, local history) so it can be tested on a temp dir
//! without the app. Paths are project-relative and pass the privacy policy
//! exactly as `read_project_file` does; writes additionally refuse app and
//! VCS folders and the user's write-deny globs, keep a local-history version
//! of the old content, write atomically and report a diff.
//!
//! Deliberately absent: shell execution, key or vault access, sync, remotes,
//! SSH, radio transmit, and flashing beyond the existing tool.

use super::{AppState, CmdResult};
use mn_events::Topic;
use mn_history::history::History;
use mn_mcp::{ControlsPatch, Gateway, ModeChange, ModeTarget, Safety, ToolControls, ToolError, ToolInfo, ToolMode, ToolSpec};
use mn_privacy::Policy;
use mn_vcs::adapter::CommitScope;
use mn_vcs::routing::{self, Routing};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};

/// Largest text file the write tools create or change.
pub const MAX_EDIT_BYTES: usize = 1024 * 1024;
/// Largest file the scanning tools (search, tasks, notes) read.
const MAX_SCAN_BYTES: u64 = 1024 * 1024;
const MAX_WALK: usize = 20_000;
const MAX_READ_LINES: usize = 400;
const MAX_LINE_CHARS: usize = 400;

/// Folders the walking tools never enter.
const SKIP_DIRS: &[&str] = &[".git", ".jj", ".hg", ".svn", "node_modules", "target", ".pio", ".venv", "__pycache__", ".maker"];
/// App-private folders no tool reads, whatever the privacy policy allows.
const NO_READ: &[&str] = &[".maker/ai", ".maker/keys", ".maker/trash", ".maker/history", ".maker/snapshots"];
/// Path components no tool writes under.
const NO_WRITE_PARTS: &[&str] = &[".git", ".jj", ".hg", ".svn", ".fslckout", "_fossil_", "node_modules"];

type R<T = Value> = Result<T, ToolError>;

/// Something a tool changed, for the app to mirror (search index, events).
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Saved { path: String, text: String, created: bool },
    Deleted { path: String, trash: String },
    Renamed { from: String, to: String },
    Committed { route: String, id: String },
}

/// Candidate files for a query from the app's search index (`None`: not ready).
pub type SearchHint = Arc<dyn Fn(&str) -> Option<Vec<String>> + Send + Sync>;
/// A file changed: `(path, bytes before or None, bytes after or None)`, for
/// provenance (`sign_edit` with the actor of the call). A move is a delete
/// plus a create.
pub type EditHook = Arc<dyn Fn(&str, Option<&[u8]>, Option<&[u8]>) + Send + Sync>;
/// Commit as the calling agent (`Provenance::commit_as`): message and paths
/// (`None`: the staged changes); returns the commit id.
pub type Committer = Arc<dyn Fn(&str, Option<&[String]>) -> Result<String, String> + Send + Sync>;
/// Files larger than this are moved or deleted without a provenance record.
const MAX_SIGNED_BYTES: u64 = 64 << 20;

/// Everything a tool needs from the app.
pub struct Ctx {
    pub root: PathBuf,
    pub policy: Policy,
    pub controls: ToolControls,
    /// Local history store (merge window 0: every tool write is a version).
    pub history: Option<History>,
    pub name: String,
    pub toolchain: Option<String>,
    pub search_hint: Option<SearchHint>,
    /// OpenSCAD library folders for `cad_check`.
    pub scad_libs: Vec<PathBuf>,
    pub openscad: String,
    /// Provenance: told about every file a tool changes.
    pub on_edit: Option<EditHook>,
    /// The model engine's folder: it and every model library are never written.
    pub engine_dir: Option<PathBuf>,
    /// Commits made for an agent are signed as that agent.
    pub committer: Option<Committer>,
    /// The agent making this call (agent id, model), from the session, never
    /// from tool arguments. Circuit edits are stamped with it.
    pub agent: Option<(String, String)>,
    changes: RefCell<Vec<Change>>,
}

impl Ctx {
    pub fn new(root: &Path, policy: Policy) -> Self {
        Self {
            root: root.to_path_buf(),
            policy,
            controls: ToolControls::default(),
            history: None,
            name: root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            toolchain: None,
            search_hint: None,
            scad_libs: Vec::new(),
            openscad: "openscad".into(),
            on_edit: None,
            engine_dir: None,
            committer: None,
            agent: None,
            changes: RefCell::new(Vec::new()),
        }
    }

    fn edited(&self, rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) {
        if let Some(h) = &self.on_edit {
            h(rel, before, after);
        }
    }

    pub fn take_changes(&self) -> Vec<Change> {
        std::mem::take(&mut *self.changes.borrow_mut())
    }
}

// ------------------------------------------------------------------ helpers

fn fail(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn refuse(e: impl ToString) -> ToolError {
    ToolError::Refused(e.to_string())
}

fn bad(arg: &str, msg: impl std::fmt::Display) -> ToolError {
    ToolError::InvalidArgs(vec![format!("{arg}: {msg}")])
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn need<'a>(a: &'a Value, k: &str) -> R<&'a str> {
    s(a, k).filter(|v| !v.trim().is_empty()).ok_or_else(|| bad(k, "is required and must not be empty"))
}

/// Integer argument; small models often send numbers as strings.
fn int(a: &Value, k: &str) -> R<Option<i64>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).map(Some).ok_or_else(|| bad(k, "must be a whole number")),
        Some(Value::String(t)) => t.trim().parse::<i64>().map(Some).map_err(|_| bad(k, format!("\"{t}\" is not a whole number"))),
        Some(_) => Err(bad(k, "must be a whole number")),
    }
}

fn count(a: &Value, k: &str, default: usize, max: usize) -> R<usize> {
    Ok(int(a, k)?.map(|n| n.clamp(1, max as i64) as usize).unwrap_or(default))
}

fn flag(a: &Value, k: &str) -> bool {
    match a.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(t)) => matches!(t.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "1"),
        _ => false,
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

fn when(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn ext(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn under(rel: &str, dir: &str) -> bool {
    let r = rel.to_ascii_lowercase();
    r == dir || r.starts_with(&format!("{dir}/"))
}

/// Privacy policy plus the app-private folders. Returns the normalised path,
/// the absolute path and the path the file really lives at inside the
/// project (differs from the first for a symlink).
fn resolve(ctx: &Ctx, rel: &str) -> R<(String, PathBuf, String)> {
    let (norm, full) = ctx.policy.resolve(&ctx.root, rel.trim()).map_err(refuse)?;
    let inner = ctx.root.canonicalize().ok().and_then(|r| full.strip_prefix(r).ok().map(|p| p.to_string_lossy().replace('\\', "/"))).unwrap_or_else(|| norm.clone());
    for p in [&norm, &inner] {
        if NO_READ.iter().any(|d| under(p, d)) {
            return Err(refuse(format!("{norm} is app-private (AI settings, audit log, keys or history) and is not available to tools")));
        }
    }
    Ok((norm, full, inner))
}

/// Read a text file the way `read_project_file` does.
fn read_text(ctx: &Ctx, rel: &str) -> R<(String, String)> {
    let (norm, ..) = resolve(ctx, rel)?;
    let (_, text) = ctx.policy.read_allowed(&ctx.root, &norm).map_err(|e| match e {
        mn_privacy::Refusal::Io(m) if m.contains("No such file") || m.contains("cannot find") => fail(format!("{norm} does not exist; use list_project_files or search_project to find the right path")),
        e => refuse(e),
    })?;
    Ok((norm, text))
}

/// Why a write to `rel` is refused, if it is (pure, for tests and prompts).
pub fn write_refusal(controls: &ToolControls, rel: &str) -> Option<String> {
    let lower = rel.to_ascii_lowercase();
    if lower.split('/').any(|c| NO_WRITE_PARTS.contains(&c)) {
        return Some(format!("{rel} is inside a version-control or dependency folder that tools never change"));
    }
    if under(rel, ".maker") || lower == "maker.config.json" {
        return Some(format!("{rel} is project configuration (settings, safety profiles, AI controls); the user changes it in the app"));
    }
    if controls.denies_write(rel) {
        return Some(format!("{rel} matches a write-deny rule the user set in the AI tool settings"));
    }
    if lower.ends_with(".design.json") {
        return Some(format!("{rel} is a BLADE design; change it with the design_* tools (design_read first) so every object records who added it"));
    }
    if lower.ends_with(".circuit.json") {
        return Some(format!("{rel} is a circuit; change it with circuit_apply_ops (see circuit_ops_schema) so every part and wire records who made it"));
    }
    None
}

/// A path a write tool may create or change.
fn writable(ctx: &Ctx, rel: &str) -> R<(String, PathBuf)> {
    let (norm, full, inner) = resolve(ctx, rel)?;
    for p in [&norm, &inner] {
        if let Some(why) = write_refusal(&ctx.controls, p) {
            return Err(refuse(why));
        }
    }
    if full.is_dir() {
        return Err(fail(format!("{norm} is a folder, not a file")));
    }
    // Model weights, the runtime and the engine's settings are never a tool's to change.
    if let Some(dir) = &ctx.engine_dir {
        mn_engine::integrity::check_agent_write(&mn_engine::EngineDir::new(dir.clone()), &full).map_err(refuse)?;
    }
    Ok((norm, full))
}

/// The file's bytes for a provenance record (`None` when too large to keep).
fn bytes_for_record(full: &Path) -> Option<Vec<u8>> {
    let md = std::fs::metadata(full).ok()?;
    (md.is_file() && md.len() <= MAX_SIGNED_BYTES).then(|| std::fs::read(full).ok()).flatten()
}

/// A text file as the edit tools see it: LF line ends, original kept for history.
#[derive(Debug, Clone, PartialEq)]
pub struct Existing {
    pub text: String,
    pub raw: String,
    pub crlf: bool,
}

fn load(norm: &str, full: &Path) -> R<Option<Existing>> {
    let Ok(meta) = std::fs::metadata(full) else { return Ok(None) };
    if !meta.is_file() {
        return Err(fail(format!("{norm} is not a regular file")));
    }
    if meta.len() > MAX_EDIT_BYTES as u64 {
        return Err(refuse(format!("{norm} is {} KiB; tools only edit text files up to {} KiB", meta.len() / 1024, MAX_EDIT_BYTES / 1024)));
    }
    let bytes = std::fs::read(full).map_err(|e| fail(format!("{norm}: {e}")))?;
    if bytes.contains(&0) {
        return Err(refuse(format!("{norm} is a binary file; tools only edit text")));
    }
    let raw = String::from_utf8(bytes).map_err(|_| refuse(format!("{norm} is not UTF-8 text; edit it in the app, which keeps its encoding")))?;
    if mn_privacy::has_encrypted_tag(&raw) {
        return Err(refuse(format!("{norm} is an encrypted note; tools cannot read or change it")));
    }
    let crlf = raw.contains("\r\n");
    Ok(Some(Existing { text: if crlf { raw.replace("\r\n", "\n") } else { raw.clone() }, raw, crlf }))
}

fn existing(norm: &str, full: &Path) -> R<Existing> {
    load(norm, full)?.ok_or_else(|| fail(format!("{norm} does not exist; create it with write_file, or check the path with list_project_files")))
}

// ------------------------------------------------------------- diff + plans

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    /// First lines of a unified diff (no file header).
    pub preview: String,
}

/// Line counts and a short unified diff of `old` -> `new`.
pub fn diff_summary(old: &str, new: &str, max_lines: usize) -> DiffSummary {
    let d = similar::TextDiff::from_lines(old, new);
    let (mut added, mut removed) = (0, 0);
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    let full = d.unified_diff().context_radius(1).to_string();
    let total = full.lines().count();
    let mut preview: Vec<String> = full.lines().take(max_lines).map(|l| clip(l, 160)).collect();
    if total > max_lines {
        preview.push(format!("… {} more diff lines", total - max_lines));
    }
    DiffSummary { added, removed, preview: preview.join("\n") }
}

/// A file change worked out but not yet written. The approval prompt shows
/// it; [`apply`] writes it.
#[derive(Debug, Clone)]
pub struct Plan {
    pub path: String,
    full: PathBuf,
    pub old: Option<Existing>,
    /// New content, LF line ends.
    pub new: String,
    /// One sentence for the approval prompt.
    pub what: String,
    /// Extra result fields (e.g. the line a task landed on).
    pub extra: Value,
}

impl Plan {
    fn old_text(&self) -> &str {
        self.old.as_ref().map(|o| o.text.as_str()).unwrap_or("")
    }

    pub fn describe(&self) -> String {
        let d = diff_summary(self.old_text(), &self.new, 14);
        format!("{}\n+{} −{} lines\n{}", self.what, d.added, d.removed, d.preview)
    }
}

/// Write a plan: history version of the old content, atomic write, history
/// version of the new content, and a diff summary for the model.
pub fn apply(ctx: &Ctx, plan: Plan) -> R {
    if plan.old.as_ref().is_some_and(|o| o.text == plan.new) {
        return Ok(json!({ "path": plan.path, "changed": false, "note": "the file already has this content; nothing was written" }));
    }
    if plan.new.len() > MAX_EDIT_BYTES {
        return Err(refuse(format!("the new content is {} KiB; tools write text files up to {} KiB", plan.new.len() / 1024, MAX_EDIT_BYTES / 1024)));
    }
    if plan.new.contains('\0') {
        return Err(refuse("the content has NUL bytes; tools only write text"));
    }
    let crlf = plan.old.as_ref().is_some_and(|o| o.crlf);
    let raw = if crlf { plan.new.replace('\n', "\r\n") } else { plan.new.clone() };
    // The old content must be recoverable before it is replaced.
    if let (Some(h), Some(old)) = (&ctx.history, &plan.old) {
        h.record(&plan.path, &old.raw).map_err(|e| fail(format!("could not save a history version of {} ({e}); nothing was written", plan.path)))?;
    }
    if let Some(dir) = plan.full.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(format!("{}: {e}", plan.path)))?;
    }
    mn_project::atomic_write(&plan.full, raw.as_bytes()).map_err(|e| fail(format!("{}: {e}", plan.path)))?;
    ctx.edited(&plan.path, plan.old.as_ref().map(|o| o.raw.as_bytes()), Some(raw.as_bytes()));
    let versioned = ctx.history.as_ref().is_some_and(|h| h.record(&plan.path, &raw).is_ok());
    let d = diff_summary(plan.old_text(), &plan.new, 30);
    let created = plan.old.is_none();
    ctx.changes.borrow_mut().push(Change::Saved { path: plan.path.clone(), text: raw, created });
    let mut out = json!({
        "path": plan.path, "changed": true, "created": created,
        "added": d.added, "removed": d.removed, "total_lines": plan.new.lines().count(), "diff": d.preview,
    });
    if versioned && !created {
        out["undo"] = json!("restore_file_version with version 1 brings the previous content back");
    }
    if let (Value::Object(o), Value::Object(e)) = (&mut out, plan.extra) {
        o.extend(e);
    }
    Ok(out)
}

fn line_of(text: &str, byte: usize) -> usize {
    text[..byte].matches('\n').count() + 1
}

/// Replace `old` with `new` in `text`. `old` must occur exactly once unless
/// `all`. Errors say where the text nearly matched so the model can retry.
pub fn replace_exact(text: &str, old: &str, new: &str, all: bool) -> Result<(String, usize), String> {
    let (old, new) = (old.replace("\r\n", "\n"), new.replace("\r\n", "\n"));
    if old.is_empty() {
        return Err("old_text is empty; give the exact text to replace (or use append_to_file / insert_at_line to add text)".into());
    }
    if old == new {
        return Err("old_text and new_text are the same; nothing would change".into());
    }
    let hits: Vec<usize> = text.match_indices(&old).map(|(i, _)| i).collect();
    match hits.len() {
        0 => {
            // Same lines apart from indentation or trailing spaces?
            let want: Vec<&str> = old.lines().map(str::trim).collect();
            let lines: Vec<&str> = text.lines().collect();
            if !want.is_empty() && want.iter().any(|l| !l.is_empty()) {
                let loose: Vec<usize> = (0..lines.len().saturating_sub(want.len() - 1)).filter(|&i| want.iter().enumerate().all(|(k, w)| lines[i + k].trim() == *w)).collect();
                if let Some(i) = loose.first() {
                    return Err(format!(
                        "old_text was not found exactly, but lines {}-{} match apart from spaces or tabs. Copy the text exactly, including indentation (read it with read_file_lines).",
                        i + 1,
                        i + want.len()
                    ));
                }
            }
            let probe = old.lines().map(str::trim).find(|l| l.len() >= 3).unwrap_or(old.trim());
            let near: Vec<String> = lines.iter().enumerate().filter(|(_, l)| !probe.is_empty() && l.contains(probe)).take(5).map(|(i, l)| format!("{}: {}", i + 1, clip(l.trim(), 80))).collect();
            Err(if near.is_empty() {
                "old_text was not found in the file. Read the file with read_file_lines and copy the text exactly.".to_string()
            } else {
                format!("old_text was not found as a whole. Its first line appears on these lines: {}. Read around them with read_file_lines and copy the text exactly.", near.join(" | "))
            })
        }
        1 => Ok((text.replacen(&old, &new, 1), 1)),
        n if all => Ok((text.replace(&old, &new), n)),
        n => {
            let at: Vec<String> = hits.iter().take(8).map(|&i| line_of(text, i).to_string()).collect();
            Err(format!("old_text matches {n} places (lines {}). Add more surrounding text so it matches once, or set replace_all to true.", at.join(", ")))
        }
    }
}

fn plan_write(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let content = a.get("content").and_then(Value::as_str).ok_or_else(|| bad("content", "is required (the whole new file text)"))?;
    let old = load(&path, &full)?;
    if old.is_some() && !flag(a, "overwrite") {
        return Err(fail(format!("{path} already exists. To change part of it use edit_file; to replace all of it call write_file again with overwrite set to true.")));
    }
    let what = if old.is_some() { format!("Replace the whole file {path}") } else { format!("Create the file {path}") };
    Ok(Plan { path, full, old, new: content.replace("\r\n", "\n"), what, extra: Value::Null })
}

fn plan_edit(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let old = existing(&path, &full)?;
    let from = a.get("old_text").and_then(Value::as_str).ok_or_else(|| bad("old_text", "is required"))?;
    let to = a.get("new_text").and_then(Value::as_str).ok_or_else(|| bad("new_text", "is required (use \"\" to delete the text)"))?;
    let (new, n) = replace_exact(&old.text, from, to, flag(a, "replace_all")).map_err(|e| fail(format!("{path}: {e}")))?;
    let what = if n == 1 { format!("Edit {path}") } else { format!("Edit {path} in {n} places") };
    Ok(Plan { path, full, old: Some(old), new, what, extra: json!({ "replacements": n }) })
}

fn plan_append(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let add = need(a, "text")?.replace("\r\n", "\n");
    let old = load(&path, &full)?;
    let mut new = old.as_ref().map(|o| o.text.clone()).unwrap_or_default();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(&add);
    if !new.ends_with('\n') {
        new.push('\n');
    }
    let what = if old.is_some() { format!("Add text at the end of {path}") } else { format!("Create the file {path}") };
    Ok(Plan { path, full, old, new, what, extra: Value::Null })
}

/// Insert `add` before 1-based `line` (`lines + 1` appends).
pub fn insert_lines(text: &str, line: usize, add: &str) -> Result<String, String> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let trailing = text.ends_with('\n');
    if trailing {
        lines.pop();
    }
    if line == 0 || line > lines.len() + 1 {
        return Err(format!("line {line} is out of range; the file has {} lines (use 1 to {} to insert before a line, {} to add at the end)", lines.len(), lines.len().max(1), lines.len() + 1));
    }
    let add = add.replace("\r\n", "\n");
    let add = add.strip_suffix('\n').unwrap_or(&add);
    let mut out: Vec<&str> = lines[..line - 1].to_vec();
    out.extend(add.split('\n'));
    out.extend(&lines[line - 1..]);
    let mut s = out.join("\n");
    if trailing || text.is_empty() {
        s.push('\n');
    }
    Ok(s)
}

fn plan_insert(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let old = existing(&path, &full)?;
    let line = int(a, "line")?.ok_or_else(|| bad("line", "is required (1-based; the text goes before this line)"))?;
    let add = a.get("text").and_then(Value::as_str).ok_or_else(|| bad("text", "is required"))?;
    let new = insert_lines(&old.text, line.max(0) as usize, add).map_err(|e| fail(format!("{path}: {e}")))?;
    Ok(Plan { what: format!("Insert text before line {line} of {path}"), path, full, old: Some(old), new, extra: Value::Null })
}

fn is_date(d: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])$").unwrap());
    RE.is_match(d)
}

fn plan_add_task(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    if ext(&path) != "md" {
        return Err(bad("path", "tasks live in Markdown notes; give a .md file"));
    }
    let text = need(a, "text")?.trim();
    if text.contains('\n') {
        return Err(bad("text", "a task is one line"));
    }
    let mut item = format!("- [ ] {text}");
    if let Some(due) = s(a, "due").filter(|d| !d.trim().is_empty()) {
        if !is_date(due.trim()) {
            return Err(bad("due", format!("\"{due}\" is not a date; use YYYY-MM-DD")));
        }
        item.push_str(&format!(" @{}", due.trim()));
    }
    match s(a, "priority").map(|p| p.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => {}
        Some(p @ ("high" | "medium" | "low")) => item.push_str(&format!(" !{p}")),
        Some(p) => return Err(bad("priority", format!("\"{p}\" is not one of high, medium, low"))),
    }
    let old = load(&path, &full)?;
    let (new, line) = match &old {
        None => (format!("# Tasks\n\n{item}\n"), 3),
        Some(o) => {
            // After the last task when there is one, otherwise at the end.
            match mn_markdown::tasks::extract(&o.text).iter().map(|t| t.line).max() {
                Some(last) => (insert_lines(&o.text, last + 2, &item).map_err(fail)?, last + 2),
                None => {
                    let mut t = o.text.clone();
                    if !t.is_empty() && !t.ends_with('\n') {
                        t.push('\n');
                    }
                    t.push_str(&item);
                    t.push('\n');
                    let n = t.lines().count();
                    (t, n)
                }
            }
        }
    };
    Ok(Plan { what: format!("Add a task to {path}: {}", clip(text, 100)), path, full, old, new, extra: json!({ "line": line, "task": item }) })
}

/// Tick (or untick) the task on 1-based `line`, but only when that line
/// still holds a task containing `expect`: a stale line number must never
/// change a different task.
pub fn toggle_task(text: &str, line: usize, expect: &str, done: bool) -> Result<String, String> {
    let expect = expect.trim().to_lowercase();
    if expect.is_empty() {
        return Err("text is required: give some words of the task so the right one is changed".into());
    }
    let tasks = mn_markdown::tasks::extract(text);
    let matches = |t: &mn_markdown::Task| t.text.to_lowercase().contains(&expect);
    match tasks.iter().find(|t| t.line + 1 == line) {
        Some(t) if matches(t) => {
            if t.done == done {
                return Err(format!("the task on line {line} is already {}", if done { "done" } else { "open" }));
            }
            mn_markdown::tasks::edit_line(text, t.line, &mn_markdown::tasks::TaskEdit { done: Some(done), ..Default::default() })
        }
        found => {
            let elsewhere: Vec<String> = tasks.iter().filter(|t| matches(t)).take(5).map(|t| format!("line {}: {}", t.line + 1, clip(&t.text, 80))).collect();
            let here = match found {
                Some(t) => format!("line {line} now holds a different task (\"{}\")", clip(&t.text, 80)),
                None => format!("line {line} is not a task"),
            };
            Err(if elsewhere.is_empty() {
                format!("{here}, and no task contains that text. Call list_tasks to get current lines. Nothing was changed.")
            } else {
                format!("{here}. Tasks containing that text: {}. Call again with the right line. Nothing was changed.", elsewhere.join(" | "))
            })
        }
    }
}

fn plan_complete_task(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let old = existing(&path, &full)?;
    let line = int(a, "line")?.ok_or_else(|| bad("line", "is required (the line list_tasks reported)"))?;
    let done = a.get("done").is_none() || flag(a, "done");
    let new = toggle_task(&old.text, line.max(0) as usize, need(a, "text")?, done).map_err(|e| fail(format!("{path}: {e}")))?;
    Ok(Plan { what: format!("Mark the task on line {line} of {path} as {}", if done { "done" } else { "open" }), path, full, old: Some(old), new, extra: Value::Null })
}

/// An OpenSCAD literal for a JSON value (number, boolean, string, or a
/// vector of those). Expressions are not accepted here.
pub fn scad_literal(v: &Value) -> Result<String, String> {
    match v {
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => {
            let f = n.as_f64().filter(|f| f.is_finite()).ok_or("not a finite number")?;
            Ok(if f.fract() == 0.0 && f.abs() < 1e15 { format!("{}", f as i64) } else { format!("{f}") })
        }
        Value::String(t) => {
            if t.contains('\n') {
                return Err("a string value must be one line".into());
            }
            Ok(format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))
        }
        Value::Array(a) => Ok(format!("[{}]", a.iter().map(scad_literal).collect::<Result<Vec<_>, _>>()?.join(", "))),
        _ => Err("value must be a number, true/false, a string or a list of those".into()),
    }
}

/// Byte range of the value in a one-line `name = value;` statement.
fn scad_value_span(line: &str, name: &str) -> Option<(usize, usize)> {
    let lead = line.len() - line.trim_start().len();
    let rest = line[lead..].strip_prefix(name)?;
    let after = rest.trim_start();
    if !after.starts_with('=') || after.starts_with("==") {
        return None;
    }
    let start = line.len() - after.len() + 1;
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, c) in line[start..].char_indices() {
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ';' if depth == 0 => return Some((start, start + i)),
            _ => {}
        }
    }
    None
}

/// Change one top-level `name = value;` assignment. Returns the new text,
/// the 1-based line and the old value.
pub fn set_scad_param(text: &str, name: &str, literal: &str) -> Result<(String, usize, String), String> {
    use mn_cad::symbols::Kind;
    let vars: Vec<_> = mn_cad::symbols::parse(text).symbols.into_iter().filter(|x| x.kind == Kind::Variable).collect();
    // OpenSCAD uses the last assignment of a name.
    let Some(sym) = vars.iter().rfind(|v| v.name == name) else {
        let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).take(30).collect();
        return Err(if names.is_empty() {
            format!("there is no top-level variable \"{name}\"; this file has none")
        } else {
            format!("there is no top-level variable \"{name}\". Variables in this file: {}", names.join(", "))
        });
    };
    let idx = sym.line as usize - 1;
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let line = lines.get(idx).ok_or("the file changed while it was read")?.clone();
    let (a, b) = scad_value_span(&line, name)
        .ok_or_else(|| format!("\"{name}\" on line {} is not a simple one-line `{name} = value;` statement; change it with edit_file instead", idx + 1))?;
    let old = line[a..b].trim().to_string();
    lines[idx] = format!("{} {literal}{}", &line[..a], &line[b..]);
    Ok((lines.join("\n"), idx + 1, old))
}

fn scad_file(ctx: &Ctx, a: &Value) -> R<(String, PathBuf)> {
    let (path, full, _) = resolve(ctx, need(a, "path")?)?;
    if ext(&path) != "scad" {
        return Err(bad("path", "give an OpenSCAD .scad file"));
    }
    Ok((path, full))
}

fn plan_cad_set(ctx: &Ctx, a: &Value) -> R<Plan> {
    scad_file(ctx, a)?;
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let old = existing(&path, &full)?;
    let name = need(a, "name")?.trim();
    let lit = scad_literal(a.get("value").ok_or_else(|| bad("value", "is required"))?).map_err(|e| bad("value", e))?;
    let (new, line, was) = set_scad_param(&old.text, name, &lit).map_err(|e| fail(format!("{path}: {e}")))?;
    Ok(Plan { what: format!("Set {name} = {lit} in {path} (was {})", clip(&was, 60)), path, full, old: Some(old), new, extra: json!({ "name": name, "line": line, "old_value": was, "new_value": lit }) })
}

fn history(ctx: &Ctx) -> R<&History> {
    ctx.history.as_ref().ok_or_else(|| fail("local history is not available for this project"))
}

fn plan_restore(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    let version = int(a, "version")?.ok_or_else(|| bad("version", "is required (a version number from history_list)"))?;
    let h = history(ctx)?;
    let versions = h.versions(&path).map_err(fail)?;
    let Some(v) = versions.iter().find(|v| v.index as i64 == version) else {
        return Err(fail(format!("{path} has no version {version}; history_list shows versions 0 to {}", versions.len().saturating_sub(1))));
    };
    let text = h.get(&path, v.index).map_err(fail)?;
    let old = load(&path, &full)?;
    Ok(Plan { what: format!("Restore {path} to version {version} (saved {})", when(v.ts)), path, full, old, new: text.replace("\r\n", "\n"), extra: json!({ "restored_version": version }) })
}

// ------------------------------------------------------------- other writes

fn create_note(ctx: &Ctx, a: &Value) -> R {
    use mn_library::notes;
    let id = s(a, "template").map(str::trim).filter(|t| !t.is_empty()).unwrap_or("idea");
    let Some(t) = notes::find(id, Some(&ctx.root)) else {
        let ids: Vec<String> = notes::all_templates(Some(&ctx.root)).into_iter().map(|t| t.id).collect();
        return Err(bad("template", format!("\"{id}\" is not a note template. Templates: {}", ids.join(", "))));
    };
    let title = s(a, "title").unwrap_or("").trim();
    let folder = s(a, "folder").map(|f| f.trim().trim_matches('/')).filter(|f| !f.is_empty()).unwrap_or(&t.folder).to_string();
    writable(ctx, &format!("{folder}/note.md"))?;
    let (path, existed) = notes::create(&ctx.root, &t, title, Some(&folder), &notes::Ctx::now(title, &ctx.name)).map_err(fail)?;
    // The name comes from the title; check where it really landed.
    writable(ctx, &path)?;
    if !existed {
        let text = std::fs::read_to_string(ctx.root.join(&path)).unwrap_or_default();
        if let Some(h) = &ctx.history {
            let _ = h.record(&path, &text);
        }
        ctx.edited(&path, None, Some(text.as_bytes()));
        ctx.changes.borrow_mut().push(Change::Saved { path: path.clone(), text, created: true });
    }
    Ok(json!({ "path": path, "created": !existed, "template": t.id, "note": if existed { "this note already existed; nothing was changed" } else { "fill it in with edit_file or append_to_file" } }))
}

fn describe_create_note(ctx: &Ctx, a: &Value) -> Option<String> {
    let id = s(a, "template").unwrap_or("idea");
    let t = mn_library::notes::find(id, Some(&ctx.root))?;
    let folder = s(a, "folder").filter(|f| !f.trim().is_empty()).unwrap_or(&t.folder);
    Some(format!("Create a new note \"{}\" from the {} template in {folder}/", s(a, "title").unwrap_or(&t.title), t.title))
}

fn move_file(ctx: &Ctx, a: &Value) -> R {
    let (from, src) = writable(ctx, need(a, "from")?)?;
    let (to, dst) = writable(ctx, need(a, "to")?)?;
    if !src.is_file() {
        return Err(fail(format!("{from} does not exist or is not a file (folders are moved in the app)")));
    }
    if dst.exists() {
        return Err(fail(format!("{to} already exists; move_file never overwrites. Pick another name.")));
    }
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(fail)?;
    }
    let bytes = ctx.on_edit.as_ref().and_then(|_| bytes_for_record(&src));
    std::fs::rename(&src, &dst).map_err(|e| fail(format!("{from} -> {to}: {e}")))?;
    if let Some(b) = &bytes {
        ctx.edited(&from, Some(b), None);
        ctx.edited(&to, None, Some(b));
    }
    if let Some(h) = &ctx.history {
        let _ = h.rename(&from, &to);
    }
    ctx.changes.borrow_mut().push(Change::Renamed { from: from.clone(), to: to.clone() });
    Ok(json!({ "from": from, "to": to, "moved": true }))
}

/// Move a file to the project trash (`.maker/trash/<time>/<path>`), the
/// same place the app's file tree uses; the user restores it from there.
fn delete_file(ctx: &Ctx, a: &Value) -> R {
    let (path, full) = writable(ctx, need(a, "path")?)?;
    if !full.is_file() {
        return Err(fail(format!("{path} does not exist or is not a file (folders are deleted in the app)")));
    }
    // Text content also goes to local history, so it can be restored by version.
    if let (Some(h), Ok(Some(old))) = (&ctx.history, load(&path, &full)) {
        let _ = h.record(&path, &old.raw);
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f").to_string();
    let dest = ctx.root.join(".maker").join("trash").join(&stamp).join(&path);
    std::fs::create_dir_all(dest.parent().expect("has a parent")).map_err(fail)?;
    let bytes = ctx.on_edit.as_ref().and_then(|_| bytes_for_record(&full));
    std::fs::rename(&full, &dest).map_err(|e| fail(format!("{path}: {e}")))?;
    if let Some(b) = &bytes {
        ctx.edited(&path, Some(b), None);
    }
    let entry = format!("{stamp}/{path}");
    ctx.changes.borrow_mut().push(Change::Deleted { path: path.clone(), trash: stamp });
    Ok(json!({ "path": path, "deleted": true, "trash": entry, "note": "moved to the project trash; the user can restore it from the file tree" }))
}

// ------------------------------------------------------------------ walking

/// Visit every policy-visible file (sorted, breadth first). `f` returns
/// false to stop. Returns false when the walk was cut short.
fn walk(ctx: &Ctx, mut f: impl FnMut(&str, &Path) -> bool) -> bool {
    let mut seen = 0usize;
    let mut stack: VecDeque<PathBuf> = VecDeque::from([PathBuf::new()]);
    while let Some(rel) = stack.pop_front() {
        let Ok(rd) = std::fs::read_dir(ctx.root.join(&rel)) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let rp = rel.join(&name);
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push_back(rp);
                }
                continue;
            }
            let norm = rp.to_string_lossy().replace('\\', "/");
            if !ctx.policy.permits(&norm) {
                continue;
            }
            seen += 1;
            if seen > MAX_WALK || !f(&norm, &e.path()) {
                return false;
            }
        }
    }
    true
}

/// Text of a file for scanning: small, not binary, not encrypted.
fn scan_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SCAN_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (!mn_privacy::has_encrypted_tag(&text)).then_some(text)
}

fn glob_arg(a: &Value, k: &str) -> R<Option<globset::GlobMatcher>> {
    match s(a, k).map(str::trim).filter(|g| !g.is_empty()) {
        None => Ok(None),
        Some(g) => globset::GlobBuilder::new(g).case_insensitive(true).build().map(|g| Some(g.compile_matcher())).map_err(|e| bad(k, e)),
    }
}

fn glob_hit(m: &Option<globset::GlobMatcher>, pattern: Option<&str>, rel: &str) -> bool {
    match m {
        None => true,
        // "*.ino" should find files in any folder.
        Some(m) => m.is_match(rel) || (!pattern.unwrap_or("").contains('/') && m.is_match(rel.rsplit('/').next().unwrap_or(rel))),
    }
}

// --------------------------------------------------------------- read tools

fn markers(root: &Path) -> Vec<&'static str> {
    let has = |n: &str| root.join(n).exists();
    let mut v = Vec::new();
    for (file, name) in [
        ("platformio.ini", "platformio"),
        ("Cargo.toml", "cargo"),
        ("CMakeLists.txt", "cmake"),
        ("Makefile", "make"),
        ("package.json", "node"),
        ("pyproject.toml", "python"),
        ("requirements.txt", "python"),
    ] {
        if has(file) && !v.contains(&name) {
            v.push(name);
        }
    }
    v
}

fn project_overview(ctx: &Ctx, _: &Value) -> R {
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let (mut files, mut open, mut done) = (0usize, 0usize, 0usize);
    let complete = walk(ctx, |rel, path| {
        files += 1;
        let top = rel.split_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_else(|| "(project folder)".into());
        *folders.entry(top).or_default() += 1;
        let e = ext(rel);
        if !e.is_empty() {
            *kinds.entry(e.clone()).or_default() += 1;
        }
        if e == "md" {
            if let Some(t) = scan_text(path) {
                for task in mn_markdown::tasks::extract(&t) {
                    if task.done {
                        done += 1
                    } else {
                        open += 1
                    }
                }
            }
        }
        true
    });
    let mut toolchains: Vec<&str> = markers(&ctx.root);
    for (e, name) in [("ino", "arduino"), ("scad", "openscad"), ("kicad_pro", "kicad"), ("kicad_pcb", "kicad"), ("ipynb", "jupyter"), ("py", "python")] {
        if kinds.contains_key(e) && !toolchains.contains(&name) {
            toolchains.push(name);
        }
    }
    let mut top: Vec<(String, usize)> = kinds.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let vcs = match mn_vcs::status(&ctx.root) {
        Ok(Some(st)) => json!({ "engine": "git", "branch": st.branch, "changed_files": st.files.len(), "ahead": st.ahead, "behind": st.behind }),
        _ => match Routing::load(&ctx.root).ok().and_then(|r| r.routes.first().map(|x| x.engine.name())) {
            Some(engine) => json!({ "engine": engine }),
            None => Value::Null,
        },
    };
    Ok(json!({
        "name": ctx.name,
        "configured_toolchain": ctx.toolchain,
        "toolchains_found": toolchains,
        "files": files,
        "listing_complete": complete,
        "folders": folders.into_iter().map(|(folder, n)| json!({ "folder": folder, "files": n })).collect::<Vec<_>>(),
        "file_types": top.into_iter().take(12).map(|(e, n)| json!({ "ext": e, "files": n })).collect::<Vec<_>>(),
        "tasks": { "open": open, "done": done },
        "vcs": vcs,
    }))
}

fn search_project(ctx: &Ctx, a: &Value) -> R {
    let query = need(a, "query")?.trim();
    let needle = query.to_lowercase();
    let pattern = s(a, "glob");
    let glob = glob_arg(a, "glob")?;
    let max = count(a, "max_results", 20, 100)?;
    // (results, files read, cut short)
    let state: RefCell<(Vec<Value>, usize, bool)> = RefCell::new((Vec::new(), 0, false));
    let scan = |rel: &str, path: &Path| -> bool {
        if !glob_hit(&glob, pattern, rel) {
            return true;
        }
        let Some(text) = scan_text(path) else { return true };
        let mut st = state.borrow_mut();
        st.1 += 1;
        let mut in_file = 0;
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                if st.0.len() >= max {
                    st.2 = true;
                    return false;
                }
                st.0.push(json!({ "file": rel, "line": i + 1, "snippet": clip(line.trim(), 200) }));
                in_file += 1;
                // Leave room for other files.
                if in_file >= 8 {
                    break;
                }
            }
        }
        true
    };
    // The app's index narrows the files to read; without it, scan the project.
    let hinted = ctx.search_hint.as_ref().and_then(|h| h(query)).filter(|v| !v.is_empty());
    let mut source = "scan";
    if let Some(paths) = hinted {
        source = "index";
        for rel in paths {
            let Ok((norm, full, _)) = resolve(ctx, &rel) else { continue };
            if !scan(&norm, &full) {
                break;
            }
        }
    }
    if state.borrow().0.is_empty() {
        source = "scan";
        *state.borrow_mut() = (Vec::new(), 0, false);
        if !walk(ctx, scan) {
            state.borrow_mut().2 = true;
        }
    }
    let (results, scanned, truncated) = state.into_inner();
    let mut out = json!({ "query": query, "results": results, "truncated": truncated, "files_searched": scanned, "source": source });
    if results_empty(&out) {
        out["truncated"] = json!(false);
        out["note"] = json!("no match. The search is a plain, case-insensitive substring: try one distinctive word, or list_project_files with a glob.");
    }
    Ok(out)
}

fn results_empty(v: &Value) -> bool {
    v["results"].as_array().is_none_or(|a| a.is_empty())
}

fn read_file_lines(ctx: &Ctx, a: &Value) -> R {
    let (path, text) = read_text(ctx, need(a, "path")?)?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let start = int(a, "start")?.unwrap_or(1).max(1) as usize;
    if start > total.max(1) {
        return Err(fail(format!("start {start} is past the end; {path} has {total} lines")));
    }
    let end = int(a, "end")?.map(|e| e.max(start as i64) as usize).unwrap_or(start + 199).min(total).min(start + MAX_READ_LINES - 1);
    let width = end.to_string().len();
    let body: String = lines.iter().enumerate().skip(start - 1).take(end + 1 - start).map(|(i, l)| format!("{:>width$}| {}\n", i + 1, clip(l, MAX_LINE_CHARS))).collect();
    let mut out = json!({ "path": path, "start": start, "end": end, "total_lines": total, "text": body });
    if end < total {
        out["next_start"] = json!(end + 1);
    }
    Ok(out)
}

struct Rule {
    kind: &'static str,
    re: Regex,
}

fn rules(list: &[(&'static str, &str)]) -> Vec<Rule> {
    list.iter().map(|(kind, re)| Rule { kind, re: Regex::new(re).expect("static pattern") }).collect()
}

static C_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    rules(&[
        ("define", r"^\s*#\s*define\s+(\w+)"),
        ("type", r"^\s*(?:typedef\s+)?(?:class|struct|enum|union|namespace)\s+(\w+)[^;]*$"),
        ("function", r"^[A-Za-z_][\w\s\*&:<>,\[\]~]*?\b([A-Za-z_~][\w:~]*)\s*\([^;{}]*\)\s*(?:const\s*)?(?:noexcept\s*)?(?:override\s*)?\{?\s*$"),
    ])
});
static PY_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| rules(&[("class", r"^\s*class\s+(\w+)"), ("function", r"^\s*(?:async\s+)?def\s+(\w+)")]));
static RS_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    rules(&[
        ("function", r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)"),
        ("type", r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|trait|union|type)\s+(\w+)"),
        ("module", r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)"),
        ("impl", r"^\s*impl(?:<[^>]*>)?\s+([\w:<>, ']+?)\s*(?:\{|where|$)"),
    ])
});
static JS_RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    rules(&[
        ("function", r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*(\w+)"),
        ("class", r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+(\w+)"),
        ("function", r"^\s*(?:export\s+)?(?:const|let|var)\s+(\w+)\s*=\s*(?:async\s*)?(?:\([^)]*\)|\w+)\s*=>"),
        ("type", r"^\s*(?:export\s+)?(?:interface|type|enum)\s+(\w+)"),
    ])
});
const C_NOT_FUNCTIONS: &[&str] = &["if", "for", "while", "switch", "return", "else", "do", "sizeof", "catch", "defined"];

/// Headings, functions, types and modules with 1-based lines.
pub fn outline(path: &str, text: &str) -> (&'static str, Vec<Value>) {
    let e = ext(path);
    let by_rules = |rules: &[Rule], c_like: bool| -> Vec<Value> {
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
                continue;
            }
            for r in rules {
                let Some(name) = r.re.captures(line).and_then(|c| c.get(1)).map(|m| m.as_str()) else { continue };
                if c_like && r.kind == "function" && (C_NOT_FUNCTIONS.contains(&name) || line.starts_with(char::is_whitespace)) {
                    continue;
                }
                out.push(json!({ "line": i + 1, "kind": r.kind, "name": name }));
                break;
            }
        }
        out
    };
    match e.as_str() {
        "md" | "markdown" => {
            let mut out = Vec::new();
            let mut fence = false;
            for (i, line) in text.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("```") || t.starts_with("~~~") {
                    fence = !fence;
                    continue;
                }
                let level = t.chars().take_while(|c| *c == '#').count();
                if !fence && (1..=6).contains(&level) && t[level..].starts_with(' ') {
                    out.push(json!({ "line": i + 1, "kind": "heading", "level": level, "name": clip(t[level..].trim(), 120) }));
                }
            }
            ("markdown", out)
        }
        "scad" => {
            use mn_cad::symbols::Kind;
            let items = mn_cad::symbols::parse(text)
                .symbols
                .into_iter()
                .map(|x| {
                    let kind = match x.kind {
                        Kind::Module => "module",
                        Kind::Function => "function",
                        Kind::Variable => "variable",
                    };
                    let mut v = json!({ "line": x.line, "kind": kind, "name": x.name });
                    if let Some(p) = x.params {
                        v["params"] = json!(clip(&p, 120));
                    }
                    if let Some(val) = x.value {
                        v["value"] = json!(clip(&val, 60));
                    }
                    v
                })
                .collect();
            ("openscad", items)
        }
        "c" | "h" | "cpp" | "hpp" | "cc" | "cxx" | "ino" | "pde" => ("c/c++", by_rules(&C_RULES, true)),
        "py" => ("python", by_rules(&PY_RULES, false)),
        "rs" => ("rust", by_rules(&RS_RULES, false)),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "svelte" => ("javascript", by_rules(&JS_RULES, false)),
        _ => ("unknown", Vec::new()),
    }
}

fn file_outline(ctx: &Ctx, a: &Value) -> R {
    let (path, text) = read_text(ctx, need(a, "path")?)?;
    let (kind, mut items) = outline(&path, &text);
    if kind == "unknown" {
        return Err(fail(format!("no outline for .{} files (supported: md, c/cpp/h/ino, py, rs, js/ts, scad). Use read_file_lines instead; {path} has {} lines.", ext(&path), text.lines().count())));
    }
    let total = items.len();
    items.truncate(300);
    Ok(json!({ "path": path, "language": kind, "total_lines": text.lines().count(), "items": items, "truncated": total > 300 }))
}

fn list_tasks(ctx: &Ctx, a: &Value) -> R {
    let status = s(a, "status").map(str::trim).filter(|x| !x.is_empty()).unwrap_or("open").to_ascii_lowercase();
    if !["open", "done", "all"].contains(&status.as_str()) {
        return Err(bad("status", "must be open, done or all"));
    }
    let scope = s(a, "path").map(|p| p.trim().trim_matches('/').to_string()).filter(|p| !p.is_empty());
    let tag = s(a, "tag").map(|t| t.trim().trim_start_matches('#').to_lowercase()).filter(|t| !t.is_empty());
    let max = count(a, "max_results", 50, 200)?;
    let mut tasks = Vec::new();
    let mut total = 0usize;
    walk(ctx, |rel, path| {
        if ext(rel) != "md" || scope.as_ref().is_some_and(|sc| rel != sc && !rel.starts_with(&format!("{sc}/"))) {
            return true;
        }
        let Some(text) = scan_text(path) else { return true };
        for t in mn_markdown::tasks::extract(&text) {
            if (status == "open" && t.done) || (status == "done" && !t.done) || tag.as_ref().is_some_and(|g| !t.meta.tags.iter().any(|x| x.to_lowercase() == *g)) {
                continue;
            }
            total += 1;
            if tasks.len() < max {
                let mut v = json!({ "file": rel, "line": t.line + 1, "text": clip(&t.text, 200), "done": t.done });
                if let Some(d) = &t.meta.due {
                    v["due"] = json!(d);
                }
                if let Some(p) = t.meta.priority {
                    v["priority"] = json!(["high", "medium", "low"].get(p as usize - 1).copied().unwrap_or("low"));
                }
                if !t.meta.tags.is_empty() {
                    v["tags"] = json!(t.meta.tags);
                }
                tasks.push(v);
            }
        }
        true
    });
    Ok(json!({ "status": status, "tasks": tasks, "total": total, "truncated": total > max }))
}

fn note_title(rel: &str, text: &str) -> String {
    text.lines().find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string())).filter(|t| !t.is_empty()).unwrap_or_else(|| Path::new(rel).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default())
}

fn list_notes(ctx: &Ctx, a: &Value) -> R {
    let folder = s(a, "folder").map(|p| p.trim().trim_matches('/').to_string()).filter(|p| !p.is_empty());
    let tag = s(a, "tag").map(|t| t.trim().trim_start_matches('#').to_lowercase()).filter(|t| !t.is_empty());
    let max = count(a, "max_results", 50, 200)?;
    let mut notes = Vec::new();
    let mut total = 0usize;
    let mut all_tags: BTreeMap<String, usize> = BTreeMap::new();
    walk(ctx, |rel, path| {
        if ext(rel) != "md" || folder.as_ref().is_some_and(|f| !rel.starts_with(&format!("{f}/"))) {
            return true;
        }
        let Some(text) = scan_text(path) else { return true };
        let mut tags: Vec<String> = Vec::new();
        for (t, _) in mn_library::notes::tags(&text) {
            let t = t.to_lowercase();
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
        for t in &tags {
            *all_tags.entry(t.clone()).or_default() += 1;
        }
        if tag.as_ref().is_some_and(|g| !tags.contains(g)) {
            return true;
        }
        total += 1;
        if notes.len() < max {
            tags.truncate(10);
            notes.push(json!({ "path": rel, "title": clip(&note_title(rel, &text), 100), "tags": tags, "lines": text.lines().count() }));
        }
        true
    });
    let mut out = json!({ "notes": notes, "total": total, "truncated": total > max });
    if total == 0 && tag.is_some() {
        let mut known: Vec<(String, usize)> = all_tags.into_iter().collect();
        known.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out["tags_in_use"] = json!(known.into_iter().take(30).map(|(t, _)| t).collect::<Vec<_>>());
    }
    Ok(out)
}

fn note_backlinks(ctx: &Ctx, a: &Value) -> R {
    let (path, ..) = resolve(ctx, need(a, "path")?)?;
    let mut notes: Vec<(String, String)> = Vec::new();
    walk(ctx, |rel, p| {
        if ext(rel) == "md" {
            if let Some(t) = scan_text(p) {
                notes.push((rel.to_string(), t));
            }
        }
        notes.len() < 3000
    });
    if !notes.iter().any(|(p, _)| *p == path) {
        return Err(fail(format!("{path} is not a note in this project; list_notes shows the notes")));
    }
    let links = mn_markdown::links::backlinks(&path, &notes);
    let total = links.len();
    let items: Vec<Value> = links.into_iter().take(50).map(|b| json!({ "file": b.file, "line": b.line + 1, "text": clip(&b.text, 160) })).collect();
    Ok(json!({ "path": path, "backlinks": items, "total": total }))
}

fn library_find_snippet(_: &Ctx, a: &Value) -> R {
    let query = need(a, "query")?;
    let lang = s(a, "lang").map(|l| l.trim().to_ascii_lowercase()).filter(|l| !l.is_empty());
    if let Some(l) = &lang {
        if !["cpp", "python", "openscad"].contains(&l.as_str()) {
            return Err(bad("lang", "must be cpp, python or openscad"));
        }
    }
    let all = mn_library::snippets::all();
    let hits = mn_library::snippets::search(&all, query, lang.as_deref());
    let total = hits.len();
    let items: Vec<Value> = hits
        .into_iter()
        .take(count(a, "max_results", 3, 8)?)
        .map(|x| json!({ "id": x.id, "lang": x.lang, "title": x.title, "about": x.about, "needs_library": x.needs, "code": clip(&x.code, 3000) }))
        .collect();
    Ok(json!({ "snippets": items, "total": total }))
}

fn cad_info(ctx: &Ctx, a: &Value) -> R {
    let (path, _) = scad_file(ctx, a)?;
    let (_, text) = read_text(ctx, &path)?;
    use mn_cad::symbols::Kind;
    let parsed = mn_cad::symbols::parse(&text);
    let custom = mn_cad::customizer::parse(&text);
    let mut params = Vec::new();
    let (mut modules, mut functions) = (Vec::new(), Vec::new());
    for x in &parsed.symbols {
        match x.kind {
            Kind::Variable => {
                let mut v = json!({ "name": x.name, "value": x.value, "line": x.line });
                if let Some(c) = custom.iter().find(|c| c.name == x.name) {
                    if !c.description.is_empty() {
                        v["description"] = json!(c.description);
                    }
                    v["group"] = json!(c.group);
                    v["widget"] = json!(c.widget);
                } else if !x.doc.is_empty() {
                    v["description"] = json!(clip(&x.doc, 160));
                }
                params.push(v);
            }
            Kind::Module => modules.push(json!({ "name": x.name, "params": x.params, "line": x.line })),
            Kind::Function => functions.push(json!({ "name": x.name, "params": x.params, "line": x.line })),
        }
    }
    let includes: Vec<Value> = parsed.refs.iter().map(|r| json!({ "file": r.target, "how": if r.is_use { "use" } else { "include" } })).collect();
    params.truncate(100);
    modules.truncate(100);
    functions.truncate(100);
    Ok(json!({ "path": path, "parameters": params, "modules": modules, "functions": functions, "includes": includes, "total_lines": text.lines().count() }))
}

/// Compile a model with the native OpenSCAD into a temp folder (the project
/// is only read) and report errors, warnings and the bounding box.
fn cad_check(ctx: &Ctx, a: &Value) -> R {
    let (path, full) = scad_file(ctx, a)?;
    read_text(ctx, &path)?;
    let timeout = Duration::from_secs(count(a, "timeout_s", 60, 180)? as u64);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("mn-cadcheck-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(fail)?;
    let out = tmp.join("out.stl");
    let libs: Vec<String> = ctx.scad_libs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let started = Instant::now();
    let spawned = std::process::Command::new(&ctx.openscad)
        .arg("-o")
        .arg(&out)
        .arg(&full)
        .env("OPENSCADPATH", libs.join(if cfg!(windows) { ";" } else { ":" }))
        .current_dir(full.parent().unwrap_or(&ctx.root))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(fail(if e.kind() == std::io::ErrorKind::NotFound {
                "OpenSCAD is not installed on this computer (no `openscad` on PATH), so the model cannot be compiled here. cad_info still shows its parameters and modules.".to_string()
            } else {
                format!("could not start openscad: {e}")
            }));
        }
    };
    // Drain stderr on a thread so a chatty render cannot block on a full pipe.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut log = Vec::new();
        if let Some(e) = stderr.as_mut() {
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut *e, 1 << 20), &mut log);
            // Keep draining so a chatty render never blocks on a full pipe.
            let _ = std::io::copy(e, &mut std::io::sink());
        }
        String::from_utf8_lossy(&log).into_owned()
    });
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => break None,
        }
    };
    let log = reader.join().unwrap_or_default();
    let ms = started.elapsed().as_millis() as u64;
    let here = full.parent().map(|p| format!("{}/", p.display())).unwrap_or_default();
    let pick = |word: &str| -> Vec<String> { log.lines().filter(|l| l.contains(word)).take(20).map(|l| clip(&l.replace(&here, ""), 300)).collect() };
    let (errors, warnings) = (pick("ERROR"), pick("WARNING"));
    let mesh = std::fs::metadata(&out).ok().filter(|m| m.len() > 0 && m.len() < 128 << 20).and_then(|_| std::fs::read(&out).ok()).and_then(|b| mn_cad::mesh::parse_stl(&b).ok());
    let _ = std::fs::remove_dir_all(&tmp);
    let ok = status.is_some_and(|st| st.success()) && mesh.is_some();
    let mut v = json!({ "path": path, "ok": ok, "timed_out": timed_out, "ms": ms, "errors": errors, "warnings": warnings });
    if let Some(m) = mesh {
        let st = m.stats();
        v["triangles"] = json!(st.triangles);
        v["bounding_box_mm"] = json!({ "min": st.min, "max": st.max, "size": st.size });
        v["volume_mm3"] = json!((st.volume * 100.0).round() / 100.0);
    }
    if timed_out {
        v["note"] = json!(format!("the render did not finish in {} s and was stopped; the model may be too detailed (lower $fn) or stuck", timeout.as_secs()));
    } else if !ok && v["errors"].as_array().is_some_and(|e| e.is_empty()) {
        v["note"] = json!(clip(log.lines().last().unwrap_or("OpenSCAD produced no geometry (the model may be empty)"), 300));
    }
    Ok(v)
}

fn history_list(ctx: &Ctx, a: &Value) -> R {
    let (path, ..) = resolve(ctx, need(a, "path")?)?;
    let versions = history(ctx)?.versions(&path).map_err(fail)?;
    let total = versions.len();
    let items: Vec<Value> = versions.into_iter().take(30).map(|v| json!({ "version": v.index, "saved": when(v.ts), "bytes": v.size })).collect();
    Ok(json!({ "path": path, "versions": items, "total": total, "note": if total == 0 { "no saved versions yet (versions are made when the file is saved in the app or changed by a tool)" } else { "version 0 is the latest saved content; restore_file_version brings an older one back" } }))
}

// ---------------------------------------------------------------------- vcs

fn to_route(route: &str, p: &str) -> String {
    if route.is_empty() {
        p.to_string()
    } else {
        p.strip_prefix(&format!("{route}/")).unwrap_or(p).to_string()
    }
}

fn routing_of(ctx: &Ctx) -> R<Routing> {
    let r = Routing::load(&ctx.root).map_err(fail)?;
    if r.routes.is_empty() {
        return Err(fail("this project is not under version control (the user can set it up in the Source control column)"));
    }
    Ok(r)
}

fn vcs_status(ctx: &Ctx, _: &Value) -> R {
    let Ok(r) = routing_of(ctx) else {
        return Ok(json!({ "repository": false, "note": "this project is not under version control" }));
    };
    let mut repos = Vec::new();
    let mut dirty = 0usize;
    for rc in routing::changes_all(&ctx.root, &r) {
        let branch = r.open(&ctx.root, &rc.route).ok().and_then(|v| v.branches().ok()).and_then(|b| b.into_iter().find(|b| b.current).map(|b| b.name));
        let visible: Vec<_> = rc.changes.iter().filter(|c| ctx.policy.permits(&c.path)).collect();
        dirty += visible.len();
        repos.push(json!({
            "folder": if rc.route.path.is_empty() { ".".to_string() } else { rc.route.path.clone() },
            "engine": rc.route.engine.name(),
            "branch": branch,
            "changed_files": visible.len(),
            "changes": visible.iter().take(100).map(|c| json!({ "path": c.path, "change": c.kind, "staged": c.staged })).collect::<Vec<_>>(),
            "error": rc.error,
        }));
    }
    Ok(json!({ "repository": true, "changed_files": dirty, "repositories": repos }))
}

fn vcs_log(ctx: &Ctx, a: &Value) -> R {
    let r = routing_of(ctx)?;
    let limit = count(a, "limit", 10, 50)?;
    let (commits, scope) = match s(a, "path").map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let (norm, ..) = resolve(ctx, p)?;
            let route = r.route_for(&norm).ok_or_else(|| fail(format!("{norm} is not inside a repository")))?;
            (r.open(&ctx.root, route).and_then(|v| v.file_history(&to_route(&route.path, &norm), limit)).map_err(fail)?, norm)
        }
        None => {
            let route = r.routes.iter().find(|x| x.path.is_empty()).unwrap_or(&r.routes[0]);
            (r.open(&ctx.root, route).and_then(|v| v.log(limit)).map_err(fail)?, if route.path.is_empty() { ".".to_string() } else { route.path.clone() })
        }
    };
    let items: Vec<Value> = commits
        .iter()
        .map(|c| json!({ "id": c.short, "date": when((c.time.max(0) as u64) * 1000), "author": c.author, "summary": clip(&c.summary, 160), "refs": c.refs, "head": c.head }))
        .collect();
    Ok(json!({ "scope": scope, "commits": items }))
}

/// Policy-checked paths that all belong to one repository.
/// (repository, route-relative paths, project-relative paths)
type VcsPaths = (routing::Route, Vec<String>, Vec<String>);

fn vcs_paths(ctx: &Ctx, r: &Routing, a: &Value) -> R<Option<VcsPaths>> {
    let Some(list) = a.get("paths").and_then(Value::as_array).filter(|l| !l.is_empty()) else { return Ok(None) };
    let mut route: Option<routing::Route> = None;
    let (mut rel, mut shown) = (Vec::new(), Vec::new());
    for p in list {
        let p = p.as_str().ok_or_else(|| bad("paths", "must be a list of project-relative paths"))?;
        let (norm, ..) = resolve(ctx, p)?;
        let rt = r.route_for(&norm).ok_or_else(|| fail(format!("{norm} is not inside a repository")))?;
        if route.as_ref().is_some_and(|x| x.path != rt.path) {
            return Err(fail("these paths are in different repositories; commit each repository separately"));
        }
        rel.push(to_route(&rt.path, &norm));
        shown.push(norm);
        route = Some(rt.clone());
    }
    Ok(route.map(|rt| (rt, rel, shown)))
}

fn vcs_stage(ctx: &Ctx, a: &Value) -> R {
    let r = routing_of(ctx)?;
    let (route, rel, shown) = vcs_paths(ctx, &r, a)?.ok_or_else(|| bad("paths", "is required: the files to stage"))?;
    let unstage = flag(a, "unstage");
    let v = r.open(&ctx.root, &route).map_err(fail)?;
    if unstage { v.unstage(&rel) } else { v.stage(&rel) }.map_err(fail)?;
    Ok(json!({ "paths": shown, "staged": !unstage }))
}

fn vcs_commit(ctx: &Ctx, a: &Value) -> R {
    let r = routing_of(ctx)?;
    let message = need(a, "message")?.trim();
    if message.len() > 4000 {
        return Err(bad("message", "is too long (4000 characters at most)"));
    }
    let (route, scope, shown) = match vcs_paths(ctx, &r, a)? {
        Some((route, rel, shown)) => (route, CommitScope::Paths { paths: rel }, shown),
        None => (r.routes.iter().find(|x| x.path.is_empty()).unwrap_or(&r.routes[0]).clone(), CommitScope::Staged, Vec::new()),
    };
    let failed = |e: String| fail(format!("commit failed: {e}. Check vcs_status; with no paths given, only staged changes are committed (vcs_stage)."));
    // A commit for an agent at the project's git root is signed with that
    // agent's key (author, trailers, SSH signature); others use the normal path.
    let (id, signed) = match (&ctx.committer, route.path.is_empty() && route.engine == mn_vcs::adapter::Engine::Git) {
        (Some(c), true) => (c(message, (!shown.is_empty()).then_some(shown.as_slice())).map_err(failed)?, true),
        _ => (r.open(&ctx.root, &route).and_then(|v| v.commit(message, &scope)).map_err(|e| failed(e.to_string()))?, false),
    };
    ctx.changes.borrow_mut().push(Change::Committed { route: route.path.clone(), id: id.clone() });
    Ok(json!({ "commit": id.chars().take(12).collect::<String>(), "message": message, "paths": shown, "scope": if matches!(scope, CommitScope::Staged) { "staged changes" } else { "the given paths" }, "signed_by_agent": signed }))
}

fn describe_commit(ctx: &Ctx, a: &Value) -> Option<String> {
    let msg = s(a, "message").unwrap_or("");
    let paths: Vec<&str> = a.get("paths").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let what = if paths.is_empty() { "the staged changes".to_string() } else { format!("{} file(s): {}", paths.len(), clip(&paths.join(", "), 200)) };
    let branch = mn_vcs::status(&ctx.root).ok().flatten().and_then(|st| st.branch).map(|b| format!(" on branch {b}")).unwrap_or_default();
    Some(format!("Commit {what}{branch} (local only, nothing is pushed)\nMessage: {}", clip(msg, 300)))
}

// --------------------------------------------------------------------- calc

struct Expr<'a> {
    src: &'a [u8],
    pos: usize,
    depth: u32,
}

impl Expr<'_> {
    fn ws(&mut self) {
        while self.src.get(self.pos).is_some_and(|c| c.is_ascii_whitespace()) {
            self.pos += 1;
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.src.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn sum(&mut self) -> Result<f64, String> {
        let mut v = self.product()?;
        loop {
            if self.eat(b'+') {
                v += self.product()?;
            } else if self.eat(b'-') {
                v -= self.product()?;
            } else {
                return Ok(v);
            }
        }
    }
    fn product(&mut self) -> Result<f64, String> {
        let mut v = self.unary()?;
        loop {
            if self.eat(b'*') {
                v *= self.unary()?;
            } else if self.eat(b'/') {
                let d = self.unary()?;
                if d == 0.0 {
                    return Err("division by zero".into());
                }
                v /= d;
            } else if self.eat(b'%') {
                let d = self.unary()?;
                if d == 0.0 {
                    return Err("modulo by zero".into());
                }
                v %= d;
            } else {
                return Ok(v);
            }
        }
    }
    fn unary(&mut self) -> Result<f64, String> {
        if self.eat(b'-') {
            return Ok(-self.unary()?);
        }
        if self.eat(b'+') {
            return self.unary();
        }
        let base = self.atom()?;
        if self.eat(b'^') {
            // Right-associative, binds tighter than unary minus on the left.
            return Ok(base.powf(self.unary()?));
        }
        Ok(base)
    }
    fn atom(&mut self) -> Result<f64, String> {
        self.ws();
        self.depth += 1;
        if self.depth > 64 {
            return Err("the expression is nested too deeply".into());
        }
        let out = self.atom_inner();
        self.depth -= 1;
        out
    }
    fn atom_inner(&mut self) -> Result<f64, String> {
        if self.eat(b'(') {
            let v = self.sum()?;
            return if self.eat(b')') { Ok(v) } else { Err("missing )".into()) };
        }
        let start = self.pos;
        let c = *self.src.get(self.pos).ok_or("the expression ends early")?;
        if c.is_ascii_digit() || c == b'.' {
            while self.src.get(self.pos).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                self.pos += 1;
            }
            // Exponent: 1e3, 2.5E-6 (only when digits follow, so "2e" + name still fails cleanly).
            if self.src.get(self.pos).is_some_and(|c| *c == b'e' || *c == b'E') {
                let mut p = self.pos + 1;
                if self.src.get(p).is_some_and(|c| *c == b'+' || *c == b'-') {
                    p += 1;
                }
                if self.src.get(p).is_some_and(u8::is_ascii_digit) {
                    while self.src.get(p).is_some_and(u8::is_ascii_digit) {
                        p += 1;
                    }
                    self.pos = p;
                }
            }
            let text = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
            let mut v: f64 = text.parse().map_err(|_| format!("\"{text}\" is not a number"))?;
            // SI suffix directly after the digits: 4.7k, 100n, 2M.
            let mult = match self.src.get(self.pos) {
                Some(b'p') => 1e-12,
                Some(b'n') => 1e-9,
                Some(b'u') => 1e-6,
                Some(b'm') => 1e-3,
                Some(b'k') | Some(b'K') => 1e3,
                Some(b'M') => 1e6,
                Some(b'G') => 1e9,
                _ => 1.0,
            };
            if mult != 1.0 && !self.src.get(self.pos + 1).is_some_and(|c| c.is_ascii_alphanumeric()) {
                self.pos += 1;
                v *= mult;
            }
            return Ok(v);
        }
        if c.is_ascii_alphabetic() {
            while self.src.get(self.pos).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                self.pos += 1;
            }
            let name = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("").to_ascii_lowercase();
            if !self.eat(b'(') {
                return match name.as_str() {
                    "pi" => Ok(std::f64::consts::PI),
                    "e" => Ok(std::f64::consts::E),
                    _ => Err(format!("unknown name \"{name}\" (constants: pi, e; functions: sqrt abs ln log10 log2 exp sin cos tan asin acos atan floor ceil round min max pow; angles in degrees)")),
                };
            }
            let mut args = Vec::new();
            if !self.eat(b')') {
                loop {
                    args.push(self.sum()?);
                    if self.eat(b')') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err(format!("missing ) after {name}("));
                    }
                }
            }
            let one = |f: fn(f64) -> f64| -> Result<f64, String> { if args.len() == 1 { Ok(f(args[0])) } else { Err(format!("{name}() takes one value")) } };
            return match name.as_str() {
                "sqrt" => one(f64::sqrt),
                "abs" => one(f64::abs),
                "ln" => one(f64::ln),
                "log" | "log10" => one(f64::log10),
                "log2" => one(f64::log2),
                "exp" => one(f64::exp),
                "sin" => one(|x| x.to_radians().sin()),
                "cos" => one(|x| x.to_radians().cos()),
                "tan" => one(|x| x.to_radians().tan()),
                "asin" => one(|x| x.asin().to_degrees()),
                "acos" => one(|x| x.acos().to_degrees()),
                "atan" => one(|x| x.atan().to_degrees()),
                "floor" => one(f64::floor),
                "ceil" => one(f64::ceil),
                "round" => one(f64::round),
                "min" if !args.is_empty() => Ok(args.iter().copied().fold(f64::INFINITY, f64::min)),
                "max" if !args.is_empty() => Ok(args.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
                "pow" if args.len() == 2 => Ok(args[0].powf(args[1])),
                _ => Err(format!("unknown function {name}() or wrong number of values")),
            };
        }
        Err(format!("unexpected \"{}\" at position {}", c as char, self.pos + 1))
    }
}

/// Evaluate arithmetic: `+ - * / % ^`, parentheses, SI suffixes on numbers
/// (`4.7k`, `100n`), `pi`, `e` and a few functions. Angles are in degrees.
pub fn eval_expr(src: &str) -> Result<f64, String> {
    if src.len() > 500 {
        return Err("the expression is too long (500 characters at most)".into());
    }
    let cleaned = src.replace('×', "*").replace('÷', "/").replace("**", "^");
    let mut p = Expr { src: cleaned.as_bytes(), pos: 0, depth: 0 };
    let v = p.sum()?;
    p.ws();
    if p.pos < p.src.len() {
        return Err(format!("unexpected \"{}\" at position {}", cleaned[p.pos..].chars().next().unwrap_or(' '), p.pos + 1));
    }
    if !v.is_finite() {
        return Err("the result is not a finite number".into());
    }
    Ok(v)
}

/// A numeric argument: a JSON number, or text in engineering notation
/// (`4k7`, `20mA`, `100nF`).
fn num(a: &Value, k: &str) -> R<Option<f64>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => Ok(n.as_f64()),
        Some(Value::String(t)) => mn_calc::eng::parse(t, &["ohms", "ohm", "Ω", "v", "a", "w", "f", "hz", "h"]).map(Some).ok_or_else(|| bad(k, format!("\"{t}\" is not a number (examples: 4700, 4.7k, 4k7, 20mA, 100n)"))),
        Some(_) => Err(bad(k, "must be a number")),
    }
}

fn num_req(a: &Value, k: &str, op: &str) -> R<f64> {
    num(a, k)?.ok_or_else(|| bad(k, format!("is required for op \"{op}\"")))
}

fn r4(v: f64) -> f64 {
    mn_calc::eng::sig(v, 6).parse().unwrap_or(v)
}

pub const CALC_OPS: &[&str] = &["eval", "ohms_law", "divider", "led_resistor", "nearest_e", "parallel", "series", "rc_cutoff", "convert", "radix"];

fn calc(_: &Ctx, a: &Value) -> R {
    use mn_calc::{electronics as el, eng, radix, units};
    let op = need(a, "op")?.trim().to_ascii_lowercase();
    let no = |what: &str| fail(format!("{op}: {what}"));
    let values = |min: usize| -> R<Vec<f64>> {
        let list = a.get("values").and_then(Value::as_array).ok_or_else(|| bad("values", format!("is required for op \"{op}\": a list of numbers")))?;
        let v: Vec<f64> = list
            .iter()
            .map(|x| match x {
                Value::Number(n) => n.as_f64(),
                Value::String(t) => eng::parse(t, &["ohms", "ohm", "Ω", "f", "h"]),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or_else(|| bad("values", "every entry must be a number like 4700 or \"4k7\""))?;
        if v.len() < min {
            return Err(bad("values", format!("needs at least {min} numbers")));
        }
        Ok(v)
    };
    Ok(match op.as_str() {
        "eval" => {
            let expr = need(a, "expr")?;
            let v = eval_expr(expr).map_err(|e| fail(format!("cannot evaluate \"{expr}\": {e}")))?;
            json!({ "op": op, "expr": expr, "result": r4(v), "engineering": eng::format(v, "") })
        }
        "ohms_law" => {
            let (v, i, r) = (num(a, "v")?, num(a, "i")?, num(a, "r")?);
            let (v, i, r, w) = el::ohms_law(v, i, r).ok_or_else(|| no("give exactly two of v (volts), i (amps), r (ohms); the divisor must not be zero"))?;
            json!({ "op": op, "volts": r4(v), "amps": r4(i), "ohms": r4(r), "watts": r4(w), "text": format!("{} , {} , {} , {}", eng::format(v, "V"), eng::format(i, "A"), eng::format(r, "Ω"), eng::format(w, "W")) })
        }
        "divider" => {
            let (vin, r1, r2) = (num_req(a, "vin", &op)?, num_req(a, "r1", &op)?, num_req(a, "r2", &op)?);
            let (vout, i, w) = el::divider(vin, r1, r2).ok_or_else(|| no("r1 and r2 must be positive resistances"))?;
            json!({ "op": op, "vout": r4(vout), "amps": r4(i), "watts": r4(w), "text": format!("Vout = {} (r1 on top, r2 to ground), {} through the divider", eng::format(vout, "V"), eng::format(i, "A")) })
        }
        "led_resistor" => {
            let (vs, vf, i) = (num_req(a, "vs", &op)?, num_req(a, "vf", &op)?, num_req(a, "i", &op)?);
            let (ohms, w) = el::led_resistor(vs, vf, i).ok_or_else(|| no("vs must be above vf and i (amps, e.g. 0.02 or \"20mA\") must be positive"))?;
            let e24 = el::nearest_e(ohms, 24).map(|(_, up)| up);
            json!({ "op": op, "ohms": r4(ohms), "resistor_watts": r4(w), "next_e24_up": e24.map(r4), "text": format!("{} exactly; use {}", eng::format(ohms, "Ω"), e24.map(|x| eng::format(x, "Ω")).unwrap_or_default()) })
        }
        "nearest_e" => {
            let value = num_req(a, "value", &op)?;
            let series = int(a, "series")?.unwrap_or(24) as u32;
            let (near, up) = el::nearest_e(value, series).ok_or_else(|| no("value must be positive and series one of 6, 12, 24, 48, 96"))?;
            json!({ "op": op, "series": format!("E{series}"), "nearest": r4(near), "next_up": r4(up), "error_percent": r4((near - value) / value * 100.0), "text": format!("nearest {}, next up {}", eng::format(near, ""), eng::format(up, "")) })
        }
        "parallel" => {
            let v = values(2)?;
            if v.iter().any(|x| *x <= 0.0) {
                return Err(no("every value must be positive"));
            }
            let total = 1.0 / v.iter().map(|x| 1.0 / x).sum::<f64>();
            json!({ "op": op, "result": r4(total), "text": eng::format(total, ""), "note": "resistors or inductors in parallel (capacitors in series use the same formula)" })
        }
        "series" => {
            let total: f64 = values(2)?.iter().sum();
            json!({ "op": op, "result": r4(total), "text": eng::format(total, "") })
        }
        "rc_cutoff" => {
            let (r, c) = (num_req(a, "r", &op)?, num_req(a, "c", &op)?);
            if r <= 0.0 || c <= 0.0 {
                return Err(no("r (ohms) and c (farads, e.g. \"100n\") must be positive"));
            }
            let f = 1.0 / (2.0 * std::f64::consts::PI * r * c);
            json!({ "op": op, "cutoff_hz": r4(f), "time_constant_s": r4(r * c), "text": format!("fc = {}, tau = {}", eng::format(f, "Hz"), eng::format(r * c, "s")) })
        }
        "convert" => {
            let value = num_req(a, "value", &op)?;
            let unit = |k: &str| -> R<units::Unit> { units::Unit::parse(need(a, k)?).ok_or_else(|| bad(k, "must be one of mm, cm, m, in, mil, ft, C, F, K")) };
            let (from, to) = (unit("from")?, unit("to")?);
            let v = units::convert(value, from, to).ok_or_else(|| no("cannot convert between a length and a temperature (or below absolute zero)"))?;
            json!({ "op": op, "result": r4(v), "unit": to.symbol(), "text": format!("{} {} = {} {}", value, from.symbol(), eng::sig(v, 6), to.symbol()) })
        }
        "radix" => {
            let text = match a.get("value") {
                Some(Value::String(t)) => t.trim().to_string(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return Err(bad("value", "is required for op \"radix\": a whole number like 255, 0xFF or 0b1010")),
            };
            let n = radix::parse_int(&text).ok_or_else(|| bad("value", format!("\"{text}\" is not a whole number (use 255, 0xFF, 0b1010 or 0o17)")))?;
            json!({ "op": op, "decimal": n.to_string(), "hex": radix::format_int(n, radix::Base::Hex), "binary": radix::format_int(n, radix::Base::Bin), "text": radix::all_bases(n) })
        }
        other => return Err(bad("op", format!("\"{other}\" is not an operation. Use one of: {}", CALC_OPS.join(", ")))),
    })
}

// ------------------------------------------------------------------ catalog

/// How a tool runs.
#[derive(Clone, Copy)]
pub enum Run {
    /// Observes only.
    Read(fn(&Ctx, &Value) -> R),
    /// Changes a file through a [`Plan`]; the prompt shows the diff.
    Edit(fn(&Ctx, &Value) -> R<Plan>),
    /// Other state change, with its own prompt text.
    Act(fn(&Ctx, &Value) -> R, fn(&Ctx, &Value) -> Option<String>),
}

pub struct Def {
    pub name: &'static str,
    pub group: &'static str,
    pub description: &'static str,
    pub schema: Value,
    pub run: Run,
}

impl Def {
    pub fn safety(&self) -> Safety {
        match self.run {
            Run::Read(_) => Safety::ReadOnly,
            _ => Safety::StateChanging,
        }
    }
}

fn obj(required: &[&str], props: Value) -> Value {
    json!({ "type": "object", "required": required, "additionalProperties": false, "properties": props })
}

fn p_path(what: &str) -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": 1024, "description": format!("Project-relative path, {what}") })
}

fn p_int(what: &str) -> Value {
    json!({ "type": ["integer", "string"], "description": what })
}

fn p_bool(what: &str) -> Value {
    json!({ "type": ["boolean", "string"], "description": what })
}

fn p_str(what: &str) -> Value {
    json!({ "type": "string", "description": what })
}

fn p_num(what: &str) -> Value {
    json!({ "type": ["number", "string"], "description": what })
}

fn describe_move(_: &Ctx, a: &Value) -> Option<String> {
    Some(format!("Move {} to {} (nothing is overwritten)", s(a, "from")?, s(a, "to")?))
}

fn describe_delete(_: &Ctx, a: &Value) -> Option<String> {
    Some(format!("Delete {} (it goes to the project trash and can be restored from the file tree)", s(a, "path")?))
}

fn describe_stage(_: &Ctx, a: &Value) -> Option<String> {
    let paths: Vec<&str> = a.get("paths")?.as_array()?.iter().filter_map(Value::as_str).collect();
    Some(format!("{} {} file(s) for the next commit: {}", if flag(a, "unstage") { "Unstage" } else { "Stage" }, paths.len(), clip(&paths.join(", "), 300)))
}

/// Every tool that needs only a [`Ctx`].
pub fn catalog() -> Vec<Def> {
    const PW: &str = mn_mcp::controls::PROJECT_WRITE;
    vec![
        Def {
            name: "project_overview",
            group: "files",
            description: "Start here. A summary of the open project: name, toolchains found, top-level folders with file counts, file types, open task count and version-control state. No arguments.",
            schema: obj(&[], json!({})),
            run: Run::Read(project_overview),
        },
        Def {
            name: "search_project",
            group: "files",
            description: "Find text in project files (plain, case-insensitive substring; not a regex). Returns file, line number and the matching line. Use it to locate code or notes before reading them.",
            schema: obj(&["query"], json!({
                "query": { "type": "string", "minLength": 1, "maxLength": 200, "description": "Text to find, e.g. a function name or a phrase" },
                "glob": { "type": "string", "maxLength": 256, "description": "Optional file filter, e.g. \"*.ino\" or \"notes/**\"" },
                "max_results": p_int("How many matches to return (default 20, at most 100)"),
            })),
            run: Run::Read(search_project),
        },
        Def {
            name: "read_file_lines",
            group: "files",
            description: "Read part of a text file with line numbers (\"12| code\"). Reads 200 lines from `start` unless `end` is given (400 lines at most). Use `next_start` from the result to read on.",
            schema: obj(&["path"], json!({ "path": p_path("e.g. \"src/main.ino\""), "start": p_int("First line, 1-based (default 1)"), "end": p_int("Last line, inclusive") })),
            run: Run::Read(read_file_lines),
        },
        Def {
            name: "file_outline",
            group: "code",
            description: "The structure of one file with line numbers: Markdown headings, or functions, classes and modules for C/C++/Arduino, Python, Rust, JavaScript/TypeScript and OpenSCAD. Use it to find where to read or edit in a long file.",
            schema: obj(&["path"], json!({ "path": p_path("the file to outline") })),
            run: Run::Read(file_outline),
        },
        Def {
            name: "list_tasks",
            group: "notes",
            description: "Checkbox tasks (\"- [ ] ...\") from the project's Markdown notes, with file, line, due date, priority and tags. Give the file and line to complete_task.",
            schema: obj(&[], json!({
                "status": { "type": "string", "enum": ["open", "done", "all"], "description": "Default open" },
                "path": p_str("Optional: one note, or a folder such as \"notes\""),
                "tag": p_str("Optional: only tasks with this #tag"),
                "max_results": p_int("Default 50, at most 200"),
            })),
            run: Run::Read(list_tasks),
        },
        Def {
            name: "list_notes",
            group: "notes",
            description: "The project's Markdown notes with title and tags. Filter by folder or by a #tag to find notes on a topic.",
            schema: obj(&[], json!({ "folder": p_str("Optional folder, e.g. \"notes/logs\""), "tag": p_str("Optional tag, with or without #"), "max_results": p_int("Default 50, at most 200") })),
            run: Run::Read(list_notes),
        },
        Def {
            name: "note_backlinks",
            group: "notes",
            description: "Which notes link to this note ([[wiki links]] and Markdown links), with the linking line.",
            schema: obj(&["path"], json!({ "path": p_path("a .md note") })),
            run: Run::Read(note_backlinks),
        },
        Def {
            name: "library_find_snippet",
            group: "code",
            description: "Search the built-in, tested code snippets (ESP32/Arduino C++, Python, OpenSCAD) for a task such as \"debounce button\" or \"wifi connect\". Returns ready-to-use code; put it in a file with edit_file or write_file.",
            schema: obj(&["query"], json!({ "query": { "type": "string", "minLength": 1, "maxLength": 120 }, "lang": { "type": "string", "enum": ["cpp", "python", "openscad"] }, "max_results": p_int("Default 3, at most 8") })),
            run: Run::Read(library_find_snippet),
        },
        Def {
            name: "cad_info",
            group: "cad",
            description: "Inspect an OpenSCAD (.scad) model: its top-level parameters with current values and customizer hints, its modules and functions, and the files it includes. Use before cad_set_parameter.",
            schema: obj(&["path"], json!({ "path": p_path("a .scad file") })),
            run: Run::Read(cad_info),
        },
        Def {
            name: "cad_check",
            group: "cad",
            description: "Compile an OpenSCAD model with the installed OpenSCAD and report errors, warnings and the bounding box in mm. Use after changing a .scad file to verify it. Changes nothing in the project. Can take up to a minute.",
            schema: obj(&["path"], json!({ "path": p_path("a .scad file"), "timeout_s": p_int("Default 60, at most 180") })),
            run: Run::Read(cad_check),
        },
        Def {
            name: "vcs_status",
            group: "vcs",
            description: "Version-control state: branch and the changed files (added, modified, deleted, untracked; staged or not). Use get_vcs_diff to see the changes themselves.",
            schema: obj(&[], json!({})),
            run: Run::Read(vcs_status),
        },
        Def {
            name: "vcs_log",
            group: "vcs",
            description: "Recent commits (id, date, author, summary), for the project or for one file.",
            schema: obj(&[], json!({ "limit": p_int("Default 10, at most 50"), "path": p_str("Optional: history of this file only") })),
            run: Run::Read(vcs_log),
        },
        Def {
            name: "calc",
            group: "general",
            description: "Calculator. Always use it instead of doing arithmetic yourself. op=eval: `expr` such as \"(5-2.1)/0.02\" or \"4.7k*100n\" (+ - * / ^, sqrt, pi; angles in degrees). op=ohms_law: two of v, i, r. op=divider: vin, r1, r2. op=led_resistor: vs, vf, i. op=nearest_e: value, series (6/12/24/48/96). op=parallel or series: values. op=rc_cutoff: r, c. op=convert: value, from, to (mm cm m in mil ft C F K). op=radix: value (255, 0xFF, 0b1010). Numbers may be text like \"4k7\" or \"20mA\".",
            schema: obj(&["op"], json!({
                "op": { "type": "string", "enum": CALC_OPS },
                "expr": p_str("For eval: the arithmetic expression"),
                "v": p_num("Volts"), "i": p_num("Amps"), "r": p_num("Ohms"), "c": p_num("Farads"),
                "vin": p_num("Divider input volts"), "r1": p_num("Top resistor, ohms"), "r2": p_num("Bottom resistor, ohms"),
                "vs": p_num("Supply volts"), "vf": p_num("LED forward volts"),
                "value": p_num("The number to convert or round"), "series": p_int("E-series: 6, 12, 24, 48 or 96"),
                "from": p_str("Unit to convert from"), "to": p_str("Unit to convert to"),
                "values": { "type": "array", "maxItems": 32, "items": { "type": ["number", "string"] }, "description": "For parallel and series" },
            })),
            run: Run::Read(calc),
        },
        Def {
            name: "history_list",
            group: "files",
            description: "Saved versions of a file from the app's local history (version 0 is the latest). Use with restore_file_version to undo an edit.",
            schema: obj(&["path"], json!({ "path": p_path("the file") })),
            run: Run::Read(history_list),
        },
        // ------------------------------------------------------------ writes
        Def {
            name: "write_file",
            group: PW,
            description: "Create a new text file with the given content. To replace an existing file completely, set overwrite to true; to change part of a file, use edit_file instead. The old content is kept in local history.",
            schema: obj(&["path", "content"], json!({ "path": p_path("the file to create"), "content": { "type": "string", "description": "The whole file text" }, "overwrite": p_bool("Must be true to replace an existing file") })),
            run: Run::Edit(plan_write),
        },
        Def {
            name: "edit_file",
            group: PW,
            description: "Change part of a text file: replace `old_text` with `new_text`. `old_text` must be copied exactly from the file (including indentation) and must match exactly one place, unless replace_all is true. Read the lines first with read_file_lines. Returns a diff.",
            schema: obj(&["path", "old_text", "new_text"], json!({
                "path": p_path("the file to change"),
                "old_text": { "type": "string", "description": "Exact text now in the file" },
                "new_text": { "type": "string", "description": "Text to put in its place (\"\" deletes it)" },
                "replace_all": p_bool("Replace every match instead of requiring exactly one"),
            })),
            run: Run::Edit(plan_edit),
        },
        Def {
            name: "append_to_file",
            group: PW,
            description: "Add text at the end of a text file (creates the file if it does not exist). Good for logs and notes.",
            schema: obj(&["path", "text"], json!({ "path": p_path("the file"), "text": { "type": "string", "minLength": 1 } })),
            run: Run::Edit(plan_append),
        },
        Def {
            name: "insert_at_line",
            group: PW,
            description: "Insert text before a line number of an existing text file (line numbers as shown by read_file_lines; total_lines + 1 adds at the end).",
            schema: obj(&["path", "line", "text"], json!({ "path": p_path("the file"), "line": p_int("1-based line the text goes before"), "text": { "type": "string" } })),
            run: Run::Edit(plan_insert),
        },
        Def {
            name: "restore_file_version",
            group: PW,
            description: "Put back an earlier version of a file from local history (see history_list). The current content stays in history, so this can itself be undone.",
            schema: obj(&["path", "version"], json!({ "path": p_path("the file"), "version": p_int("Version number from history_list (1 = the one before the latest)") })),
            run: Run::Edit(plan_restore),
        },
        Def {
            name: "move_file",
            group: PW,
            description: "Rename or move one file inside the project. Never overwrites an existing file.",
            schema: obj(&["from", "to"], json!({ "from": p_path("the file now"), "to": p_path("the new path") })),
            run: Run::Act(move_file, describe_move),
        },
        Def {
            name: "delete_file",
            group: PW,
            description: "Delete one file by moving it to the project trash; the user can restore it from the file tree.",
            schema: obj(&["path"], json!({ "path": p_path("the file to delete") })),
            run: Run::Act(delete_file, describe_delete),
        },
        Def {
            name: "create_note",
            group: "notes",
            description: "Create a Markdown note from a template and return its path. Templates: daily, build-log, experiment, part, troubleshooting, decision, meeting, idea, project-hub, test-plan, print-log, order, weekly-review. Then fill it in with edit_file or append_to_file.",
            schema: obj(&["title"], json!({ "title": { "type": "string", "maxLength": 120 }, "template": p_str("Template id (default idea)"), "folder": p_str("Optional folder; default is the template's own, e.g. notes/logs") })),
            run: Run::Act(create_note, describe_create_note),
        },
        Def {
            name: "add_task",
            group: "notes",
            description: "Add a checkbox task (\"- [ ] ...\") to a Markdown note; the note is created if it does not exist.",
            schema: obj(&["path", "text"], json!({
                "path": p_path("a .md note, e.g. \"notes/todo.md\""),
                "text": { "type": "string", "minLength": 1, "maxLength": 400, "description": "The task, one line" },
                "due": p_str("Optional due date, YYYY-MM-DD"),
                "priority": { "type": "string", "enum": ["high", "medium", "low"] },
            })),
            run: Run::Edit(plan_add_task),
        },
        Def {
            name: "complete_task",
            group: "notes",
            description: "Tick a task as done (or reopen it with done=false). Give the file and line from list_tasks plus some words of the task: the change is made only if that line still holds that task.",
            schema: obj(&["path", "line", "text"], json!({
                "path": p_path("the note"),
                "line": p_int("Line number from list_tasks"),
                "text": { "type": "string", "minLength": 1, "description": "Words from the task text, to make sure the right task is changed" },
                "done": p_bool("Default true; false reopens the task"),
            })),
            run: Run::Edit(plan_complete_task),
        },
        Def {
            name: "cad_set_parameter",
            group: "cad",
            description: "Change one top-level parameter (`name = value;`) of an OpenSCAD model. `value` is a number, true/false, a string or a list of numbers; for an expression use edit_file. See cad_info for the names; verify with cad_check.",
            schema: obj(&["path", "name", "value"], json!({ "path": p_path("a .scad file"), "name": { "type": "string", "minLength": 1, "maxLength": 80 }, "value": { "description": "New value, e.g. 42, true, \"text\" or [10, 20, 5]" } })),
            run: Run::Edit(plan_cad_set),
        },
        Def {
            name: "circuit_summary",
            group: "cad",
            description: "Parts, nets, unrouted connections, ERC findings and who made what in a circuits/*.circuit.json file. Read before changing a circuit.",
            schema: obj(&["path"], json!({ "path": p_path("a .circuit.json file") })),
            run: Run::Read(circuit_summary_tool),
        },
        Def {
            name: "circuit_ops_schema",
            group: "cad",
            description: "The circuit ops (add parts, wire pins, place on breadboard, convert to PCB, …) and their fields, for circuit_apply_ops.",
            schema: obj(&[], json!({})),
            run: Run::Read(circuit_ops_schema_tool),
        },
        Def {
            name: "circuit_find_part",
            group: "cad",
            description: "Search the circuit part library (resistors, LEDs, ESP32 boards, displays, drivers, …): id, name and pins with their names. Use the id in circuit_apply_ops.",
            schema: obj(&["query"], json!({ "query": { "type": "string", "minLength": 1, "maxLength": 120 }, "max_results": p_int("Default 8, at most 20") })),
            run: Run::Read(circuit_find_part),
        },
        Def {
            name: "circuit_apply_ops",
            group: "cad",
            description: "Apply circuit ops to a .circuit.json file (see circuit_ops_schema). Everything you add is tagged as made by you (the AI). Failed ops come back with suggestions; the others still apply.",
            schema: obj(&["path", "ops"], json!({ "path": p_path("a .circuit.json file"), "ops": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "type": "object" }, "description": "Ops from circuit_ops_schema" } })),
            run: Run::Edit(plan_circuit_ops),
        },
        Def {
            name: "circuit_check",
            group: "cad",
            description: "Electrical (ERC) and board (DRC) checks for a circuit: shorts, missing resistors, voltage mismatches, clearance, unrouted nets.",
            schema: obj(&["path"], json!({ "path": p_path("a .circuit.json file") })),
            run: Run::Read(circuit_check_tool),
        },
        Def {
            name: "circuit_autoroute",
            group: "cad",
            description: "Route the circuit's PCB (needs the convert_to_pcb op first). Traces are tagged as made by the router. Reports nets that could not be routed.",
            schema: obj(&["path"], json!({ "path": p_path("a .circuit.json file"), "passes": p_int("Rip-up passes, default 6, at most 20") })),
            run: Run::Edit(plan_circuit_route),
        },
        Def {
            name: "circuit_export",
            group: "cad",
            description: "Write fabrication files for a circuit next to it: kind kicad, gerbers, pnp, bom, dsn, svg, png, wiring, netlist or all.",
            schema: obj(&["path", "kind"], json!({ "path": p_path("a .circuit.json file"), "kind": { "type": "string", "enum": mn_circuit::api::EXPORT_KINDS } })),
            run: Run::Act(circuit_export_tool, circuit_export_describe),
        },
        Def {
            name: "vcs_stage",
            group: "vcs",
            description: "Stage files for the next commit (or unstage them with unstage=true).",
            schema: obj(&["paths"], json!({ "paths": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "type": "string" } }, "unstage": p_bool("Remove from the staging area instead") })),
            run: Run::Act(vcs_stage, describe_stage),
        },
        Def {
            name: "vcs_commit",
            group: "vcs",
            description: "Make a local commit with a message. With `paths`, commits just those files; without, commits what is staged. Nothing is pushed. Check vcs_status first.",
            schema: obj(&["message"], json!({ "message": { "type": "string", "minLength": 1, "maxLength": 4000 }, "paths": { "type": "array", "maxItems": 100, "items": { "type": "string" } } })),
            run: Run::Act(vcs_commit, describe_commit),
        },
    ]
}

/// Builds a [`Ctx`] for one call.
pub type CtxSource = Arc<dyn Fn() -> R<Ctx> + Send + Sync>;
/// Mirrors what a call changed into the app (index, events).
pub type Settle = Arc<dyn Fn(&Ctx) + Send + Sync>;

/// Register `defs` on the gateway.
pub fn register_defs(gw: &Gateway, defs: Vec<Def>, source: CtxSource, settle: Settle) {
    for d in defs {
        let (src, done, run, name) = (source.clone(), settle.clone(), d.run, d.name);
        let mut spec = ToolSpec::new(d.name, d.description, d.schema.clone(), d.safety(), move |a| {
            let ctx = src()?;
            let out = match run {
                Run::Read(f) | Run::Act(f, _) => f(&ctx, &a),
                Run::Edit(plan) => plan(&ctx, &a).and_then(|p| apply(&ctx, p)),
            };
            done(&ctx);
            out
        })
        .group(d.group);
        let src = source.clone();
        match run {
            Run::Read(_) => {}
            Run::Edit(plan) => {
                spec = spec.describe(move |a| {
                    let ctx = src().ok()?;
                    Some(match plan(&ctx, a) {
                        Ok(p) => p.describe(),
                        Err(e) => format!("{name}: this call will fail and change nothing ({e})"),
                    })
                });
            }
            Run::Act(_, describe) => spec = spec.describe(move |a| describe(&src().ok()?, a)),
        }
        gw.register(spec);
    }
}

// ----------------------------------------------------------------- circuits

fn circuit_path(ctx: &Ctx, a: &Value) -> R<(String, PathBuf)> {
    let (norm, full, _) = resolve(ctx, need(a, "path")?)?;
    if !norm.to_ascii_lowercase().ends_with(".circuit.json") {
        return Err(bad("path", "must be a .circuit.json file"));
    }
    Ok((norm, full))
}

fn circuit_load(ctx: &Ctx, a: &Value) -> R<(String, PathBuf, mn_circuit::Circuit)> {
    let (norm, full) = circuit_path(ctx, a)?;
    let c = mn_circuit::store::load(&ctx.root, &norm).map_err(fail)?;
    Ok((norm, full, c))
}

/// Circuit writes keep the other write rules (no .maker, user deny rules);
/// only the circuit-file rule is lifted, since these tools record origins.
fn circuit_writable(ctx: &Ctx, norm: &str) -> R<()> {
    let lower = norm.to_ascii_lowercase();
    if lower.split('/').any(|c| NO_WRITE_PARTS.contains(&c)) || under(norm, ".maker") || ctx.controls.denies_write(norm) {
        return Err(refuse(write_refusal(&ctx.controls, norm).unwrap_or_else(|| format!("{norm} is not writable"))));
    }
    Ok(())
}

/// A person calling through the tools (`human/<name>`) stays manual; any other agent is AI.
fn circuit_origin(agent: &str, model: &str) -> mn_circuit::Origin {
    match agent.strip_prefix("human/") {
        Some(who) => mn_circuit::Origin::manual(who),
        None => mn_circuit::Origin::ai(agent, if model.is_empty() { agent } else { model }),
    }
}

fn circuit_summary_tool(ctx: &Ctx, a: &Value) -> R {
    let (path, _, c) = circuit_load(ctx, a)?;
    Ok(json!({ "path": path, "summary": c.summary(), "made_by": c.origin_summary().text }))
}

fn circuit_ops_schema_tool(_: &Ctx, _: &Value) -> R {
    Ok(mn_circuit::ops_schema())
}

fn circuit_find_part(_: &Ctx, a: &Value) -> R {
    let max = count(a, "max_results", 8, 20)?;
    let hits: Vec<Value> = mn_circuit::library::library()
        .search(need(a, "query")?)
        .into_iter()
        .take(max)
        .map(|p| json!({ "id": p.id, "name": p.name, "category": p.category, "about": clip(&p.description, 200), "pins": p.pins.iter().map(|x| format!("{} {}", x.num, x.name)).collect::<Vec<_>>() }))
        .collect();
    Ok(json!({ "parts": hits }))
}

fn circuit_check_tool(ctx: &Ctx, a: &Value) -> R {
    let (path, _, c) = circuit_load(ctx, a)?;
    Ok(json!({ "path": path, "erc": c.erc(), "drc": c.drc() }))
}

fn plan_circuit_ops(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (agent, model) = ctx.agent.clone().ok_or_else(|| refuse("circuit changes need a known agent; this call has none"))?;
    let (path, full, mut c) = circuit_load(ctx, a)?;
    circuit_writable(ctx, &path)?;
    let old = existing(&path, &full)?;
    let ops: Vec<Value> = a.get("ops").and_then(Value::as_array).cloned().ok_or_else(|| bad("ops", "is required (a list of ops)"))?;
    if ops.len() > 100 {
        return Err(bad("ops", "at most 100 per call"));
    }
    let n = ops.len();
    let report = mn_circuit::apply_all(&mut c, ops, &circuit_origin(&agent, &model));
    Ok(Plan { path: path.clone(), full, old: Some(old), new: c.to_json(), what: format!("Apply {n} circuit op(s) to {path}"), extra: json!({ "report": report }) })
}

fn plan_circuit_route(ctx: &Ctx, a: &Value) -> R<Plan> {
    let (path, full, mut c) = circuit_load(ctx, a)?;
    circuit_writable(ctx, &path)?;
    let old = existing(&path, &full)?;
    let mut o = mn_circuit::router::RouteOptions::default();
    if let Some(p) = a.get("passes").and_then(Value::as_u64) {
        o.passes = (p as u32).clamp(1, 20);
    }
    let report = mn_circuit::router::autoroute(&mut c, &o, &mut |_| true);
    Ok(Plan { path: path.clone(), full, old: Some(old), new: c.to_json(), what: format!("Autoroute the PCB in {path}"), extra: json!({ "report": report }) })
}

fn circuit_export_tool(ctx: &Ctx, a: &Value) -> R {
    let (path, _) = circuit_path(ctx, a)?;
    let kind = need(a, "kind")?;
    circuit_writable(ctx, &path)?;
    let written = mn_circuit::api::export_file(&ctx.root, &path, kind, None).map_err(fail)?;
    Ok(json!({ "written": written }))
}

fn circuit_export_describe(_: &Ctx, a: &Value) -> Option<String> {
    Some(format!("Write {} files for {}", a.get("kind")?.as_str()?, a.get("path")?.as_str()?))
}

// ----------------------------------------------------------------- app glue

fn app_ctx(app: &AppHandle) -> R<Ctx> {
    let st = app.state::<AppState>();
    let (root, policy, name, toolchain) = {
        let guard = st.project.lock().unwrap();
        let p = guard.as_ref().ok_or_else(|| fail("no project is open"))?;
        let policy = Policy::from_ai_config(p.config.extra.get("ai")).map_err(fail)?;
        let name = if p.config.project_name.trim().is_empty() { p.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { p.config.project_name.clone() };
        let toolchain = p.config.build.enabled.then(|| serde_json::to_value(p.config.build.toolchain).ok().and_then(|v| v.as_str().map(str::to_string))).flatten();
        (p.root.clone(), policy, name, toolchain)
    };
    let mut ctx = Ctx::new(&root, policy);
    ctx.name = name;
    ctx.toolchain = toolchain;
    ctx.controls = app.state::<super::mcp::McpState>().gateway.controls();
    ctx.history = st.history().ok().map(|mut h| {
        // Every tool write is its own version: nothing merges into the one before it.
        h.merge_window_ms = 0;
        h
    });
    ctx.scad_libs = super::cad::library_dirs(app, Some(&root));
    ctx.engine_dir = Some(st.data_dir.join("engine"));
    // Provenance: edits and commits are signed as the actor of the call (the
    // chat model, the run's model, the assistant, a flow), when one is set.
    let a = app.clone();
    ctx.on_edit = Some(Arc::new(move |rel: &str, before: Option<&[u8]>, after: Option<&[u8]>| super::provenance::sign_edit_current(&a, rel, before, after)));
    ctx.agent = super::provenance::current_actor().map(|act| (act.spec.agent_id(), act.spec.model.clone()));
    if super::provenance::current_actor().is_some() {
        let (a, r) = (app.clone(), root.clone());
        ctx.committer = Some(Arc::new(move |msg: &str, paths: Option<&[String]>| {
            let actor = super::provenance::current_actor().ok_or("no agent is making this call")?;
            let ps = a.try_state::<super::provenance::ProvenanceState>().ok_or("provenance is not available")?;
            ps.commit_as(&r, &actor, msg, paths)
        }));
    }
    let index = st.search.clone();
    ctx.search_hint = Some(Arc::new(move |q: &str| {
        let guard = index.lock().unwrap();
        guard.as_ref()?.search(q, 200).ok().map(|hits| hits.into_iter().map(|h| h.path).collect())
    }));
    Ok(ctx)
}

/// What the app's own save path does after a write: search index, bus
/// events, sync. (The file watcher tells open editors and the tree.)
fn settle(app: &AppHandle, ctx: &Ctx) {
    let st = app.state::<AppState>();
    let mut saved = false;
    for c in ctx.take_changes() {
        match c {
            Change::Saved { path, text, created } => {
                if let Some(idx) = st.search.lock().unwrap().as_mut() {
                    let mtime = std::fs::metadata(ctx.root.join(&path)).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0);
                    let _ = idx.put(&path, &text, mtime, text.len() as i64);
                }
                st.publish(if created { Topic::FileCreate } else { Topic::FileSave }, "ai_tool", json!({ "file": path }));
                saved = true;
            }
            Change::Deleted { path, trash } => {
                if let Some(idx) = st.search.lock().unwrap().as_mut() {
                    let _ = idx.remove(&path);
                }
                st.publish(Topic::FileDelete, "ai_tool", json!({ "file": path, "trash": trash }));
                saved = true;
            }
            Change::Renamed { from, to } => {
                if let Some(idx) = st.search.lock().unwrap().as_mut() {
                    let _ = idx.remove(&from);
                }
                st.publish(Topic::FileDelete, "ai_tool", json!({ "file": from, "renamed_to": to }));
                st.publish(Topic::FileCreate, "ai_tool", json!({ "file": to, "renamed_from": from }));
                saved = true;
            }
            Change::Committed { route, id } => st.publish(Topic::VcsCommit, "ai_tool", json!({ "route": route, "commit": id })),
        }
    }
    if saved {
        super::sync::poke();
    }
}

fn stock_row(r: &mn_inventory::db::StockRow) -> Value {
    let p = &r.part;
    json!({
        "sku": p.sku, "name": p.name, "category": p.category, "value": p.value_text, "package": p.package, "mpn": p.mpn,
        "on_hand": r.on_hand, "reserved": r.reserved, "available": r.available, "locations": r.locations, "low_stock": r.low,
    })
}

fn register_app_tools(app: &AppHandle, gw: &Gateway) {
    use super::inventory::{self, InventoryState};

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "library_find_part",
            "Search the installed OpenSCAD part libraries (BOSL2, NopSCADlib, MCAD, Gridfinity, ...) for a ready-made part such as \"M3 screw\", \"gear\" or \"bearing\". Returns the include lines and a call to paste into a .scad file.",
            obj(&["query"], json!({ "query": { "type": "string", "minLength": 1, "maxLength": 120 }, "lib": p_str("Optional library folder name, e.g. BOSL2"), "category": { "type": "string", "enum": ["Fasteners", "Bearings & motion", "Motors", "Electronics", "Gears", "Frame & extrusion", "Enclosures", "Shapes", "Other"], "description": "Optional catalog to search in" }, "max_results": p_int("Default 8, at most 20") })),
            Safety::ReadOnly,
            move |args| {
                let max = count(&args, "max_results", 8, 20)?;
                let v = tauri::async_runtime::block_on(super::library::library_scad_parts(a.clone(), need(&args, "query")?.to_string(), s(&args, "lib").map(str::to_string), s(&args, "category").map(str::to_string))).map_err(fail)?;
                let libs: Vec<Value> = v["libs"].as_array().map(|l| l.iter().map(|x| json!({ "lib": x["dir"], "parts": x["count"] })).collect()).unwrap_or_default();
                let parts: Vec<Value> = v["parts"]
                    .as_array()
                    .map(|l| {
                        l.iter()
                            .take(max)
                            .map(|p| json!({ "name": p["name"], "kind": p["kind"], "lib": p["lib"], "file": p["file"], "params": clip(p["params"].as_str().unwrap_or(""), 200), "about": clip(p["doc"].as_str().unwrap_or(""), 200), "category": p["category"], "includes": p["includes"], "call": p["call"] }))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut out = json!({ "parts": parts, "libraries": libs });
                if libs_empty(&out) {
                    out["note"] = json!("no OpenSCAD libraries are installed; the user can add them in the Library column");
                }
                Ok(out)
            },
        )
        .group("cad"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "inventory_search",
            "Search the user's parts stockroom by name, value, package or SKU (e.g. \"10k 0603\", \"ESP32\", \"M3 screw\"). Returns stock on hand, what is available and where it is stored.",
            obj(&["query"], json!({ "query": { "type": "string", "maxLength": 200 }, "in_stock": p_bool("Only parts with stock"), "max_results": p_int("Default 15, at most 50") })),
            Safety::ReadOnly,
            move |args| {
                let max = count(&args, "max_results", 15, 50)?;
                let rows = inventory::inventory_search(s(&args, "query").unwrap_or("").to_string(), flag(&args, "in_stock"), a.state::<AppState>(), a.state::<InventoryState>()).map_err(fail)?;
                Ok(json!({ "parts": rows.iter().take(max).map(stock_row).collect::<Vec<_>>(), "total": rows.len(), "truncated": rows.len() > max }))
            },
        )
        .group("inventory"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "bom_check",
            "Check a bill of materials file (Markdown table or CSV in the project) against the stockroom: how many units can be built, which parts are short or unknown, and the cost per unit.",
            obj(&["path"], json!({ "path": p_path("the BOM file, e.g. \"bom.md\""), "units": p_int("Units to build (default 1)"), "variant": p_str("Optional BOM variant") })),
            Safety::ReadOnly,
            move |args| {
                let ctx = app_ctx(&a)?;
                let (path, _) = read_text(&ctx, need(&args, "path")?)?;
                let units = count(&args, "units", 1, 1_000_000)? as u64;
                let plan = inventory::inventory_bom_plan(path.clone(), s(&args, "variant").map(str::to_string).filter(|v| !v.is_empty()), units, a.state::<AppState>(), a.state::<InventoryState>()).map_err(fail)?;
                let v = serde_json::to_value(plan).map_err(fail)?;
                let p = &v["plan"];
                let lines: Vec<Value> = p["lines"]
                    .as_array()
                    .map(|l| {
                        l.iter()
                            .map(|x| json!({ "part": x["sku"].as_str().map(str::to_string).unwrap_or_else(|| x["key"]["id"].as_str().unwrap_or("?").to_string()), "name": x["name"], "need": x["need"], "available": x["available"], "short": x["short"] }))
                            .collect()
                    })
                    .unwrap_or_default();
                let short: Vec<&Value> = lines.iter().filter(|l| l["short"].as_f64().unwrap_or(0.0) > 0.0).collect();
                Ok(json!({
                    "path": path, "units": p["units"], "max_buildable_units": p["max_units"], "can_build": short.is_empty() && p["unknown"].as_array().is_none_or(|u| u.is_empty()),
                    "short": short, "unknown_parts": p["unknown"], "bottlenecks": p["bottlenecks"], "unit_cost": p["unit_cost"],
                    "lifecycle_warnings": p["lifecycle_warnings"], "lines": lines.iter().take(60).collect::<Vec<_>>(), "variants": v["variants"],
                }))
            },
        )
        .group("inventory"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "inventory_adjust",
            "Add to or take from the stock of one part, with a note saying why (e.g. used 2 in the prototype). `delta` is positive to add, negative to use. Find the SKU with inventory_search. Taking more than is on hand is refused.",
            obj(&["sku", "delta", "note"], json!({
                "sku": { "type": "string", "minLength": 1, "maxLength": 120 },
                "delta": p_num("Quantity change, e.g. -2 or 10"),
                "note": { "type": "string", "minLength": 3, "maxLength": 200, "description": "Why the stock changes" },
                "location": p_str("Where added stock goes (only when delta is positive)"),
            })),
            Safety::StateChanging,
            move |args| {
                let (sku, note) = (need(&args, "sku")?.trim().to_string(), need(&args, "note")?.trim().to_string());
                let delta = num(&args, "delta")?.filter(|d| d.is_finite() && *d != 0.0).ok_or_else(|| bad("delta", "must be a number other than 0 (negative to use stock, positive to add)"))?;
                let (state, inv) = (a.state::<AppState>(), a.state::<InventoryState>());
                let reason = format!("AI tool: {note}");
                let row = inventory::with(&state, &inv, |db| {
                    let before = db.stock(&sku)?.on_hand;
                    if delta > 0.0 {
                        db.receive(&mn_inventory::db::LotInput { sku: sku.clone(), quantity: delta, location: s(&args, "location").map(str::to_string).filter(|l| !l.trim().is_empty()), ..Default::default() }, &reason)?;
                    } else {
                        db.consume(&sku, -delta, &reason, None, false)?;
                    }
                    Ok((before, db.stock(&sku)?))
                })
                .map_err(|e| fail(format!("{e}. Check the SKU with inventory_search.")))?;
                Ok(json!({ "sku": sku, "delta": delta, "on_hand_before": row.0, "on_hand": row.1.on_hand, "available": row.1.available, "note": note }))
            },
        )
        .describe(|a| {
            let d = a.get("delta").map(|d| d.to_string().trim_matches('"').to_string()).unwrap_or_default();
            Some(format!("Change the stock of {} by {d}\nReason: {}", s(a, "sku")?, s(a, "note").unwrap_or("")))
        })
        .group("inventory"),
    );

    let a = app.clone();
    let a2 = app.clone();
    gw.register(
        ToolSpec::new(
            "download_request",
            "Ask the user to download a file (http/https URL) or a torrent (magnet link or .torrent URL) into the project's downloads folder. The user sees the address and the network route and must confirm every time. Returns a job id; progress shows in the Web column. Nothing is opened or run.",
            obj(&["url"], json!({ "url": { "type": "string", "minLength": 8, "maxLength": 4000, "description": "http(s) URL, magnet link or .torrent URL" } })),
            Safety::StateChanging,
            move |args| {
                let url = need(&args, "url")?.trim().to_string();
                let torrent = is_torrent(&url);
                if !torrent && !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(bad("url", "must start with http://, https:// or magnet:?"));
                }
                let started = if torrent { tauri::async_runtime::block_on(super::web::web_torrent_start(a.clone(), url.clone(), None)) } else { tauri::async_runtime::block_on(super::web::web_download(a.clone(), url.clone())) };
                let job = started.map_err(|e| fail(format!("the download did not start: {e}")))?;
                Ok(json!({ "job": job, "kind": if torrent { "torrent" } else { "file" }, "state": "started", "note": "the download runs in the background; the user sees its progress in the Web column. Do not assume it has finished." }))
            },
        )
        .describe(move |args| {
            let url = s(args, "url")?.trim().to_string();
            let key = if is_torrent(&url) { "torrent" } else { "download" };
            let status = tauri::async_runtime::block_on(super::web::web_status(a2.clone())).ok().and_then(|st| serde_json::to_value(st).ok());
            let route = status.as_ref().map(|st| {
                let r = &st["routes"][key];
                format!("{}{}", r["label"].as_str().unwrap_or("unknown"), if r["ok"].as_bool() == Some(false) { " (not ready: the download will not start)" } else { "" })
            });
            let dir = status.as_ref().and_then(|st| st["download_dir"].as_str().map(str::to_string));
            Some(format!(
                "Download {} into the project\nFrom: {}\nNetwork route: {}\nInto: {}/\nFiles from the internet can be unsafe. Nothing is opened or run.",
                if key == "torrent" { "a torrent" } else { "a file" },
                clip(&url, 400),
                route.unwrap_or_else(|| "unknown".into()),
                dir.unwrap_or_else(|| "downloads".into())
            ))
        })
        .group("web")
        .confirm_each_call(),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "blade_status",
            "Read the BLADE assistant's current status: persona name, autonomy level, pending inbox items, pending memories, and audit chain integrity.",
            obj(&[], json!({})),
            Safety::ReadOnly,
            move |_| Ok(super::assistant::blade_status_json(&a)),
        )
        .group("assistant"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "blade_memories",
            "Search or list the user's consented BLADE long-term memories (preferences, project facts, workshop notes).",
            obj(&[], json!({ "query": p_str("Optional search query; omit to list all active memories") })),
            Safety::ReadOnly,
            move |args| super::assistant::blade_memories_json(&a, s(&args, "query")).map_err(fail),
        )
        .group("assistant"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "blade_remember",
            "Queue a proposed fact, preference, or project note for BLADE's consented long-term memory (checked for secrets; pending user confirmation unless already approved).",
            obj(
                &["text"],
                json!({
                    "text": p_str("Concise fact, preference, or project note to remember"),
                    "kind": { "type": "string", "enum": ["fact", "preference", "project", "person"], "description": "Memory category (default: fact)" },
                    "project_only": p_bool("Scope memory to the current project only (default: false)")
                }),
            ),
            Safety::StateChanging,
            move |args| super::assistant::blade_remember_text(&a, need(&args, "text")?, s(&args, "kind"), flag(&args, "project_only")).map_err(fail),
        )
        .group("assistant"),
    );

    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "blade_briefing",
            "Generate a BLADE status briefing (morning overview, evening wrap-up, or recent activity summary).",
            obj(
                &[],
                json!({
                    "kind": { "type": "string", "enum": ["morning", "evening", "what_i_did"], "description": "Briefing kind (default: what_i_did)" }
                }),
            ),
            Safety::ReadOnly,
            move |args| Ok(super::assistant::blade_briefing_json(&a, s(&args, "kind"))),
        )
        .group("assistant"),
    );
}

fn libs_empty(v: &Value) -> bool {
    v["libraries"].as_array().is_none_or(|a| a.is_empty())
}

fn is_torrent(url: &str) -> bool {
    let l = url.trim().to_ascii_lowercase();
    l.starts_with("magnet:?") || l.split(['?', '#']).next().unwrap_or("").ends_with(".torrent")
}

/// Register every project tool on the gateway.
pub fn register(app: &AppHandle, gw: &Arc<Gateway>) {
    let (a, b) = (app.clone(), app.clone());
    register_defs(gw, catalog().into_iter().chain(design::defs()).collect(), Arc::new(move || app_ctx(&a)), Arc::new(move |ctx| settle(&b, ctx)));
    register_app_tools(app, gw);
}

// ----------------------------------------------------------------- commands

/// One row of the tool settings list.
#[derive(Debug, Clone, Serialize)]
pub struct ToolRow {
    #[serde(flatten)]
    pub info: ToolInfo,
    /// Mode the user set for this tool itself (`null`: none).
    pub tool_override: Option<ToolMode>,
    /// Mode the user set for the tool's group (`null`: none).
    pub group_override: Option<ToolMode>,
    /// Modes this tool can be set to.
    pub allowed_modes: Vec<ToolMode>,
}

fn rows(gw: &Gateway) -> Vec<ToolRow> {
    let c = gw.controls();
    gw.tools()
        .into_iter()
        .filter(|t| t.group != mn_mcp::controls::INTERNAL_GROUP)
        .map(|info| {
            let allowed = [ToolMode::Off, ToolMode::Ask, ToolMode::AskOnce, ToolMode::Allow].into_iter().filter(|m| rank(*m) <= rank(max_mode(&info))).collect();
            ToolRow { tool_override: c.modes.get(&info.name).copied(), group_override: c.groups.get(&info.group).copied(), allowed_modes: allowed, info }
        })
        .collect()
}

fn rank(m: ToolMode) -> u8 {
    match m {
        ToolMode::Off => 0,
        ToolMode::Ask => 1,
        ToolMode::AskOnce => 2,
        ToolMode::Allow => 3,
    }
}

/// The most relaxed mode a tool can have.
fn max_mode(t: &ToolInfo) -> ToolMode {
    match (t.safety, t.default_mode) {
        (Safety::ReadOnly, _) => ToolMode::Allow,
        (_, ToolMode::Ask) => ToolMode::Ask,
        (Safety::StateChanging, _) if t.group == mn_mcp::controls::PROJECT_WRITE => ToolMode::Allow,
        (Safety::StateChanging, _) => ToolMode::AskOnce,
        (Safety::Actuating, _) => ToolMode::Ask,
    }
}

/// Every tool (also the ones turned off) with group, safety and mode.
#[tauri::command]
pub fn ai_tools_list(mcp: State<'_, super::mcp::McpState>) -> CmdResult<Vec<ToolRow>> {
    Ok(rows(&mcp.gateway))
}

/// Set the mode of one tool or of a group; `mode: null` clears the override.
#[tauri::command]
pub fn ai_tools_set_mode(target: ModeTarget, name: String, mode: Option<ToolMode>, mcp: State<'_, super::mcp::McpState>) -> CmdResult<ModeChange> {
    mcp.gateway.set_mode(target, &name, mode)
}

#[tauri::command]
pub fn ai_tools_controls_get(mcp: State<'_, super::mcp::McpState>) -> CmdResult<ToolControls> {
    Ok(mcp.gateway.controls())
}

/// Change any of read_only_session, max_calls_per_minute, max_result_bytes, write_globs_deny.
#[tauri::command]
pub fn ai_tools_controls_set(patch: ControlsPatch, mcp: State<'_, super::mcp::McpState>) -> CmdResult<ToolControls> {
    mcp.gateway.update_controls(&patch)
}

/// Newest audit records (oldest first).
#[tauri::command]
pub fn ai_tools_audit(limit: Option<usize>, mcp: State<'_, super::mcp::McpState>) -> CmdResult<Vec<mn_mcp::audit::AuditRecord>> {
    Ok(mcp.gateway.audit_log(limit.unwrap_or(100).clamp(1, 2000)))
}

// BLADE design tools (docs/cad-design.md): a child module so it shares the path rules and plans.
#[path = "design_tools.rs"]
mod design;

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        dir: tempfile::TempDir,
        _hist: tempfile::TempDir,
        ctx: Ctx,
    }

    fn setup(files: &[(&str, &str)]) -> T {
        let dir = tempfile::tempdir().unwrap();
        for (p, body) in files {
            let f = dir.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        }
        let hist = tempfile::tempdir().unwrap();
        let mut ctx = Ctx::new(dir.path(), Policy::default());
        let mut h = History::new(hist.path());
        h.merge_window_ms = 0;
        ctx.history = Some(h);
        ctx.openscad = "mn-test-no-such-openscad".into();
        T { dir, _hist: hist, ctx }
    }

    fn tool(name: &str) -> Def {
        catalog().into_iter().find(|d| d.name == name).unwrap()
    }

    fn call(t: &T, name: &str, a: Value) -> R {
        match tool(name).run {
            Run::Read(f) | Run::Act(f, _) => f(&t.ctx, &a),
            Run::Edit(p) => p(&t.ctx, &a).and_then(|p| apply(&t.ctx, p)),
        }
    }

    fn read(t: &T, p: &str) -> String {
        std::fs::read_to_string(t.dir.path().join(p)).unwrap()
    }

    fn err(r: R) -> String {
        r.expect_err("expected an error").to_string()
    }

    #[test]
    fn catalog_is_well_formed() {
        let defs = catalog();
        let mut names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len(), "unique names");
        for d in &defs {
            assert!(d.schema["type"] == "object" && d.schema["additionalProperties"] == false, "{}", d.name);
            assert!(d.description.len() > 40 && d.description.len() < 900, "{}", d.name);
            if d.safety() == Safety::StateChanging {
                assert!(["project_write", "notes", "cad", "vcs"].contains(&d.group), "{}", d.name);
            }
        }
        let gw = Gateway::new(Arc::new(mn_mcp::DenyAll));
        register_defs(&gw, catalog(), Arc::new(|| Err(fail("no project"))), Arc::new(|_| {}));
        let edit = gw.tools().into_iter().find(|t| t.name == "edit_file").unwrap();
        assert_eq!((edit.group.as_str(), edit.safety, edit.mode), ("project_write", Safety::StateChanging, ToolMode::AskOnce));
    }

    #[test]
    fn circuit_ops_are_tagged_with_the_session_agent_and_raw_writes_are_refused() {
        let mut t = setup(&[]);
        mn_circuit::store::create(t.dir.path(), "circuits/a.circuit.json", "a").unwrap();
        let ops = json!({ "path": "circuits/a.circuit.json", "ops": [{ "op": "place_part", "part": "resistor", "value": "220" }] });
        // No agent on the call: refused, the file is unchanged.
        assert!(matches!(call(&t, "circuit_apply_ops", ops.clone()), Err(ToolError::Refused(_))));
        t.ctx.agent = Some(("local/qwen3.5-9b".into(), "qwen3.5-9b".into()));
        call(&t, "circuit_apply_ops", ops).unwrap();
        let c = mn_circuit::store::load(t.dir.path(), "circuits/a.circuit.json").unwrap();
        assert!(c.origin_summary().text.contains("qwen3.5-9b"), "{}", c.origin_summary().text);
        // Origins can't be forged by editing the file as text.
        for name in ["write_file", "append_to_file"] {
            let r = call(&t, name, json!({ "path": "circuits/a.circuit.json", "content": "{}", "overwrite": true, "text": "x" }));
            assert!(matches!(r, Err(ToolError::Refused(_))), "{name}: {r:?}");
        }
        assert!(call(&t, "circuit_summary", json!({ "path": "circuits/a.circuit.json" })).unwrap()["summary"].as_str().is_some());
        assert!(!call(&t, "circuit_find_part", json!({ "query": "esp32" })).unwrap()["parts"].as_array().unwrap().is_empty());
        assert!(call(&t, "circuit_summary", json!({ "path": "notes.md" })).is_err());
        assert_eq!(circuit_origin("human/gabe", ""), mn_circuit::Origin::manual("gabe"));
    }

    #[test]
    fn paths_are_refused_for_secrets_app_folders_traversal_and_deny_globs() {
        let mut t = setup(&[("src/a.c", "x"), (".env", "K=V"), (".maker/ai/tools.json", "{}"), (".maker/keys/k", "s"), (".git/config", "[core]")]);
        for p in ["../outside.txt", "/etc/passwd", ".env", ".env.local", ".git/config", "keys/id_rsa", "a/server.pem", ".maker/ai/tools.json", ".maker/keys/k", ".maker/ai/tool_audit.jsonl"] {
            let r = call(&t, "read_file_lines", json!({ "path": p }));
            assert!(matches!(r, Err(ToolError::Refused(_))), "{p}: {r:?}");
            let w = call(&t, "write_file", json!({ "path": p, "content": "x" }));
            assert!(matches!(w, Err(ToolError::Refused(_))), "write {p}: {w:?}");
        }
        // Readable but not writable: project config, VCS folders.
        for p in [".maker/config.json", "sub/.git/hooks/pre-commit", "node_modules/x/index.js", "maker.config.json"] {
            assert!(write_refusal(&t.ctx.controls, p).is_some(), "{p}");
            assert!(matches!(call(&t, "write_file", json!({ "path": p, "content": "x" })), Err(ToolError::Refused(_))), "{p}");
        }
        t.ctx.controls.apply(&ControlsPatch { write_globs_deny: Some(vec!["firmware/**".into(), "*.lock".into()]), ..Default::default() }).unwrap();
        assert!(err(call(&t, "write_file", json!({ "path": "firmware/main.ino", "content": "x" }))).contains("write-deny"));
        assert!(matches!(call(&t, "append_to_file", json!({ "path": "deps/Cargo.lock", "text": "x" })), Err(ToolError::Refused(_))));
        assert!(call(&t, "write_file", json!({ "path": "src/b.c", "content": "int b;\n" })).is_ok());
        assert_eq!(read(&t, ".env"), "K=V");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_smuggle_writes() {
        let t = setup(&[("ok.md", "hi\n"), (".maker/config.json", "{}")]);
        let out = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(out.path(), t.dir.path().join("escape")).unwrap();
        std::os::unix::fs::symlink(t.dir.path().join(".maker"), t.dir.path().join("cfg")).unwrap();
        assert!(matches!(call(&t, "write_file", json!({ "path": "escape/x.txt", "content": "x" })), Err(ToolError::Refused(_))));
        assert!(matches!(call(&t, "write_file", json!({ "path": "cfg/config.json", "content": "x", "overwrite": true })), Err(ToolError::Refused(_))));
        assert!(std::fs::read_dir(out.path()).unwrap().next().is_none());
    }

    #[test]
    fn exact_edit_matching() {
        let text = "fn a() {\n    let x = 1;\n}\nfn b() {\n    let x = 1;\n}\n";
        assert!(replace_exact(text, "let x = 1;", "let x = 2;", false).unwrap_err().contains("matches 2 places (lines 2, 5)"));
        let (all, n) = replace_exact(text, "let x = 1;", "let x = 2;", true).unwrap();
        assert_eq!((n, all.matches("x = 2").count()), (2, 2));
        let (one, _) = replace_exact(text, "fn b() {\n    let x = 1;", "fn b() {\n    let x = 3;", false).unwrap();
        assert!(one.contains("x = 3") && one.matches("x = 1").count() == 1);
        // Wrong indentation: told which lines nearly match.
        assert!(replace_exact(text, "fn b() {\nlet x = 1;", "z", false).unwrap_err().contains("lines 4-5 match apart from spaces"));
        // Not found: the first line's occurrences are listed.
        let e = replace_exact(text, "fn a() {\n    let y = 1;", "z", false).unwrap_err();
        assert!(e.contains("1: fn a() {"), "{e}");
        assert!(replace_exact(text, "", "z", false).is_err());
        assert!(replace_exact(text, "fn a", "fn a", false).unwrap_err().contains("same"));
        // CRLF in the request matches LF text.
        assert!(replace_exact("a\nb\n", "a\r\nb", "c", false).is_ok());
    }

    #[test]
    fn edits_keep_history_line_endings_and_report_a_diff() {
        let t = setup(&[("w.ino", "void setup() {\r\n  pinMode(2, OUTPUT);\r\n}\r\n")]);
        let r = call(&t, "edit_file", json!({ "path": "w.ino", "old_text": "pinMode(2, OUTPUT);", "new_text": "pinMode(4, OUTPUT);" })).unwrap();
        assert_eq!((r["added"].as_u64(), r["removed"].as_u64(), r["changed"].as_bool()), (Some(1), Some(1), Some(true)));
        assert!(r["diff"].as_str().unwrap().contains("+  pinMode(4, OUTPUT);"));
        assert_eq!(read(&t, "w.ino"), "void setup() {\r\n  pinMode(4, OUTPUT);\r\n}\r\n", "CRLF kept");
        // Undo through history.
        let h = call(&t, "history_list", json!({ "path": "w.ino" })).unwrap();
        assert_eq!(h["total"], 2);
        call(&t, "restore_file_version", json!({ "path": "w.ino", "version": 1 })).unwrap();
        assert!(read(&t, "w.ino").contains("pinMode(2, OUTPUT)"));
        assert_eq!(call(&t, "history_list", json!({ "path": "w.ino" })).unwrap()["total"], 3, "the restore can itself be undone");
        assert!(err(call(&t, "restore_file_version", json!({ "path": "w.ino", "version": 9 }))).contains("no version 9"));
        // The approval prompt shows the sentence and a diff.
        let Run::Edit(plan) = tool("edit_file").run else { panic!() };
        let d = plan(&t.ctx, &json!({ "path": "w.ino", "old_text": "pinMode(2", "new_text": "pinMode(5" })).unwrap().describe();
        assert!(d.starts_with("Edit w.ino\n+1 −1 lines") && d.contains("+  pinMode(5"), "{d}");
        let changes = t.ctx.take_changes();
        assert!(matches!(&changes[0], Change::Saved { path, created: false, .. } if path == "w.ino"));
    }

    #[test]
    fn write_append_insert_and_refusals() {
        let t = setup(&[("a.txt", "one\ntwo\n"), ("bin.dat", "a\0b"), ("enc.md", "secret\n#encrypted\n")]);
        assert!(err(call(&t, "write_file", json!({ "path": "a.txt", "content": "x" }))).contains("overwrite"));
        call(&t, "write_file", json!({ "path": "a.txt", "content": "x\n", "overwrite": true })).unwrap();
        assert_eq!(read(&t, "a.txt"), "x\n");
        let r = call(&t, "write_file", json!({ "path": "new/dir/n.md", "content": "# N\n" })).unwrap();
        assert_eq!(r["created"], true);
        assert_eq!(call(&t, "write_file", json!({ "path": "new/dir/n.md", "content": "# N\n", "overwrite": true })).unwrap()["changed"], false);
        call(&t, "append_to_file", json!({ "path": "a.txt", "text": "y" })).unwrap();
        assert_eq!(read(&t, "a.txt"), "x\ny\n");
        call(&t, "insert_at_line", json!({ "path": "a.txt", "line": "2", "text": "mid" })).unwrap();
        assert_eq!(read(&t, "a.txt"), "x\nmid\ny\n");
        call(&t, "insert_at_line", json!({ "path": "a.txt", "line": 4, "text": "end\n" })).unwrap();
        assert_eq!(read(&t, "a.txt"), "x\nmid\ny\nend\n");
        assert!(err(call(&t, "insert_at_line", json!({ "path": "a.txt", "line": 9, "text": "z" }))).contains("out of range"));
        assert!(matches!(call(&t, "edit_file", json!({ "path": "bin.dat", "old_text": "a", "new_text": "c" })), Err(ToolError::Refused(_))));
        assert!(matches!(call(&t, "append_to_file", json!({ "path": "enc.md", "text": "z" })), Err(ToolError::Refused(_))));
        let big = "x".repeat(MAX_EDIT_BYTES + 1);
        assert!(matches!(call(&t, "write_file", json!({ "path": "big.txt", "content": big })), Err(ToolError::Refused(_))));
        assert!(err(call(&t, "edit_file", json!({ "path": "nope.txt", "old_text": "a", "new_text": "b" }))).contains("does not exist"));
    }

    #[test]
    fn diff_summary_counts_and_previews() {
        let d = diff_summary("a\nb\nc\n", "a\nB\nc\nd\n", 20);
        assert_eq!((d.added, d.removed), (2, 1));
        assert!(d.preview.contains("-b") && d.preview.contains("+B") && d.preview.contains("+d"));
        let long_old: String = (0..200).map(|i| format!("{i}\n")).collect();
        let d = diff_summary(&long_old, "", 10);
        assert_eq!(d.removed, 200);
        assert!(d.preview.lines().count() <= 11 && d.preview.contains("more diff lines"));
    }

    #[test]
    fn scad_parameter_rewrite() {
        let src = "// Width\nwidth = 40; // [10:100]\nlabel = \"a;b\";\nsize = [1, 2, 3];\nmodule box() { width = 5; cube(width); }\nheight=10;\nheight = 12;\n";
        let (out, line, old) = set_scad_param(src, "width", "55").unwrap();
        assert_eq!((line, old.as_str()), (2, "40"));
        assert!(out.contains("width = 55; // [10:100]") && out.contains("{ width = 5;"), "{out}");
        let (out, _, old) = set_scad_param(src, "label", &scad_literal(&json!("x\"y")).unwrap()).unwrap();
        assert_eq!(old, "\"a;b\"");
        assert!(out.contains("label = \"x\\\"y\";"));
        let (out, ..) = set_scad_param(src, "size", &scad_literal(&json!([4, 5.5, 6])).unwrap()).unwrap();
        assert!(out.contains("size = [4, 5.5, 6];"));
        // The last assignment is the one OpenSCAD uses.
        let (out, line, _) = set_scad_param(src, "height", "20").unwrap();
        assert_eq!(line, 7);
        assert!(out.contains("height=10;\nheight = 20;"));
        assert!(set_scad_param(src, "depth", "1").unwrap_err().contains("width"));
        assert!(scad_literal(&json!({"a": 1})).is_err());
        assert!(scad_literal(&json!("two\nlines")).is_err());

        let t = setup(&[("m.scad", src)]);
        let r = call(&t, "cad_set_parameter", json!({ "path": "m.scad", "name": "width", "value": 60 })).unwrap();
        assert_eq!((r["old_value"].as_str(), r["new_value"].as_str()), (Some("40"), Some("60")));
        assert!(read(&t, "m.scad").contains("width = 60;"));
        let info = call(&t, "cad_info", json!({ "path": "m.scad" })).unwrap();
        assert!(info["parameters"].as_array().unwrap().iter().any(|p| p["name"] == "width"));
        assert!(info["modules"].as_array().unwrap().iter().any(|m| m["name"] == "box"));
        assert!(err(call(&t, "cad_check", json!({ "path": "m.scad" }))).contains("not installed"));
        assert!(matches!(call(&t, "cad_info", json!({ "path": "a.txt" })), Err(ToolError::InvalidArgs(_))));
    }

    #[test]
    fn task_toggle_refuses_stale_lines() {
        let text = "# Todo\n\n- [ ] buy resistors #parts @2026-12-01\n- [ ] solder header !high\n- [x] order PCB\n";
        let out = toggle_task(text, 4, "solder", true).unwrap();
        assert!(out.contains("- [x] solder header"));
        // A line number that now points at another task changes nothing and says where the task is.
        let e = toggle_task(text, 3, "solder", true).unwrap_err();
        assert!(e.contains("different task") && e.contains("line 4"), "{e}");
        assert!(toggle_task(text, 1, "solder", true).unwrap_err().contains("not a task"));
        assert!(toggle_task(text, 5, "order", true).unwrap_err().contains("already done"));
        assert!(toggle_task(text, 5, "order", false).unwrap().contains("- [ ] order PCB"));
        assert!(toggle_task(text, 4, " ", true).is_err());

        let t = setup(&[("notes/todo.md", text)]);
        let l = call(&t, "list_tasks", json!({})).unwrap();
        assert_eq!(l["total"], 2);
        let first = &l["tasks"][0];
        assert_eq!((first["line"].as_u64(), first["due"].as_str()), (Some(3), Some("2026-12-01")));
        assert_eq!(l["tasks"][1]["priority"], "high");
        assert_eq!(call(&t, "list_tasks", json!({ "tag": "#parts" })).unwrap()["total"], 1);
        call(&t, "add_task", json!({ "path": "notes/todo.md", "text": "test board", "due": "2026-12-05", "priority": "low" })).unwrap();
        assert!(read(&t, "notes/todo.md").contains("- [x] order PCB\n- [ ] test board @2026-12-05 !low\n"));
        assert!(matches!(call(&t, "add_task", json!({ "path": "notes/todo.md", "text": "x", "due": "tomorrow" })), Err(ToolError::InvalidArgs(_))));
        call(&t, "complete_task", json!({ "path": "notes/todo.md", "line": 3, "text": "resistors" })).unwrap();
        assert!(read(&t, "notes/todo.md").contains("- [x] buy resistors"));
        let before = read(&t, "notes/todo.md");
        assert!(call(&t, "complete_task", json!({ "path": "notes/todo.md", "line": 3, "text": "solder" })).is_err());
        assert_eq!(read(&t, "notes/todo.md"), before);
        let r = call(&t, "add_task", json!({ "path": "notes/new.md", "text": "first" })).unwrap();
        assert_eq!(r["line"], 3);
        assert_eq!(read(&t, "notes/new.md"), "# Tasks\n\n- [ ] first\n");
    }

    #[test]
    fn reading_searching_and_outlines() {
        let code = "#include <Arduino.h>\n#define LED 2\n\nvoid setup() {\n  pinMode(LED, OUTPUT);\n}\n\nvoid loop() {\n  if (x) {\n  }\n}\n";
        let t = setup(&[("src/main.ino", code), ("notes/a.md", "# Alpha\n\nlink to [[b]] #idea\n\n## Wiring\n"), ("notes/b.md", "# Beta\n"), (".env", "LED=secret"), ("big/x.txt", "pinMode here")]);
        let r = call(&t, "read_file_lines", json!({ "path": "src/main.ino", "start": 4, "end": 5 })).unwrap();
        assert_eq!(r["text"], "4| void setup() {\n5|   pinMode(LED, OUTPUT);\n");
        assert_eq!(r["next_start"], 6);
        assert!(err(call(&t, "read_file_lines", json!({ "path": "src/main.ino", "start": 99 }))).contains("11 lines"));
        let s = call(&t, "search_project", json!({ "query": "PINMODE" })).unwrap();
        assert_eq!(s["results"].as_array().unwrap().len(), 2);
        let s = call(&t, "search_project", json!({ "query": "pinMode", "glob": "*.ino" })).unwrap();
        assert_eq!(s["results"][0], json!({ "file": "src/main.ino", "line": 5, "snippet": "pinMode(LED, OUTPUT);" }));
        assert!(call(&t, "search_project", json!({ "query": "secret" })).unwrap()["results"].as_array().unwrap().is_empty(), ".env never searched");
        let o = call(&t, "file_outline", json!({ "path": "src/main.ino" })).unwrap();
        let names: Vec<&str> = o["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["LED", "setup", "loop"]);
        let o = call(&t, "file_outline", json!({ "path": "notes/a.md" })).unwrap();
        assert_eq!(o["items"][1], json!({ "line": 5, "kind": "heading", "level": 2, "name": "Wiring" }));
        let (_, py) = outline("x.py", "class A:\n    def m(self):\n        pass\nasync def f():\n");
        assert_eq!(py.len(), 3);
        let (_, rs) = outline("x.rs", "pub struct S;\nimpl S {\n    pub fn new() -> Self { S }\n}\nmod t {}\n");
        assert_eq!(rs.iter().map(|i| i["kind"].as_str().unwrap()).collect::<Vec<_>>(), vec!["type", "impl", "function", "module"]);
        let n = call(&t, "list_notes", json!({ "tag": "idea" })).unwrap();
        assert_eq!((n["total"].as_u64(), n["notes"][0]["title"].as_str()), (Some(1), Some("Alpha")));
        let b = call(&t, "note_backlinks", json!({ "path": "notes/b.md" })).unwrap();
        assert_eq!(b["backlinks"][0]["file"], "notes/a.md");
        let ov = call(&t, "project_overview", json!({})).unwrap();
        assert!(ov["toolchains_found"].as_array().unwrap().contains(&json!("arduino")));
        assert_eq!(ov["vcs"], Value::Null);
        // The index hint narrows the files read, and a stale hint falls back to a scan.
        let mut t = t;
        t.ctx.search_hint = Some(Arc::new(|_| Some(vec!["notes/b.md".into()])));
        let s = call(&t, "search_project", json!({ "query": "pinMode" })).unwrap();
        assert_eq!((s["source"].as_str(), s["results"].as_array().unwrap().len()), (Some("scan"), 2));
        let s = call(&t, "search_project", json!({ "query": "Beta" })).unwrap();
        assert_eq!(s["source"], "index");
    }

    #[test]
    fn move_delete_and_note_creation() {
        let t = setup(&[("a.md", "hello\n"), ("b.md", "taken\n")]);
        assert!(err(call(&t, "move_file", json!({ "from": "a.md", "to": "b.md" }))).contains("never overwrites"));
        call(&t, "move_file", json!({ "from": "a.md", "to": "docs/a.md" })).unwrap();
        assert_eq!(read(&t, "docs/a.md"), "hello\n");
        let r = call(&t, "delete_file", json!({ "path": "docs/a.md" })).unwrap();
        assert!(!t.dir.path().join("docs/a.md").exists());
        let trash = t.dir.path().join(".maker/trash").join(r["trash"].as_str().unwrap());
        assert_eq!(std::fs::read_to_string(trash).unwrap(), "hello\n");
        assert!(matches!(call(&t, "move_file", json!({ "from": "b.md", "to": ".maker/trash/x.md" })), Err(ToolError::Refused(_))));
        let n = call(&t, "create_note", json!({ "title": "Motor driver", "template": "part" })).unwrap();
        assert_eq!(n["path"], "notes/parts/Motor driver.md");
        assert!(read(&t, "notes/parts/Motor driver.md").contains("Motor driver"));
        assert!(matches!(call(&t, "create_note", json!({ "title": "x", "template": "nope" })), Err(ToolError::InvalidArgs(_))));
        assert!(matches!(call(&t, "create_note", json!({ "title": "x", "folder": ".git" })), Err(ToolError::Refused(_))));
    }

    #[test]
    fn calculator() {
        let c = |a: Value| calc(&setup(&[]).ctx, &a);
        assert_eq!(eval_expr("(5-2.1)/0.02").unwrap(), 145.0);
        assert!((eval_expr("4.7k*100n").unwrap() - 4.7e-4).abs() < 1e-12);
        assert_eq!(eval_expr("2^3^2").unwrap(), 512.0);
        assert_eq!(eval_expr("-2^2").unwrap(), -4.0);
        assert!((eval_expr("sin(30)").unwrap() - 0.5).abs() < 1e-12);
        assert_eq!(eval_expr("max(1, 7, 3) + 1e3").unwrap(), 1007.0);
        for bad in ["1/0", "2+", "foo(1)", "(1", "1 2", "", "x"] {
            assert!(eval_expr(bad).is_err(), "{bad}");
        }
        assert!(eval_expr(&"(".repeat(300)).is_err());
        let r = c(json!({ "op": "ohms_law", "v": 5, "i": "20mA" })).unwrap();
        assert_eq!(r["ohms"], 250.0);
        let r = c(json!({ "op": "divider", "vin": 12, "r1": "10k", "r2": "4k7" })).unwrap();
        assert!((r["vout"].as_f64().unwrap() - 3.83673).abs() < 1e-4);
        let r = c(json!({ "op": "led_resistor", "vs": 5, "vf": 2, "i": 0.02 })).unwrap();
        assert_eq!((r["ohms"].as_f64(), r["next_e24_up"].as_f64()), (Some(150.0), Some(150.0)));
        assert_eq!(c(json!({ "op": "parallel", "values": ["10k", 10000] })).unwrap()["result"], 5000.0);
        assert_eq!(c(json!({ "op": "radix", "value": "0xFF" })).unwrap()["binary"], "0b11111111");
        assert_eq!(c(json!({ "op": "convert", "value": 1, "from": "in", "to": "mm" })).unwrap()["result"], 25.4);
        assert!(c(json!({ "op": "ohms_law", "v": 5 })).is_err());
        assert!(err(c(json!({ "op": "magic" }))).contains("ohms_law"));
    }

    #[test]
    fn vcs_tools_on_a_temp_repo() {
        let t = setup(&[("a.txt", "one\n")]);
        let ok = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(t.dir.path()).output().is_ok_and(|o| o.status.success()), "git {args:?}");
        ok(&["init", "-q", "-b", "main"]);
        ok(&["-c", "user.name=T", "-c", "user.email=t@e", "add", "a.txt"]);
        ok(&["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "first"]);
        std::fs::write(t.dir.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(t.dir.path().join("b.txt"), "new\n").unwrap();
        let st = call(&t, "vcs_status", json!({})).unwrap();
        assert_eq!(st["changed_files"], 2);
        assert_eq!(st["repositories"][0]["branch"], "main");
        call(&t, "vcs_stage", json!({ "paths": ["a.txt"] })).unwrap();
        assert!(matches!(call(&t, "vcs_stage", json!({ "paths": [".git/config"] })), Err(ToolError::Refused(_))));
        let r = call(&t, "vcs_commit", json!({ "message": "second" })).unwrap();
        assert_eq!(r["scope"], "staged changes");
        let log = call(&t, "vcs_log", json!({ "limit": 5 })).unwrap();
        assert_eq!(log["commits"][0]["summary"], "second");
        assert_eq!(call(&t, "vcs_log", json!({ "path": "a.txt" })).unwrap()["commits"].as_array().unwrap().len(), 2);
        assert_eq!(call(&t, "vcs_status", json!({})).unwrap()["changed_files"], 1, "b.txt left uncommitted");
        assert!(t.ctx.take_changes().iter().any(|c| matches!(c, Change::Committed { .. })));
    }

    type Edits = Arc<std::sync::Mutex<Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)>>>;

    fn record_edits(t: &mut T) -> Edits {
        let seen: Edits = Arc::default();
        let s2 = seen.clone();
        t.ctx.on_edit = Some(Arc::new(move |rel: &str, b: Option<&[u8]>, a: Option<&[u8]>| s2.lock().unwrap().push((rel.to_string(), b.map(<[u8]>::to_vec), a.map(<[u8]>::to_vec)))));
        seen
    }

    #[test]
    fn every_write_reports_its_before_and_after_bytes_for_provenance() {
        let mut t = setup(&[("a.txt", "one\r\n"), ("m.md", "# M\n")]);
        let seen = record_edits(&mut t);
        call(&t, "write_file", json!({ "path": "new.txt", "content": "fresh\n" })).unwrap();
        call(&t, "edit_file", json!({ "path": "a.txt", "old_text": "one", "new_text": "two" })).unwrap();
        call(&t, "append_to_file", json!({ "path": "m.md", "text": "more" })).unwrap();
        call(&t, "move_file", json!({ "from": "new.txt", "to": "docs/new.txt" })).unwrap();
        call(&t, "delete_file", json!({ "path": "m.md" })).unwrap();
        // An unchanged write reports nothing.
        call(&t, "write_file", json!({ "path": "a.txt", "content": "two\n", "overwrite": true })).unwrap();
        let got = seen.lock().unwrap().clone();
        let b = |s: &str| Some(s.as_bytes().to_vec());
        assert_eq!(got[0], ("new.txt".into(), None, b("fresh\n")));
        // The bytes on disk (CRLF kept), not the LF text the tools work in.
        assert_eq!(got[1], ("a.txt".into(), b("one\r\n"), b("two\r\n")));
        assert_eq!(got[2].0, "m.md");
        assert_eq!(got[2].1, b("# M\n"));
        // A move is a delete plus a create.
        assert_eq!(got[3], ("new.txt".into(), b("fresh\n"), None));
        assert_eq!(got[4], ("docs/new.txt".into(), None, b("fresh\n")));
        assert_eq!(got[5].0, "m.md");
        assert_eq!(got[5].2, None);
        // The last write had the same text (line ends aside): nothing written, nothing reported.
        assert_eq!(got.len(), 6, "{got:?}");
    }

    #[test]
    fn writes_into_the_engine_or_a_model_library_are_refused() {
        let mut t = setup(&[("models/x.gguf", "w"), ("src/a.c", "x")]);
        // An engine whose library lives inside the project.
        let engine = tempfile::tempdir().unwrap();
        let lib = t.dir.path().join("models");
        std::fs::write(engine.path().join("libraries.json"), serde_json::to_vec(&json!({"version": 1, "libraries": [{"id": "proj", "name": "Project models", "path": lib, "kind": "external"}]})).unwrap()).unwrap();
        t.ctx.engine_dir = Some(engine.path().to_path_buf());
        let roots = mn_engine::integrity::protected_roots(&mn_engine::EngineDir::new(engine.path()));
        if roots.iter().any(|r| lib.canonicalize().is_ok_and(|l| l == *r)) {
            let r = call(&t, "write_file", json!({ "path": "models/y.gguf", "content": "x" }));
            assert!(matches!(&r, Err(ToolError::Refused(m)) if m.contains("model")), "{r:?}");
        }
        assert!(call(&t, "write_file", json!({ "path": "src/b.c", "content": "y" })).is_ok());
        // The engine folder itself is never writable, wherever it is.
        let inner = t.dir.path().join("engine-in-project");
        std::fs::create_dir_all(&inner).unwrap();
        t.ctx.engine_dir = Some(inner);
        let r = call(&t, "write_file", json!({ "path": "engine-in-project/settings.json", "content": "{}" }));
        assert!(matches!(&r, Err(ToolError::Refused(_))), "{r:?}");
    }

    #[test]
    fn an_agent_commit_goes_through_the_committer() {
        let mut t = setup(&[("a.txt", "one\n")]);
        let ok = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(t.dir.path()).output().is_ok_and(|o| o.status.success()), "git {args:?}");
        ok(&["init", "-q", "-b", "main"]);
        type Commits = Arc<std::sync::Mutex<Vec<(String, Option<Vec<String>>)>>>;
        let seen: Commits = Arc::default();
        let s2 = seen.clone();
        t.ctx.committer = Some(Arc::new(move |msg: &str, paths: Option<&[String]>| {
            s2.lock().unwrap().push((msg.to_string(), paths.map(<[String]>::to_vec)));
            Ok("0123456789abcdef0123".to_string())
        }));
        let r = call(&t, "vcs_commit", json!({ "message": "agent work", "paths": ["a.txt"] })).unwrap();
        assert_eq!(r["commit"], "0123456789ab");
        assert_eq!(r["signed_by_agent"], true);
        assert_eq!(seen.lock().unwrap()[0], ("agent work".to_string(), Some(vec!["a.txt".to_string()])));
        call(&t, "vcs_commit", json!({ "message": "staged only" })).unwrap();
        assert_eq!(seen.lock().unwrap()[1].1, None);
    }

    #[test]
    fn tool_rows_show_allowed_modes() {
        let gw = Gateway::new(Arc::new(mn_mcp::DenyAll));
        register_defs(&gw, catalog(), Arc::new(|| Err(fail("x"))), Arc::new(|_| {}));
        gw.register(ToolSpec::new("dl", "d", json!({"type":"object"}), Safety::StateChanging, |_| Ok(json!(1))).group("web").confirm_each_call());
        let r = rows(&gw);
        let get = |n: &str| r.iter().find(|x| x.info.name == n).unwrap();
        assert_eq!(get("edit_file").allowed_modes, vec![ToolMode::Off, ToolMode::Ask, ToolMode::AskOnce, ToolMode::Allow]);
        assert_eq!(get("vcs_commit").allowed_modes, vec![ToolMode::Off, ToolMode::Ask, ToolMode::AskOnce]);
        assert_eq!(get("dl").allowed_modes, vec![ToolMode::Off, ToolMode::Ask]);
        assert_eq!(get("calc").allowed_modes.len(), 4);
        let v = serde_json::to_value(get("edit_file")).unwrap();
        assert_eq!((v["name"].as_str(), v["group"].as_str(), v["mode"].as_str(), v["tool_override"].clone()), (Some("edit_file"), Some("project_write"), Some("ask_once"), Value::Null));
    }
}
