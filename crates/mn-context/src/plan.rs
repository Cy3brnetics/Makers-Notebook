//! Building a [`Pack`]: candidates with scores, then a greedy fill by
//! score per token, strictly within the budget.

use crate::budget::{Budget, SizeClass};
use crate::intent::{self, Intent};
use crate::outline::{self, Lang, Sym};
use crate::scan::{self, Analysis, FileClass, Project};
use crate::squeeze::{self, ContentKind, Level, Opts};
use crate::text::{self, QTerm};
use crate::{Dropped, Inputs, Item, Kind, Pack, RankedFile};
use mn_privacy::estimate_tokens;
use mn_privacy::policy::{Policy, Refusal};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const PREAMBLE: &str = "Project context, picked for this question. `N|text` is line N of the file; ⟦…⟧ marks lines left out (read_file_lines fetches them).\n";

/// The text block of one item, as rendered.
pub(crate) fn block(it: &Item) -> String {
    format!("<<< {} >>>\n{}\n<<< end >>>\n", it.title, it.text)
}

pub(crate) fn render(items: &[Item]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = String::from(PREAMBLE);
    for it in items {
        out.push_str(&block(it));
    }
    out
}

fn finish(mut it: Item) -> Item {
    it.tokens = estimate_tokens(&block(&it));
    it
}

fn item(kind: Kind, source: &str, title: String, text: String, raw_tokens: u32, score: f32, why: String) -> Item {
    finish(Item { kind, source: source.to_string(), title, text, tokens: 0, raw_tokens, score, why })
}

/// Normalise a project-relative path the way the scan writes it.
fn norm(rel: &str) -> String {
    let r = rel.replace('\\', "/");
    r.trim_start_matches("./").trim_start_matches('/').to_string()
}

fn dir_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(d, _)| d)
}

fn refusal_reason(r: &Refusal) -> &'static str {
    match r {
        Refusal::Binary(_) => "binary",
        Refusal::TooLarge(_) => "too large",
        Refusal::Io(_) => "unreadable",
        Refusal::Escape(_) => "outside the project",
        _ => "privacy policy",
    }
}

struct Ctx<'a> {
    inputs: &'a Inputs<'a>,
    policy: &'a Policy,
    class: SizeClass,
    level: Level,
    avail: u32,
    intent: Intent,
    qterms: Vec<QTerm>,
    qmap: HashMap<String, f32>,
    sent: HashSet<String>,
    now_ns: u128,
}

impl Ctx<'_> {
    fn max_window_lines(&self) -> usize {
        match self.class {
            SizeClass::Tiny => 30,
            SizeClass::Small => 50,
            SizeClass::Medium => 80,
            SizeClass::Large => 120,
        }
    }

    /// Words shown in a `why` and kept by elision: the query's own terms.
    fn keep_terms(&self) -> Vec<String> {
        self.qterms.iter().filter(|q| q.weight >= 0.9).map(|q| q.shown.clone()).collect()
    }

    /// May content of `rel` go out? `Err(reason)` when not.
    fn allowed(&self, rel: &str) -> Result<(), &'static str> {
        if !self.policy.permits(rel) {
            return Err("privacy policy");
        }
        if self.policy.is_local_only(rel) && !self.inputs.local_destination {
            return Err("local-only");
        }
        Ok(())
    }

    fn line_weights(&self, lines: &[&str]) -> Vec<(usize, f32)> {
        let mut out = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let mut w = 0.0;
            seen.clear();
            text::for_terms(l, |_, st| {
                if let Some((k, v)) = self.qmap.get_key_value(st) {
                    if !seen.contains(&k.as_str()) {
                        seen.push(k.as_str());
                        w += v;
                    }
                }
            });
            if w > 0.0 {
                out.push((i, w));
            }
        }
        out
    }
}

// ---------------------------------------------------------------- line helpers

fn split_lines(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text.split('\n').collect();
    if v.len() > 1 && v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// `N|text` for lines `a..=b` (0-based). Blank lines are skipped: the
/// numbers show where they were.
fn numbered(lines: &[&str], a: usize, b: usize, out: &mut String) {
    for (i, l) in lines.iter().enumerate().take(b + 1).skip(a) {
        let t = l.trim_end();
        if t.is_empty() {
            continue;
        }
        out.push_str(&(i + 1).to_string());
        out.push('|');
        out.push_str(t);
        out.push('\n');
    }
}

fn numbered_chars(lines: &[&str], a: usize, b: usize) -> usize {
    lines[a..=b].iter().map(|l| l.trim_end()).filter(|l| !l.is_empty()).map(|l| l.chars().count() + 6).sum()
}

fn raw_tokens(lines: &[&str], ranges: &[(usize, usize)]) -> u32 {
    ranges.iter().map(|&(a, b)| estimate_tokens(&lines[a..=b].join("\n"))).sum()
}

/// Text for the given ranges, with a placeholder for each gap between them.
fn ranges_text(lines: &[&str], ranges: &[(usize, usize)]) -> String {
    let mut out = String::new();
    let mut prev: Option<usize> = None;
    for &(a, b) in ranges {
        if let Some(p) = prev {
            if a > p + 1 && lines[p + 1..a].iter().any(|l| !l.trim().is_empty()) {
                out.push_str(&format!("⟦lines {}–{} elided⟧\n", p + 2, a));
            }
        }
        numbered(lines, a, b, &mut out);
        prev = Some(b);
    }
    out.trim_end().to_string()
}

fn ranges_label(ranges: &[(usize, usize)]) -> String {
    ranges.iter().map(|(a, b)| if a == b { format!("{}", a + 1) } else { format!("{}-{}", a + 1, b + 1) }).collect::<Vec<_>>().join(", ")
}

/// Innermost block symbol containing 0-based line `l` with at most `max` lines.
fn block_at(syms: &[Sym], l: usize, max: usize) -> Option<(usize, usize)> {
    let ln = l as u32 + 1;
    syms.iter()
        .filter(|s| s.block && s.line <= ln && ln <= s.end && (s.end - s.line + 1) as usize <= max)
        .min_by_key(|s| (s.end - s.line, s.line))
        .map(|s| (s.line as usize - 1, s.end as usize - 1))
}

fn merge(mut r: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    r.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in r {
        match out.last_mut() {
            Some(last) if a <= last.1 + 2 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn total_chars(lines: &[&str], r: &[(usize, usize)]) -> usize {
    r.iter().map(|&(a, b)| numbered_chars(lines, a, b)).sum()
}

/// Windows around the best hit lines, snapped to the enclosing function,
/// module or section when it is small enough, within `cap_chars`.
fn hit_windows(lines: &[&str], syms: &[Sym], hits: &[(usize, f32)], cap_chars: usize, max_lines: usize) -> Vec<(usize, usize)> {
    let n = lines.len();
    let mut order: Vec<(usize, f32)> = hits.to_vec();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut chosen: Vec<(usize, usize)> = Vec::new();
    for &(h, _) in order.iter().take(48) {
        if chosen.iter().any(|&(a, b)| a <= h && h <= b) {
            continue;
        }
        let near = (h.saturating_sub(3), (h + 3).min(n - 1));
        for r in [block_at(syms, h, max_lines), Some(near), Some((h, h))].into_iter().flatten() {
            let mut next = chosen.clone();
            next.push(r);
            let next = merge(next);
            if total_chars(lines, &next) <= cap_chars {
                chosen = next;
                break;
            }
        }
    }
    chosen
}

// ---------------------------------------------------------------- items

fn content_kind(rel: &str) -> ContentKind {
    let lower = rel.to_ascii_lowercase();
    match intent::ext_of(&lower) {
        "json" | "geojson" | "ipynb" => ContentKind::Json,
        "log" | "out" => ContentKind::Log,
        "html" | "htm" => ContentKind::Html,
        "txt" | "rst" => ContentKind::Prose,
        _ => match outline::lang_name(rel) {
            "" => ContentKind::Auto,
            l => ContentKind::Code { lang: l.to_string() },
        },
    }
}

/// Files we show with line numbers (code, Markdown, config). Others go through `squeeze`.
fn line_numbered(rel: &str) -> bool {
    outline::lang_of(rel) != Lang::Other || !outline::lang_name(rel).is_empty() || intent::ext_of(&rel.to_ascii_lowercase()) == "csv"
}

fn header_tokens(title: &str) -> u32 {
    estimate_tokens(title) + 8
}

/// A relevant file at most `cap` tokens: whole when it fits, else the
/// best-matching snippets, else its outline.
#[allow(clippy::too_many_arguments)]
fn file_item(ctx: &Ctx, rel: &str, text: &str, an: &Analysis, cap: u32, score: f32, why: &str, whole_ok: bool) -> Option<Item> {
    let lines = split_lines(text);
    if lines.is_empty() || text.trim().is_empty() {
        return None;
    }
    if !line_numbered(rel) {
        let title = format!("file {rel}");
        let keep = ctx.keep_terms();
        let room = cap.checked_sub(header_tokens(&title))?;
        let s = squeeze::squeeze_opts(text, &Opts { kind: content_kind(rel), level: ctx.level, max_tokens: Some(room), keep_terms: &keep, source: Some(rel), ..Default::default() });
        if s.text.trim().is_empty() || s.after_tokens > room {
            return None;
        }
        let kind = if s.lossless { Kind::File } else { Kind::Snippet };
        return Some(item(kind, rel, title, s.text, s.before_tokens, score, why.to_string()));
    }
    let last = lines.len() - 1;
    let whole_title = format!("file {rel} (whole, {} lines)", lines.len());
    if whole_ok && numbered_chars(&lines, 0, last) as u32 / 4 + header_tokens(&whole_title) <= cap {
        let mut t = String::new();
        numbered(&lines, 0, last, &mut t);
        return Some(item(Kind::File, rel, whole_title, t.trim_end().to_string(), estimate_tokens(text), score, why.to_string()));
    }
    let hits = ctx.line_weights(&lines);
    if !hits.is_empty() {
        let room = cap.saturating_sub(header_tokens(rel) + 12) as usize * 4;
        let ranges = hit_windows(&lines, &an.syms, &hits, room.saturating_sub(room / 8), ctx.max_window_lines());
        if !ranges.is_empty() {
            let title = format!("snippet {rel} lines {}", ranges_label(&ranges));
            let it = item(Kind::Snippet, rel, title, ranges_text(&lines, &ranges), raw_tokens(&lines, &ranges), score, why.to_string());
            if it.tokens <= cap {
                return Some(it);
            }
        }
    }
    outline_item(rel, &an.syms, lines.len(), cap, score * 0.6, why)
}

fn outline_item(rel: &str, syms: &[Sym], n_lines: usize, cap: u32, score: f32, why: &str) -> Option<Item> {
    let syms: Vec<Sym> = syms.iter().filter(|s| s.depth <= 2).cloned().collect();
    if syms.is_empty() {
        return None;
    }
    let title = format!("outline {rel} ({n_lines} lines)");
    let room = cap.checked_sub(header_tokens(&title))? as usize * 4;
    let (t, n) = outline::outline_text(&syms, room.saturating_sub(16));
    if n == 0 {
        return None;
    }
    let it = item(Kind::Outline, rel, title, t, 0, score, why.to_string());
    (it.tokens <= cap).then_some(it)
}

/// The focused file: whole when it fits `cap`, else a window around the
/// cursor snapped to symbol boundaries (or the best hits), plus an outline
/// of the rest as a second item.
fn focus_items(ctx: &Ctx, rel: &str, text: &str, an: &Analysis, cap: u32, why: &str) -> (Option<Item>, Option<Item>) {
    let lines = split_lines(text);
    if text.trim().is_empty() {
        return (None, None);
    }
    let last = lines.len() - 1;
    let whole_title = format!("focus {rel} (whole, {} lines)", lines.len());
    if numbered_chars(&lines, 0, last) as u32 / 4 + header_tokens(&whole_title) <= cap {
        let mut t = String::new();
        numbered(&lines, 0, last, &mut t);
        return (Some(item(Kind::Focus, rel, whole_title, t.trim_end().to_string(), estimate_tokens(text), 100.0, why.to_string())), None);
    }
    if !line_numbered(rel) {
        let title = format!("focus {rel}");
        let keep = ctx.keep_terms();
        let s = squeeze::squeeze_opts(text, &Opts { kind: content_kind(rel), level: ctx.level, max_tokens: Some(cap.saturating_sub(header_tokens(&title))), keep_terms: &keep, source: Some(rel), ..Default::default() });
        return (Some(item(Kind::Focus, rel, title, s.text, s.before_tokens, 100.0, why.to_string())), None);
    }
    let win_cap = (cap * 3 / 4).saturating_sub(header_tokens(rel) + 8) as usize * 4;
    let cursor = ctx.inputs.focused.as_ref().and_then(|f| f.cursor_line).map(|c| c.clamp(1, lines.len()) - 1);
    let ranges: Vec<(usize, usize)> = match cursor {
        Some(c) => vec![cursor_window(&lines, &an.syms, c, win_cap)],
        None => {
            let hits = ctx.line_weights(&lines);
            let r = hit_windows(&lines, &an.syms, &hits, win_cap, ctx.max_window_lines() * 2);
            if r.is_empty() {
                vec![cursor_window(&lines, &an.syms, 0, win_cap)]
            } else {
                r
            }
        }
    };
    let title = format!("focus {rel} lines {} of {}", ranges_label(&ranges), lines.len());
    let near = cursor.map_or(String::new(), |c| format!(", cursor at line {}", c + 1));
    let f = item(Kind::Focus, rel, title, ranges_text(&lines, &ranges), raw_tokens(&lines, &ranges), 100.0, format!("{why}{near}"));
    let rest: Vec<Sym> = an.syms.iter().filter(|s| !ranges.iter().any(|&(a, b)| s.line as usize > a && s.end as usize <= b + 1)).cloned().collect();
    let o = outline_item(rel, &rest, lines.len(), cap.saturating_sub(f.tokens).max(40), 6.0, "outline of the rest of the focused file");
    (Some(f), o)
}

/// The largest symbol around line `c` that fits; else lines around it with
/// both ends snapped to symbol boundaries.
fn cursor_window(lines: &[&str], syms: &[Sym], c: usize, cap_chars: usize) -> (usize, usize) {
    let n = lines.len();
    let ln = c as u32 + 1;
    let mut around: Vec<&Sym> = syms.iter().filter(|s| s.block && s.line <= ln && ln <= s.end).collect();
    around.sort_by_key(|s| (s.end - s.line, s.line));
    let mut best: Option<(usize, usize)> = None;
    for s in &around {
        let r = (s.line as usize - 1, s.end as usize - 1);
        if numbered_chars(lines, r.0, r.1) <= cap_chars {
            best = Some(r);
        } else {
            break;
        }
    }
    let (mut a, mut b) = best.unwrap_or((c, c));
    // Grow by whole neighbouring symbols (or lines between them) while it fits.
    loop {
        let mut grew = false;
        if a > 0 {
            let na = block_at(syms, a - 1, usize::MAX).map_or(a - 1, |(s, _)| s.min(a - 1));
            if numbered_chars(lines, na, b) <= cap_chars {
                a = na;
                grew = true;
            }
        }
        if b + 1 < n {
            let nb = block_at(syms, b + 1, usize::MAX).map_or(b + 1, |(_, e)| e.max(b + 1));
            if numbered_chars(lines, a, nb) <= cap_chars {
                b = nb;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    (a, b)
}

// ---------------------------------------------------------------- ranking

pub(crate) struct Ranked {
    pub rel: String,
    pub score: f32,
    pub why: String,
    pub analysis: Arc<Analysis>,
}

/// Raw references of the focused file resolved to project files (one hop).
fn resolve_refs(files: &BTreeMap<String, scan::Entry>, from: &str, refs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let dir = dir_of(from);
    let md = outline::lang_of(from) == Lang::Markdown;
    for r in refs {
        let r = norm(r);
        let mut tries: Vec<String> = Vec::new();
        let joined = if dir.is_empty() { r.clone() } else { format!("{dir}/{r}") };
        for base in [joined, r.clone(), format!("src/{r}"), format!("include/{r}"), format!("lib/{r}")] {
            let clean = clean_path(&base);
            if md && intent::ext_of(&clean).is_empty() {
                tries.push(format!("{clean}.md"));
            }
            tries.push(clean);
        }
        let mut hit = tries.into_iter().find(|t| files.contains_key(t));
        if hit.is_none() {
            let tail = r.trim_start_matches("../").trim_start_matches("./").to_string();
            let want = if md && intent::ext_of(&tail).is_empty() { format!("{tail}.md") } else { tail };
            let suffix = format!("/{}", want.to_lowercase());
            hit = files.keys().find(|k| k.to_lowercase().ends_with(&suffix) || k.eq_ignore_ascii_case(&want)).cloned();
        }
        if let Some(h) = hit {
            if h != from && !out.contains(&h) {
                out.push(h);
            }
        }
    }
    out
}

fn clean_path(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    parts.join("/")
}

/// Score every readable, permitted file against the query. Files whose
/// content may not be used but whose name matches go to `dropped`.
fn rank(project: &mut Project, ctx: &Ctx, focus_rel: Option<&str>, links: &[String], dropped: &mut Vec<Dropped>) -> Vec<Ranked> {
    let root = ctx.inputs.root;
    let open: Vec<String> = ctx.inputs.open_files.iter().map(|p| norm(p)).collect();
    let direct: Vec<&QTerm> = ctx.qterms.iter().filter(|q| q.weight >= 0.9).collect();
    let keys: Vec<String> = project.files.keys().cloned().collect();
    let mut docs: Vec<(String, Arc<Analysis>)> = Vec::with_capacity(keys.len());
    let mut refused_named = 0;
    for rel in keys {
        if Some(rel.as_str()) == focus_rel {
            continue;
        }
        let is_open = open.contains(&rel);
        let named = {
            let e = &project.files[&rel];
            direct.iter().any(|q| e.path_terms.iter().any(|t| **t == *q.term))
        };
        let note = |why: &str, dropped: &mut Vec<Dropped>, refused_named: &mut usize| {
            if is_open || (named && *refused_named < 8) {
                *refused_named += usize::from(!is_open);
                dropped.push(Dropped { source: rel.clone(), why: why.to_string() });
            }
        };
        if !ctx.policy.permits(&rel) {
            note("privacy policy", dropped, &mut refused_named);
            continue;
        }
        match project.files[&rel].class {
            FileClass::Text => {}
            FileClass::Binary => {
                note("binary", dropped, &mut refused_named);
                continue;
            }
            FileClass::TooLarge => {
                note("too large", dropped, &mut refused_named);
                continue;
            }
            FileClass::Opaque => {
                note("generated or not useful as text", dropped, &mut refused_named);
                continue;
            }
        }
        project.ensure_analysis(root, &rel);
        let Some(a) = project.files[&rel].analysis.clone() else { continue };
        if let Some(why) = a.refused {
            note(why, dropped, &mut refused_named);
            continue;
        }
        docs.push((rel, a));
    }
    let n = docs.len().max(1) as f32;
    let avg_len = (docs.iter().map(|(_, a)| a.body_len as f64).sum::<f64>() / n as f64).max(1.0) as f32;
    let idf: Vec<f32> = ctx
        .qterms
        .iter()
        .map(|q| {
            let df = docs.iter().filter(|(_, a)| a.body.contains_key(q.term.as_str())).count() as f32;
            (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
        })
        .collect();
    let wants_tasks = intent::wants_tasks(&ctx.inputs.query.to_lowercase());
    let focus_dir = focus_rel.map(dir_of);
    let focus_ext = focus_rel.map(|f| intent::ext_of(f).to_string());
    let focus_name = focus_rel.map(intent::file_name).unwrap_or("");
    let (k1, b) = (1.2f32, 0.75f32);
    let mut out: Vec<Ranked> = Vec::new();
    for (rel, a) in docs {
        let e = &project.files[&rel];
        let mut base = 0.0f32;
        let mut contrib: Vec<(f32, usize)> = Vec::new();
        for (qi, q) in ctx.qterms.iter().enumerate() {
            let tf = a.body.get(q.term.as_str()).copied().unwrap_or(0) as f32;
            let mut s = 0.0;
            if tf > 0.0 {
                s += tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * a.body_len as f32 / avg_len));
            }
            if e.path_terms.iter().any(|t| **t == *q.term) {
                s += 2.5;
            }
            if a.sym_terms.contains(q.term.as_str()) {
                s += 1.2;
            }
            if s > 0.0 {
                let c = s * q.weight * idf[qi];
                base += c;
                contrib.push((c, qi));
            }
        }
        let mut task_hit = false;
        if wants_tasks && !a.tasks.is_empty() {
            base += 1.0 + 0.5 * a.tasks.len().min(6) as f32;
            task_hit = true;
        }
        let is_open = open.iter().position(|o| *o == rel);
        let linked = links.contains(&rel);
        if base <= 0.0 && is_open.is_none() && !linked {
            continue;
        }
        let aff = intent::file_affinity(ctx.intent, &rel);
        let mut s = base * (1.0 + 0.6 * aff);
        let mut why: Vec<String> = Vec::new();
        if let Some(i) = is_open {
            s += 1.5 / (1.0 + 0.25 * i as f32);
            why.push("open in the editor".into());
        }
        if linked {
            s += 2.0;
            why.push(format!("linked from {focus_name}"));
        }
        if base > 0.0 {
            if focus_dir == Some(dir_of(&rel)) {
                s += 0.4;
            }
            if focus_ext.as_deref() == Some(intent::ext_of(&rel)) {
                s += 0.2;
            }
            let age_h = ctx.now_ns.saturating_sub(e.mtime_ns) / 3_600_000_000_000;
            if age_h < 24 {
                s += 0.3;
            } else if age_h < 24 * 7 {
                s += 0.15;
            }
            contrib.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
            let words: Vec<String> = contrib.iter().take(3).map(|(_, qi)| format!("'{}'", ctx.qterms[*qi].shown)).collect();
            if !words.is_empty() {
                why.push(format!("matches {}", words.join(", ")));
            }
            if task_hit {
                why.push(format!("{} open tasks", a.tasks.len()));
            }
        }
        out.push(Ranked { rel, score: s, why: why.join("; "), analysis: a });
    }
    out.sort_by(|x, y| y.score.total_cmp(&x.score).then_with(|| x.rel.cmp(&y.rel)));
    out
}

// ---------------------------------------------------------------- brief, tree, tasks

fn brief(project: &Project, ctx: &Ctx) -> Option<Item> {
    let root = ctx.inputs.root;
    let mut lines: Vec<String> = Vec::new();
    let mut name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut kind: Option<String> = None;
    if let Ok(bytes) = std::fs::read(root.join(".maker/config.json")) {
        if bytes.len() < 256 * 1024 {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                let s = |p: &str| v.pointer(p).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty() && x.len() < 80).map(str::to_string);
                if let Some(n) = s("/project_name").or_else(|| s("/name")) {
                    name = n;
                }
                kind = s("/project_type").or_else(|| s("/type")).or_else(|| s("/build/toolchain").filter(|t| t != "none"));
            }
        }
    }
    lines.push(match kind {
        Some(k) => format!("Project: {name} ({k})"),
        None => format!("Project: {name}"),
    });
    let permitted = |rel: &str| ctx.policy.permits(rel);
    let count = |ext: &str| project.files.keys().filter(|k| intent::ext_of(&k.to_ascii_lowercase()) == ext && permitted(k)).count();
    let has = |n: &str| project.files.keys().any(|k| intent::file_name(&k.to_ascii_lowercase()) == n && permitted(k));
    let mut tools: Vec<String> = Vec::new();
    if let Some(pio) = project.files.keys().find(|k| k.eq_ignore_ascii_case("platformio.ini")).filter(|k| permitted(k)) {
        let envs = std::fs::read_to_string(root.join(pio)).map(|t| pio_envs(&t)).unwrap_or_default();
        tools.push(if envs.is_empty() { "PlatformIO".into() } else { format!("PlatformIO ({})", envs.join("; ")) });
    }
    for (ext, label) in [("ino", "Arduino sketch"), ("scad", "OpenSCAD"), ("kicad_pro", "KiCad project"), ("py", "Python")] {
        let c = count(ext);
        if c > 0 {
            tools.push(format!("{label} ×{c}"));
        }
    }
    for (file, label) in [("cmakelists.txt", "CMake"), ("cargo.toml", "Cargo"), ("package.json", "npm"), ("makefile", "Make")] {
        if has(file) {
            tools.push(label.into());
        }
    }
    if !tools.is_empty() {
        lines.push(format!("Toolchains: {}", tools.join(", ")));
    }
    let readme = project.files.keys().find(|k| !k.contains('/') && k.to_ascii_lowercase().starts_with("readme")).filter(|k| ctx.allowed(k).is_ok());
    if let Some(r) = readme {
        if let Ok(t) = std::fs::read_to_string(root.join(r)) {
            if let Some(s) = readme_summary(&t) {
                lines.push(format!("README: {s}"));
            }
        }
    }
    let cap = match ctx.class {
        SizeClass::Tiny => 120,
        SizeClass::Small => 200,
        SizeClass::Medium => 300,
        SizeClass::Large => 400,
    };
    let mut text = lines.join("\n");
    let max_chars = (cap - 12) * 4;
    if text.chars().count() > max_chars {
        text = text.chars().take(max_chars - 1).collect::<String>() + "…";
    }
    Some(item(Kind::Brief, "project", "project".into(), text, 0, 50.0, "project summary".into()))
}

fn pio_envs(ini: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut env: Option<String> = None;
    let mut board: Option<String> = None;
    let mut flush = |env: &mut Option<String>, board: &mut Option<String>| {
        if let Some(e) = env.take() {
            out.push(match board.take() {
                Some(b) => format!("env {e}: board {b}"),
                None => format!("env {e}"),
            });
        }
        *board = None;
    };
    for l in ini.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            flush(&mut env, &mut board);
            env = t.trim_matches(['[', ']']).strip_prefix("env:").map(|e| e.trim().to_string());
        } else if let Some((k, v)) = t.split_once('=') {
            if k.trim() == "board" && env.is_some() {
                board = Some(v.trim().to_string());
            }
        }
    }
    flush(&mut env, &mut board);
    out.truncate(4);
    out
}

fn readme_summary(t: &str) -> Option<String> {
    let mut head: Option<&str> = None;
    let mut para: Vec<&str> = Vec::new();
    let mut fence = false;
    for l in t.lines() {
        let s = l.trim();
        if s.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence || s.starts_with("<!--") || s.starts_with("![") || s.starts_with("[![") || s.starts_with('<') {
            continue;
        }
        if s.starts_with('#') {
            if head.is_none() {
                head = Some(s.trim_start_matches('#').trim());
                continue;
            }
            if !para.is_empty() {
                break;
            }
            continue;
        }
        if s.is_empty() {
            if !para.is_empty() {
                break;
            }
            continue;
        }
        para.push(s);
    }
    let p = para.join(" ");
    let p: String = if p.chars().count() > 300 { p.chars().take(299).collect::<String>() + "…" } else { p };
    match (head, p.is_empty()) {
        (Some(h), false) => Some(format!("{h}: {p}")),
        (Some(h), true) => Some(h.to_string()),
        (None, false) => Some(p),
        (None, true) => None,
    }
}

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<String>,
    total: usize,
}

fn tree(project: &Project, ctx: &Ctx) -> Option<Item> {
    let mut root = Dir::default();
    for rel in project.files.keys().filter(|k| ctx.policy.permits(k)) {
        let parts: Vec<&str> = rel.split('/').collect();
        let mut d = &mut root;
        d.total += 1;
        for p in &parts[..parts.len() - 1] {
            d = d.dirs.entry((*p).to_string()).or_default();
            d.total += 1;
        }
        d.files.push(parts[parts.len() - 1].to_string());
    }
    if root.total == 0 {
        return None;
    }
    let (depth, max_entries) = match ctx.class {
        SizeClass::Tiny => (1, 24),
        SizeClass::Small => (2, 40),
        SizeClass::Medium => (3, 90),
        SizeClass::Large => (4, 200),
    };
    let mut out = String::new();
    if depth == 1 {
        let mut parts: Vec<String> = root.dirs.iter().map(|(n, d)| format!("{n}/ ({})", d.total)).collect();
        parts.extend(root.files.iter().cloned());
        if parts.len() > max_entries {
            let more = parts.len() - max_entries;
            parts.truncate(max_entries);
            parts.push(format!("+{more}"));
        }
        out = parts.join("  ");
    } else {
        let mut budget = max_entries;
        walk_tree(&root, 0, depth, &mut budget, &mut out);
    }
    Some(item(Kind::Tree, "tree", format!("folders ({} files)", root.total), out.trim_end().to_string(), 0, if ctx.class == SizeClass::Tiny { 1.0 } else { 2.0 }, "project layout".into()))
}

fn walk_tree(d: &Dir, level: usize, depth: usize, budget: &mut usize, out: &mut String) {
    let pad = "  ".repeat(level);
    for (name, sub) in &d.dirs {
        if *budget == 0 {
            out.push_str(&format!("{pad}…\n"));
            return;
        }
        *budget -= 1;
        out.push_str(&format!("{pad}{name}/ ({})\n", sub.total));
        if level + 1 < depth {
            walk_tree(sub, level + 1, depth, budget, out);
        }
    }
    let shown = d.files.len().min(*budget).min(if level == 0 { 20 } else { 8 });
    for f in &d.files[..shown] {
        out.push_str(&format!("{pad}{f}\n"));
    }
    *budget -= shown;
    if shown < d.files.len() {
        out.push_str(&format!("{pad}+{} files\n", d.files.len() - shown));
    }
}

fn tasks(project: &mut Project, ctx: &Ctx) -> Option<Item> {
    let lower = ctx.inputs.query.to_lowercase();
    let wants = intent::wants_tasks(&lower);
    let broad = wants || matches!(ctx.intent, Intent::Notes | Intent::General);
    let root = ctx.inputs.root;
    let keys: Vec<String> = project.files.keys().filter(|k| outline::lang_of(k) == Lang::Markdown).cloned().collect();
    let mut all: Vec<(f32, u128, String, u32, String)> = Vec::new();
    for rel in keys {
        if ctx.allowed(&rel).is_err() || project.files[&rel].class != FileClass::Text {
            continue;
        }
        project.ensure_analysis(root, &rel);
        let e = &project.files[&rel];
        let Some(a) = e.analysis.as_ref().filter(|a| a.refused.is_none()) else { continue };
        for (line, t) in &a.tasks {
            let mut m = 0.0;
            let mut seen: Vec<String> = Vec::new();
            text::for_terms(t, |_, st| {
                if let Some(w) = ctx.qmap.get(st) {
                    if !seen.iter().any(|s| s == st) {
                        seen.push(st.to_string());
                        m += w;
                    }
                }
            });
            if broad || m >= 0.9 {
                all.push((m, e.mtime_ns, rel.clone(), *line, t.clone()));
            }
        }
    }
    if all.is_empty() {
        return None;
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    let cap = match ctx.class {
        SizeClass::Tiny => if wants { 8 } else { 4 },
        SizeClass::Small => if wants { 12 } else { 6 },
        SizeClass::Medium => 20,
        SizeClass::Large => 30,
    };
    let total = all.len();
    let best = all[0].0;
    all.truncate(cap);
    let mut text: String = all.iter().map(|(_, _, rel, line, t)| format!("- [ ] {t} ({rel}:{line})\n")).collect();
    if total > all.len() {
        text.push_str(&format!("(+{} more open tasks)\n", total - all.len()));
    }
    let score = if wants { 12.0 } else if best >= 0.9 { 3.0 + best } else { 2.5 };
    let why = if wants { "you asked about open tasks".to_string() } else if best >= 0.9 { "open tasks matching the question".into() } else { "open tasks".into() };
    Some(item(Kind::Tasks, "tasks", format!("open tasks ({total})"), text.trim_end().to_string(), 0, score, why))
}

fn daily(project: &Project, ctx: &Ctx) -> Option<Item> {
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let rel = ["notes/daily", "daily", "journal", "notes/journal", "notes"].iter().map(|d| format!("{d}/{day}.md")).find(|p| project.files.contains_key(p))?;
    if ctx.allowed(&rel).is_err() || ctx.sent.contains(&rel) {
        return None;
    }
    let a = project.files[&rel].analysis.as_ref();
    if a.is_some_and(|a| a.refused.is_some()) {
        return None;
    }
    let t = std::fs::read_to_string(ctx.inputs.root.join(&rel)).ok()?;
    if mn_privacy::has_encrypted_tag(&t) {
        return None;
    }
    let lines = split_lines(&t);
    if lines.is_empty() {
        return None;
    }
    let mut end = 0;
    let mut chars = 0;
    for (i, l) in lines.iter().enumerate() {
        chars += l.len() + 6;
        if chars > 600 {
            break;
        }
        end = i;
    }
    let mut text = String::new();
    numbered(&lines, 0, end, &mut text);
    let score = match ctx.intent {
        Intent::Notes => 5.0,
        Intent::General => 2.0,
        _ => 0.6,
    };
    let title = if end + 1 < lines.len() { format!("daily note {rel} lines 1-{}", end + 1) } else { format!("daily note {rel}") };
    Some(item(Kind::Notes, &rel, title, text.trim_end().to_string(), estimate_tokens(&lines[..=end].join("\n")), score, "today's daily note".into()))
}

fn changes(project: &Project, ctx: &Ctx) -> Option<Item> {
    let git = ctx.intent == Intent::Git;
    if !git && ctx.class < SizeClass::Medium {
        return None;
    }
    let horizon: u128 = 3 * 24 * 3_600_000_000_000;
    let mut recent: Vec<(&String, u128)> = project
        .files
        .iter()
        .filter(|(k, e)| e.class == FileClass::Text && ctx.now_ns.saturating_sub(e.mtime_ns) < horizon && ctx.policy.permits(k))
        .map(|(k, e)| (k, e.mtime_ns))
        .collect();
    if recent.is_empty() {
        return None;
    }
    recent.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    recent.truncate(if git { 12 } else { 8 });
    let text: String = recent
        .iter()
        .map(|(k, t)| {
            let mins = ctx.now_ns.saturating_sub(*t) / 60_000_000_000;
            let ago = match mins {
                0..=59 => "within the hour".to_string(),
                60..=1439 => format!("{}h ago", mins / 60),
                _ => format!("{}d ago", mins / 1440),
            };
            format!("{k} ({ago})\n")
        })
        .collect();
    let why = if git { "recently edited files (by modification time; git is not read)" } else { "recently edited files" };
    Some(item(Kind::Changes, "recent edits", "recently edited".into(), text.trim_end().to_string(), 0, if git { 8.0 } else { 0.8 }, why.into()))
}

// ---------------------------------------------------------------- the fill

struct Cand<'a> {
    item: Item,
    group: u8,
    forced: bool,
    rebuild: Option<Box<dyn Fn(u32) -> Option<Item> + 'a>>,
}

fn group_of(kind: Kind, source_is_focus: bool) -> u8 {
    match kind {
        Kind::Brief => 0,
        Kind::Selection => 1,
        Kind::Focus => 2,
        Kind::Outline if source_is_focus => 3,
        Kind::File | Kind::Snippet => 4,
        Kind::Outline => 5,
        Kind::Tasks => 6,
        Kind::Notes => 7,
        Kind::Changes => 8,
        Kind::Tree => 9,
    }
}

fn file_cap(class: SizeClass, avail: u32, rank: usize) -> u32 {
    let share = match class {
        SizeClass::Tiny => 0.38,
        SizeClass::Small => 0.30,
        SizeClass::Medium => 0.22,
        SizeClass::Large => 0.15,
    };
    let c = avail as f32 * share * 0.65f32.powi(rank.min(4) as i32);
    (c as u32).max(60)
}

fn top_k(class: SizeClass) -> usize {
    match class {
        SizeClass::Tiny => 3,
        SizeClass::Small => 5,
        SizeClass::Medium => 10,
        SizeClass::Large => 16,
    }
}

pub(crate) fn ranked_files(project: &mut Project, inputs: &Inputs, policy: &Policy, limit: usize) -> Vec<RankedFile> {
    let budget = Budget::for_window(8192);
    let ctx = make_ctx(inputs, policy, &budget);
    let focus_rel = inputs.focused.as_ref().map(|f| norm(&f.path));
    let links = focus_links(project, &ctx, focus_rel.as_deref());
    let mut dropped = Vec::new();
    rank(project, &ctx, focus_rel.as_deref(), &links, &mut dropped).into_iter().filter(|r| ctx.allowed(&r.rel).is_ok()).take(limit).map(|r| RankedFile { path: r.rel, score: r.score, why: r.why }).collect()
}

fn make_ctx<'a>(inputs: &'a Inputs<'a>, policy: &'a Policy, budget: &Budget) -> Ctx<'a> {
    let class = budget.class();
    let qterms = text::query_terms(inputs.query, &inputs.recent_queries);
    let qmap = qterms.iter().map(|q| (q.term.clone(), q.weight)).collect();
    Ctx {
        inputs,
        policy,
        class,
        level: Level::for_class(class),
        avail: budget.available(),
        intent: intent::classify(inputs.query, inputs.focused.as_ref()),
        qterms,
        qmap,
        sent: inputs.already_sent.iter().map(|s| norm(s)).collect(),
        now_ns: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()),
    }
}

/// The focused file's text: unsaved editor text wins over the disk.
fn focus_text(ctx: &Ctx, rel: &str) -> Result<String, &'static str> {
    let f = ctx.inputs.focused.as_ref().ok_or("no focus")?;
    if let Some(t) = &f.unsaved_text {
        if t.len() as u64 > scan::MAX_FILE_BYTES {
            return Err("too large");
        }
        if mn_privacy::has_encrypted_tag(t) {
            return Err("privacy policy");
        }
        return Ok(t.clone());
    }
    let (_, text) = ctx.policy.read_allowed(ctx.inputs.root, rel).map_err(|r| refusal_reason(&r))?;
    if text.len() as u64 > scan::MAX_FILE_BYTES {
        return Err("too large");
    }
    Ok(text)
}

fn focus_links(project: &Project, ctx: &Ctx, focus_rel: Option<&str>) -> Vec<String> {
    let Some(rel) = focus_rel else { return Vec::new() };
    if ctx.allowed(rel).is_err() {
        return Vec::new();
    }
    let Ok(t) = focus_text(ctx, rel) else { return Vec::new() };
    let lines = split_lines(&t);
    resolve_refs(&project.files, rel, &outline::refs(&lines, outline::lang_of(rel)))
}

pub(crate) fn run(project: &mut Project, inputs: &Inputs, policy: &Policy, budget: &Budget) -> Pack {
    let ctx = make_ctx(inputs, policy, budget);
    let avail = ctx.avail;
    let mut dropped: Vec<Dropped> = Vec::new();
    let mut cands: Vec<Cand> = Vec::new();
    let focus_rel = inputs.focused.as_ref().map(|f| norm(&f.path)).filter(|p| !p.is_empty());

    if let Some(b) = brief(project, &ctx) {
        cands.push(Cand { group: 0, forced: true, rebuild: None, item: b });
    }

    let mut links: Vec<String> = Vec::new();
    if let (Some(rel), Some(f)) = (focus_rel.as_deref(), inputs.focused.as_ref()) {
        match ctx.allowed(rel) {
            Err(why) => dropped.push(Dropped { source: rel.to_string(), why: why.into() }),
            Ok(()) => {
                if let Some(sel) = f.selection.as_deref().filter(|s| !s.trim().is_empty() && !mn_privacy::has_encrypted_tag(s)) {
                    let title = match f.cursor_line {
                        Some(c) => format!("selection in {rel} near line {c}"),
                        None => format!("selection in {rel}"),
                    };
                    let cap = (avail / 4).saturating_sub(header_tokens(&title)).max(24);
                    let lvl = ctx.level.min(Level::Light);
                    let s = squeeze::squeeze_opts(sel, &Opts { kind: content_kind(rel), level: lvl, max_tokens: Some(cap), source: None, ..Default::default() });
                    let it = item(Kind::Selection, rel, title, s.text, s.before_tokens, 90.0, "selected in the editor".into());
                    cands.push(Cand { group: 1, forced: true, rebuild: None, item: it });
                }
                match focus_text(&ctx, rel) {
                    Err(why) => dropped.push(Dropped { source: rel.to_string(), why: why.into() }),
                    Ok(text) => {
                        let an = scan::analyse(rel, &text);
                        links = resolve_refs(&project.files, rel, &an.refs);
                        let resent = ctx.sent.contains(rel) && f.unsaved_text.is_none();
                        if resent {
                            dropped.push(Dropped { source: rel.to_string(), why: "already sent".into() });
                        } else {
                            let why = if f.unsaved_text.is_some() { "open in the editor (unsaved)" } else { "open in the editor" };
                            let cap = avail * 2 / 5;
                            let (fi, oi) = focus_items(&ctx, rel, &text, &an, cap, why);
                            if let Some(fi) = fi {
                                let text = Arc::new(text);
                                let an = Arc::new(an);
                                let c = &ctx;
                                let (t2, a2, r2) = (text.clone(), an.clone(), rel.to_string());
                                let rb: Box<dyn Fn(u32) -> Option<Item> + '_> = Box::new(move |room| focus_items(c, &r2, &t2, &a2, room, why).0);
                                cands.push(Cand { group: 2, forced: true, rebuild: Some(rb), item: fi });
                            }
                            if let Some(oi) = oi {
                                cands.push(Cand { group: 3, forced: false, rebuild: None, item: oi });
                            }
                        }
                    }
                }
            }
        }
    }

    // Query-relevant files.
    let ranked = rank(project, &ctx, focus_rel.as_deref(), &links, &mut dropped);
    let k = top_k(ctx.class);
    let top = ranked.first().map_or(1.0, |r| r.score).max(4.0);
    let mut taken = 0usize;
    let mut outlines = 0usize;
    for r in ranked.iter() {
        if r.score < 0.5 {
            break;
        }
        if let Err(why) = ctx.allowed(&r.rel) {
            dropped.push(Dropped { source: r.rel.clone(), why: why.into() });
            continue;
        }
        if ctx.sent.contains(&r.rel) {
            dropped.push(Dropped { source: r.rel.clone(), why: "already sent".into() });
            continue;
        }
        let norm_score = 10.0 * r.score / top;
        // The best K always compete; up to 2K more when still a quarter as relevant.
        if taken < k || (taken < 2 * k && norm_score >= 2.5) {
            let Ok(bytes) = std::fs::read(inputs.root.join(&r.rel)) else { continue };
            let text = Arc::new(String::from_utf8_lossy(&bytes).into_owned());
            let cap = file_cap(ctx.class, avail, taken);
            let whole_ok = r.analysis.tokens <= cap * 2 || r.analysis.tokens < avail / 8;
            if let Some(it) = file_item(&ctx, &r.rel, &text, &r.analysis, cap, norm_score, &r.why, whole_ok) {
                let c = &ctx;
                let (rel, an, why) = (r.rel.clone(), r.analysis.clone(), r.why.clone());
                let rb: Box<dyn Fn(u32) -> Option<Item> + '_> = Box::new(move |room| file_item(c, &rel, &text, &an, room, norm_score, &why, false));
                cands.push(Cand { group: group_of(it.kind, false), forced: false, rebuild: Some(rb), item: it });
                taken += 1;
            }
        } else if ctx.class >= SizeClass::Medium && outlines < 6 {
            if let Some(it) = outline_item(&r.rel, &r.analysis.syms, r.analysis.lines as usize, file_cap(ctx.class, avail, 4), norm_score * 0.3, &r.why) {
                cands.push(Cand { group: 5, forced: false, rebuild: None, item: it });
                outlines += 1;
            }
        }
    }

    if let Some(t) = tasks(project, &ctx) {
        cands.push(Cand { group: 6, forced: false, rebuild: None, item: t });
    }
    if let Some(d) = daily(project, &ctx) {
        cands.push(Cand { group: 7, forced: false, rebuild: None, item: d });
    }
    if let Some(c) = changes(project, &ctx) {
        cands.push(Cand { group: 8, forced: false, rebuild: None, item: c });
    }
    if let Some(t) = tree(project, &ctx) {
        cands.push(Cand { group: 9, forced: false, rebuild: None, item: t });
    }

    // Fill: forced items first, in order, then by score per token.
    let mut left = avail.saturating_sub(estimate_tokens(PREAMBLE));
    let mut chosen: Vec<(u8, Item)> = Vec::new();
    let (forced, mut rest): (Vec<Cand>, Vec<Cand>) = cands.into_iter().partition(|c| c.forced);
    rest.sort_by(|a, b| {
        let pa = a.item.score / (a.item.tokens as f32 + 80.0);
        let pb = b.item.score / (b.item.tokens as f32 + 80.0);
        pb.total_cmp(&pa).then(a.group.cmp(&b.group)).then_with(|| a.item.source.cmp(&b.item.source))
    });
    let content = |k: Kind| matches!(k, Kind::Focus | Kind::File | Kind::Snippet | Kind::Notes);
    for c in forced.into_iter().chain(rest) {
        let source = c.item.source.clone();
        // One content item per file: a note picked by the query is not repeated as "today's note".
        if content(c.item.kind) && chosen.iter().any(|(_, i)| i.source == source && content(i.kind)) {
            continue;
        }
        let it = if c.item.tokens <= left {
            Some(c.item)
        } else {
            match &c.rebuild {
                Some(rb) if left >= 60 => rb(left).filter(|i| i.tokens <= left),
                _ => None,
            }
        };
        match it {
            Some(i) => {
                left -= i.tokens;
                chosen.push((c.group, i));
            }
            None => dropped.push(Dropped { source, why: "budget".into() }),
        }
    }
    chosen.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.score.total_cmp(&a.1.score)).then_with(|| a.1.source.cmp(&b.1.source)));
    let mut items: Vec<Item> = chosen.into_iter().map(|(_, i)| i).collect();

    // Verify on the final text and trim if the estimate drifted.
    let mut out = render(&items);
    while estimate_tokens(&out) > avail && !items.is_empty() {
        let (at, _) = items.iter().enumerate().filter(|(_, i)| i.kind != Kind::Brief).min_by(|a, b| a.1.score.total_cmp(&b.1.score).then(b.0.cmp(&a.0))).unwrap_or((items.len() - 1, &items[0]));
        let gone = items.remove(at);
        dropped.push(Dropped { source: gone.source, why: "budget".into() });
        out = render(&items);
    }
    let mut seen: HashSet<(String, String)> = HashSet::new();
    dropped.retain(|d| seen.insert((d.source.clone(), d.why.clone())));
    let saved_tokens = items.iter().map(|i| i.raw_tokens.saturating_sub(estimate_tokens(&i.text))).sum();
    Pack { total_tokens: estimate_tokens(&out), budget: avail, items, dropped, intent: ctx.intent, saved_tokens, class: ctx.class, level: ctx.level }
}
