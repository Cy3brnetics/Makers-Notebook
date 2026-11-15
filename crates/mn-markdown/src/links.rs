//! Wiki-links (`[[Note]]`, `[[Note|label]]`, `[[Note#Heading]]`) and
//! Markdown links between notes: resolution and backlinks.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    /// 0-based line.
    pub line: usize,
    /// Target as written (without `#heading` or `|label`).
    pub target: String,
    pub wiki: bool,
}

/// Every link in a note, outside fenced code blocks.
pub fn links(text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut fence = false;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let mut rest = line;
        while let Some(a) = rest.find("[[") {
            let after = &rest[a + 2..];
            let Some(b) = after.find("]]") else { break };
            let inner = &after[..b];
            let target = inner.split('|').next().unwrap_or("").split('#').next().unwrap_or("").trim();
            if !target.is_empty() {
                out.push(Link { line: i, target: target.to_string(), wiki: true });
            }
            rest = &after[b + 2..];
        }
        // [label](target.md) — only local Markdown targets count as note links.
        let mut rest = line;
        while let Some(a) = rest.find("](") {
            let after = &rest[a + 2..];
            let Some(b) = after.find(')') else { break };
            let target = after[..b].split('#').next().unwrap_or("").trim();
            let local = !target.contains("://") && !target.starts_with("mailto:");
            if local && target.to_lowercase().ends_with(".md") {
                out.push(Link { line: i, target: target.to_string(), wiki: false });
            }
            rest = &after[b + 1..];
        }
    }
    out
}

fn stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").or_else(|| name.strip_suffix(".MD")).unwrap_or(name).to_lowercase()
}

/// Resolve a wiki target against project-relative note paths: an exact
/// path (with or without `.md`) wins, then a unique file-name match, then
/// the shortest path among same-named notes.
pub fn resolve<'a>(target: &str, notes: &'a [String]) -> Option<&'a String> {
    let t = target.trim().trim_start_matches("./");
    let with_md = if t.to_lowercase().ends_with(".md") { t.to_string() } else { format!("{t}.md") };
    if let Some(n) = notes.iter().find(|n| n.eq_ignore_ascii_case(&with_md)) {
        return Some(n);
    }
    let want = stem(t);
    notes.iter().filter(|n| stem(n) == want).min_by_key(|n| (n.matches('/').count(), n.len()))
}

/// Resolve a relative Markdown link written in `from`.
fn resolve_relative(from: &str, target: &str) -> String {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Backlink {
    pub file: String,
    pub line: usize,
    pub text: String,
}

/// Notes (other than `path` itself) that link to `path`.
pub fn backlinks(path: &str, notes: &[(String, String)]) -> Vec<Backlink> {
    let names: Vec<String> = notes.iter().map(|(p, _)| p.clone()).collect();
    let mut out = Vec::new();
    for (file, text) in notes {
        if file == path {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        for l in links(text) {
            let hit = if l.wiki {
                resolve(&l.target, &names).is_some_and(|r| r == path)
            } else {
                resolve_relative(file, &l.target).eq_ignore_ascii_case(path)
            };
            if hit {
                out.push(Backlink { file: file.clone(), line: l.line, text: lines.get(l.line).unwrap_or(&"").trim().to_string() });
            }
        }
    }
    out.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    out.dedup_by(|a, b| a.file == b.file && a.line == b.line);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_outside_code() {
        let l = links("See [[Motor Driver|the driver]] and [[plan#Todo]].\n```\n[[ignored]]\n```\n[spec](../docs/spec.md) [web](https://x.y/a.md)\n");
        assert_eq!(l.iter().map(|x| x.target.as_str()).collect::<Vec<_>>(), ["Motor Driver", "plan", "../docs/spec.md"]);
        assert_eq!(l[2].line, 4);
        assert!(!l[2].wiki);
    }

    #[test]
    fn resolves_by_path_then_name() {
        let notes: Vec<String> = ["notes/plan.md", "archive/2025/plan.md", "docs/Motor Driver.md", "docs/spec.md"].map(String::from).to_vec();
        assert_eq!(resolve("plan", &notes).unwrap(), "notes/plan.md", "shallowest wins");
        assert_eq!(resolve("archive/2025/plan", &notes).unwrap(), "archive/2025/plan.md");
        assert_eq!(resolve("motor driver", &notes).unwrap(), "docs/Motor Driver.md");
        assert!(resolve("nope", &notes).is_none());
    }

    #[test]
    fn backlinks_from_wiki_and_relative_links() {
        let notes = vec![
            ("notes/plan.md".to_string(), "# Plan\nUses [[spec]].\n".to_string()),
            ("notes/log.md".to_string(), "Day 1: see [the spec](../docs/spec.md)\nnothing\n".to_string()),
            ("docs/spec.md".to_string(), "Self [[spec]] link\n".to_string()),
            ("other.md".to_string(), "[[unrelated]]\n".to_string()),
        ];
        let b = backlinks("docs/spec.md", &notes);
        assert_eq!(b.iter().map(|x| (x.file.as_str(), x.line)).collect::<Vec<_>>(), [("notes/log.md", 0), ("notes/plan.md", 1)]);
        assert_eq!(b[1].text, "Uses [[spec]].");
    }
}
