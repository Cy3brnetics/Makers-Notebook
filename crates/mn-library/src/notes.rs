//! Notes in the style of Obsidian: templates with `{{placeholders}}`, daily
//! notes, ready-made note systems, and a tag index.

use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteTemplate {
    pub id: String,
    pub title: String,
    pub description: String,
    /// Folder new notes go to, relative to the project.
    pub folder: String,
    /// File-name pattern, without `.md` (placeholders allowed).
    pub name: String,
    pub builtin: bool,
    #[serde(skip)]
    pub body: String,
}

macro_rules! tpl {
    ($id:expr, $title:expr, $desc:expr, $folder:expr, $name:expr) => {
        ($id, $title, $desc, $folder, $name, include_str!(concat!("../data/notes/", $id, ".md")))
    };
}

const BUILTIN: &[(&str, &str, &str, &str, &str, &str)] = &[
    tpl!("daily", "Daily note", "Plan, log and carry-over for one day, linked to yesterday and tomorrow", "notes/daily", "{{date}}"),
    tpl!("build-log", "Build log", "One work session: goal, steps, wiring, result", "notes/logs", "{{date}} {{title}}"),
    tpl!("experiment", "Experiment", "Hypothesis, setup, data table, conclusion", "notes/experiments", "{{title}}"),
    tpl!("part", "Part", "A component: specs, pinout, gotchas, where it's used", "notes/parts", "{{title}}"),
    tpl!("troubleshooting", "Troubleshooting", "Symptom, checks, findings and the fix", "notes/issues", "{{title}}"),
    tpl!("decision", "Decision record", "Context, options, decision and consequences", "notes/decisions", "{{date}} {{title}}"),
    tpl!("meeting", "Meeting", "Agenda, notes, decisions and actions", "notes/meetings", "{{date}} {{title}}"),
    tpl!("idea", "Idea (Zettel)", "One idea per note, with a timestamp id", "notes/ideas", "{{title}}"),
    tpl!("project-hub", "Project hub", "A map of the project: status, links, tag views", "notes", "{{title}}"),
    tpl!("test-plan", "Test plan", "Cases with expected results and sign-off", "notes/tests", "{{title}}"),
    tpl!("print-log", "3D print log", "Printer settings, result and changes", "notes/prints", "{{date}} {{title}}"),
    tpl!("order", "Order", "Parts, quantities, prices and delivery", "notes/orders", "{{date}} {{title}}"),
    tpl!("weekly-review", "Weekly review", "Done, stuck, next week", "notes/weekly", "{{date:YYYY-[W]WW}}"),
];

pub fn builtins() -> Vec<NoteTemplate> {
    BUILTIN
        .iter()
        .map(|(id, title, desc, folder, name, body)| NoteTemplate { id: id.to_string(), title: title.to_string(), description: desc.to_string(), folder: folder.to_string(), name: name.to_string(), builtin: true, body: body.to_string() })
        .collect()
}

/// Folders searched for project templates (`templates/` is Obsidian's usual one).
pub const PROJECT_DIRS: &[&str] = &[".maker/note-templates", "templates"];

pub fn project_templates(root: &Path) -> Vec<NoteTemplate> {
    let mut out = Vec::new();
    for dir in PROJECT_DIRS {
        let Ok(rd) = std::fs::read_dir(root.join(dir)) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
        files.sort();
        for p in files {
            let Ok(body) = std::fs::read_to_string(&p) else { continue };
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let builtin = builtins().into_iter().find(|b| b.id == stem);
            out.push(NoteTemplate {
                id: format!("{dir}/{stem}.md"),
                title: builtin.as_ref().map(|b| b.title.clone()).unwrap_or_else(|| stem.replace(['-', '_'], " ")),
                description: format!("Project template ({dir})"),
                folder: builtin.as_ref().map(|b| b.folder.clone()).unwrap_or_else(|| "notes".into()),
                name: builtin.map(|b| b.name).unwrap_or_else(|| "{{title}}".into()),
                builtin: false,
                body,
            });
        }
    }
    out
}

/// Built-ins, with project copies of the same name taking their place.
pub fn all_templates(root: Option<&Path>) -> Vec<NoteTemplate> {
    let project = root.map(project_templates).unwrap_or_default();
    let mut out: Vec<NoteTemplate> = builtins().into_iter().filter(|b| !project.iter().any(|p| p.id.ends_with(&format!("/{}.md", b.id)))).collect();
    out.extend(project);
    out
}

pub fn find(id: &str, root: Option<&Path>) -> Option<NoteTemplate> {
    all_templates(root).into_iter().find(|t| t.id == id)
}

/// What placeholders expand to.
pub struct Ctx {
    pub title: String,
    pub project: String,
    pub now: DateTime<Local>,
}

impl Ctx {
    pub fn now(title: &str, project: &str) -> Ctx {
        Ctx { title: title.to_string(), project: project.to_string(), now: Local::now() }
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// A moment.js-style date format (the subset Obsidian users use): YYYY YY MMMM MMM MM M DD D
/// dddd ddd HH H hh h mm ss A a WW W, with `[literal]` text.
pub fn format_date<Tz: TimeZone>(t: &DateTime<Tz>, fmt: &str) -> String {
    let mut out = String::new();
    let b = fmt.as_bytes();
    let mut i = 0;
    let tok = |s: &str, i: usize| fmt[i..].starts_with(s);
    while i < b.len() {
        if b[i] == b'[' {
            if let Some(end) = fmt[i + 1..].find(']') {
                out.push_str(&fmt[i + 1..i + 1 + end]);
                i += end + 2;
                continue;
            }
        }
        let (text, n): (String, usize) = if tok("YYYY", i) {
            (format!("{:04}", t.year()), 4)
        } else if tok("YY", i) {
            (format!("{:02}", t.year() % 100), 2)
        } else if tok("MMMM", i) {
            (MONTHS[t.month0() as usize].to_string(), 4)
        } else if tok("MMM", i) {
            (MONTHS[t.month0() as usize][..3].to_string(), 3)
        } else if tok("MM", i) {
            (format!("{:02}", t.month()), 2)
        } else if tok("M", i) {
            (t.month().to_string(), 1)
        } else if tok("DD", i) {
            (format!("{:02}", t.day()), 2)
        } else if tok("D", i) {
            (t.day().to_string(), 1)
        } else if tok("dddd", i) {
            (DAYS[t.weekday().num_days_from_monday() as usize].to_string(), 4)
        } else if tok("ddd", i) {
            (DAYS[t.weekday().num_days_from_monday() as usize][..3].to_string(), 3)
        } else if tok("HH", i) {
            (format!("{:02}", t.hour()), 2)
        } else if tok("H", i) {
            (t.hour().to_string(), 1)
        } else if tok("hh", i) {
            (format!("{:02}", (t.hour() + 11) % 12 + 1), 2)
        } else if tok("h", i) {
            (((t.hour() + 11) % 12 + 1).to_string(), 1)
        } else if tok("mm", i) {
            (format!("{:02}", t.minute()), 2)
        } else if tok("ss", i) {
            (format!("{:02}", t.second()), 2)
        } else if tok("A", i) {
            ((if t.hour() < 12 { "AM" } else { "PM" }).to_string(), 1)
        } else if tok("a", i) {
            ((if t.hour() < 12 { "am" } else { "pm" }).to_string(), 1)
        } else if tok("WW", i) {
            (format!("{:02}", t.iso_week().week()), 2)
        } else if tok("W", i) {
            (t.iso_week().week().to_string(), 1)
        } else {
            let c = fmt[i..].chars().next().unwrap();
            (c.to_string(), c.len_utf8())
        };
        out.push_str(&text);
        i += n;
    }
    out
}

/// Expand `{{title}}`, `{{date}}`, `{{time}}`, `{{date:FMT}}`, `{{time:FMT}}`, `{{project}}`,
/// `{{yesterday}}`, `{{tomorrow}}`; unknown placeholders stay as written. `{{cursor}}` is removed.
pub fn expand(body: &str, ctx: &Ctx) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let inner = after[..j].trim();
        let (key, arg) = inner.split_once(':').map(|(k, a)| (k.trim(), Some(a))).unwrap_or((inner, None));
        let v = match (key.to_ascii_lowercase().as_str(), arg) {
            ("title", _) => Some(ctx.title.clone()),
            ("project", _) => Some(ctx.project.clone()),
            ("date", None) => Some(format_date(&ctx.now, "YYYY-MM-DD")),
            ("time", None) => Some(format_date(&ctx.now, "HH:mm")),
            ("date" | "time", Some(f)) => Some(format_date(&ctx.now, f)),
            ("yesterday", f) => Some(format_date(&(ctx.now - Duration::days(1)), f.unwrap_or("YYYY-MM-DD"))),
            ("tomorrow", f) => Some(format_date(&(ctx.now + Duration::days(1)), f.unwrap_or("YYYY-MM-DD"))),
            ("cursor", _) => Some(String::new()),
            _ => None,
        };
        match v {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..i + 2 + j + 2]),
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    out
}

/// A safe file name (no path separators or reserved characters).
pub fn file_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|#^[]".contains(c) { '-' } else { c }).collect();
    let n = n.trim().trim_matches('.').to_string();
    if n.is_empty() {
        "Untitled".into()
    } else {
        n.chars().take(120).collect()
    }
}

fn free(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (2..).map(|i| path.with_file_name(format!("{stem} {i}.md"))).find(|p| !p.exists()).unwrap()
}

fn inside(rel: &str) -> Result<(), String> {
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("the folder must be inside the project".into());
    }
    Ok(())
}

/// Create a note from a template. Returns the new path (relative) and whether it already existed
/// (daily-style names that already exist are opened, not duplicated).
pub fn create(root: &Path, t: &NoteTemplate, title: &str, folder: Option<&str>, ctx: &Ctx) -> Result<(String, bool), String> {
    let folder = folder.filter(|f| !f.trim().is_empty()).unwrap_or(&t.folder);
    inside(folder)?;
    let title = if title.trim().is_empty() { t.title.clone() } else { title.trim().to_string() };
    let ctx = Ctx { title: title.clone(), project: ctx.project.clone(), now: ctx.now };
    let name = file_name(&expand(&t.name, &ctx));
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("{name}.md"));
    let dated_only = !t.name.contains("{{title}}");
    if target.exists() && dated_only {
        return Ok((rel(root, &target), true));
    }
    let target = free(&target);
    std::fs::write(&target, expand(&t.body, &ctx)).map_err(|e| e.to_string())?;
    Ok((rel(root, &target), false))
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

// ------------------------------------------------------------------ note systems

#[derive(Debug, Clone, Serialize)]
pub struct Framework {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// What it creates, for the confirmation.
    pub creates: Vec<String>,
}

fn framework_files(id: &str) -> Option<Vec<(String, String)>> {
    let folder_note = |title: &str, text: &str| format!("# {title}\n\n{text}\n");
    let tpl_copy = |ids: &[&str]| -> Vec<(String, String)> { builtins().into_iter().filter(|b| ids.contains(&b.id.as_str())).map(|b| (format!(".maker/note-templates/{}.md", b.id), b.body)).collect() };
    let mut files: Vec<(String, String)> = match id {
        "lab-notebook" => vec![
            ("notes/index.md".into(), "---\ntags: [hub]\n---\n# {{project}} lab notebook\n\n> [!abstract] How this notebook works\n> Daily notes are the timeline. Anything worth keeping gets its own note and a link from the day it happened.\n\n- **Today:** use *Daily note* (Ctrl+K -)\n- [[notes/experiments/README|Experiments]]: hypothesis → data → conclusion\n- [[notes/parts/README|Parts]]: one note per component you use\n- [[notes/decisions/README|Decisions]]: why things are the way they are\n- [[notes/logs/README|Build logs]]: what happened at the bench\n\n## Open questions\n- \n".into()),
            ("notes/daily/README.md".into(), folder_note("Daily notes", "One note per day, named YYYY-MM-DD. Open today's with Ctrl+K -.")),
            ("notes/experiments/README.md".into(), folder_note("Experiments", "Use the Experiment template: a hypothesis, a setup, a data table and a conclusion.")),
            ("notes/parts/README.md".into(), folder_note("Parts", "One note per part: key specs, pinout, gotchas and where you used it. Tag them `#part`.")),
            ("notes/decisions/README.md".into(), folder_note("Decisions", "Decision records: context, options, the choice and its consequences.")),
            ("notes/logs/README.md".into(), folder_note("Build logs", "What happened in each work session, so you can pick up where you left off.")),
        ],
        "para" => vec![
            ("notes/index.md".into(), "---\ntags: [hub]\n---\n# {{project}}\n\nPARA: everything lives in one of four places, by how actionable it is.\n\n1. [[notes/1 Projects/README|Projects]]: things with a goal and an end\n2. [[notes/2 Areas/README|Areas]]: ongoing responsibilities with a standard to keep\n3. [[notes/3 Resources/README|Resources]]: topics of interest and reference\n4. [[notes/4 Archive/README|Archive]]: inactive items from the other three\n".into()),
            ("notes/1 Projects/README.md".into(), folder_note("Projects", "Short-term efforts with a goal and a deadline. Start each with the Project hub template.")),
            ("notes/2 Areas/README.md".into(), folder_note("Areas", "Ongoing responsibilities: the workshop, the 3D printer, the home lab.")),
            ("notes/3 Resources/README.md".into(), folder_note("Resources", "Reference material: datasheets summaries, techniques, suppliers.")),
            ("notes/4 Archive/README.md".into(), folder_note("Archive", "Finished or paused projects and anything no longer active.")),
        ],
        "zettelkasten" => vec![
            ("notes/index.md".into(), "---\ntags: [hub]\n---\n# {{project}} slip box\n\n- [[notes/inbox/README|Inbox]]: quick captures, process them daily\n- [[notes/literature/README|Literature notes]]: what a source says, in your words\n- [[notes/zettel/README|Permanent notes]]: one idea per note, linked to others\n\nEntry points into the web of notes:\n- \n".into()),
            ("notes/inbox/README.md".into(), folder_note("Inbox", "Capture fast, sort later. Empty it into literature or permanent notes.")),
            ("notes/literature/README.md".into(), folder_note("Literature notes", "Short notes on a source (datasheet, article, video), with a link to it.")),
            ("notes/zettel/README.md".into(), folder_note("Permanent notes", "One idea per note, written to be understood later, linked to related ideas. Use the Idea template (it adds a timestamp id).")),
        ],
        _ => return None,
    };
    files.extend(tpl_copy(match id {
        "lab-notebook" => &["daily", "experiment", "part", "decision", "build-log", "troubleshooting"],
        "para" => &["daily", "project-hub", "meeting", "weekly-review"],
        _ => &["daily", "idea"],
    }));
    Some(files)
}

pub fn frameworks() -> Vec<Framework> {
    [
        ("lab-notebook", "Lab notebook", "For making things: daily notes as the timeline, plus experiments, parts, decisions and build logs."),
        ("para", "PARA", "Projects, Areas, Resources, Archive: organise by how actionable things are."),
        ("zettelkasten", "Zettelkasten", "A slip box: inbox, literature notes and linked permanent notes, one idea each."),
    ]
    .into_iter()
    .map(|(id, title, description)| Framework { id, title, description, creates: framework_files(id).unwrap_or_default().into_iter().map(|(p, _)| p).collect() })
    .collect()
}

/// Create the system's folders, index notes and template copies. Never overwrites; returns what was created.
pub fn apply_framework(root: &Path, id: &str, ctx: &Ctx) -> Result<Vec<String>, String> {
    let files = framework_files(id).ok_or("unknown note system")?;
    let mut created = Vec::new();
    for (rel_path, body) in files {
        let p = root.join(&rel_path);
        if p.exists() {
            continue;
        }
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let body = if rel_path.starts_with(".maker/note-templates/") { body } else { expand(&body, ctx) };
        std::fs::write(&p, body).map_err(|e| e.to_string())?;
        created.push(rel_path);
    }
    Ok(created)
}

// ------------------------------------------------------------------ tags

/// `#tags` in a note (outside code) and in its frontmatter `tags:`, with 1-based lines.
pub fn tags(text: &str) -> Vec<(String, usize)> {
    use std::sync::LazyLock;
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?:^|[\s(\[,])#([A-Za-z_][\w/-]*)").unwrap());
    let mut out = Vec::new();
    let mut in_code = false;
    let mut lines = text.lines().enumerate().peekable();
    // Frontmatter
    if text.starts_with("---\n") || text.starts_with("---\r\n") {
        lines.next();
        let mut in_tags = false;
        for (n, l) in lines.by_ref() {
            let t = l.trim();
            if t == "---" {
                break;
            }
            if let Some(v) = t.strip_prefix("tags:").or_else(|| t.strip_prefix("tag:")) {
                in_tags = v.trim().is_empty();
                for tag in v.trim().trim_matches(['[', ']']).split(',') {
                    let tag = tag.trim().trim_matches(['"', '\'']).trim_start_matches('#');
                    if !tag.is_empty() {
                        out.push((tag.to_string(), n + 1));
                    }
                }
            } else if in_tags && t.starts_with("- ") {
                let tag = t[2..].trim().trim_matches(['"', '\'']).trim_start_matches('#');
                if !tag.is_empty() {
                    out.push((tag.to_string(), n + 1));
                }
            } else {
                in_tags = false;
            }
        }
    }
    for (n, l) in lines {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || l.starts_with("    ") || l.starts_with('\t') {
            continue;
        }
        // Drop inline code spans.
        let mut clean = String::new();
        let mut code = false;
        for c in l.chars() {
            if c == '`' {
                code = !code;
            } else if !code {
                clean.push(c);
            }
        }
        for c in TAG.captures_iter(&clean) {
            let tag = c[1].trim_end_matches(['/', '-']).to_string();
            if !tag.chars().all(|ch| ch.is_ascii_digit() || ch == '_') {
                out.push((tag, n + 1));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx { title: "Motor driver test".into(), project: "Line follower".into(), now: Local.with_ymd_and_hms(2026, 11, 18, 9, 5, 7).unwrap() }
    }

    #[test]
    fn expands_placeholders_and_dates() {
        let c = ctx();
        assert_eq!(expand("# {{title}} ({{project}})", &c), "# Motor driver test (Line follower)");
        assert_eq!(expand("{{date}} {{time}}", &c), "2026-11-18 09:05");
        assert_eq!(expand("{{date:dddd D MMMM YYYY}}", &c), "Wednesday 18 November 2026");
        assert_eq!(expand("{{date:YYYY-[W]WW}} {{date:ddd h:mm A}}", &c), "2026-W47 Wed 9:05 AM");
        assert_eq!(expand("[[{{yesterday}}]] [[{{tomorrow}}]]", &c), "[[2026-11-17]] [[2026-11-19]]");
        assert_eq!(expand("{{date:YYYYMMDDHHmm}}", &c), "202611180905");
        assert_eq!(expand("keep {{unknown}} and {{cursor}}x {{", &c), "keep {{unknown}} and x {{");
        assert_eq!(file_name("a/b: c?"), "a-b- c-");
    }

    #[test]
    fn creates_notes_and_daily_notes() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx();
        let daily = builtins().into_iter().find(|t| t.id == "daily").unwrap();
        let (p, existed) = create(d.path(), &daily, "", None, &c).unwrap();
        assert_eq!((p.as_str(), existed), ("notes/daily/2026-11-18.md", false));
        let text = std::fs::read_to_string(d.path().join(&p)).unwrap();
        assert!(text.contains("# Wednesday 18 November 2026") && text.contains("[[2026-11-17]]") && text.contains("- 09:05"));
        assert_eq!(create(d.path(), &daily, "", None, &c).unwrap(), (p.clone(), true), "today's note is reused");
        let exp = builtins().into_iter().find(|t| t.id == "experiment").unwrap();
        let (a, _) = create(d.path(), &exp, "Motor driver test", None, &c).unwrap();
        let (b, _) = create(d.path(), &exp, "Motor driver test", None, &c).unwrap();
        assert_eq!(a, "notes/experiments/Motor driver test.md");
        assert_eq!(b, "notes/experiments/Motor driver test 2.md", "never overwrites");
        assert!(create(d.path(), &exp, "x", Some("../out"), &c).is_err());
        // a project template overrides the built-in of the same name
        std::fs::create_dir_all(d.path().join(".maker/note-templates")).unwrap();
        std::fs::write(d.path().join(".maker/note-templates/daily.md"), "# my day {{date}}\n").unwrap();
        std::fs::write(d.path().join(".maker/note-templates/bench-check.md"), "# {{title}}\n").unwrap();
        let all = all_templates(Some(d.path()));
        let mine = all.iter().find(|t| t.title == "Daily note").unwrap();
        assert!(!mine.builtin && mine.folder == "notes/daily" && mine.body.starts_with("# my day"));
        assert!(all.iter().any(|t| t.title == "bench check" && t.folder == "notes"));
        assert_eq!(all.iter().filter(|t| t.title == "Daily note").count(), 1);
    }

    #[test]
    fn frameworks_create_without_overwriting() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        std::fs::write(d.path().join("notes/index.md"), "mine").unwrap();
        let created = apply_framework(d.path(), "lab-notebook", &ctx()).unwrap();
        assert!(!created.contains(&"notes/index.md".to_string()));
        assert_eq!(std::fs::read_to_string(d.path().join("notes/index.md")).unwrap(), "mine");
        assert!(created.contains(&"notes/parts/README.md".to_string()));
        assert!(created.contains(&".maker/note-templates/experiment.md".to_string()));
        let copied = std::fs::read_to_string(d.path().join(".maker/note-templates/daily.md")).unwrap();
        assert!(copied.contains("{{date}}"), "template copies keep their placeholders");
        assert!(apply_framework(d.path(), "lab-notebook", &ctx()).unwrap().is_empty(), "second run creates nothing");
        assert_eq!(frameworks().len(), 3);
        let para = apply_framework(d.path(), "para", &ctx()).unwrap();
        assert!(para.iter().any(|p| p == "notes/2 Areas/README.md"));
    }

    #[test]
    fn finds_tags_but_not_headings_code_or_urls() {
        let t = "---\ntags: [daily, \"esp32\"]\naliases:\n  - x\n---\n# Heading\nWorking on #motor-driver and #esp32/i2s today.\n`#notatag` and http://x.org/#anchor\n```\n#include <Wire.h>\n```\n#123 is an issue, #v2 is a tag\n";
        let got: Vec<(String, usize)> = tags(t);
        assert_eq!(got, vec![("daily".into(), 2), ("esp32".into(), 2), ("motor-driver".into(), 7), ("esp32/i2s".into(), 7), ("v2".into(), 12)]);
        let list = tags("---\ntags:\n  - part\n  - '#sensor'\ntitle: x\n---\nbody\n");
        assert_eq!(list, vec![("part".into(), 3), ("sensor".into(), 4)]);
    }
}
