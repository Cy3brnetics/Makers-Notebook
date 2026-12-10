//! User controls over the tool surface: a mode per tool or per group, a
//! read-only master switch, a call-rate limit, a result size cap and write
//! deny globs. Stored per project in `.maker/ai/tools.json` and enforced
//! inside [`crate::Gateway::call`], before approval.

use crate::tool::Safety;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_CALLS_PER_MINUTE: u32 = 60;
pub const DEFAULT_MAX_RESULT_BYTES: usize = 60_000;
pub const MIN_RESULT_BYTES: usize = 1_024;
pub const MAX_RESULT_BYTES: usize = 1_000_000;
pub const MAX_DENY_GLOBS: usize = 200;

/// The only group whose state-changing tools may run without a prompt.
pub const PROJECT_WRITE: &str = "project_write";
/// Infrastructure tools (the Claude Code permission prompt). Not subject to
/// modes, the read-only switch or the rate limit.
pub const INTERNAL_GROUP: &str = "internal";

/// How a tool may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    /// Hidden from the model; calls are refused.
    Off,
    /// The user approves every single call.
    Ask,
    /// The user approves once per session (per tool and device).
    AskOnce,
    /// No prompt. Only for read-only tools and for state-changing tools in
    /// the `project_write` group; never for actuating tools.
    Allow,
}

impl ToolMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" => Self::Off,
            "ask" => Self::Ask,
            "ask_once" => Self::AskOnce,
            "allow" => Self::Allow,
            _ => return None,
        })
    }
}

/// Mode of a tool the user has not configured.
pub fn default_mode(safety: Safety) -> ToolMode {
    match safety {
        Safety::ReadOnly => ToolMode::Allow,
        Safety::StateChanging => ToolMode::AskOnce,
        Safety::Actuating => ToolMode::Ask,
    }
}

/// The mode actually applied, and why it differs from `want` when it does.
/// Tightening (`Off`, `Ask`) is always accepted; relaxing has a floor.
pub fn clamp(safety: Safety, group: &str, want: ToolMode) -> (ToolMode, Option<String>) {
    match (safety, want) {
        (Safety::Actuating, ToolMode::Allow | ToolMode::AskOnce) => {
            (ToolMode::Ask, Some("tools that drive a physical output or start something that cannot be undone always ask before every call".into()))
        }
        (Safety::StateChanging, ToolMode::Allow) if group != PROJECT_WRITE => (
            ToolMode::AskOnce,
            Some(format!("only read-only tools and project file edits (group \"{PROJECT_WRITE}\") can run without asking; this tool asks once per session")),
        ),
        _ => (want, None),
    }
}

/// What a mode applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeTarget {
    Tool,
    Group,
}

/// Result of [`crate::Gateway::set_mode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModeChange {
    /// What was stored (`None`: the override was removed, defaults apply).
    pub mode: Option<ToolMode>,
    /// Set when the requested mode was tightened, or cannot fully apply.
    pub reason: Option<String>,
}

/// Partial update of the scalar controls (`None`: leave unchanged).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ControlsPatch {
    #[serde(default)]
    pub read_only_session: Option<bool>,
    #[serde(default)]
    pub max_calls_per_minute: Option<u32>,
    #[serde(default)]
    pub max_result_bytes: Option<usize>,
    #[serde(default)]
    pub write_globs_deny: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolControls {
    pub schema_version: u32,
    /// Tool name -> mode. Wins over the group.
    pub modes: BTreeMap<String, ToolMode>,
    /// Group -> mode.
    pub groups: BTreeMap<String, ToolMode>,
    /// Master switch: refuse (and hide) every tool that is not read-only.
    pub read_only_session: bool,
    /// Sliding one-minute window over all calls; 0 = no limit.
    pub max_calls_per_minute: u32,
    /// Larger tool results are cut (head and tail kept).
    pub max_result_bytes: usize,
    /// Project-relative globs the write tools must refuse.
    pub write_globs_deny: Vec<String>,
}

impl Default for ToolControls {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            modes: BTreeMap::new(),
            groups: BTreeMap::new(),
            read_only_session: false,
            max_calls_per_minute: DEFAULT_CALLS_PER_MINUTE,
            max_result_bytes: DEFAULT_MAX_RESULT_BYTES,
            write_globs_deny: Vec::new(),
        }
    }
}

pub fn path(root: &Path) -> PathBuf {
    root.join(".maker").join("ai").join("tools.json")
}

fn glob(pattern: &str) -> Result<globset::GlobMatcher, String> {
    globset::GlobBuilder::new(pattern).case_insensitive(true).build().map(|g| g.compile_matcher()).map_err(|e| format!("bad glob \"{pattern}\": {e}"))
}

fn clean_globs(globs: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for g in globs {
        let g = g.trim().replace('\\', "/");
        if g.is_empty() || out.contains(&g) {
            continue;
        }
        if g.len() > 256 {
            return Err("a glob is longer than 256 characters".into());
        }
        glob(&g)?;
        out.push(g);
    }
    if out.len() > MAX_DENY_GLOBS {
        return Err(format!("at most {MAX_DENY_GLOBS} globs"));
    }
    Ok(out)
}

fn mode_map(v: Option<&Value>) -> BTreeMap<String, ToolMode> {
    v.and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), ToolMode::parse(v.as_str()?)?))).collect())
        .unwrap_or_default()
}

impl ToolControls {
    /// Tolerant parse: unknown keys, wrong types and bad values fall back to
    /// the default for that one field, never to a more permissive setting.
    pub fn from_value(v: &Value) -> Self {
        let d = Self::default();
        let globs: Vec<String> = v
            .get("write_globs_deny")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|g| g.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        // Keep every glob that compiles; one bad entry must not drop the rest.
        let globs: Vec<String> = globs.into_iter().filter(|g| clean_globs(std::slice::from_ref(g)).is_ok_and(|c| !c.is_empty())).take(MAX_DENY_GLOBS).collect();
        Self {
            schema_version: SCHEMA_VERSION,
            modes: mode_map(v.get("modes")),
            groups: mode_map(v.get("groups")),
            read_only_session: v.get("read_only_session").and_then(Value::as_bool).unwrap_or(d.read_only_session),
            max_calls_per_minute: v.get("max_calls_per_minute").and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32).unwrap_or(d.max_calls_per_minute),
            max_result_bytes: v
                .get("max_result_bytes")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).clamp(MIN_RESULT_BYTES, MAX_RESULT_BYTES))
                .unwrap_or(d.max_result_bytes),
            write_globs_deny: globs,
        }
    }

    /// Controls of the project at `root`; defaults when the file is missing
    /// or unreadable.
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(path(root)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| Self::from_value(&v)).unwrap_or_default()
    }

    /// Atomic save (temp file, then rename).
    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let p = path(root);
        let dir = p.parent().expect("has a parent");
        std::fs::create_dir_all(dir)?;
        let mut text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        text.push('\n');
        let tmp = dir.join(format!("tools.json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &p).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// Apply `patch`, validating it. Nothing changes when it is invalid.
    pub fn apply(&mut self, patch: &ControlsPatch) -> Result<(), String> {
        let globs = patch.write_globs_deny.as_deref().map(clean_globs).transpose()?;
        if let Some(n) = patch.max_result_bytes {
            if !(MIN_RESULT_BYTES..=MAX_RESULT_BYTES).contains(&n) {
                return Err(format!("max_result_bytes must be between {MIN_RESULT_BYTES} and {MAX_RESULT_BYTES}"));
            }
            self.max_result_bytes = n;
        }
        if let Some(b) = patch.read_only_session {
            self.read_only_session = b;
        }
        if let Some(n) = patch.max_calls_per_minute {
            self.max_calls_per_minute = n;
        }
        if let Some(g) = globs {
            self.write_globs_deny = g;
        }
        Ok(())
    }

    /// Mode the user asked for (tool override, then group), before clamping.
    pub fn requested(&self, tool: &str, group: &str) -> Option<ToolMode> {
        self.modes.get(tool).or_else(|| self.groups.get(group)).copied()
    }

    /// Effective mode of a tool.
    pub fn mode_for(&self, tool: &str, group: &str, safety: Safety) -> ToolMode {
        if group == INTERNAL_GROUP {
            return ToolMode::Allow;
        }
        clamp(safety, group, self.requested(tool, group).unwrap_or_else(|| default_mode(safety))).0
    }

    /// True when a write tool must refuse `rel` (a normalised project-relative
    /// path). A glob without `/` also matches the file name in any folder.
    pub fn denies_write(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        self.write_globs_deny.iter().any(|g| {
            let Ok(m) = glob(g) else { return true };
            m.is_match(rel) || (!g.contains('/') && m.is_match(name)) || rel.starts_with(&format!("{}/", g.trim_end_matches('/')))
        })
    }
}

/// Cut `s` to about `max` bytes, keeping the head and the tail.
pub fn cap_text(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let marker = format!("\n... [{} bytes cut by the tool result limit] ...\n", s.len().saturating_sub(max));
    let keep = max.saturating_sub(marker.len()).max(64);
    let (mut head, mut tail) = (keep * 2 / 3, s.len() - keep / 3);
    while !s.is_char_boundary(head) {
        head -= 1;
    }
    while !s.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}{marker}{}", &s[..head], &s[tail..])
}

fn longest_string(v: &mut Value) -> Option<&mut String> {
    match v {
        Value::String(s) => Some(s),
        Value::Array(a) => a.iter_mut().filter_map(longest_string).max_by_key(|s| s.len()),
        Value::Object(o) => o.values_mut().filter_map(longest_string).max_by_key(|s| s.len()),
        _ => None,
    }
}

/// Keep a tool result within `max` bytes of JSON so one call cannot flood a
/// small model's context. A long string is cut in place (the result keeps its
/// shape); when that is not enough the whole result becomes cut JSON text.
pub fn cap_result(mut v: Value, max: usize) -> Value {
    let size = v.to_string().len();
    if size <= max {
        return v;
    }
    if let Value::String(s) = &v {
        let mut budget = max;
        loop {
            let out = Value::String(cap_text(s, budget));
            if out.to_string().len() <= max || budget <= 64 {
                return out;
            }
            budget = budget * 3 / 4;
        }
    }
    let excess = size - max;
    if let Some(s) = longest_string(&mut v) {
        // JSON escaping can make the string longer on the wire than in memory.
        if s.len() > excess + 512 {
            *s = cap_text(s, s.len() - excess - 256);
            if v.to_string().len() <= max {
                if let Value::Object(o) = &mut v {
                    o.insert("result_truncated".into(), Value::Bool(true));
                }
                return v;
            }
        }
    }
    // Escaping the JSON text again makes it longer; shrink until it fits.
    let text = v.to_string();
    let mut budget = max.saturating_sub(256);
    loop {
        let out = json!({ "result_truncated": true, "note": "the result was too large and was cut; ask for less (a narrower path, range or max_results)", "json": cap_text(&text, budget) });
        if out.to_string().len() <= max || budget <= 64 {
            return out;
        }
        budget = budget * 3 / 4;
    }
}
