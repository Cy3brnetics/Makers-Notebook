//! Generated pages (A–Z, by tag, recently changed), table-of-contents
//! insertion, page templates and page creation.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hub::{Hub, PageRef};
use crate::page::headings;
use crate::util::{atomic_write, link_encode, relative, safe_rel, stem, strip_md};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexKind {
    AToZ,
    Tags,
    Recent,
}

impl IndexKind {
    pub fn default_path(self) -> &'static str {
        match self {
            IndexKind::AToZ => "Index.md",
            IndexKind::Tags => "Tags.md",
            IndexKind::Recent => "Recently-Changed.md",
        }
    }
}

/// A link to page `to` written in a page at `from_rel`, in the source's style:
/// Markdown links for GitHub wikis (both GitHub and Obsidian follow them),
/// wiki links otherwise.
pub fn page_link(github: bool, from_rel: &str, to_rel: &str, title: &str) -> String {
    if github {
        let r = relative(crate::util::dir_of(from_rel), to_rel);
        format!("[{}]({})", title.replace(['[', ']'], ""), link_encode(&r))
    } else {
        let s = stem(to_rel);
        if s.eq_ignore_ascii_case(title) {
            format!("[[{s}]]")
        } else {
            format!("[[{s}|{}]]", title.replace(['[', ']', '|'], ""))
        }
    }
}

/// Markdown for an index page of source `source`, to be saved at `at`.
pub fn generate(hub: &Hub, source: &str, kind: IndexKind, at: &str, recent: usize) -> Result<String> {
    let s = hub.md_index(source).ok_or_else(|| Error::NotFound(format!("source {source}")))?;
    let m = &hub.md[s];
    let pages: Vec<usize> = (0..m.pages.len()).filter(|&i| !m.is_special(i) && !m.pages[i].rel.eq_ignore_ascii_case(at)).collect();
    let link = |i: usize| page_link(m.github, at, &m.pages[i].rel, &m.pages[i].title);
    let mut out = String::new();
    match kind {
        IndexKind::AToZ => {
            out.push_str("# Index\n\n");
            let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for &i in &pages {
                let first = m.pages[i].title.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
                let key = if first.chars().all(char::is_alphabetic) && !first.is_empty() { first } else { "#".into() };
                groups.entry(key).or_default().push(i);
            }
            for (k, mut v) in groups {
                v.sort_by_key(|&i| m.pages[i].title.to_lowercase());
                out.push_str(&format!("## {k}\n\n"));
                for i in v {
                    out.push_str(&format!("- {}\n", link(i)));
                }
                out.push('\n');
            }
        }
        IndexKind::Tags => {
            out.push_str("# Tags\n\n");
            let mut by: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            let mut untagged = Vec::new();
            for &i in &pages {
                if m.pages[i].tags.is_empty() {
                    untagged.push(i);
                }
                for t in &m.pages[i].tags {
                    by.entry(t.to_lowercase()).or_default().push(i);
                }
            }
            for (t, mut v) in by {
                v.sort_by_key(|&i| m.pages[i].title.to_lowercase());
                out.push_str(&format!("## {t}\n\n"));
                for i in v {
                    out.push_str(&format!("- {}\n", link(i)));
                }
                out.push('\n');
            }
            if !untagged.is_empty() {
                out.push_str(&format!("## Untagged\n\n{} pages have no tags.\n", untagged.len()));
            }
        }
        IndexKind::Recent => {
            out.push_str("# Recently changed\n\n");
            let mut v = pages.clone();
            v.sort_by(|&a, &b| m.pages[b].mtime.cmp(&m.pages[a].mtime).then(m.pages[a].rel.cmp(&m.pages[b].rel)));
            for i in v.into_iter().take(recent.max(1)) {
                out.push_str(&format!("- {} ({})\n", link(i), date(m.pages[i].mtime)));
            }
        }
    }
    Ok(out.trim_end().to_string() + "\n")
}

fn date(secs: u64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

const TOC_NAMES: &[&str] = &["contents", "table of contents", "toc"];

/// Insert or refresh a `## Contents` list of the page's headings (levels 2–4)
/// right after the first `# H1` (or at the top).
pub fn insert_toc(text: &str) -> String {
    let hs: Vec<_> = headings(text).into_iter().filter(|h| (2..=4).contains(&h.level) && !TOC_NAMES.contains(&h.text.to_lowercase().as_str())).collect();
    let mut toc = vec!["## Contents".to_string(), String::new()];
    for h in &hs {
        toc.push(format!("{}- [{}](#{})", "  ".repeat(h.level as usize - 2), h.text.replace(['[', ']'], ""), h.slug));
    }
    let lines: Vec<&str> = text.lines().collect();
    let all = headings(text);
    // Replace an existing contents section.
    if let Some(old) = all.iter().find(|h| h.level == 2 && TOC_NAMES.contains(&h.text.to_lowercase().as_str())) {
        let mut end = old.line + 1;
        while end < lines.len() && (lines[end].trim().is_empty() || lines[end].trim_start().starts_with("- ") || lines[end].trim_start().starts_with("* ")) {
            end += 1;
        }
        // Keep one blank line before the next block.
        while end > old.line + 1 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        let mut out: Vec<String> = lines[..old.line].iter().map(|s| s.to_string()).collect();
        out.extend(toc);
        out.extend(lines[end..].iter().map(|s| s.to_string()));
        return out.join("\n") + if text.ends_with('\n') { "\n" } else { "" };
    }
    let at = all.iter().find(|h| h.level == 1).map(|h| h.line + 1).unwrap_or(0);
    let mut out: Vec<String> = lines[..at.min(lines.len())].iter().map(|s| s.to_string()).collect();
    if at > 0 {
        out.push(String::new());
    }
    out.extend(toc);
    let rest: Vec<String> = lines[at.min(lines.len())..].iter().map(|s| s.to_string()).collect();
    let rest_trim: Vec<String> = rest.into_iter().skip_while(|l| l.trim().is_empty()).collect();
    out.push(String::new());
    out.extend(rest_trim);
    out.join("\n") + if text.ends_with('\n') || text.is_empty() { "\n" } else { "" }
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub builtin: bool,
    /// From the notes templates (mn-library) rather than a wiki template.
    pub note_template: bool,
}

const WIKI_TEMPLATES: &[(&str, &str, &str, &str)] = &[
    ("wiki/page", "Wiki page", "Summary, details, see also", "# {{title}}\n\nOne-paragraph summary.\n\n## Details\n\n## See also\n\n"),
    ("wiki/howto", "How-to", "Goal, what you need, steps, troubleshooting", "# {{title}}\n\n**Goal:** \n\n## You need\n\n- \n\n## Steps\n\n1. \n\n## Troubleshooting\n\n"),
    ("wiki/reference", "Reference", "Specs table, pinout, notes, sources", "# {{title}}\n\n| Spec | Value |\n| :--- | :--- |\n|  |  |\n\n## Notes\n\n## Sources\n\n"),
    ("wiki/stub", "Stub", "A title and a line to fill in later", "# {{title}}\n\n_This page is a stub._\n"),
];

/// Wiki templates first, then the note templates (project ones included).
pub fn templates(project_root: Option<&Path>) -> Vec<TemplateInfo> {
    let mut out: Vec<TemplateInfo> = WIKI_TEMPLATES.iter().map(|(id, t, d, _)| TemplateInfo { id: id.to_string(), title: t.to_string(), description: d.to_string(), builtin: true, note_template: false }).collect();
    out.extend(mn_library::notes::all_templates(project_root).into_iter().map(|t| TemplateInfo { id: t.id, title: t.title, description: t.description, builtin: t.builtin, note_template: true }));
    out
}

fn template_body(id: &str, project_root: Option<&Path>) -> Option<String> {
    if let Some((_, _, _, b)) = WIKI_TEMPLATES.iter().find(|x| x.0 == id) {
        return Some(b.to_string());
    }
    mn_library::notes::find(id, project_root).map(|t| t.body)
}

#[derive(Debug, Clone, Serialize)]
pub struct Created {
    pub page: PageRef,
    pub text: String,
    pub abs: String,
    /// Dry run: nothing was written.
    pub dry_run: bool,
}

/// Create a page from a template (default `wiki/page`) in a source.
pub fn create_page(hub: &Hub, source: &str, title: &str, template: Option<&str>, folder: Option<&str>, dry_run: bool) -> Result<Created> {
    let s = hub.md_index(source).ok_or_else(|| Error::NotFound(format!("source {source}")))?;
    let src = hub.source(source).ok_or_else(|| Error::NotFound(format!("source {source}")))?;
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("a page needs a title".into()));
    }
    let m = &hub.md[s];
    let name = format!("{}.md", m.file_name_for(title));
    let rel = match folder.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => format!("{}/{name}", safe_rel(f).ok_or_else(|| Error::Invalid("the folder must be inside the wiki".into()))?),
        None => name,
    };
    if m.page(&rel).is_some() || m.root.join(&rel).exists() {
        return Err(Error::Invalid(format!("{rel} already exists")));
    }
    let project = src.project_root.as_deref();
    let body = template_body(template.unwrap_or("wiki/page"), project).ok_or_else(|| Error::NotFound(format!("template {}", template.unwrap_or(""))))?;
    let pname = project.map(crate::registry::project_name).unwrap_or_else(|| src.name.clone());
    let text = mn_library::notes::expand(&body, &mn_library::notes::Ctx::now(title, &pname));
    let text = if text.trim_start().starts_with('#') || text.starts_with("---") { text } else { format!("# {title}\n\n{text}") };
    let abs = m.root.join(&rel);
    if !dry_run {
        atomic_write(&abs, text.as_bytes())?;
    }
    Ok(Created { page: PageRef::new(source, &rel), text, abs: abs.display().to_string(), dry_run })
}

/// Default title for a missing link target (`Page-Name.md` → `Page Name`).
pub fn title_for_target(target: &str) -> String {
    crate::util::humanize(strip_md(target.rsplit('/').next().unwrap_or(target)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Privacy, Registry, SourceKind};

    #[test]
    fn index_pages_in_both_styles() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join("g");
        let o = d.path().join("o");
        write(&g, &[("Home.md", "# Home"), ("Alpha-Beta.md", "# Alpha beta\n#hw"), ("zeta.md", "# Zeta\n#hw #sw"), ("2nd.md", "# 2nd")]);
        write(&o, &[("Motor Driver.md", "# Motor Driver"), ("sub/plan.md", "# The plan")]);
        let mut r = Registry::default();
        r.sources.push(source("g", SourceKind::Vault, &g, None, Privacy::Shared, true));
        r.sources.push(source("o", SourceKind::Vault, &o, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let az = generate(&h, "g", IndexKind::AToZ, "Index.md", 10).unwrap();
        assert_eq!(az, "# Index\n\n## #\n\n- [2nd](2nd.md)\n\n## A\n\n- [Alpha beta](Alpha-Beta.md)\n\n## Z\n\n- [Zeta](zeta.md)\n");
        let tags = generate(&h, "g", IndexKind::Tags, "Tags.md", 10).unwrap();
        assert!(tags.contains("## hw\n\n- [Alpha beta](Alpha-Beta.md)\n- [Zeta](zeta.md)\n\n## sw\n\n- [Zeta](zeta.md)"));
        assert!(tags.contains("1 pages have no tags"));
        let recent = generate(&h, "g", IndexKind::Recent, "Recent.md", 2).unwrap();
        assert_eq!(recent.lines().filter(|l| l.starts_with("- ")).count(), 2);
        let oz = generate(&h, "o", IndexKind::AToZ, "Index.md", 10).unwrap();
        assert!(oz.contains("- [[Motor Driver]]") && oz.contains("- [[plan|The plan]]"), "{oz}");
        // Generated index links resolve.
        std::fs::write(g.join("Index.md"), &az).unwrap();
        let mut h = h;
        h.refresh();
        assert!(crate::checks::broken_links(&h, &crate::View::human(None), Some("g")).is_empty());
    }

    #[test]
    fn toc_insert_and_refresh() {
        let t = "# Title\nIntro\n## Wiring\n### Power & ground\n## Code\n";
        let once = insert_toc(t);
        assert_eq!(once, "# Title\n\n## Contents\n\n- [Wiring](#wiring)\n  - [Power & ground](#power--ground)\n- [Code](#code)\n\nIntro\n## Wiring\n### Power & ground\n## Code\n");
        assert_eq!(insert_toc(&once), once, "idempotent");
        let more = once.replace("## Code\n", "## Code\n## Tests\n");
        assert!(insert_toc(&more).contains("- [Tests](#tests)\n\nIntro"));
    }

    #[test]
    fn create_from_templates() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join("g");
        write(&g, &[("Home.md", "# Home"), ("_Sidebar.md", "")]);
        let mut r = Registry::default();
        r.sources.push(source("g", SourceKind::Vault, &g, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let dry = create_page(&h, "g", "Stepper Motors", Some("wiki/howto"), Some("guides"), true).unwrap();
        assert_eq!(dry.page.path, "guides/Stepper-Motors.md");
        assert!(dry.text.starts_with("# Stepper Motors\n\n**Goal:**"));
        assert!(!g.join("guides/Stepper-Motors.md").exists());
        create_page(&h, "g", "Stepper Motors", Some("part"), None, false).unwrap();
        assert!(g.join("Stepper-Motors.md").exists());
        assert!(create_page(&h, "g", "Home", None, None, false).is_err());
        assert!(templates(None).iter().any(|t| t.id == "part" && t.note_template));
        assert_eq!(title_for_target("docs/Page-Name.md"), "Page Name");
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_700_000_000), "2023-11-14");
    }
}
