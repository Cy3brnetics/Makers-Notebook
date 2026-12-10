//! Executable cells in a Markdown note.
//!
//! A cell is a fenced code block whose info string has `{run}`:
//!
//! ````text
//! ```python {run}
//! print(6 * 7)
//! ```
//! ````
//!
//! Its result is written right after it as an `output` fence, replaced on
//! every run, so results live in the file (and in version control):
//!
//! ````text
//! ```output {of=3f2a9c ok=true ms=12}
//! 42
//! ```
//! ````
//!
//! A cell's id is `id=` from its info string, or else a hash of its language
//! and position among the cells, stable while cells aren't reordered.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cell {
    /// Index among the runnable cells of the note (0-based).
    pub index: usize,
    pub id: String,
    pub lang: String,
    pub code: String,
    pub format: Option<String>,
    pub deps: Vec<String>,
    /// 0-based line of the opening fence.
    pub line: usize,
    /// 0-based line just after the closing fence (or the end of the note).
    pub end: usize,
    /// The output fence that belongs to this cell, if present: (start, end).
    pub output: Option<(usize, usize)>,
    /// `timeout=<seconds>` from the info string (capped at 600).
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Output {
    pub ok: bool,
    pub ms: u64,
    pub text: String,
}

struct Fence {
    line: usize,
    end: usize,
    indent: usize,
    info: String,
    body: Vec<String>,
}

/// Every fenced block in the note (unclosed ones run to the end).
fn fences(lines: &[&str]) -> Vec<Fence> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let indent = l.len() - l.trim_start_matches(' ').len();
        let t = &l[indent..];
        let ch = t.chars().next();
        if indent <= 3 && matches!(ch, Some('`') | Some('~')) {
            let c = ch.unwrap();
            let n = t.chars().take_while(|&x| x == c).count();
            let info = t[n..].trim();
            if n >= 3 && !(c == '`' && info.contains('`')) {
                let marker: String = std::iter::repeat_n(c, n).collect();
                let mut body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    let lt = lines[j].trim_start_matches(' ');
                    let lind = lines[j].len() - lt.len();
                    if lind <= 3 && lt.starts_with(&marker) && lt.trim_start_matches(c).trim().is_empty() {
                        closed = true;
                        break;
                    }
                    body.push(lines[j].to_string());
                    j += 1;
                }
                let end = if closed { j + 1 } else { lines.len() };
                out.push(Fence { line: i, end, indent, info: info.to_string(), body });
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `python {run id=load}` -> ("python", Some(attrs)) when it is runnable.
fn parse_info(info: &str) -> (String, Option<Vec<(String, String)>>) {
    let lang = info.split(|c: char| c.is_whitespace() || c == '{').next().unwrap_or("").to_ascii_lowercase();
    let Some(open) = info.find('{') else { return (lang, None) };
    let Some(close) = info[open..].find('}') else { return (lang, None) };
    let inner = &info[open + 1..open + close];
    let mut toks = inner.split_whitespace();
    let mut attrs = Vec::new();
    let mut runnable = false;
    for t in toks.by_ref() {
        match t.split_once('=') {
            Some((k, v)) => attrs.push((k.to_string(), v.trim_matches('"').to_string())),
            None if t == "run" || t == ".run" => runnable = true,
            None => attrs.push((t.to_string(), String::new())),
        }
    }
    (lang, runnable.then_some(attrs))
}

fn attr<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

fn auto_id(lang: &str, index: usize) -> String {
    let h = blake3::hash(format!("{lang}:{index}").as_bytes());
    h.to_hex()[..6].to_string()
}

/// The runnable cells of a note, with their output fences.
pub fn parse(text: &str) -> Vec<Cell> {
    let lines: Vec<&str> = text.split('\n').collect();
    let fs = fences(&lines);
    let mut cells: Vec<Cell> = Vec::new();
    for (k, f) in fs.iter().enumerate() {
        let (lang, attrs) = parse_info(&f.info);
        let Some(attrs) = attrs else { continue };
        if lang.is_empty() || lang == "output" {
            continue;
        }
        let index = cells.len();
        let id = attr(&attrs, "id").filter(|v| valid_id(v)).map(str::to_string).unwrap_or_else(|| auto_id(&lang, index));
        // The output fence is the next fence if it is an `output` fence and
        // only blank lines separate them.
        let output = fs.get(k + 1).filter(|o| {
            let (ol, _) = parse_info(&o.info);
            ol == "output" && (f.end..o.line).all(|i| lines[i].trim().is_empty())
        });
        let strip = |s: &String| s.strip_prefix(&" ".repeat(f.indent)).unwrap_or(s.trim_start()).to_string();
        cells.push(Cell { index, id, lang, format: attr(&attrs, "format").filter(|f| matches!(*f, "image" | "plot")).map(str::to_owned), deps: attr(&attrs, "deps").into_iter().flat_map(|v| v.split(',')).map(str::to_owned).collect(), code: f.body.iter().map(strip).collect::<Vec<_>>().join("\n"), line: f.line, end: f.end, output: output.map(|o| (o.line, o.end)), timeout: attr(&attrs, "timeout").and_then(|t| t.parse::<u64>().ok()).map(|t| t.clamp(1, 600)) });
    }
    cells
}

fn valid_id(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A fence long enough that nothing in `text` closes it early.
fn marker_for(text: &str) -> String {
    let longest = text.lines().map(|l| l.trim_start().chars().take_while(|&c| c == '`').count()).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

/// Write (or replace) the output of cell `index`. Returns the new note.
pub fn set_output(text: &str, index: usize, out: &Output) -> Option<String> {
    let cells = parse(text);
    let cell = cells.get(index)?;
    let lines: Vec<&str> = text.split('\n').collect();
    let m = marker_for(&out.text);
    let format = cell.format.as_ref().filter(|_| out.ok).map(|f| format!(" format={f}")).unwrap_or_default();
    let mut block = vec![format!("{m}output {{of={} ok={} ms={}{format}}}", cell.id, out.ok, out.ms)];
    if !out.text.is_empty() {
        block.extend(out.text.trim_end_matches('\n').split('\n').map(str::to_string));
    }
    block.push(m);
    let (from, to) = match cell.output {
        Some((s, e)) => (cell.end, e.max(s)),
        None => (cell.end, cell.end),
    };
    let mut new: Vec<String> = lines[..from].iter().map(|s| s.to_string()).collect();
    new.push(String::new());
    new.extend(block);
    let rest = &lines[to.min(lines.len())..];
    // Keep exactly one blank line between the output and what follows.
    let rest: Vec<&str> = rest.iter().copied().skip_while(|l| l.trim().is_empty()).collect();
    if !rest.is_empty() {
        new.push(String::new());
        new.extend(rest.iter().map(|s| s.to_string()));
    } else if text.ends_with('\n') {
        new.push(String::new());
    }
    Some(new.join("\n"))
}

/// Remove every output fence (for "clear outputs").
pub fn clear_outputs(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut drop = vec![false; lines.len()];
    for c in parse(text) {
        if let Some((s, e)) = c.output {
            // The blank line(s) between the cell and its output go too.
            for d in drop.iter_mut().take(e.min(lines.len())).skip(c.end) {
                *d = true;
            }
            let _ = s;
        }
    }
    lines.iter().zip(drop).filter(|(_, d)| !d).map(|(l, _)| *l).collect::<Vec<_>>().join("\n")
}

/// Capabilities declared in the note's front matter: `caps: [fs.read, net]`
/// (also `caps: fs.read, net` or a YAML list).
pub fn declared_caps(text: &str) -> Vec<String> {
    let mut lines = text.split('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return vec![];
    }
    let mut out = Vec::new();
    let mut in_list = false;
    for l in lines {
        let t = l.trim_end();
        if t == "---" || t == "..." {
            break;
        }
        if in_list {
            if let Some(item) = t.trim_start().strip_prefix("- ") {
                out.push(item.trim().trim_matches(['"', '\'']).to_string());
                continue;
            }
            in_list = false;
        }
        if let Some(v) = t.strip_prefix("caps:") {
            let v = v.trim();
            if v.is_empty() {
                in_list = true;
            } else {
                out.extend(v.trim_matches(['[', ']']).split(',').map(|s| s.trim().trim_matches(['"', '\'']).to_string()).filter(|s| !s.is_empty()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\ncaps: [net, fs.read]\n---\n# Bench\n\n```python {run}\nprint(6*7)\n```\n\nText.\n\n```js {run id=calc}\n1+1\n```\n\n```python\nnot runnable\n```\n";

    #[test]
    fn finds_runnable_cells_only() {
        let c = parse(NOTE);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].lang.as_str(), c[0].code.as_str(), c[0].line), ("python", "print(6*7)", 5));
        assert_eq!(c[1].id, "calc");
        assert_eq!(c[0].id.len(), 6);
        assert_eq!(declared_caps(NOTE), ["fs.read", "net"]);
    }

    #[test]
    fn output_is_inserted_then_replaced_in_place() {
        let a = set_output(NOTE, 0, &Output { ok: true, ms: 3, text: "42\n".into() }).unwrap();
        assert!(a.contains("```python {run}\nprint(6*7)\n```\n\n```output {of="), "{a}");
        assert!(a.contains("ok=true ms=3}\n42\n```\n\nText."), "{a}");
        let b = set_output(&a, 0, &Output { ok: false, ms: 9, text: "boom".into() }).unwrap();
        assert_eq!(b.matches("```output").count(), 1, "{b}");
        assert!(b.contains("ok=false ms=9}\nboom\n```\n\nText."), "{b}");
        // Output of the second cell, at the end of a section.
        let c = set_output(&b, 1, &Output { ok: true, ms: 1, text: "2".into() }).unwrap();
        assert!(parse(&c)[1].output.is_some());
        assert_eq!(c.matches("```output").count(), 2);
        // Clearing restores the original note.
        assert_eq!(clear_outputs(&c), NOTE);
    }

    #[test]
    fn output_containing_fences_is_not_cut_short() {
        let a = set_output(NOTE, 0, &Output { ok: true, ms: 1, text: "```\nfake\n```".into() }).unwrap();
        assert!(a.contains("````output"), "{a}");
        assert_eq!(parse(&a)[0].output.map(|(s, e)| e - s), Some(5));
        assert_eq!(clear_outputs(&a), NOTE);
    }

    #[test]
    fn caps_as_yaml_list_and_bad_ids() {
        assert_eq!(declared_caps("---\ntitle: x\ncaps:\n  - shell\n  - net\n---\n"), ["net", "shell"]);
        assert!(declared_caps("caps: [net]\n").is_empty(), "front matter only");
        let c = parse("```sh {run id=../x}\nls\n```\n");
        assert_ne!(c[0].id, "../x");
    }
}
