//! Deterministic token reduction that loses nothing.
//!
//! Two kinds of rule only:
//!
//! 1. **Reversible encodings.** Whitespace that carries no meaning is
//!    collapsed, runs of identical lines become `line ⟨×N⟩`, JSON is
//!    minified, ANSI colour codes are stripped, HTML becomes text, and (from
//!    [`Level::Balanced`]) long strings repeated three times or more become
//!    `§n` aliases with a legend on top. [`unsqueeze`] undoes the run-length
//!    markers and the aliases exactly; what it returns equals
//!    [`normalise`]`(input)`.
//! 2. **Elision by reference.** Only when a `max_tokens` cap would otherwise
//!    be missed: a span is replaced by an addressable placeholder such as
//!    `⟦lines 120–310 of src/main.cpp elided · read_file_lines⟧` or
//!    `⟦stash:ID lines 40–90 elided · read_stash⟧`, and recorded in
//!    [`Squeezed::elided`]. Nothing is dropped silently.
//!
//! The normal form ([`normalise`]) differs from the input only in: trailing
//! spaces/tabs/CR on a line; runs of blank lines (kept as one); for prose and
//! Markdown, typographic quotes and no-break/zero-width spaces (straight
//! quotes, plain spaces); ANSI escapes in logs; whitespace between JSON
//! tokens; and, for HTML, the markup itself (text, links and image
//! references are kept). Inside Markdown code fences, multi-line string
//! literals and YAML blank lines nothing is touched; indentation never is.

use crate::budget::SizeClass;
use mn_privacy::estimate_tokens;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

/// How hard to squeeze.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Off,
    /// Whitespace, run-length markers, JSON minify, ANSI strip, HTML to text.
    Light,
    /// Light plus `§n` aliases for repeated long strings.
    Balanced,
    /// Balanced; the level meant to be paired with a `max_tokens` cap, where
    /// elision by reference does the rest.
    Aggressive,
}

impl Level {
    pub fn for_class(class: SizeClass) -> Level {
        match class {
            SizeClass::Tiny => Level::Aggressive,
            SizeClass::Small => Level::Balanced,
            SizeClass::Medium => Level::Light,
            SizeClass::Large => Level::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentKind {
    Prose,
    Code { lang: String },
    Markdown,
    Json,
    Log,
    Html,
    /// Output of a tool: detected like `Auto`, but never treated as prose.
    ToolResult,
    Auto,
}

/// One span replaced by a placeholder. Lines are 1-based and inclusive, in
/// the source file or in the stashed text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Elision {
    /// The file path, or `stash:ID`, the span can be fetched from.
    pub source: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Squeezed {
    pub text: String,
    pub before_tokens: u32,
    pub after_tokens: u32,
    /// Which rules fired, for the UI.
    pub steps: Vec<String>,
    pub elided: Vec<Elision>,
    /// True when nothing was elided: `unsqueeze(text)` is the normal form of the input.
    pub lossless: bool,
    /// The aliases in use, `("§1", "/long/string/")`, in legend order.
    pub legend: Vec<(String, String)>,
}

/// Keeps elided text that has no file behind it (a web page, a tool result)
/// so a `read_stash` tool can serve it later.
pub trait SpanStore {
    /// Store `text` and return its id.
    fn put(&self, text: &str) -> String;
}

/// Everything `squeeze` can be told.
pub struct Opts<'a> {
    pub kind: ContentKind,
    pub level: Level,
    /// Hard cap; met by elision by reference when the encodings are not enough.
    pub max_tokens: Option<u32>,
    /// Lines containing one of these (case-insensitive) are elided last.
    pub keep_terms: &'a [String],
    /// Project-relative path the text was read from, if any.
    pub source: Option<&'a str>,
    /// Line number in `source` of the first line of the text (1 for a whole file).
    pub first_line: usize,
    pub store: Option<&'a dyn SpanStore>,
    /// Tool named in placeholders that point at `source`.
    pub read_tool: &'a str,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts { kind: ContentKind::Auto, level: Level::Balanced, max_tokens: None, keep_terms: &[], source: None, first_line: 1, store: None, read_tool: "read_file_lines" }
    }
}

const LEGEND_OPEN: &str = "⟦legend⟧";
const LEGEND_CLOSE: &str = "⟦/legend⟧";

pub fn squeeze(text: &str, kind: ContentKind, level: Level, max_tokens: Option<u32>) -> Squeezed {
    squeeze_opts(text, &Opts { kind, level, max_tokens, ..Default::default() })
}

/// [`squeeze`] that elides the lines least related to `keep_terms` first.
pub fn squeeze_with(text: &str, kind: ContentKind, level: Level, max_tokens: Option<u32>, keep_terms: &[String]) -> Squeezed {
    squeeze_opts(text, &Opts { kind, level, max_tokens, keep_terms, ..Default::default() })
}

/// The system prompt or skills header: treated as Markdown, never elided.
pub fn squeeze_system(prompt: &str, level: Level) -> Squeezed {
    squeeze(prompt, ContentKind::Markdown, level, None)
}

// ---------------------------------------------------------------- kinds

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum K {
    Prose,
    Code { yaml: bool },
    Markdown,
    Json,
    Log,
    Html,
    /// Unknown text: whitespace rules only.
    Text,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).expect("static regex"))
        }
    };
}

re!(ansi_re, r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)");
re!(html_tag_re, r"(?i)<(?:!doctype|/?(?:html|head|body|div|p|span|a|ul|ol|li|table|tr|td|h[1-6]|script|style|br|img|section|article|title|meta|link|nav|footer|header|pre|code|em|strong|b|i)\b)");
re!(log_line_re, r"(?i)^\[?\d{4}-\d\d-\d\d|^\[?\d\d:\d\d:\d\d|\b(?:error|warning|warn|info|debug|trace)\b\s*[:\]]|^\s+at |: (?:fatal )?(?:error|warning|note):|^(?:Compiling|Linking|Archiving|Building|Checking|Uploading|Writing at) ");
re!(alert_re, r"(?i)\b(?:error|warn|warning|fail|failed|failure|panic|panicked|undefined|not found|fatal|exception|traceback|denied|cannot|no such file)\b");

fn resolve(kind: &ContentKind, text: &str) -> K {
    match kind {
        ContentKind::Prose => K::Prose,
        ContentKind::Code { lang } => K::Code { yaml: matches!(lang.to_ascii_lowercase().as_str(), "yaml" | "yml") },
        ContentKind::Markdown => K::Markdown,
        ContentKind::Json => K::Json,
        ContentKind::Log => K::Log,
        ContentKind::Html => K::Html,
        ContentKind::ToolResult => match detect(text) {
            K::Prose => K::Text,
            k => k,
        },
        ContentKind::Auto => detect(text),
    }
}

fn detect(text: &str) -> K {
    let t = text.trim_start();
    if (t.starts_with('{') || t.starts_with('[')) && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok() {
        return K::Json;
    }
    let head: String = t.chars().take(4000).collect();
    let lower = head.to_ascii_lowercase();
    if lower.starts_with("<!doctype") || lower.starts_with("<html") || html_tag_re().find_iter(&head).count() >= 5 {
        return K::Html;
    }
    let lines: Vec<&str> = text.lines().take(200).collect();
    let loggy = lines.iter().filter(|l| log_line_re().is_match(l)).count();
    if text.contains("\x1b[") || (loggy >= 3 && loggy * 5 >= lines.len()) {
        return K::Log;
    }
    if text.contains("```") || lines.iter().any(|l| l.starts_with("# ") || l.starts_with("## ")) {
        return K::Markdown;
    }
    let codey = lines.iter().filter(|l| matches!(l.trim_end().chars().last(), Some(';' | '{' | '}'))).count();
    if lines.len() >= 3 && codey * 3 >= lines.len() {
        return K::Code { yaml: false };
    }
    K::Prose
}

// ---------------------------------------------------------------- lossless rules

#[derive(Default)]
struct Stats {
    trimmed: bool,
    blanks: usize,
    punct: bool,
    rle_lines: usize,
}

fn ascii_punct(s: &str) -> Cow<'_, str> {
    let odd = |c: char| matches!(c, '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2018}' | '\u{2019}' | '\u{00A0}' | '\u{202F}' | '\u{2009}' | '\u{2007}' | '\u{200B}' | '\u{FEFF}' | '\u{00AD}');
    if !s.chars().any(odd) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{201C}' | '\u{201D}' | '\u{201E}' => out.push('"'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{00A0}' | '\u{202F}' | '\u{2009}' | '\u{2007}' => out.push(' '),
            '\u{200B}' | '\u{FEFF}' | '\u{00AD}' => {}
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// True when the line flips a multi-line string open or closed
/// (`"""`, `'''`, a JS template literal).
fn flips_multiline(line: &str) -> bool {
    let n = line.matches("\"\"\"").count() + line.matches("'''").count() + line.matches('`').count();
    n % 2 == 1
}

/// Whitespace rules. Never touches indentation, fenced code, or lines inside
/// a multi-line string.
fn light(lines: &[&str], k: K, st: &mut Stats) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence = false;
    let mut multi = false;
    let prose = matches!(k, K::Prose | K::Markdown | K::Html);
    for l in lines {
        let mut protected = false;
        match k {
            K::Markdown => {
                if is_fence(l) {
                    fence = !fence;
                    protected = true;
                } else {
                    protected = fence;
                }
            }
            K::Code { .. } => {
                let was = multi;
                if flips_multiline(l) {
                    multi = !multi;
                }
                protected = was || multi;
            }
            _ => {}
        }
        if protected {
            out.push((*l).to_string());
            continue;
        }
        let mut line: Cow<str> = Cow::Borrowed(*l);
        if prose && !l.contains('`') {
            if let Cow::Owned(s) = ascii_punct(l) {
                st.punct = true;
                line = Cow::Owned(s);
            }
        }
        let t = line.trim_end_matches([' ', '\t', '\r']);
        if t.len() != line.len() {
            st.trimmed = true;
        }
        let collapse = !matches!(k, K::Code { yaml: true });
        if collapse && t.is_empty() && out.last().is_some_and(|p| p.is_empty()) {
            st.blanks += 1;
            continue;
        }
        out.push(t.to_string());
    }
    out
}

/// Runs of three or more identical lines become `line ⟨×N⟩`.
fn rle(lines: Vec<String>, st: &mut Stats) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let mut j = i + 1;
        while j < lines.len() && lines[j] == lines[i] {
            j += 1;
        }
        let run = j - i;
        let len = lines[i].chars().count();
        if run >= 3 && !lines[i].is_empty() && (run - 1) * (len + 1) > 10 {
            out.push(format!("{} ⟨×{run}⟩", lines[i]));
            st.rle_lines += run - 1;
        } else {
            for l in &lines[i..j] {
                out.push(l.clone());
            }
        }
        i = j;
    }
    out
}

fn rle_expand(line: &str) -> Option<(&str, usize)> {
    let body = line.strip_suffix('⟩')?;
    let at = body.rfind(" ⟨×")?;
    let n: usize = body[at + " ⟨×".len()..].parse().ok()?;
    (3..=1_000_000).contains(&n).then_some((&body[..at], n))
}

fn is_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '=' | ':' | '|' | '{' | '}')
}

const MAX_ALIASES: usize = 16;
const DICT_MAX_BYTES: usize = 400 * 1024;

/// Replace long strings that repeat with `§n` aliases, when that is shorter
/// including the legend. `shield` is text (placeholders) no alias may be cut from.
fn dictionary(text: &str, shield: &str) -> Option<(String, Vec<(String, String)>)> {
    if text.len() > DICT_MAX_BYTES || text.len() < 200 {
        return None;
    }
    let mut cur = text.to_string();
    let mut legend: Vec<(String, String)> = Vec::new();
    while legend.len() < MAX_ALIASES {
        let alias = format!("§{}", legend.len() + 1);
        let alias_len = alias.chars().count() as i64;
        let mut counts: HashMap<&str, i64> = HashMap::new();
        for word in cur.split(is_delim) {
            if word.len() < 8 || word.contains('§') || word.contains('⟦') || word.contains('⟧') || word.contains('⟨') {
                continue;
            }
            *counts.entry(word).or_insert(0) += 1;
            if word.contains('/') {
                for (i, _) in word.match_indices('/') {
                    let prefix = &word[..=i];
                    if prefix.len() >= 8 && prefix.len() < word.len() {
                        *counts.entry(prefix).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut best: Option<(i64, &str)> = None;
        for (w, c) in &counts {
            if *c < 3 || shield.contains(w) {
                continue;
            }
            let len = w.chars().count() as i64;
            let saving = c * (len - alias_len) - (len + alias_len + 2);
            if saving >= 24 && best.is_none_or(|(s, bw)| saving > s || (saving == s && (w.len() > bw.len() || (w.len() == bw.len() && *w < bw)))) {
                best = Some((saving, w));
            }
        }
        let Some((_, w)) = best else { break };
        let w = w.to_string();
        cur = cur.replace(&w, &alias);
        legend.push((alias, w));
    }
    if legend.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(cur.len() + 64);
    out.push_str(LEGEND_OPEN);
    out.push('\n');
    for (a, v) in &legend {
        out.push_str(a);
        out.push('=');
        out.push_str(v);
        out.push('\n');
    }
    out.push_str(LEGEND_CLOSE);
    out.push('\n');
    out.push_str(&cur);
    (estimate_tokens(&out) < estimate_tokens(text)).then_some((out, legend))
}

/// Read the legend off the top of squeezed text: the aliases and the body.
pub fn parse_legend(text: &str) -> (Vec<(String, String)>, &str) {
    let Some(rest) = text.strip_prefix(LEGEND_OPEN).and_then(|r| r.strip_prefix('\n')) else { return (Vec::new(), text) };
    let mut legend = Vec::new();
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        at += line.len();
        let l = line.trim_end_matches('\n');
        if l == LEGEND_CLOSE {
            return (legend, &rest[at..]);
        }
        match l.split_once('=') {
            Some((a, v)) if a.starts_with('§') => legend.push((a.to_string(), v.to_string())),
            _ => break,
        }
    }
    (Vec::new(), text)
}

/// Replace `§n` aliases by their strings. An alias directly followed by
/// another digit is a different (unknown) alias and is left alone.
fn expand_aliases(text: &str, legend: &[(String, String)]) -> String {
    if legend.is_empty() || !text.contains('§') {
        return text.to_string();
    }
    let map: HashMap<&str, &str> = legend.iter().map(|(a, v)| (a.as_str(), v.as_str())).collect();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('§') {
        out.push_str(&rest[..i]);
        let after = &rest[i + '§'.len_utf8()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let key = &rest[i..i + '§'.len_utf8() + digits];
        match map.get(key) {
            Some(v) if digits > 0 => out.push_str(v),
            _ => out.push_str(key),
        }
        rest = &after[digits..];
    }
    out.push_str(rest);
    out
}

/// Undo the reversible encodings: expand the legend's aliases and the
/// `⟨×N⟩` run-length markers. Elision placeholders stay as they are.
pub fn unsqueeze(text: &str) -> String {
    let (legend, body) = parse_legend(text);
    let body = expand_aliases(body, &legend);
    if !body.contains("⟨×") {
        return body;
    }
    let mut out: Vec<&str> = Vec::new();
    for line in body.split('\n') {
        match rle_expand(line) {
            Some((l, n)) => out.extend(std::iter::repeat_n(l, n)),
            None => out.push(line),
        }
    }
    out.join("\n")
}

/// The normal form of `text` for `kind`: what `unsqueeze(squeeze(text))`
/// returns when nothing was elided. See the module docs for what may differ.
pub fn normalise(text: &str, kind: ContentKind) -> String {
    let k = resolve(&kind, text);
    let (doc, k) = prepare(text, k, &mut Vec::new());
    if k == K::Json {
        return doc.into_owned();
    }
    let lines: Vec<&str> = doc.split('\n').collect();
    light(&lines, k, &mut Stats::default()).join("\n")
}

/// Kind-level conversion that keeps the content: HTML to text, ANSI strip,
/// JSON minify. Invalid JSON is handled as plain text.
fn prepare<'a>(text: &'a str, k: K, steps: &mut Vec<String>) -> (Cow<'a, str>, K) {
    match k {
        K::Html => {
            let t = html_to_text(text);
            if t != text {
                steps.push("HTML to text".into());
            }
            (Cow::Owned(t), K::Html)
        }
        K::Log | K::Text if text.contains('\x1b') => {
            steps.push("strip ANSI codes".into());
            (Cow::Owned(ansi_re().replace_all(text, "").into_owned()), k)
        }
        K::Json => match minify_json(text) {
            Some(m) => {
                if m.len() != text.len() {
                    steps.push("minify JSON".into());
                }
                (Cow::Owned(m), K::Json)
            }
            None => (Cow::Borrowed(text), K::Text),
        },
        _ => (Cow::Borrowed(text), k),
    }
}

/// Drop whitespace between JSON tokens. Key order, numbers and strings are
/// untouched. `None` when the text is not valid JSON.
fn minify_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut in_str = false;
    let mut esc = false;
    for c in text.chars() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- elision

enum Ref {
    Source(String),
    Stash(String),
    None,
}

impl Ref {
    fn make(o: &Opts, doc: &str, doc_is_source: bool) -> Ref {
        match (o.source, o.store) {
            (Some(s), _) if doc_is_source => Ref::Source(s.to_string()),
            (_, Some(store)) => Ref::Stash(format!("stash:{}", store.put(doc))),
            _ => Ref::None,
        }
    }

    fn name(&self) -> Option<String> {
        match self {
            Ref::Source(s) | Ref::Stash(s) => Some(s.clone()),
            Ref::None => None,
        }
    }

    /// Placeholder for the doc lines `a..=b` (1-based, already offset).
    fn lines(&self, a: usize, b: usize, tool: &str) -> String {
        let span = if a == b { format!("line {a}") } else { format!("lines {a}–{b}") };
        match self {
            Ref::Source(s) => format!("⟦{span} of {s} elided · {tool}⟧"),
            Ref::Stash(id) => format!("⟦{id} {span} elided · read_stash⟧"),
            Ref::None => format!("⟦{span} elided⟧"),
        }
    }

    fn rest_of_line(&self, n: usize, line: usize, tool: &str) -> String {
        match self {
            Ref::Source(s) => format!("⟦+{n} chars of line {line} of {s} elided · {tool}⟧"),
            Ref::Stash(id) => format!("⟦{id} +{n} chars of line {line} elided · read_stash⟧"),
            Ref::None => format!("⟦+{n} chars of line {line} elided⟧"),
        }
    }

    fn suffix(&self) -> String {
        match self {
            Ref::Source(s) | Ref::Stash(s) => format!(" · {s}"),
            Ref::None => String::new(),
        }
    }
}

/// Pick the lines to keep within `budget` characters: some head and tail,
/// then lines matching `keep_terms` (and alerts, in logs) with context, then
/// structure, then as much of the top as fits.
fn choose_keep(lines: &[Cow<str>], k: K, keep_terms: &[String], budget: usize, ph: usize) -> Vec<bool> {
    let n = lines.len();
    let cost: Vec<usize> = lines.iter().map(|l| l.chars().count() + 1).collect();
    if cost.iter().sum::<usize>() <= budget {
        return vec![true; n];
    }
    let mut keep = vec![false; n];
    let mut left = budget as i64 - ph as i64;
    fn add(i: usize, keep: &mut [bool], left: &mut i64, cost: &[usize], ph: usize) -> bool {
        if keep[i] {
            return true;
        }
        let alone = !(i > 0 && keep[i - 1]) && !(i + 1 < keep.len() && keep[i + 1]);
        let c = cost[i] as i64 + if alone && i > 0 { ph as i64 } else { 0 };
        if c > *left {
            return false;
        }
        *left -= c;
        keep[i] = true;
        true
    }
    let head_cap = left - (budget as i64) * 12 / 100;
    for i in 0..n {
        if left <= head_cap || !add(i, &mut keep, &mut left, &cost, ph) {
            break;
        }
    }
    let tail_cap = left - (budget as i64) * 8 / 100;
    for i in (0..n).rev() {
        if left <= tail_cap || !add(i, &mut keep, &mut left, &cost, ph) {
            break;
        }
    }
    let terms: Vec<String> = keep_terms.iter().map(|t| t.to_lowercase()).filter(|t| t.chars().count() >= 2).collect();
    let alerts = matches!(k, K::Log | K::Text);
    let ctx = if alerts { 1 } else { 2 };
    let hit = |l: &str| {
        (alerts && alert_re().is_match(l)) || (!terms.is_empty() && {
            let low = l.to_lowercase();
            terms.iter().any(|t| low.contains(t.as_str()))
        })
    };
    let hits: Vec<usize> = (0..n).filter(|i| hit(&lines[*i])).collect();
    for &i in &hits {
        add(i, &mut keep, &mut left, &cost, ph);
    }
    for &i in &hits {
        if keep[i] {
            for j in i.saturating_sub(ctx)..=(i + ctx).min(n - 1) {
                add(j, &mut keep, &mut left, &cost, ph);
            }
        }
    }
    let structural = |l: &str| match k {
        K::Markdown | K::Prose | K::Html => l.starts_with('#'),
        K::Code { .. } => {
            let t = l.trim_end();
            !t.is_empty() && !l.starts_with([' ', '\t', '}', ')', ']', '*']) && !t.starts_with("//") && !t.starts_with("/*")
        }
        _ => false,
    };
    for (i, l) in lines.iter().enumerate() {
        if structural(l) {
            add(i, &mut keep, &mut left, &cost, ph);
        }
    }
    for i in 0..n {
        if !keep[i] && !add(i, &mut keep, &mut left, &cost, ph) {
            break;
        }
    }
    // A gap cheaper than its placeholder is kept instead.
    let mut i = 0;
    while i < n {
        if keep[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && !keep[j] {
            j += 1;
        }
        if cost[i..j].iter().sum::<usize>() <= ph {
            keep[i..j].iter_mut().for_each(|k| *k = true);
        }
        i = j;
    }
    keep
}

struct Ctx<'a> {
    o: &'a Opts<'a>,
    k: K,
    encode: bool,
    rle: bool,
    dict: bool,
}

struct Built {
    text: String,
    legend: Vec<(String, String)>,
    elided: Vec<Elision>,
    stats: Stats,
}

/// Apply the lossless rules to the kept runs of `doc` and put placeholders
/// where lines (or the rest of a very long line) were left out.
fn build(c: &Ctx, doc_lines: &[&str], budget: Option<usize>, r: &Ref) -> Built {
    let first = c.o.first_line.max(1);
    let tool = c.o.read_tool;
    let mut stats = Stats::default();
    let mut elided: Vec<Elision> = Vec::new();
    let mut shield = String::new();
    let mut work: Vec<Cow<str>> = doc_lines.iter().map(|l| Cow::Borrowed(*l)).collect();
    let mut keep = vec![true; work.len()];
    if let Some(budget) = budget {
        let cap = (budget / 3).max(160);
        for (i, l) in doc_lines.iter().enumerate() {
            let n = l.chars().count();
            if n > cap + 80 {
                let head: String = l.chars().take(cap).collect();
                let mark = r.rest_of_line(n - cap, first + i, tool);
                elided.push(Elision { source: r.name(), start_line: first + i, end_line: first + i, tokens: estimate_tokens(l).saturating_sub(estimate_tokens(&head)) });
                shield.push_str(&mark);
                work[i] = Cow::Owned(format!("{head}{mark}"));
            }
        }
        let ph = r.lines(first + work.len(), first + work.len(), tool).chars().count() + 3;
        keep = choose_keep(&work, c.k, c.o.keep_terms, budget, ph);
    }
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < work.len() {
        let mut j = i;
        while j < work.len() && keep[j] == keep[i] {
            j += 1;
        }
        if keep[i] {
            let run: Vec<&str> = work[i..j].iter().map(|l| l.as_ref()).collect();
            let mut seg = if c.encode { light(&run, c.k, &mut stats) } else { run.iter().map(|s| s.to_string()).collect() };
            if c.rle {
                seg = rle(seg, &mut stats);
            }
            out.extend(seg);
        } else if work[i..j].iter().all(|l| l.trim().is_empty()) {
            out.push(String::new());
        } else {
            let mark = r.lines(first + i, first + j - 1, tool);
            let gone = doc_lines[i..j].join("\n");
            elided.push(Elision { source: r.name(), start_line: first + i, end_line: first + j - 1, tokens: estimate_tokens(&gone) });
            shield.push_str(&mark);
            out.push(mark);
        }
        i = j;
    }
    let text = out.join("\n");
    elided.sort_by_key(|e| (e.start_line, e.end_line));
    match if c.dict { dictionary(&text, &shield) } else { None } {
        Some((text, legend)) => Built { text, legend, elided, stats },
        None => Built { text, legend: Vec::new(), elided, stats },
    }
}

/// Shorten a JSON value in place, keeping it valid: long arrays keep their
/// first items plus a marker string, long strings are cut, deep levels fold.
fn json_elide(v: &mut Value, max_items: usize, max_str: usize, depth: usize, suffix: &str) {
    match v {
        Value::String(s) => {
            let n = s.chars().count();
            if n > max_str + 24 {
                let head: String = s.chars().take(max_str).collect();
                *s = format!("{head}⟦+{} chars{suffix}⟧", n - max_str);
            }
        }
        Value::Array(a) => {
            if depth == 0 {
                *v = Value::String(format!("⟦array: {} items{suffix}⟧", a.len()));
                return;
            }
            if a.len() > max_items + 1 {
                let more = a.len() - max_items;
                a.truncate(max_items);
                a.push(Value::String(format!("⟦array: {more} more items{suffix}⟧")));
            }
            for x in a.iter_mut() {
                json_elide(x, max_items, max_str, depth - 1, suffix);
            }
        }
        Value::Object(m) => {
            if depth == 0 {
                *v = Value::String(format!("⟦object: {} keys{suffix}⟧", m.len()));
                return;
            }
            for (_, x) in m.iter_mut() {
                json_elide(x, max_items, max_str, depth - 1, suffix);
            }
        }
        _ => {}
    }
}

fn steps_of(st: &Stats, steps: &mut Vec<String>) {
    if st.trimmed {
        steps.push("trim trailing whitespace".into());
    }
    if st.blanks > 0 {
        steps.push(format!("collapse {} blank lines", st.blanks));
    }
    if st.punct {
        steps.push("ASCII quotes and spaces".into());
    }
    if st.rle_lines > 0 {
        steps.push(format!("run-length: {} repeated lines", st.rle_lines));
    }
}

/// The full form of [`squeeze`].
pub fn squeeze_opts(text: &str, o: &Opts) -> Squeezed {
    let before = estimate_tokens(text);
    let plain = |text: String, steps: Vec<String>| {
        let after = estimate_tokens(&text);
        Squeezed { text, before_tokens: before, after_tokens: after, steps, elided: Vec::new(), lossless: true, legend: Vec::new() }
    };
    let over = |t: &str| o.max_tokens.is_some_and(|m| estimate_tokens(t) > m);
    if text.is_empty() || (o.level == Level::Off && !over(text)) {
        return plain(text.to_string(), Vec::new());
    }
    let mut steps: Vec<String> = Vec::new();
    let encode = o.level >= Level::Light;
    let k0 = resolve(&o.kind, text);
    let (doc, k) = if encode { prepare(text, k0, &mut steps) } else { (Cow::Borrowed(text), if k0 == K::Json { K::Text } else { k0 }) };
    let doc_is_source = !matches!(k, K::Html | K::Json);
    // Text that already carries our markers is not encoded again.
    let c = Ctx {
        o,
        k,
        encode,
        rle: encode && !doc.contains("⟨×"),
        dict: o.level >= Level::Balanced && !matches!(k, K::Code { .. } | K::Json) && !doc.contains('§'),
    };
    let finish = |b: Built, mut steps: Vec<String>| {
        steps_of(&b.stats, &mut steps);
        if !b.legend.is_empty() {
            steps.push(format!("{} aliases", b.legend.len()));
        }
        if !b.elided.is_empty() {
            steps.push(format!("elided {} spans by reference", b.elided.len()));
        }
        let after = estimate_tokens(&b.text);
        Squeezed { text: b.text, before_tokens: before, after_tokens: after, steps, lossless: b.elided.is_empty(), elided: b.elided, legend: b.legend }
    };

    // Lossless pass.
    let lines: Vec<&str> = doc.split('\n').collect();
    let whole = if k == K::Json { Built { text: doc.to_string(), legend: Vec::new(), elided: Vec::new(), stats: Stats::default() } } else { build(&c, &lines, None, &Ref::None) };
    let Some(max) = o.max_tokens else { return finish(whole, steps) };
    if estimate_tokens(&whole.text) <= max {
        return finish(whole, steps);
    }

    // Over the cap: elide by reference.
    let r = Ref::make(o, &doc, doc_is_source);
    if k == K::Json {
        if let Ok(v) = serde_json::from_str::<Value>(&doc) {
            for (items, strs, depth) in [(20, 400, 8), (10, 200, 6), (5, 120, 5), (3, 80, 4), (2, 40, 3), (1, 24, 2), (0, 12, 1)] {
                let mut cut = v.clone();
                json_elide(&mut cut, items, strs, depth, &r.suffix());
                let s = cut.to_string();
                if estimate_tokens(&s) <= max {
                    let el = Elision { source: r.name(), start_line: 1, end_line: text.lines().count().max(1), tokens: before.saturating_sub(estimate_tokens(&s)) };
                    steps.push("JSON: long arrays, strings and deep levels folded".into());
                    return finish(Built { text: s, legend: Vec::new(), elided: vec![el], stats: Stats::default() }, steps);
                }
            }
        }
    }
    let mut budget = max as usize * 4;
    while budget >= 24 {
        let b = build(&c, &lines, Some(budget), &r);
        if estimate_tokens(&b.text) <= max {
            return finish(b, steps);
        }
        budget = budget * 85 / 100 - 4;
    }
    // Nothing fits but a single placeholder, cut to the cap if it must be.
    let first = o.first_line.max(1);
    let mark: String = r.lines(first, first + lines.len() - 1, o.read_tool).chars().take(max as usize * 4).collect();
    let el = Elision { source: r.name(), start_line: first, end_line: first + lines.len() - 1, tokens: before };
    finish(Built { text: mark, legend: Vec::new(), elided: vec![el], stats: Stats::default() }, steps)
}

// ---------------------------------------------------------------- HTML

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let at = from + p;
        from = at + name.len();
        if at > 0 && !lower.as_bytes()[at - 1].is_ascii_whitespace() {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let val = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
        };
        return Some(decode_entities(val));
    }
    None
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail[1..].find(';').filter(|e| *e <= 10).map(|e| e + 1);
        let decoded = end.and_then(|e| {
            let name = &tail[1..e];
            Some(match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                "mdash" => '—',
                "ndash" => '–',
                "hellip" => '…',
                "copy" => '©',
                "rsquo" | "lsquo" => '\'',
                "rdquo" | "ldquo" => '"',
                "deg" => '°',
                "micro" => 'µ',
                "times" => '×',
                _ => {
                    let n = name.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            })
        });
        match (decoded, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &tail[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text of an HTML page: scripts and styles go, block tags become line
/// breaks, headings and list items get Markdown marks, links and images keep
/// their targets as `[text](url)` / `![alt](src)`.
fn html_to_text(html: &str) -> String {
    if !html_tag_re().is_match(html) {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() / 2);
    let mut skip: Option<String> = None;
    let mut pre = false;
    let mut link: Option<(usize, Option<String>)> = None;
    let mut i = 0;
    let b = html.as_bytes();
    let newline = |out: &mut String| {
        while out.ends_with(' ') {
            out.pop();
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    while i < b.len() {
        if html[i..].starts_with("<!--") {
            i = html[i..].find("-->").map_or(b.len(), |e| i + e + 3);
            continue;
        }
        let tag_start = b[i] == b'<' && b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'/' || *c == b'!');
        if tag_start {
            let mut j = i + 1;
            let mut q: Option<u8> = None;
            while j < b.len() {
                match (q, b[j]) {
                    (Some(c), x) if x == c => q = None,
                    (None, b'"' | b'\'') => q = Some(b[j]),
                    (None, b'>') => break,
                    _ => {}
                }
                j += 1;
            }
            let tag = &html[i + 1..j.min(b.len())];
            i = (j + 1).min(b.len());
            let closing = tag.starts_with('/');
            let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
            if let Some(s) = &skip {
                if closing && name == *s {
                    skip = None;
                }
                continue;
            }
            match name.as_str() {
                "script" | "style" | "noscript" | "svg" | "template" | "iframe" if !closing && !tag.ends_with('/') => skip = Some(name),
                "br" => out.push('\n'),
                "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside" | "ul" | "ol" | "table" | "tr" | "blockquote" | "hr" | "title" | "form" | "figure" | "dl" | "dt" | "dd" | "body" | "html" | "head" => newline(&mut out),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    newline(&mut out);
                    if !closing {
                        out.push('\n');
                        out.push_str(&"#".repeat((name.as_bytes()[1] - b'0') as usize));
                        out.push(' ');
                    }
                }
                "li" if !closing => {
                    newline(&mut out);
                    out.push_str("- ");
                }
                "td" | "th" if closing => out.push_str(" | "),
                "pre" => {
                    pre = !closing;
                    newline(&mut out);
                }
                "a" if !closing => link = Some((out.len(), attr(tag, "href"))),
                "a" => {
                    if let Some((start, href)) = link.take() {
                        let start = start.min(out.len());
                        let t = out.split_off(start);
                        let label = t.trim();
                        match href.filter(|h| !h.is_empty() && !h.starts_with('#') && !h.to_ascii_lowercase().starts_with("javascript:")) {
                            Some(h) if label.is_empty() || label == h => out.push_str(&h),
                            Some(h) => out.push_str(&format!("[{label}]({h})")),
                            None => out.push_str(&t),
                        }
                    }
                }
                "img" => {
                    let alt = attr(tag, "alt").unwrap_or_default();
                    match attr(tag, "src") {
                        Some(src) if !src.starts_with("data:") && !src.is_empty() => out.push_str(&format!("![{alt}]({src})")),
                        _ => out.push_str(&format!("[image: {alt}]")),
                    }
                }
                _ => {}
            }
            continue;
        }
        // Text up to the next tag.
        let end = html[i + 1..].find('<').map_or(b.len(), |e| i + 1 + e);
        let chunk = &html[i..end];
        i = end;
        if skip.is_some() {
            continue;
        }
        let chunk = decode_entities(chunk);
        if pre {
            out.push_str(&chunk);
            continue;
        }
        for ch in chunk.chars() {
            if ch.is_whitespace() {
                if !out.is_empty() && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
            } else {
                out.push(ch);
            }
        }
    }
    let mut lines: Vec<&str> = Vec::new();
    for l in out.split('\n') {
        let l = l.trim_end();
        if l.is_empty() && lines.last().is_none_or(|p| p.is_empty()) {
            continue;
        }
        lines.push(l);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

// ---------------------------------------------------------------- tool schemas

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_sentence(s: &str, max_chars: usize) -> String {
    let s = one_line(s);
    let mut end = s.len();
    for (i, c) in s.char_indices() {
        if i >= 8 && matches!(c, '.' | '!' | '?') && s[i + 1..].starts_with(' ') {
            end = i + 1;
            break;
        }
    }
    let cut = &s[..end];
    if cut.chars().count() > max_chars {
        let head: String = cut.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", head.trim_end())
    } else {
        cut.to_string()
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let n = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    n(a) == n(b)
}

fn schema_walk(v: &Value, level: Level, prop_name: Option<&str>) -> Value {
    match v {
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (key, val) in m {
                let drop = match key.as_str() {
                    "$schema" | "$id" => level >= Level::Balanced,
                    "additionalProperties" => level >= Level::Balanced && val == &Value::Bool(false),
                    "title" => level >= Level::Aggressive || (level >= Level::Balanced && val.as_str().is_some_and(|t| prop_name.is_some_and(|p| same_name(t, p)))),
                    "examples" | "example" | "default" | "$comment" => level >= Level::Aggressive,
                    _ => false,
                };
                if drop {
                    continue;
                }
                let new = match (key.as_str(), val) {
                    ("description", Value::String(s)) if level >= Level::Aggressive => Value::String(first_sentence(s, 120)),
                    ("description", Value::String(s)) => Value::String(one_line(s)),
                    // The keys of these maps are parameter names, not schema keywords.
                    ("properties" | "$defs" | "definitions" | "patternProperties", Value::Object(props)) => {
                        Value::Object(props.iter().map(|(name, s)| (name.clone(), schema_walk(s, level, Some(name)))).collect())
                    }
                    ("enum" | "const" | "required", _) => val.clone(),
                    _ => schema_walk(val, level, None),
                };
                out.insert(key.clone(), new);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| schema_walk(x, level, None)).collect()),
        other => other.clone(),
    }
}

/// Shrink a tool's JSON schema and description. Names, types, `required` and
/// enums are always kept.
///
/// - `Light`: whitespace in descriptions only.
/// - `Balanced`: also drops keys that tell a model nothing about how to call
///   the tool (`$schema`, `$id`, `additionalProperties: false`, a `title`
///   that repeats the parameter name).
/// - `Aggressive`: **lossy**, and there is nothing to fetch the rest from:
///   descriptions are cut to their first sentence and `examples`, `default`,
///   `title` go. Use it only when the tool list would not fit otherwise.
pub fn squeeze_tool_schema(schema: &Value, description: &str, level: Level) -> (Value, String) {
    match level {
        Level::Off => (schema.clone(), description.to_string()),
        Level::Light | Level::Balanced => (schema_walk(schema, level, None), one_line(description)),
        Level::Aggressive => (schema_walk(schema, level, None), first_sentence(description, 200)),
    }
}

// ---------------------------------------------------------------- output side

/// Instructions to append to the system prompt so the reply is compact and
/// the model can read what `squeeze` produces. Empty for `Level::Off`.
pub fn reply_rules(level: Level, class: SizeClass) -> &'static str {
    match (level, class) {
        (Level::Off, _) => "",
        (Level::Light, SizeClass::Tiny | SizeClass::Small) => "Reply rules: answer directly and briefly. No preamble, no restating the question, no closing summary. In the context, `x ⟨×N⟩` means line x repeated N times, and ⟦…⟧ marks content left out: fetch it with the named tool only if you need it.",
        (Level::Light, _) => "Reply rules: answer directly, without preamble or restating the question. Show only the lines that change, not whole files. In the context, `x ⟨×N⟩` means line x repeated N times, and ⟦…⟧ marks content left out: fetch it with the named tool only if you need it.",
        (Level::Balanced, SizeClass::Tiny | SizeClass::Small) => "Reply rules: answer directly and briefly. No preamble, no restating the question, no closing summary. Point at code as path:line instead of quoting it. Change files with the edit tools; never reprint a whole file. In the context, a legend defines §n aliases (you may use them in your reply), `x ⟨×N⟩` means line x repeated N times, and ⟦…⟧ marks content left out: fetch it with the named tool only if you need it.",
        (Level::Balanced, _) => "Reply rules: answer directly, without preamble or restating the question. Point at code as path:line instead of quoting it. Change files with the edit tools; show a short diff or snippet, never a whole file. In the context, a legend defines §n aliases (you may use them in your reply), `x ⟨×N⟩` means line x repeated N times, and ⟦…⟧ marks content left out: fetch it with the named tool only if you need it.",
        (Level::Aggressive, SizeClass::Tiny) => "Reply rules: be terse. Answer first, at most a few sentences. No preamble, no restating, no summary. Point at code as path:line; do not quote it. Change files only with the edit tools. Context marks: §n = alias from the legend (reuse them), `x ⟨×N⟩` = line x repeated N times, ⟦…⟧ = left out, fetch with the named tool only if needed.",
        (Level::Aggressive, _) => "Reply rules: be terse. Answer first, then only what is needed to act on it. No preamble, no restating the question, no closing summary. Point at code as path:line instead of quoting it. Change files only with the edit tools; never reprint a file. Context marks: §n = alias from the legend (reuse them in your reply), `x ⟨×N⟩` = line x repeated N times, ⟦…⟧ = content left out, fetch it with the named tool only if needed.",
    }
}

/// Suggested `max_tokens` for the reply.
pub fn reply_token_cap(class: SizeClass) -> u32 {
    match class {
        SizeClass::Tiny => 512,
        SizeClass::Small => 1024,
        SizeClass::Medium => 2048,
        SizeClass::Large => 4096,
    }
}

/// Restore a reply for the user: expand any `§n` aliases the model reused
/// from `legend` (as in [`Squeezed::legend`]) and any `⟨×N⟩` markers it wrote.
pub fn expand_reply(text: &str, legend: &[(String, String)]) -> String {
    let body = expand_aliases(text, legend);
    if !body.contains("⟨×") {
        return body;
    }
    let mut out: Vec<&str> = Vec::new();
    for line in body.split('\n') {
        match rle_expand(line) {
            Some((l, n)) if n <= 10_000 => out.extend(std::iter::repeat_n(l, n)),
            _ => out.push(line),
        }
    }
    out.join("\n")
}

fn solid_lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// Length in lines of the block that repeats at the end of `lines` at least
/// three times, if any.
fn tail_block(lines: &[&str]) -> Option<usize> {
    let n = lines.len();
    (2..=12).find(|&k| {
        n >= 3 * k && lines[n - k..] == lines[n - 2 * k..n - k] && lines[n - k..] == lines[n - 3 * k..n - 2 * k] && lines[n - k..].iter().map(|l| l.chars().count()).sum::<usize>() >= 60
    })
}

/// `(period, repeats)` of a stretch of characters repeating at the end of
/// `text`, when it repeats at least four times over 320+ characters.
fn char_loop(text: &str) -> Option<(usize, usize)> {
    let mut tail: Vec<char> = text.chars().rev().take(4000).collect();
    tail.reverse();
    let n = tail.len();
    for p in 16..=200 {
        if n < 4 * p {
            break;
        }
        let mut reps = 1;
        while n >= (reps + 1) * p && tail[n - (reps + 1) * p..n - reps * p] == tail[n - p..] {
            reps += 1;
        }
        if reps >= 4 && reps * p >= 320 {
            return Some((p, reps));
        }
    }
    None
}

/// True when the end of `text` is stuck repeating itself: the same line, the
/// same block of lines, or the same stretch of characters over and over.
/// Meant to be polled while a reply streams, to stop generation early.
pub fn is_looping(text: &str) -> bool {
    let lines = solid_lines(text);
    if let Some(last) = lines.last() {
        let run = lines.iter().rev().take_while(|l| *l == last).count();
        let len = last.chars().count();
        if (run >= 4 && len >= 12) || (run >= 3 && len >= 60) {
            return true;
        }
    }
    if tail_block(&lines).is_some() {
        return true;
    }
    char_loop(text).is_some()
}

/// Remove what a looping model repeated: runs of the same long line or
/// paragraph keep one copy, and a block repeating at the end keeps one copy.
pub fn trim_loop(text: &str) -> String {
    let mut paras: Vec<&str> = Vec::new();
    for p in text.split("\n\n") {
        if p.trim().chars().count() >= 40 && paras.last().is_some_and(|q| q.trim() == p.trim()) {
            continue;
        }
        paras.push(p);
    }
    let joined = paras.join("\n\n");
    let mut lines: Vec<&str> = Vec::new();
    for l in joined.split('\n') {
        if l.trim().chars().count() >= 12 && lines.last().is_some_and(|q| q.trim() == l.trim()) {
            continue;
        }
        lines.push(l);
    }
    loop {
        let solid: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| !l.trim().is_empty()).map(|(i, _)| i).collect();
        let trimmed: Vec<&str> = solid.iter().map(|i| lines[*i].trim()).collect();
        let Some(k) = tail_block(&trimmed) else { break };
        // Keep the first of the copies.
        let n = trimmed.len();
        let mut reps = 3;
        while n >= (reps + 1) * k && trimmed[n - (reps + 1) * k..n - reps * k] == trimmed[n - k..] {
            reps += 1;
        }
        lines.truncate(solid[n - (reps - 1) * k]);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let mut out = lines.join("\n");
    while let Some((p, reps)) = char_loop(&out) {
        let keep = out.chars().count() - (reps - 1) * p;
        out = out.chars().take(keep).collect();
    }
    out
}
