//! Pin base images to digests (`image:tag` → `image:tag@sha256:…`), only
//! when the user asks. Nothing in this crate calls these functions on its
//! own, and an already pinned reference is only re-resolved with
//! [`PinMode::Refresh`]: updating is always a deliberate step.
//!
//! [`image_refs`] and [`apply_pins`] are pure; [`pin_text`] resolves digests
//! with `docker buildx imagetools inspect` (falling back to the digest of a
//! locally pulled image) and then applies them.

use crate::dockerfile::{image_name, parse};
use crate::runtime::Runtime;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

static DIGEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^sha256:[0-9a-f]{64}$").expect("regex"));

pub fn is_digest(s: &str) -> bool {
    DIGEST.is_match(s)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    From,
    /// `COPY --from=<image>` (or ADD).
    CopyFrom,
    /// `RUN --mount=…,from=<image>`.
    MountFrom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageRef {
    pub line: usize,
    pub kind: RefKind,
    /// As written in the file.
    pub reference: String,
    /// Without the digest.
    pub name: String,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinMode {
    /// Pin references that have no digest yet.
    #[default]
    MissingOnly,
    /// Re-resolve every reference, replacing existing digests (an update).
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinChange {
    pub line: usize,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinApplied {
    pub text: String,
    pub changes: Vec<PinChange>,
    /// References that needed a pin but had no valid digest in the map.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinOutcome {
    pub text: String,
    pub changes: Vec<PinChange>,
    /// (reference, why it could not be resolved)
    pub failures: Vec<(String, String)>,
}

fn split_digest(r: &str) -> (String, Option<String>) {
    match r.split_once('@') {
        Some((n, d)) => (n.to_string(), Some(d.to_string())),
        None => (r.to_string(), None),
    }
}

/// External image references: `FROM`, `COPY --from=` and `RUN --mount from=`,
/// skipping stage names, `scratch` and references built from variables.
pub fn image_refs(text: &str) -> Vec<ImageRef> {
    let df = parse(text);
    let mut out = Vec::new();
    let is_stage = |upto: usize, r: &str| df.stages.iter().take(upto).any(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(r)));
    let usable = |r: &str| !r.is_empty() && !r.contains('$') && !r.eq_ignore_ascii_case("scratch") && !r.chars().all(|c| c.is_ascii_digit());
    for i in &df.instructions {
        let stage = i.stage.unwrap_or(0);
        let mut push = |kind: RefKind, r: &str| {
            if usable(r) && !is_stage(if kind == RefKind::From { stage } else { stage + 1 }, r) {
                let (name, digest) = split_digest(r);
                out.push(ImageRef { line: i.line, kind, reference: r.to_string(), name, digest });
            }
        };
        match i.keyword.as_str() {
            "FROM" => {
                let base = df.stages[stage].base.clone();
                push(RefKind::From, &base);
            }
            "COPY" | "ADD" => {
                if let Some(f) = i.flag("from") {
                    push(RefKind::CopyFrom, f);
                }
            }
            "RUN" => {
                for m in i.flag_values("mount") {
                    for kv in m.split(',') {
                        if let Some(f) = kv.strip_prefix("from=") {
                            push(RefKind::MountFrom, f);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Replace `reference` as a whole token on `line` (after whitespace or `=`).
fn replace_token(line: &str, reference: &str, with: &str) -> Option<String> {
    let mut start = 0;
    while let Some(off) = line[start..].find(reference) {
        let at = start + off;
        let end = at + reference.len();
        let before_ok = at == 0 || line[..at].ends_with(|c: char| c.is_whitespace() || c == '=');
        let after_ok = end == line.len() || line[end..].starts_with(|c: char| c.is_whitespace() || c == ',' || c == '\r');
        if before_ok && after_ok {
            return Some(format!("{}{}{}", &line[..at], with, &line[end..]));
        }
        start = at + 1;
    }
    None
}

/// Apply digests (`name` without digest → `sha256:…`) to a Dockerfile.
/// Only the references are rewritten; every other byte is kept.
pub fn apply_pins(text: &str, pins: &BTreeMap<String, String>, mode: PinMode) -> PinApplied {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let mut changes = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for r in image_refs(text) {
        if mode == PinMode::MissingOnly && r.digest.is_some() {
            continue;
        }
        let Some(d) = pins.get(&r.name).filter(|d| is_digest(d)) else {
            if !missing.contains(&r.name) {
                missing.push(r.name.clone());
            }
            continue;
        };
        if r.digest.as_deref() == Some(d.as_str()) {
            continue;
        }
        let to = format!("{}@{d}", r.name);
        if let Some(l) = lines.get_mut(r.line - 1) {
            if let Some(new) = replace_token(l, &r.reference, &to) {
                *l = new;
                changes.push(PinChange { line: r.line, from: r.reference.clone(), to });
            }
        }
    }
    PinApplied { text: lines.join("\n"), changes, missing }
}

/// The manifest (index) digest of an image reference.
pub fn resolve_digest(rt: &Runtime, reference: &str) -> Result<String, String> {
    let mut why = String::new();
    if let Ok(out) = rt.cmd(&["buildx", "imagetools", "inspect", reference, "--format", "{{.Manifest.Digest}}"], Duration::from_secs(90)) {
        let d = out.stdout.trim();
        if out.ok() && is_digest(d) {
            return Ok(d.to_string());
        }
        why = out.first_error();
    }
    // Offline fallback: the digest the registry gave when the image was pulled.
    if let Ok(out) = rt.cmd(&["image", "inspect", "--format", "{{json .RepoDigests}}", reference], Duration::from_secs(30)) {
        if out.ok() {
            let repo = image_name(reference).repository.to_string();
            let short = repo.rsplit('/').next().unwrap_or(&repo).to_string();
            if let Ok(list) = serde_json::from_str::<Vec<String>>(out.stdout.trim()) {
                if let Some(d) = list.iter().find_map(|e| e.split_once('@').filter(|(r, _)| *r == repo || r.ends_with(&format!("/{short}"))).map(|(_, d)| d.to_string())).filter(|d| is_digest(d)) {
                    return Ok(d);
                }
            }
        }
    }
    Err(if why.is_empty() { format!("could not resolve {reference}") } else { format!("could not resolve {reference}: {why}") })
}

/// Resolve and apply digests for a Dockerfile's image references. Returns
/// the new text for the app's normal review-and-write flow; never writes.
pub fn pin_text(rt: &Runtime, text: &str, mode: PinMode) -> PinOutcome {
    let mut names: Vec<String> = image_refs(text).into_iter().filter(|r| mode == PinMode::Refresh || r.digest.is_none()).map(|r| r.name).collect();
    names.sort();
    names.dedup();
    let mut pins = BTreeMap::new();
    let mut failures = Vec::new();
    for n in names {
        match resolve_digest(rt, &n) {
            Ok(d) => {
                pins.insert(n, d);
            }
            Err(e) => failures.push((n, e)),
        }
    }
    let applied = apply_pins(text, &pins, mode);
    PinOutcome { text: applied.text, changes: applied.changes, failures }
}
