//! One Markdown page: title, aliases, tags, headings and links.

use serde::Serialize;

use crate::links::{self, Link};
use crate::util::{humanize, slug, stem};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub slug: String,
    /// 0-based line.
    pub line: usize,
}

/// What a project's privacy policy says about a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum Verdict {
    Allowed,
    /// May only go to local models; hidden from other projects' views.
    LocalOnly,
    /// Refused by the policy (deny globs, hard denies, outside the allow list).
    Denied(String),
    /// Tagged `#encrypted`.
    Encrypted,
}

impl Verdict {
    pub fn ai_ok(&self) -> bool {
        matches!(self, Verdict::Allowed | Verdict::LocalOnly)
    }
}

#[derive(Debug, Clone)]
pub struct Page {
    /// Path relative to the source root, `/`-separated.
    pub rel: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    pub headings: Vec<Heading>,
    pub links: Vec<Link>,
    pub text: String,
    /// Lowercased text for search.
    pub lower: String,
    pub mtime: u64,
    pub size: u64,
    pub verdict: Verdict,
}

impl Page {
    pub fn new(rel: String, text: String, mtime: u64, github: bool, verdict: Verdict) -> Page {
        let (fm_title, aliases) = front_matter(&text);
        let headings = headings(&text);
        let title = fm_title.or_else(|| headings.iter().find(|h| h.level == 1).map(|h| h.text.clone())).unwrap_or_else(|| humanize(stem(&rel)));
        let mut tags: Vec<String> = mn_library::notes::tags(&text).into_iter().map(|(t, _)| t).collect();
        tags.sort();
        tags.dedup();
        let links = links::parse(&text, github);
        let lower = text.to_lowercase();
        Page { size: text.len() as u64, rel, title, aliases, tags, headings, links, lower, text, mtime, verdict }
    }

    /// Display name from the file (`Getting-Started.md` → `Getting Started`).
    pub fn name(&self) -> String {
        humanize(stem(&self.rel))
    }

    pub fn folder(&self) -> &str {
        crate::util::dir_of(&self.rel)
    }

    /// The text under a heading (matched by text or slug, case-insensitive), heading included.
    pub fn section(&self, heading: &str) -> Option<String> {
        section_of(&self.text, heading)
    }
}

/// `title:` and `aliases:` from YAML front matter.
pub fn front_matter(text: &str) -> (Option<String>, Vec<String>) {
    let mut title = None;
    let mut aliases = Vec::new();
    if !(text.starts_with("---\n") || text.starts_with("---\r\n")) {
        return (title, aliases);
    }
    let mut in_aliases = false;
    for l in text.lines().skip(1) {
        let t = l.trim();
        if t == "---" || t == "..." {
            break;
        }
        let unq = |v: &str| v.trim().trim_matches(['"', '\'']).to_string();
        if let Some(v) = t.strip_prefix("title:") {
            let v = unq(v);
            if !v.is_empty() {
                title = Some(v);
            }
            in_aliases = false;
        } else if let Some(v) = t.strip_prefix("aliases:").or_else(|| t.strip_prefix("alias:")) {
            in_aliases = v.trim().is_empty();
            for a in v.trim().trim_matches(['[', ']']).split(',') {
                let a = unq(a);
                if !a.is_empty() {
                    aliases.push(a);
                }
            }
        } else if in_aliases && t.starts_with("- ") {
            aliases.push(unq(&t[2..]));
        } else if !t.starts_with('#') {
            in_aliases = false;
        }
    }
    (title, aliases)
}

/// ATX headings outside fenced code.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence: Option<String> = None;
    let mut in_fm = text.starts_with("---\n") || text.starts_with("---\r\n");
    for (i, line) in text.lines().enumerate() {
        if in_fm {
            if i > 0 && (line.trim() == "---" || line.trim() == "...") {
                in_fm = false;
            }
            continue;
        }
        let t = line.trim_start();
        if let Some(f) = &fence {
            if t.starts_with(f.as_str()) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(t[..3].to_string());
            continue;
        }
        if line.starts_with("    ") {
            continue;
        }
        let n = t.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&n) && (t.len() == n || t.as_bytes()[n] == b' ') {
            let text = t[n..].trim().trim_end_matches('#').trim().to_string();
            if !text.is_empty() {
                out.push(Heading { level: n as u8, slug: slug(&text), text, line: i });
            }
        }
    }
    out
}

/// The section under `heading` (text or slug match), up to the next heading of the same or higher level.
pub fn section_of(text: &str, heading: &str) -> Option<String> {
    let hs = headings(text);
    let want = heading.trim().trim_start_matches('#').trim().to_lowercase();
    let want_slug = slug(&want);
    let pos = hs.iter().position(|h| h.text.to_lowercase() == want || h.slug == want_slug)?;
    let h = &hs[pos];
    let end = hs[pos + 1..].iter().find(|x| x.level <= h.level).map(|x| x.line);
    let lines: Vec<&str> = text.lines().collect();
    let end = end.unwrap_or(lines.len()).min(lines.len());
    Some(lines[h.line..end].join("\n").trim_end().to_string())
}

/// Heading outline as indented lines.
pub fn outline(text: &str) -> String {
    headings(text).iter().map(|h| format!("{}- {}", "  ".repeat((h.level as usize).saturating_sub(1)), h.text)).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_aliases_tags_headings() {
        let t = "---\ntitle: \"Motor driver\"\naliases:\n  - H-bridge\n  - DRV8833\ntags: [hw]\n---\n# Ignored H1\nText #power\n## Wiring\n```\n# not a heading\n```\n### Pins ##\n";
        let p = Page::new("parts/motor.md".into(), t.into(), 0, false, Verdict::Allowed);
        assert_eq!(p.title, "Motor driver");
        assert_eq!(p.aliases, ["H-bridge", "DRV8833"]);
        assert_eq!(p.tags, ["hw", "power"]);
        let hs: Vec<_> = p.headings.iter().map(|h| (h.level, h.text.as_str())).collect();
        assert_eq!(hs, [(1, "Ignored H1"), (2, "Wiring"), (3, "Pins")]);
        assert_eq!(p.section("wiring").unwrap(), "## Wiring\n```\n# not a heading\n```\n### Pins ##");
        let q = Page::new("Getting-Started.md".into(), "no heading".into(), 0, true, Verdict::Allowed);
        assert_eq!(q.title, "Getting Started");
    }
}
