//! Work orders: the one brief template every hand-off uses, whatever the
//! model (an `@mention`, the picker, Hand to AI, or the manager). A worker
//! never gets only the user's raw sentence: it gets the goal in plain words,
//! the plan or file the request points at (staged drafts marked as drafts),
//! what to do, what not to do, and what to return.
//!
//! Also the hard-coded intents around hand-offs: "for sub agents" / "split
//! this up" / "hand out the steps" means fan the work out as plan steps.

use serde::{Deserialize, Serialize};

/// A file the request refers to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    /// Project-relative path.
    pub path: String,
    pub text: String,
    /// Staged by a model in the AI sandbox and not yet accepted by the human
    /// (it is not on disk in this form).
    pub draft: bool,
}

pub const DRAFT_MARK: &str = "DRAFT, not yet accepted by the human: it exists only in the app's review area, not on disk";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkOrder {
    /// The goal in plain words.
    pub goal: String,
    /// The one piece of work this worker owns (a plan step or a draft item), when there is one.
    pub item: Option<String>,
    pub refs: Vec<Artifact>,
    pub todo: Vec<String>,
    pub do_not: Vec<String>,
    pub returns: String,
}

/// Per reference, at most this much text goes into the brief.
pub const MAX_REF_CHARS: usize = 8_000;

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push_str("\n… (cut)");
        t
    }
}

/// The fixed template. Sections always appear in this order.
pub fn render(o: &WorkOrder) -> String {
    let mut s = String::new();
    s.push_str("## Goal\n");
    s.push_str(o.goal.trim());
    s.push_str("\n\n");
    if let Some(item) = o.item.as_deref().filter(|i| !i.trim().is_empty()) {
        s.push_str("## Your part\n");
        s.push_str(item.trim());
        s.push_str("\n\n");
    }
    if !o.refs.is_empty() {
        s.push_str("## Referenced files\n");
        for r in &o.refs {
            if r.draft {
                s.push_str(&format!("### {} ({DRAFT_MARK})\n", r.path));
            } else {
                s.push_str(&format!("### {}\n", r.path));
            }
            s.push_str("```\n");
            s.push_str(&clip(r.text.trim(), MAX_REF_CHARS).replace("```", "``\u{200b}`"));
            s.push_str("\n```\n");
        }
        s.push('\n');
    }
    s.push_str("## What to do\n");
    for (i, t) in o.todo.iter().enumerate() {
        s.push_str(&format!("{}. {}\n", i + 1, t.trim()));
    }
    s.push_str("\n## Do not\n");
    for t in &o.do_not {
        s.push_str(&format!("- {}\n", t.trim()));
    }
    s.push_str("\n## Return\n");
    s.push_str(o.returns.trim());
    s.push('\n');
    s
}

/// The request without `@mentions` and the fan-out phrases.
pub fn strip_request(text: &str) -> String {
    let mut words: Vec<&str> = text.split_whitespace().filter(|w| !(w.starts_with('@') && w.len() > 1 && !w[1..].contains('@'))).collect();
    let mut joined = words.join(" ");
    for p in FAN_OUT {
        if let Some(i) = joined.to_ascii_lowercase().find(p) {
            joined.replace_range(i..i + p.len(), "");
        }
    }
    words = joined.split_whitespace().collect();
    words.join(" ").trim_end_matches(['.', ',', '!', ';', ':']).trim().to_string()
}

/// Phrases that mean "turn this into plan steps and hand each to a worker".
const FAN_OUT: &[&str] = &["for sub agents", "for sub-agents", "for subagents", "with sub agents", "with sub-agents", "with subagents", "to sub agents", "to sub-agents", "to subagents", "using sub agents", "using sub-agents", "split this up", "split it up", "split the work", "hand out the steps", "hand out steps", "fan it out", "fan this out", "fan out", "one agent per step", "one worker per step", "in parallel steps"];

/// Hard-coded fan-out intent (no model involved).
pub fn is_fan_out(text: &str) -> bool {
    let t = text.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    FAN_OUT.iter().any(|p| t.contains(p))
}

/// Path-like tokens in a text: backticked, or with a `/` or a file extension.
pub fn find_paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |p: &str| {
        let p = p.trim_matches(|c: char| "`'\"()[]<>,;:!?".contains(c)).trim_end_matches('.').trim_start_matches("./");
        let ext_ok = p.rsplit_once('.').is_some_and(|(a, e)| (a.len() >= 2 || a.contains('/')) && (1..=6).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()));
        let ok = !p.is_empty() && !p.contains("://") && !p.starts_with('@') && !p.contains(char::is_whitespace) && (ext_ok || (p.contains('/') && !p.ends_with('/')));
        if ok && !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    };
    let mut rest = text;
    while let Some(a) = rest.find('`') {
        let Some(b) = rest[a + 1..].find('`') else { break };
        push(&rest[a + 1..a + 1 + b]);
        rest = &rest[a + b + 2..];
    }
    for w in text.split_whitespace().filter(|w| !w.contains('`')) {
        push(w);
    }
    out
}

/// One unit of work found in a draft (a top-level list item or a `##` section).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftItem {
    /// One line, for a step title.
    pub title: String,
    /// The whole item with its sub-lines.
    pub text: String,
    /// The first file the item names, if any.
    pub file: Option<String>,
}

fn list_marker(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for m in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some(r);
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let r = &t[digits..];
        if let Some(r) = r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")) {
            return Some(r);
        }
    }
    None
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn item_of(lines: &[&str]) -> DraftItem {
    let first = lines[0].trim();
    let first = list_marker(first).unwrap_or(first).trim_start_matches('#').trim();
    let title: String = first.replace("**", "").chars().take(160).collect();
    let text = lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n").trim().to_string();
    let file = find_paths(&text).into_iter().next();
    DraftItem { title, text, file }
}

/// Work items in a Markdown draft: the top-level list items (with their
/// sub-lines); when there are none, the `##`/`###` sections.
pub fn draft_items(markdown: &str) -> Vec<DraftItem> {
    let lines: Vec<&str> = markdown.lines().collect();
    let top = lines.iter().filter(|l| list_marker(l).is_some()).map(|l| indent(l)).min();
    let mut items = Vec::new();
    if let Some(top) = top {
        let mut cur: Vec<&str> = Vec::new();
        for l in &lines {
            let is_top = list_marker(l).is_some() && indent(l) == top;
            if is_top {
                if !cur.is_empty() {
                    items.push(item_of(&cur));
                }
                cur = vec![l];
            } else if !cur.is_empty() {
                if l.trim_start().starts_with('#') || (l.trim().is_empty() && cur.last().is_some_and(|x| x.trim().is_empty())) {
                    items.push(item_of(&cur));
                    cur.clear();
                } else if indent(l) > top || l.trim().is_empty() {
                    cur.push(l);
                } else {
                    items.push(item_of(&cur));
                    cur.clear();
                }
            }
        }
        if !cur.is_empty() {
            items.push(item_of(&cur));
        }
    } else {
        let mut cur: Vec<&str> = Vec::new();
        for l in &lines {
            if l.starts_with("## ") || l.starts_with("### ") {
                if !cur.is_empty() {
                    items.push(item_of(&cur));
                }
                cur = vec![l];
            } else if !cur.is_empty() {
                cur.push(l);
            }
        }
        if !cur.is_empty() {
            items.push(item_of(&cur));
        }
    }
    items.retain(|i| !i.title.is_empty());
    items
}

/// The draft's title: its first `#` heading, else its first line.
pub fn draft_title(markdown: &str) -> Option<String> {
    let first = markdown.lines().find(|l| l.trim_start().starts_with("# ")).or_else(|| markdown.lines().find(|l| !l.trim().is_empty()))?;
    let t = first.trim().trim_start_matches('#').trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Fixed "do not" lines for every hand-off.
pub fn standard_do_not(read_only: bool) -> Vec<String> {
    let mut v = vec![
        "Do not act on the request's wording alone; work from the goal and the referenced files above.".to_string(),
        "Do not treat a draft as approved, and do not apply or overwrite it unless the task says so.".to_string(),
        "Do not start work outside your part, and do not run commands the task does not need.".to_string(),
        "Do not flash devices, spend money or delete files.".to_string(),
    ];
    if read_only {
        v.push("Do not edit any file: this is a read-only task.".into());
    }
    v
}

pub const STANDARD_RETURN: &str = "A short report: what you did for your part, what you found (cite `path:line`), and anything you could not do and why. Keep it under 300 words.";

/// The work order for a direct hand-off (`@agent …` or the picker).
/// `refs` are the files the thread points at (drafts first); the request's
/// own words become the goal only when there is nothing else to go on, and
/// even then with the full template around them.
pub fn for_request(request: &str, refs: &[Artifact], read_only: bool) -> WorkOrder {
    let ask = strip_request(request);
    let ask = if ask.is_empty() { request.trim().to_string() } else { ask };
    let main = refs.first();
    let goal = match main {
        Some(a) => {
            let what = draft_title(&a.text).map(|t| format!(" (\"{t}\")")).unwrap_or_default();
            format!("The user asks: \"{ask}\". This refers to {}{what}{}.", a.path, if a.draft { ", a draft another model wrote earlier in this conversation" } else { "" })
        }
        None => format!("The user asks: \"{ask}\"."),
    };
    let mut todo = Vec::new();
    if let Some(a) = main {
        let items = draft_items(&a.text);
        if items.is_empty() {
            todo.push(format!("Read {} and carry out what it describes, as the user asked.", a.path));
        } else {
            todo.push(format!("Work through the {} items of {} in order:", items.len(), a.path));
            for it in items {
                todo.push(match &it.file {
                    Some(f) => format!("{} (file: {f})", it.title),
                    None => it.title.clone(),
                });
            }
        }
    } else {
        todo.push("Do what the user asks, using the conversation for context.".into());
    }
    todo.push("Report back as described under Return.".into());
    WorkOrder { goal, item: None, refs: refs.to_vec(), todo, do_not: standard_do_not(read_only), returns: STANDARD_RETURN.into() }
}

/// The worker a mention names (`@gemini` → `antigravity`), from a fixed table.
pub fn mention_worker(text: &str) -> Option<String> {
    for w in text.split_whitespace() {
        let Some(m) = w.strip_prefix('@') else { continue };
        let m = m.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_ascii_lowercase();
        let (head, model) = m.split_once(':').map(|(h, x)| (h.to_string(), Some(x.to_string()))).unwrap_or((m.clone(), None));
        let agent = match head.as_str() {
            "gemini" | "agy" | "antigravity" => "antigravity",
            "claude" | "claude-code" => "claude-code",
            "codex" => "codex",
            _ => continue,
        };
        return Some(match model {
            Some(x) if !x.is_empty() => format!("{agent}:{x}"),
            _ => agent.to_string(),
        });
    }
    None
}

/// A staged audit draft with three items (tests).
#[cfg(test)]
pub(crate) const AUDIT: &str = "# Local audit plan\n\nAudit the project before release.\n\n1. Check `src/main.cpp` for unchecked buffer writes\n   - look at the serial parser\n2. Review src/config.h for hard-coded secrets\n3. Verify that platformio.ini pins the toolchain version\n";

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn fan_out_phrases_are_an_intent() {
        for t in ["run the audit @gemini for sub agents", "Split this up please", "hand out the steps to @claude", "do it with sub-agents", "fan out"] {
            assert!(is_fan_out(t), "{t}");
        }
        for t in ["run the audit @gemini", "what is a sub agent?", "split the difference"] {
            assert!(!is_fan_out(t), "{t}");
        }
        assert_eq!(strip_request("run the audit @gemini for sub agents"), "run the audit");
        assert_eq!(mention_worker("run the audit @gemini for sub agents").as_deref(), Some("antigravity"));
        assert_eq!(mention_worker("ask @claude:opus, please").as_deref(), Some("claude-code:opus"));
        assert_eq!(mention_worker("mail me@x.org @local"), None);
    }

    #[test]
    fn draft_items_and_paths() {
        let items = draft_items(AUDIT);
        assert_eq!(items.len(), 3, "{items:#?}");
        assert_eq!(items[0].file.as_deref(), Some("src/main.cpp"));
        assert!(items[0].text.contains("serial parser"), "sub-lines stay with their item");
        assert_eq!(items[1].file.as_deref(), Some("src/config.h"));
        assert_eq!(items[2].file.as_deref(), Some("platformio.ini"));
        assert_eq!(draft_title(AUDIT).as_deref(), Some("Local audit plan"));
        let sections = draft_items("# T\n## Part one\ntext about a.rs\n## Part two\nmore\n");
        assert_eq!(sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), vec!["Part one", "Part two"]);
        assert_eq!(find_paths("see https://x.io/a.html and `notes/a b.md`, v1.2, e.g. Cargo.toml"), vec!["Cargo.toml"]);
    }

    #[test]
    fn a_direct_hand_off_is_never_the_raw_sentence() {
        let refs = vec![Artifact { path: "local-audit.md".into(), text: AUDIT.into(), draft: true }];
        let o = for_request("run the audit @gemini", &refs, true);
        let text = render(&o);
        assert_ne!(text.trim(), "run the audit @gemini");
        for s in ["## Goal", "## Referenced files", DRAFT_MARK, "## What to do", "## Do not", "## Return", "src/config.h", "read-only"] {
            assert!(text.contains(s), "{s} missing:\n{text}");
        }
        let pos = |s: &str| text.find(s).unwrap();
        assert!(pos("## Goal") < pos("## Referenced files") && pos("## What to do") < pos("## Do not") && pos("## Do not") < pos("## Return"));
        // Same template with nothing to refer to.
        let bare = render(&for_request("explain the build", &[], false));
        assert!(bare.contains("## Goal") && bare.contains("## Return") && !bare.contains("## Referenced files"));
    }
}

