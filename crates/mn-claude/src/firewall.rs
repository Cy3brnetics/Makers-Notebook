//! Self-hosting roadmap S6: the privacy firewall for agent runs.
//!
//! The app's own MCP tools go through `mn_privacy::Policy`. A Claude Code
//! run has its own file tools (Read, Grep, Glob, Edit, Write), so the same
//! policy is translated into Claude Code permission rules here and handed
//! to the run as `--settings {"permissions":{"deny":[…]}}`.
//!
//! Rule syntax (checked against `claude` 2.1.326: Read, Grep and Glob all
//! honour it): `Read(./glob)` is relative to the run's working directory
//! (the project root), `Read(//abs/glob)` is absolute, `Read(~/glob)` is
//! under the home folder; globs follow gitignore rules, so `**/name`
//! matches at any depth including the root. `Edit(…)` covers every tool
//! that writes a file.
//!
//! What cannot be translated, and is said so in the UI:
//! - a shell command the user allows or approves can read anything;
//! - the content scan (secret masking inside otherwise visible files);
//! - case-insensitive matching of the built-in secret patterns.
//!
//! A whitelist ("only these globs") has no direct form as a deny rule, and
//! an `#encrypted` note is known by its content, so [`scan`] walks the
//! project and names the paths; folders with nothing allowed in them
//! become one `dir/**` rule.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

/// Denied in every run, whatever the project's policy says (on top of
/// `mn_privacy::HARD_DENY`, so this set survives a change there).
pub const ALWAYS: [&str; 8] = ["**/.env*", "**/*.pem", "**/*.key", "**/id_rsa*", "**/id_dsa*", "**/id_ecdsa*", "**/id_ed25519*", ".maker/cache/**"];

/// The app's own records inside the project: readable, never writable by a run.
pub const WRITE_PROTECTED: [&str; 4] = [".git/**", ".maker/ai/tool_audit.jsonl", ".maker/ai/agent_runs.jsonl", ".maker/ai/usage.jsonl"];

/// Secrets in the home folder (a run may read outside the project).
pub const HOME: [&str; 7] = ["~/.ssh/**", "~/.aws/**", "~/.gnupg/**", "~/.netrc", "~/.npmrc", "~/.git-credentials", "~/.config/gh/**"];

/// Paths named one by one (whitelist, encrypted notes) before giving up.
pub const MAX_PATHS: usize = 600;
/// Directory entries one scan may look at.
pub const MAX_VISITED: usize = 150_000;
/// Largest note read to look for the `#encrypted` tag.
const MAX_NOTE: u64 = 1 << 20;
const NOTE_EXTENSIONS: [&str; 4] = ["md", "markdown", "txt", "mdx"];

/// The parts of the project's `ai` config a run's rules are made from: the
/// same keys `mn_privacy::Policy::from_ai_config` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub whitelist: Vec<String>,
    pub blacklist: Vec<String>,
    pub local_only: Vec<String>,
    pub cloud_allowed: bool,
}

impl Default for Source {
    fn default() -> Self {
        Self { whitelist: Vec::new(), blacklist: Vec::new(), local_only: Vec::new(), cloud_allowed: true }
    }
}

impl Source {
    pub fn from_ai_config(ai: Option<&Value>) -> Self {
        let cb = ai.and_then(|a| a.get("context_boundary"));
        let list = |key: &str| -> Vec<String> {
            cb.and_then(|c| c.get(key))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(|s| s.trim().trim_start_matches("./").to_string()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default()
        };
        Self {
            whitelist: list("whitelist"),
            blacklist: list("blacklist"),
            local_only: list("local_only"),
            cloud_allowed: ai.and_then(|a| a.get("cloud_allowed")).and_then(Value::as_bool).unwrap_or(true),
        }
    }

    /// True when the whitelist lets everything through (absent, or `**`).
    pub fn allows_all(&self) -> bool {
        self.whitelist.is_empty() || self.whitelist.iter().any(|g| g == "**" || g == "**/*")
    }
}

/// What a walk of the project found that the globs alone cannot say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// Files and `dir/**` folders outside the whitelist (gitignore-escaped).
    pub outside: Vec<String>,
    /// Notes tagged `#encrypted` (gitignore-escaped paths).
    pub encrypted: Vec<String>,
    /// The walk stopped early: more paths than [`MAX_PATHS`], or a tree
    /// larger than [`MAX_VISITED`]. The lists are not complete.
    pub incomplete: bool,
}

fn glob_set(globs: &[String]) -> Option<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for g in globs {
        b.add(GlobBuilder::new(g).literal_separator(true).build().ok()?);
    }
    b.build().ok()
}

/// Where a whitelist glob can match: under its leading components that
/// hold no wildcard, and (without `**`) no deeper than it has components.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reach {
    prefix: Vec<String>,
    /// Most components a folder holding a match can have.
    max_depth: Option<usize>,
}

fn reach(glob: &str) -> Reach {
    let parts: Vec<&str> = glob.split('/').collect();
    let dirs = parts.len().saturating_sub(1);
    Reach {
        prefix: parts.iter().take(dirs).take_while(|p| !p.contains(['*', '?', '[', '{'])).map(|p| p.to_string()).collect(),
        max_depth: (!parts.iter().any(|p| p.contains("**"))).then_some(dirs),
    }
}

/// A path as a literal gitignore pattern.
pub fn escape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | '!' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Walk `root` for what the globs cannot express. `excludes` are folder
/// names skipped at any depth when looking for notes (build output); the
/// whitelist is applied to everything, since a run can read those too.
pub fn scan(root: &Path, src: &Source, excludes: &[&str]) -> Scan {
    let mut out = Scan::default();
    let allow = if src.allows_all() { None } else { glob_set(&src.whitelist) };
    let reach: Vec<Reach> = src.whitelist.iter().map(|g| reach(g)).collect();
    walk(root, "", &mut Walk { allow: allow.as_ref(), reach: &reach, excludes, visited: 0, named: 0, out: &mut out });
    out.outside.sort();
    out.encrypted.sort();
    out
}

struct Walk<'a> {
    allow: Option<&'a GlobSet>,
    reach: &'a [Reach],
    excludes: &'a [&'a str],
    visited: usize,
    /// Paths named so far, including ones a parent may still fold into one rule.
    named: usize,
    out: &'a mut Scan,
}

/// True when a whitelist glob could match something inside folder `rel`.
fn reachable(reach: &[Reach], rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    reach.iter().any(|r| r.max_depth.is_none_or(|d| parts.len() <= d) && r.prefix.iter().zip(&parts).all(|(a, b)| a == b))
}

fn encrypted(path: &Path, size: u64) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    size <= MAX_NOTE && NOTE_EXTENSIONS.contains(&ext.as_str()) && std::fs::read(path).is_ok_and(|b| mn_privacy::has_encrypted_tag(&String::from_utf8_lossy(&b)))
}

/// Returns true when at least one file under `dir` is inside the whitelist
/// (always, without a whitelist).
fn walk(dir: &Path, rel: &str, w: &mut Walk) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return w.allow.is_none() };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut any_allowed = false;
    // Held back until the folder is known not to be denied as a whole.
    let (mut outside, mut notes) = (Vec::new(), Vec::new());
    for e in entries {
        w.visited += 1;
        if w.out.incomplete || w.visited > MAX_VISITED || w.named > MAX_PATHS {
            // What was found so far still holds; nothing above folds it away.
            w.out.incomplete = true;
            any_allowed = true;
            break;
        }
        let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
        let Ok(ft) = e.file_type() else { continue };
        let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if ft.is_dir() {
            if name == ".git" || child == ".maker/cache" {
                continue; // denied by the fixed rules
            }
            match w.allow {
                Some(_) if !reachable(w.reach, &child) => {
                    outside.push(format!("{}/**", escape(&child)));
                    w.named += 1;
                }
                // Build output: not searched for notes.
                None if w.excludes.contains(&name.as_str()) => {}
                _ => {
                    if walk(&e.path(), &child, w) {
                        any_allowed = true;
                    } else {
                        outside.push(format!("{}/**", escape(&child)));
                        w.named += 1;
                    }
                }
            }
        } else if ft.is_file() || ft.is_symlink() {
            match w.allow {
                Some(a) if !a.is_match(&child) => {
                    outside.push(escape(&child));
                    w.named += 1;
                }
                _ => {
                    any_allowed = true;
                    if ft.is_file() && e.metadata().is_ok_and(|m| encrypted(&e.path(), m.len())) {
                        notes.push(escape(&child));
                        w.named += 1;
                    }
                }
            }
        }
    }
    if any_allowed || rel.is_empty() || w.allow.is_none() {
        w.out.outside.append(&mut outside);
        w.out.encrypted.append(&mut notes);
        true
    } else {
        // Nothing allowed in here: the caller denies the folder as a whole.
        w.named -= outside.len() + notes.len();
        false
    }
}

/// One reason things are hidden, with its patterns as shown in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    pub id: String,
    pub title: String,
    /// Patterns as they appear inside `Read(…)`.
    pub patterns: Vec<String>,
    /// Hidden from Read, Grep and Glob.
    pub read: bool,
    /// Protected from Edit and Write.
    pub edit: bool,
}

/// The rules of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Firewall {
    pub groups: Vec<Group>,
    /// Limits the user should know about.
    pub notes: Vec<String>,
    /// Why runs are refused in this project, when they are.
    pub blocked: Option<String>,
    /// One line: what is hidden.
    pub summary: String,
    /// Number of deny rules handed to Claude Code.
    pub rules: usize,
}

/// A policy glob as a rule pattern relative to the project root. Like the
/// policy's deny rules it applies at any depth, and `dir/` means the tree.
fn deny_pattern(glob: &str) -> Option<String> {
    let g = glob.trim().trim_start_matches("./");
    if g.is_empty() || g.chars().any(char::is_control) {
        return None;
    }
    let g = match g.strip_suffix('/') {
        Some(d) => format!("{d}/**"),
        None => g.to_string(),
    };
    Some(match g.strip_prefix('/') {
        Some(anchored) => format!("./{anchored}"),
        None if g.starts_with("**/") => format!("./{g}"),
        None => format!("./**/{g}"),
    })
}

fn dedupe(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in v {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// A folder as an absolute rule pattern (`//abs/dir/**`), when it can be one.
fn abs_pattern(dir: &Path) -> Option<String> {
    let s = dir.to_str()?.replace('\\', "/");
    (s.starts_with('/') && !s.chars().any(char::is_control)).then(|| format!("/{}/**", escape(s.trim_end_matches('/'))))
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Put the rules together. `private_dirs` are folders outside the project
/// a run must not read (the app's data folder: settings, snapshots, tokens).
pub fn build(src: &Source, scan: &Scan, private_dirs: &[&Path]) -> Firewall {
    let mut groups = Vec::new();
    let mut secrets: Vec<String> = Vec::new();
    for g in ALWAYS.iter().chain(mn_privacy::HARD_DENY) {
        // `x` next to `**/x` adds nothing; `.maker/cache` goes with the app's own files.
        if g.starts_with(".maker/cache") || (!g.starts_with("**/") && mn_privacy::HARD_DENY.contains(&format!("**/{g}").as_str())) {
            continue;
        }
        secrets.push(format!("./{g}"));
    }
    secrets.extend(HOME.map(String::from));
    groups.push(Group { id: "secrets".into(), title: "Secrets, keys and credentials (always)".into(), patterns: dedupe(secrets), read: true, edit: true });

    let mut own = vec!["./.maker/cache/**".to_string()];
    own.extend(private_dirs.iter().filter_map(|d| abs_pattern(d)));
    groups.push(Group { id: "app".into(), title: "The app's own files: run baselines, search index, snapshots, settings (always)".into(), patterns: dedupe(own), read: true, edit: true });
    groups.push(Group {
        id: "protected".into(),
        title: "Readable but never written by a run: version-control internals and the audit logs (always)".into(),
        patterns: WRITE_PROTECTED.iter().map(|p| format!("./{p}")).collect(),
        read: false,
        edit: true,
    });

    let project = dedupe(src.blacklist.iter().filter_map(|g| deny_pattern(g)).collect());
    let local = dedupe(src.local_only.iter().filter_map(|g| deny_pattern(g)).collect());
    let rel = |v: &[String]| -> Vec<String> { v.iter().map(|p| format!("./{p}")).collect() };
    let (n_project, n_local, n_outside, n_notes) = (project.len(), local.len(), scan.outside.len(), scan.encrypted.len());
    if n_project > 0 {
        groups.push(Group { id: "blacklist".into(), title: "Hidden by this project's AI settings (blacklist)".into(), patterns: project, read: true, edit: true });
    }
    if n_local > 0 {
        groups.push(Group { id: "local_only".into(), title: "Marked for local models only; Claude Code is a cloud model".into(), patterns: local, read: true, edit: true });
    }
    if n_outside > 0 {
        groups.push(Group { id: "whitelist".into(), title: "Outside this project's whitelist".into(), patterns: rel(&scan.outside), read: true, edit: true });
    }
    if n_notes > 0 {
        groups.push(Group { id: "encrypted".into(), title: "Notes tagged #encrypted".into(), patterns: rel(&scan.encrypted), read: true, edit: true });
    }

    let mut notes = Vec::new();
    if scan.incomplete {
        notes.push(if src.allows_all() {
            "The project is too large to look through every note for the #encrypted tag; some tagged notes may be readable.".to_string()
        } else {
            "The whitelist could not be turned into rules completely (too many paths outside it); some files outside the whitelist may be readable. A blacklist of the folders to hide is enforced exactly.".to_string()
        });
    }
    if !src.allows_all() {
        notes.push("Files created outside the whitelist after the run starts are not covered.".to_string());
    }

    let mut parts = vec!["secrets, keys and credentials".to_string(), "the app's own files".to_string()];
    if n_project > 0 {
        parts.push(count(n_project, "project rule", "project rules"));
    }
    if n_local > 0 {
        parts.push(count(n_local, "local-only rule", "local-only rules"));
    }
    if n_outside > 0 {
        parts.push(format!("{} outside the whitelist", count(n_outside, "path", "paths")));
    }
    if n_notes > 0 {
        parts.push(count(n_notes, "encrypted note", "encrypted notes"));
    }
    let blocked = if !src.cloud_allowed {
        Some("This project's AI settings turn cloud models off (ai.cloud_allowed is false). Claude Code is a cloud model, so it does not run here.".to_string())
    } else if !src.allows_all() && glob_set(&src.whitelist).is_none() {
        // Fail closed, as the app's own tools do when the policy does not compile.
        Some("This project's AI whitelist holds a pattern that is not a valid glob, so it cannot be enforced. Correct it in Settings (AI, Privacy) before starting a run.".to_string())
    } else {
        None
    };
    let mut fw = Firewall { groups, notes, blocked, summary: String::new(), rules: 0 };
    fw.rules = fw.deny_rules().len();
    fw.summary = format!("Hidden from the agent: {}", parts.join("; "));
    fw
}

impl Firewall {
    /// Every deny rule, in group order.
    pub fn deny_rules(&self) -> Vec<String> {
        let mut out = Vec::new();
        for g in &self.groups {
            for p in &g.patterns {
                if g.read {
                    out.push(format!("Read({p})"));
                }
                if g.edit {
                    out.push(format!("Edit({p})"));
                }
            }
        }
        out
    }

    /// The value of `--settings` (inline JSON or the content of a file).
    pub fn settings_json(&self) -> String {
        json!({ "permissions": { "deny": self.deny_rules() } }).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::testing::write;

    fn rules(src: &Source, scan: &Scan) -> Vec<String> {
        build(src, scan, &[]).deny_rules()
    }

    #[test]
    fn the_always_denied_set_is_there_whatever_the_policy_says() {
        for src in [Source::default(), Source::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["**"], "blacklist": []}})))] {
            let r = rules(&src, &Scan::default());
            for want in [
                "Read(./**/.env*)",
                "Read(./**/*.pem)",
                "Read(./**/*.key)",
                "Read(./**/id_rsa*)",
                "Read(./**/id_ed25519*)",
                "Read(./.maker/cache/**)",
                "Edit(./.maker/cache/**)",
                "Edit(./**/.env*)",
                "Edit(./.git/**)",
                "Edit(./.maker/ai/agent_runs.jsonl)",
                "Read(./**/.git/**)",
                "Read(./.maker/vault/**)",
                "Read(~/.ssh/**)",
            ] {
                assert!(r.contains(&want.to_string()), "{want} missing in {r:?}");
            }
            // The audit log stays readable; only writing is refused.
            assert!(!r.contains(&"Read(./.maker/ai/tool_audit.jsonl)".to_string()));
            // Every built-in secret pattern of the app's own firewall is covered.
            for g in mn_privacy::HARD_DENY {
                assert!(r.iter().any(|x| x == &format!("Read(./{g})") || x == &format!("Read(./**/{g})")), "{g}");
            }
        }
    }

    #[test]
    fn blacklist_and_local_only_globs_apply_at_any_depth() {
        let src = Source::from_ai_config(Some(&json!({
            "cloud_allowed": true,
            "context_boundary": {"blacklist": ["secrets/", "./private/**", "*.csv", "**/dump.sql", "/top-only.txt", "  ", 7], "local_only": ["clients/**"]}
        })));
        let fw = build(&src, &Scan::default(), &[]);
        let group = |id: &str| fw.groups.iter().find(|g| g.id == id).unwrap().patterns.clone();
        assert_eq!(group("blacklist"), ["./**/secrets/**", "./**/private/**", "./**/*.csv", "./**/dump.sql", "./top-only.txt"]);
        assert_eq!(group("local_only"), ["./**/clients/**"]);
        let r = fw.deny_rules();
        assert!(r.contains(&"Read(./**/secrets/**)".to_string()) && r.contains(&"Edit(./**/secrets/**)".to_string()));
        assert_eq!(fw.rules, r.len());
        assert_eq!(fw.summary, "Hidden from the agent: secrets, keys and credentials; the app's own files; 5 project rules; 1 local-only rule");
        assert!(fw.blocked.is_none() && fw.notes.is_empty());
        let v: Value = serde_json::from_str(&fw.settings_json()).unwrap();
        assert_eq!(v["permissions"]["deny"].as_array().unwrap().len(), r.len());
    }

    #[test]
    fn the_app_data_folder_is_denied_by_absolute_path() {
        let fw = build(&Source::default(), &Scan::default(), &[Path::new("/home/u/.local/share/dev.makers [x]/")]);
        let r = fw.deny_rules();
        assert!(r.contains(&"Read(//home/u/.local/share/dev.makers \\[x\\]/**)".to_string()), "{r:?}");
        // A relative folder cannot become an absolute rule.
        assert_eq!(abs_pattern(Path::new("data")), None);
    }

    #[test]
    fn a_project_that_forbids_cloud_models_blocks_runs() {
        let src = Source::from_ai_config(Some(&json!({"cloud_allowed": false})));
        assert!(build(&src, &Scan::default(), &[]).blocked.unwrap().contains("cloud_allowed"));
        assert!(build(&Source::from_ai_config(None), &Scan::default(), &[]).blocked.is_none());
        // A whitelist that does not compile cannot be enforced: no run, rather than no whitelist.
        let broken = Source::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["src/[a-"]}})));
        assert!(build(&broken, &Scan::default(), &[]).blocked.unwrap().contains("not a valid glob"));
    }

    #[test]
    fn a_whitelist_becomes_rules_for_what_is_outside_it() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for f in ["src/a.rs", "src/deep/b.rs", "src/deep/notes.txt", "docs/guide.md", "docs/img/x.png", "target/debug/big", "README.md", "odd [1]/x.txt", ".git/config", ".maker/cache/x"] {
            write(root, f, "x");
        }
        let src = Source::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["src/**/*.rs", "docs/*.md"]}})));
        assert!(!src.allows_all());
        let s = scan(root, &src, &["target"]);
        // Folders no whitelist glob can reach are denied unread; a folder
        // with nothing allowed in it is one rule; files are named.
        assert_eq!(s.outside, [".maker/**", "README.md", "docs/img/**", "odd \\[1\\]/**", "src/deep/notes.txt", "target/**"]);
        assert!(!s.incomplete && s.encrypted.is_empty());
        let fw = build(&src, &s, &[]);
        assert!(fw.deny_rules().contains(&"Read(./src/deep/notes.txt)".to_string()));
        assert!(fw.summary.ends_with("6 paths outside the whitelist"), "{}", fw.summary);
        assert_eq!(fw.notes, ["Files created outside the whitelist after the run starts are not covered."]);
        // The translation agrees with the app's own policy on every file.
        let policy = mn_privacy::Policy::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["src/**/*.rs", "docs/*.md"]}}))).unwrap();
        let denied = glob_set(&s.outside.iter().map(|p| p.replace("\\[", "[[]").replace("\\]", "[]]")).collect::<Vec<_>>()).unwrap();
        for f in ["src/a.rs", "src/deep/b.rs", "src/deep/notes.txt", "docs/guide.md", "docs/img/x.png", "target/debug/big", "README.md", "odd [1]/x.txt"] {
            assert_eq!(policy.permits(f), !denied.is_match(f), "{f}");
        }
    }

    #[test]
    fn an_open_whitelist_needs_no_walk_of_the_tree() {
        assert!(Source::default().allows_all());
        assert!(Source::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["**"]}}))).allows_all());
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a/b.txt", "x");
        assert_eq!(scan(d.path(), &Source::default(), &[]), Scan::default());
    }

    #[test]
    fn encrypted_notes_are_named_and_build_output_is_not_searched() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "notes/plain.md", "# hello\n");
        write(root, "notes/diary.md", "#encrypted\nsecret thoughts\n");
        write(root, "notes/armored.txt", "-----BEGIN MAKER ENCRYPTED NOTE-----\nabc\n");
        write(root, "notes/code.rs", "// #encrypted is only a tag in notes\n");
        write(root, "node_modules/pkg/readme.md", "#encrypted\n");
        let s = scan(root, &Source::default(), &["node_modules"]);
        assert_eq!(s.encrypted, ["notes/armored.txt", "notes/diary.md"]);
        assert!(s.outside.is_empty());
        let fw = build(&Source::default(), &s, &[]);
        assert!(fw.deny_rules().contains(&"Read(./notes/diary.md)".to_string()));
        assert!(fw.summary.ends_with("2 encrypted notes"));
    }

    #[test]
    fn a_scan_that_finds_too_much_says_it_is_incomplete() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..(MAX_PATHS + 20) {
            write(d.path(), &format!("f{i}.txt"), "x");
        }
        write(d.path(), "keep.md", "x");
        let src = Source::from_ai_config(Some(&json!({"context_boundary": {"whitelist": ["*.md"]}})));
        let s = scan(d.path(), &src, &[]);
        assert!(s.incomplete);
        let fw = build(&src, &s, &[]);
        assert!(fw.notes[0].contains("could not be turned into rules completely"), "{:?}", fw.notes);
    }

    #[test]
    fn odd_globs_cannot_break_out_of_a_rule() {
        assert_eq!(deny_pattern("a\nb"), None);
        assert_eq!(deny_pattern("./x/"), Some("./**/x/**".into()));
        assert_eq!(escape("a*b[1]#!.txt"), "a\\*b\\[1\\]\\#\\!.txt");
        // Whatever the glob holds, it stays one JSON string in the settings.
        let src = Source { blacklist: vec!["x\")],\"allow\":[\"Bash".into()], ..Default::default() };
        let v: Value = serde_json::from_str(&build(&src, &Scan::default(), &[]).settings_json()).unwrap();
        assert!(v["permissions"].get("allow").is_none());
    }
}
