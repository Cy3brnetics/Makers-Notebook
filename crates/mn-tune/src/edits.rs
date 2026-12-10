//! Search/replace edit blocks, so a model never reprints a whole file.
//!
//! ```text
//! path/to/file.cpp
//! <<<<<<< SEARCH
//! old lines
//! =======
//! new lines
//! >>>>>>> REPLACE
//! ```
//!
//! [`parse_blocks`] reads them out of a reply (tolerant of code fences,
//! CRLF, a missing path that reuses the previous one, 5–9 marker chars).
//! [`apply`] locates the SEARCH text with graded strictness — exact, then
//! whitespace-insensitive, then indentation-shifted (the replacement is
//! re-indented by the same amount), then a bounded fuzzy line match
//! (≥ 0.9 similarity and unique) — and reports which one matched. When the
//! text is missing or ambiguous the error carries candidate line numbers and
//! the closest region, formatted by [`EditError::feedback`] for the retry
//! prompt.

use serde::{Deserialize, Serialize};

use crate::util::similarity;

/// Instruction text for the system prompt.
pub const EDIT_RULES: &str = "\
To change a file, reply with one or more SEARCH/REPLACE blocks. Never reprint a whole file.

Format, exactly:
path/to/file.ext
<<<<<<< SEARCH
the existing lines, copied exactly (same indentation, same comments)
=======
the new lines
>>>>>>> REPLACE

Rules:
- Put the file path alone on the line before <<<<<<< SEARCH.
- SEARCH must match existing lines exactly and be unique in the file: include 2-3 surrounding lines if the text appears more than once.
- Keep blocks small: only the lines that change plus a little context. Use several blocks for several changes.
- To delete lines, leave the part between ======= and >>>>>>> REPLACE empty.
- To create a new file or append to one, leave the SEARCH part empty.
- Do not use \"...\" or comments like \"rest of code unchanged\" inside a block.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditBlock {
    /// None when no path was given and none came before it.
    pub path: Option<String>,
    pub search: String,
    pub replace: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Exact,
    /// Same lines ignoring trailing whitespace and runs of inner whitespace.
    Whitespace,
    /// Same lines with a uniform indentation offset; the replacement was re-indented.
    Indent,
    /// Similar lines (score in 0.9..1.0).
    Fuzzy(f32),
    /// Empty SEARCH: the replacement created or was appended to the file.
    Append,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub text: String,
    /// 1-based first line of the replaced region in the original.
    pub line_start: usize,
    pub added: usize,
    pub removed: usize,
    /// True for anything but an exact (or append) match — worth a look.
    pub fuzzy: bool,
    pub kind: MatchKind,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error("SEARCH text not found{}", closest.as_ref().map(|c| format!(" (closest: line {}, {:.0}% similar)", c.line, c.score * 100.0)).unwrap_or_default())]
    NotFound { closest: Option<Region> },
    #[error("SEARCH text matches {} places (lines {})", candidates.len(), candidates.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", "))]
    Ambiguous { candidates: Vec<usize>, kind: MatchKind },
}

/// A region of the original file shown back to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    /// 1-based first line.
    pub line: usize,
    pub text: String,
    pub score: f32,
}

impl EditError {
    /// Text to send back to the model so it can produce a correct block.
    pub fn feedback(&self, path: Option<&str>) -> String {
        let file = path.unwrap_or("the file");
        match self {
            EditError::NotFound { closest: Some(r) } => format!(
                "The SEARCH block did not match {file}. The closest lines (from line {}) are:\n{}\nCopy the existing lines exactly into SEARCH and try again.",
                r.line, r.text
            ),
            EditError::NotFound { closest: None } => {
                format!("The SEARCH block did not match anything in {file}. Read the file again and copy the lines exactly.")
            }
            EditError::Ambiguous { candidates, .. } => format!(
                "The SEARCH block matches {} places in {file} (lines {}). Add a few surrounding lines so it matches only one.",
                candidates.len(),
                candidates.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

fn marker(line: &str, ch: char, word: &str) -> bool {
    let t = line.trim();
    let n = t.chars().take_while(|&c| c == ch).count();
    (5..=9).contains(&n) && t[n..].trim().eq_ignore_ascii_case(word)
}

fn divider(line: &str) -> bool {
    let t = line.trim();
    let n = t.chars().take_while(|&c| c == '=').count();
    (5..=9).contains(&n) && n == t.len()
}

/// A path-ish line before a SEARCH marker: strips `**`, backticks, `#`, `File:`.
fn clean_path(line: &str) -> Option<String> {
    let mut t = line.trim().trim_matches(|c| c == '*' || c == '`').trim();
    t = t.trim_start_matches('#').trim();
    for prefix in ["File:", "file:", "Path:", "path:", "Filename:"] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest.trim();
        }
    }
    let t = t.trim_matches(|c| c == '*' || c == '`' || c == ':').trim();
    if t.is_empty() || t.starts_with("```") || t.contains(char::is_whitespace) || t.len() > 260 {
        return None;
    }
    let pathish = t.contains('/') || t.contains('.') || t.contains('\\');
    pathish.then(|| t.to_string())
}

/// All edit blocks in a reply, in order.
pub fn parse_blocks(reply: &str) -> Vec<EditBlock> {
    let text = reply.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut last_path: Option<String> = None;
    let mut i = 0;
    while i < lines.len() {
        if !marker(lines[i], '<', "SEARCH") {
            i += 1;
            continue;
        }
        // path: nearest non-blank, non-fence line above
        let mut path = None;
        let mut j = i;
        while j > 0 {
            j -= 1;
            let l = lines[j].trim();
            if l.is_empty() {
                continue;
            }
            if l.starts_with("```") {
                // a fence line may carry nothing useful; keep looking one more line
                continue;
            }
            if marker(l, '>', "REPLACE") {
                break;
            }
            path = clean_path(l);
            break;
        }
        let path = path.or_else(|| last_path.clone());
        let mut k = i + 1;
        let mut search = Vec::new();
        while k < lines.len() && !divider(lines[k]) {
            search.push(lines[k]);
            k += 1;
        }
        if k >= lines.len() {
            break; // no divider: not a block
        }
        k += 1;
        let mut replace = Vec::new();
        while k < lines.len() && !marker(lines[k], '>', "REPLACE") && !marker(lines[k], '<', "SEARCH") {
            replace.push(lines[k]);
            k += 1;
        }
        // tolerate a missing REPLACE marker at the end of the reply / before a fence
        while replace.last().is_some_and(|l| l.trim().starts_with("```")) {
            replace.pop();
        }
        out.push(EditBlock { path: path.clone(), search: search.join("\n"), replace: replace.join("\n") });
        last_path = path;
        i = if k < lines.len() && marker(lines[k], '>', "REPLACE") { k + 1 } else { k };
    }
    out
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start().len()]
}

/// Uniform indentation change between a window of the file and the SEARCH
/// lines: Ok(Some((add, remove))) where the file = `add` + search line with
/// `remove` stripped from its front.
fn indent_delta(window: &[&str], search: &[&str]) -> Option<(String, String)> {
    let first = window.iter().zip(search).find(|(w, s)| !w.trim().is_empty() || !s.trim().is_empty())?;
    let (wo, so) = (leading_ws(first.0), leading_ws(first.1));
    let (add, remove) = match wo.strip_suffix(so) {
        Some(add) => (add.to_string(), String::new()),
        None => (String::new(), so.strip_suffix(wo)?.to_string()),
    };
    let ok = window.iter().zip(search).all(|(w, s)| {
        if w.trim().is_empty() && s.trim().is_empty() {
            return true;
        }
        let Some(rest) = s.trim_end().strip_prefix(remove.as_str()) else { return false };
        w.trim_end() == format!("{add}{rest}")
    });
    ok.then_some((add, remove))
}

fn reindent(line: &str, add: &str, remove: &str) -> String {
    if line.trim().is_empty() {
        return String::new();
    }
    let rest = line.strip_prefix(remove).unwrap_or_else(|| line.trim_start_matches(|c| remove.contains(c)));
    format!("{add}{rest}")
}

const FUZZY_MIN: f32 = 0.9;
const FUZZY_MAX_SEARCH_LINES: usize = 400;
const FUZZY_MAX_PAIRS: usize = 2_000_000;

fn window_score(window: &[&str], search: &[&str]) -> f32 {
    let total: usize = search.iter().map(|s| s.trim().len().max(1)).sum();
    let mut acc = 0.0;
    for (w, s) in window.iter().zip(search) {
        acc += similarity(w.trim(), s.trim()) * s.trim().len().max(1) as f32;
    }
    acc / total as f32
}

/// Best-scoring windows (start, score), highest first. Bounded: prefilters on
/// the first/last line and gives up on huge inputs.
fn fuzzy_windows(lines: &[&str], search: &[&str]) -> Vec<(usize, f32)> {
    let n = search.len();
    if n == 0 || n > lines.len() || n > FUZZY_MAX_SEARCH_LINES || (lines.len() - n + 1) * n > FUZZY_MAX_PAIRS {
        return Vec::new();
    }
    let (first, last) = (search[0].trim(), search[n - 1].trim());
    let mut scored: Vec<(usize, f32)> = (0..=lines.len() - n)
        .filter(|&s| similarity(lines[s].trim(), first) >= 0.5 || similarity(lines[s + n - 1].trim(), last) >= 0.5)
        .map(|s| (s, window_score(&lines[s..s + n], search)))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored
}

/// Apply one block to `original`; see the module docs for the match order.
pub fn apply(original: &str, block: &EditBlock) -> Result<Applied, EditError> {
    let crlf = original.contains("\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let norm = original.replace("\r\n", "\n");
    let trailing_nl = norm.ends_with('\n');
    let body = norm.strip_suffix('\n').unwrap_or(&norm);
    let lines: Vec<&str> = if body.is_empty() { Vec::new() } else { body.split('\n').collect() };
    let search_text = block.search.replace("\r\n", "\n");
    let replace_text = block.replace.replace("\r\n", "\n");
    let replace: Vec<&str> = if replace_text.is_empty() { Vec::new() } else { replace_text.split('\n').collect() };

    let finish = |out: Vec<String>, start: usize, removed_lines: &[&str], added: &[String], kind: MatchKind| -> Applied {
        let mut text = out.join(eol);
        if (trailing_nl || lines.is_empty()) && !text.is_empty() {
            text.push_str(eol);
        }
        // count only the lines that actually changed
        let pre = removed_lines.iter().zip(added).take_while(|(a, b)| **a == b.as_str()).count();
        let post = removed_lines[pre..].iter().rev().zip(added[pre..].iter().rev()).take_while(|(a, b)| **a == b.as_str()).count();
        Applied {
            text,
            line_start: start + 1,
            added: added.len() - pre - post,
            removed: removed_lines.len() - pre - post,
            fuzzy: !matches!(kind, MatchKind::Exact | MatchKind::Append),
            kind,
        }
    };

    if search_text.trim().is_empty() {
        let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
        let added: Vec<String> = replace.iter().map(|s| s.to_string()).collect();
        let start = out.len();
        out.extend(added.iter().cloned());
        return Ok(finish(out, start, &[], &added, MatchKind::Append));
    }

    // trim blank lines at the ends of SEARCH (models add them freely)
    let mut search: Vec<&str> = search_text.split('\n').collect();
    while search.first().is_some_and(|l| l.trim().is_empty()) {
        search.remove(0);
    }
    while search.last().is_some_and(|l| l.trim().is_empty()) {
        search.pop();
    }
    let n = search.len();

    let splice = |start: usize, len: usize, new: &[String], kind: MatchKind| -> Applied {
        let mut out: Vec<String> = lines[..start].iter().map(|s| s.to_string()).collect();
        out.extend(new.iter().cloned());
        out.extend(lines[start + len..].iter().map(|s| s.to_string()));
        finish(out, start, &lines[start..start + len], new, kind)
    };
    let plain: Vec<String> = replace.iter().map(|s| s.to_string()).collect();

    type Test<'a> = Box<dyn Fn(&[&str]) -> bool + 'a>;
    let collapsed: Vec<String> = search.iter().map(|s| collapse(s)).collect();
    let tests: Vec<(MatchKind, Test)> = vec![
        (MatchKind::Exact, Box::new(|w: &[&str]| w == search.as_slice())),
        (
            MatchKind::Whitespace,
            Box::new(|w: &[&str]| {
                w.iter().zip(&search).zip(&collapsed).all(|((a, b), c)| leading_ws(a) == leading_ws(b) && collapse(a) == *c)
            }),
        ),
        (MatchKind::Indent, Box::new(|w: &[&str]| indent_delta(w, &search).is_some())),
    ];
    if n <= lines.len() {
        for (kind, test) in &tests {
            let hits: Vec<usize> = (0..=lines.len() - n).filter(|&s| test(&lines[s..s + n])).collect();
            match hits.len() {
                0 => continue,
                1 => {
                    let s = hits[0];
                    let new = if *kind == MatchKind::Indent {
                        let (add, remove) = indent_delta(&lines[s..s + n], &search).expect("tested above");
                        replace.iter().map(|l| reindent(l, &add, &remove)).collect()
                    } else {
                        plain.clone()
                    };
                    return Ok(splice(s, n, &new, *kind));
                }
                _ => return Err(EditError::Ambiguous { candidates: hits.iter().map(|h| h + 1).collect(), kind: *kind }),
            }
        }
    }
    let scored = fuzzy_windows(&lines, &search);
    let good: Vec<&(usize, f32)> = scored.iter().filter(|(_, s)| *s >= FUZZY_MIN).collect();
    match good.len() {
        1 => {
            let (s, score) = *good[0];
            // keep the file's indentation if the model's was off
            let new = match indent_delta(&lines[s..s + n], &search) {
                Some((add, remove)) => replace.iter().map(|l| reindent(l, &add, &remove)).collect(),
                None => {
                    let file_ws = leading_ws(lines[s]).to_string();
                    let search_ws = leading_ws(search[0]).to_string();
                    if let Some(add) = file_ws.strip_suffix(search_ws.as_str()) {
                        replace.iter().map(|l| reindent(l, add, "")).collect()
                    } else {
                        plain.clone()
                    }
                }
            };
            Ok(splice(s, n, &new, MatchKind::Fuzzy(score)))
        }
        0 => {
            let closest = scored.first().map(|&(s, score)| Region {
                line: s + 1,
                text: lines[s..(s + n).min(lines.len())].join("\n"),
                score,
            });
            Err(EditError::NotFound { closest })
        }
        _ => {
            let mut candidates: Vec<usize> = good.iter().map(|(s, _)| s + 1).collect();
            candidates.sort_unstable();
            Err(EditError::Ambiguous { candidates, kind: MatchKind::Fuzzy(good[0].1) })
        }
    }
}

/// Apply several blocks to one file in order. On failure returns the index
/// of the failing block and its error; nothing is partially applied.
pub fn apply_all(original: &str, blocks: &[&EditBlock]) -> Result<(String, Vec<Applied>), (usize, EditError)> {
    let mut text = original.to_string();
    let mut done = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let a = apply(&text, b).map_err(|e| (i, e))?;
        text = a.text.clone();
        done.push(a);
    }
    Ok((text, done))
}

/// Compact unified diff (1 line of context) with a `+A -R` header line.
pub fn unified_summary(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let post = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..a.len() - post], &b[pre..b.len() - post]);
    // ops over the middle: ' ' keep, '-' remove, '+' add
    let mut ops: Vec<(char, &str)> = Vec::new();
    if am.len() * bm.len() <= 4_000_000 {
        let (n, m) = (am.len(), bm.len());
        let mut dp = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i][j] = if am[i] == bm[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push((' ', am[i]));
                i += 1;
                j += 1;
            } else if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
                ops.push(('-', am[i]));
                i += 1;
            } else {
                ops.push(('+', bm[j]));
                j += 1;
            }
        }
    } else {
        ops.extend(am.iter().map(|l| ('-', *l)));
        ops.extend(bm.iter().map(|l| ('+', *l)));
    }
    let added = ops.iter().filter(|o| o.0 == '+').count();
    let removed = ops.iter().filter(|o| o.0 == '-').count();
    if added == 0 && removed == 0 {
        return "no changes".to_string();
    }
    // add one line of outer context
    let mut full: Vec<(char, &str)> = Vec::new();
    if pre > 0 {
        full.push((' ', a[pre - 1]));
    }
    full.extend(ops);
    if post > 0 {
        full.push((' ', a[a.len() - post]));
    }
    let start_a = pre.saturating_sub(1);
    let mut out = format!("+{added} -{removed}\n");
    // split into hunks at runs of >2 unchanged lines
    let mut idx = 0;
    let (mut la, mut lb) = (start_a, start_a);
    while idx < full.len() {
        // skip leading context beyond 1 line
        let mut s = idx;
        while s < full.len() && full[s].0 == ' ' && full.get(s + 1).is_some_and(|n| n.0 == ' ') {
            s += 1;
            la += 1;
            lb += 1;
        }
        if s >= full.len() || (full[s].0 == ' ' && s + 1 >= full.len()) {
            break;
        }
        let mut e = s;
        let mut quiet = 0;
        while e < full.len() {
            if full[e].0 == ' ' {
                quiet += 1;
                if quiet > 2 {
                    break;
                }
            } else {
                quiet = 0;
            }
            e += 1;
        }
        let e = if quiet > 2 { e - 1 } else { e };
        let hunk = &full[s..e];
        let ca = hunk.iter().filter(|o| o.0 != '+').count();
        let cb = hunk.iter().filter(|o| o.0 != '-').count();
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", la + 1, ca, lb + 1, cb));
        for (op, l) in hunk {
            out.push_str(&format!("{op}{l}\n"));
        }
        la += ca;
        lb += cb;
        idx = e;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKETCH: &str = "#include <Arduino.h>\n\nvoid setup() {\n  pinMode(13, OUTPUT);\n  Serial.begin(9600);\n}\n\nvoid loop() {\n  digitalWrite(13, HIGH);\n  delay(500);\n  digitalWrite(13, LOW);\n  delay(500);\n}\n";

    fn block(search: &str, replace: &str) -> EditBlock {
        EditBlock { path: Some("src/main.cpp".into()), search: search.into(), replace: replace.into() }
    }

    #[test]
    fn parses_blocks_with_fences_crlf_and_path_reuse() {
        let reply = "Here you go:\r\n\r\n**src/main.cpp**\r\n```cpp\r\n<<<<<<< SEARCH\r\n  Serial.begin(9600);\r\n=======\r\n  Serial.begin(115200);\r\n>>>>>>> REPLACE\r\n```\r\n\r\nand\r\n```\r\n<<<<<<< SEARCH\r\n  delay(500);\r\n=======\r\n  delay(250);\r\n>>>>>>> REPLACE\r\n```\r\nnotes/todo.md\r\n<<<<<<<< SEARCH\r\n========\r\n- [ ] test\r\n>>>>>>>> REPLACE\r\n";
        let blocks = parse_blocks(reply);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].path.as_deref(), Some("src/main.cpp"));
        assert_eq!(blocks[0].search, "  Serial.begin(9600);");
        assert_eq!(blocks[0].replace, "  Serial.begin(115200);");
        assert_eq!(blocks[1].path.as_deref(), Some("src/main.cpp"), "reuses the last path");
        assert_eq!(blocks[2].path.as_deref(), Some("notes/todo.md"));
        assert_eq!(blocks[2].search, "");
        // missing REPLACE marker at the end is tolerated; no divider is not a block
        let b = parse_blocks("a.py\n<<<<<<< SEARCH\nx = 1\n=======\nx = 2\n```");
        assert_eq!(b, vec![EditBlock { path: Some("a.py".into()), search: "x = 1".into(), replace: "x = 2".into() }]);
        assert!(parse_blocks("a.py\n<<<<<<< SEARCH\nx = 1\n").is_empty());
        assert!(parse_blocks("<<<<<<< SEARCH\na\n=======\nb\n>>>>>>> REPLACE")[0].path.is_none());
    }

    #[test]
    fn exact_match() {
        let a = apply(SKETCH, &block("  Serial.begin(9600);", "  Serial.begin(115200);")).unwrap();
        assert_eq!(a.kind, MatchKind::Exact);
        assert!(!a.fuzzy);
        assert_eq!(a.line_start, 5);
        assert_eq!((a.added, a.removed), (1, 1));
        assert!(a.text.contains("115200") && a.text.ends_with("}\n"));
    }

    #[test]
    fn whitespace_insensitive_match() {
        let a = apply(SKETCH, &block("  pinMode(13,   OUTPUT);   \n  Serial.begin(9600);", "  pinMode(12, OUTPUT);\n  Serial.begin(9600);")).unwrap();
        assert_eq!(a.kind, MatchKind::Whitespace);
        assert!(a.fuzzy);
        assert_eq!((a.added, a.removed), (1, 1));
        assert!(a.text.contains("pinMode(12, OUTPUT);"));
    }

    #[test]
    fn indentation_shifted_match_reindents_replacement() {
        let a = apply(SKETCH, &block("digitalWrite(13, HIGH);\ndelay(500);", "digitalWrite(13, HIGH);\nif (fast) {\n  delay(100);\n}")).unwrap();
        assert_eq!(a.kind, MatchKind::Indent);
        assert!(a.text.contains("  digitalWrite(13, HIGH);\n  if (fast) {\n    delay(100);\n  }\n  digitalWrite(13, LOW);"), "{}", a.text);
        // over-indented search
        let py = "def f():\n    return 1\n";
        let a = apply(py, &block("        return 1", "        return 2")).unwrap();
        assert_eq!(a.text, "def f():\n    return 2\n");
    }

    #[test]
    fn fuzzy_match_and_closest_region() {
        // a typo in the search text
        let a = apply(SKETCH, &block("  pinMode(13, OUTPTU);\n  Serial.begin(9600);\n}", "  pinMode(13, OUTPUT);\n  Serial.begin(115200);\n}")).unwrap();
        assert!(matches!(a.kind, MatchKind::Fuzzy(s) if (0.9..1.0).contains(&s)));
        assert_eq!(a.line_start, 4);
        assert!(a.text.contains("115200"));
        // way off: not found, with the closest region for the retry prompt
        let err = apply(SKETCH, &block("  pinMode(7, INPUT_PULLUP);\n  Serial.begin(57600);", "x")).unwrap_err();
        let EditError::NotFound { closest: Some(r) } = &err else { panic!("{err:?}") };
        assert_eq!(r.line, 4);
        assert!(err.feedback(Some("src/main.cpp")).contains("pinMode(13, OUTPUT);"));
        assert!(matches!(apply(SKETCH, &block("totally unrelated", "x")).unwrap_err(), EditError::NotFound { .. }));
    }

    #[test]
    fn ambiguous_lists_candidates() {
        let err = apply(SKETCH, &block("  delay(500);", "  delay(1);")).unwrap_err();
        assert_eq!(err, EditError::Ambiguous { candidates: vec![10, 12], kind: MatchKind::Exact });
        let fb = err.feedback(None);
        assert!(fb.contains("lines 10, 12") && fb.contains("surrounding"));
        // adding context resolves it
        let ok = apply(SKETCH, &block("  digitalWrite(13, LOW);\n  delay(500);", "  digitalWrite(13, LOW);\n  delay(1);")).unwrap();
        assert_eq!(ok.line_start, 11);
    }

    #[test]
    fn create_append_delete_and_crlf() {
        let a = apply("", &block("", "line one\nline two")).unwrap();
        assert_eq!(a.text, "line one\nline two\n");
        assert_eq!(a.kind, MatchKind::Append);
        let a = apply("a\n", &block("", "b")).unwrap();
        assert_eq!((a.text.as_str(), a.line_start), ("a\nb\n", 2));
        let a = apply("a\r\nb\r\nc\r\n", &block("b", "")).unwrap();
        assert_eq!(a.text, "a\r\nc\r\n");
        assert_eq!((a.added, a.removed), (0, 1));
        let (text, applied) = apply_all("x\ny\n", &[&block("x", "X"), &block("y", "Y")]).unwrap();
        assert_eq!((text.as_str(), applied.len()), ("X\nY\n", 2));
        assert_eq!(apply_all("x\n", &[&block("x", "X"), &block("q", "Q")]).unwrap_err().0, 1);
    }

    #[test]
    fn summary_diff() {
        let new = SKETCH.replace("9600", "115200");
        let s = unified_summary(SKETCH, &new);
        assert!(s.starts_with("+1 -1\n"), "{s}");
        assert!(s.contains("@@ -4,3 +4,3 @@"), "{s}");
        assert!(s.contains("-  Serial.begin(9600);\n+  Serial.begin(115200);"));
        assert_eq!(unified_summary("a\n", "a\n"), "no changes");
        let s = unified_summary("a\nb\nc\nd\ne\nf\ng\n", "A\nb\nc\nd\ne\nf\nG\n");
        assert_eq!(s.matches("@@").count(), 4, "two hunks: {s}");
    }
}
