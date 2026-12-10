//! Rename / move a page and rewrite every link to it, across sources;
//! promote a page to a shared wiki. Always planned first (a dry-run diff of
//! every file that would change) and applied only if nothing changed on
//! disk since, and only in sources that allow writes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::hub::{Hub, PageRef, Target};
use crate::links::{splice, Link, LinkKind};
use crate::util::{atomic_write, dir_of, hash, humanize, is_md, link_encode, name_key, relative, safe_rel, stem, strip_md};
use crate::{Error, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameRequest {
    pub from: PageRef,
    /// New location; `source` may differ (a move to another wiki).
    pub to: PageRef,
    /// Also rewrite the page's `# H1` when it equals the old name.
    #[serde(default)]
    pub retitle: bool,
    /// Leave a stub page at the old path pointing to the new one.
    #[serde(default)]
    pub leave_stub: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromoteMode {
    /// Move to the shared wiki, rewrite links, leave a stub behind.
    #[default]
    Move,
    /// Copy to the shared wiki; the original gets a "Shared copy" link.
    Copy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoteRequest {
    pub page: PageRef,
    pub dest_source: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub mode: PromoteMode,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LineChange {
    /// 1-based.
    pub line: usize,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileEdit {
    pub source: String,
    pub source_name: String,
    pub project: Option<String>,
    pub path: String,
    /// Writes are allowed in this source (else the edit is listed, not applied).
    pub allowed: bool,
    pub links: usize,
    pub changes: Vec<LineChange>,
    #[serde(skip)]
    pub abs: PathBuf,
    #[serde(skip)]
    pub old_hash: u64,
    #[serde(skip)]
    pub new_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileMove {
    pub from: PageRef,
    pub to: PageRef,
    /// Text left at the old path (stub), if any.
    pub stub: Option<String>,
    #[serde(skip)]
    pub from_abs: PathBuf,
    #[serde(skip)]
    pub to_abs: PathBuf,
    #[serde(skip)]
    pub new_text: String,
    #[serde(skip)]
    pub old_hash: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct NewFile {
    pub at: PageRef,
    pub text: String,
    #[serde(skip)]
    pub abs: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub kind: &'static str,
    pub moves: Vec<FileMove>,
    pub creates: Vec<NewFile>,
    /// Edits that will be applied (writes allowed).
    pub edits: Vec<FileEdit>,
    /// Edits in sources without write permission: shown, not applied; those links will break.
    pub blocked: Vec<FileEdit>,
    pub warnings: Vec<String>,
    pub summary: String,
    /// Pass back to `apply` to prove the preview is what gets applied.
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    pub moved: Vec<PageRef>,
    pub created: Vec<PageRef>,
    pub edited: Vec<PageRef>,
    pub skipped: Vec<PageRef>,
}

/// A replacement of a byte span: (start, end, new text).
type Splice = (usize, usize, String);

fn source_allows(hub: &Hub, id: &str, req_sources: &[&str]) -> bool {
    req_sources.contains(&id) || hub.source(id).is_some_and(|s| s.allow_writes)
}

/// The text of a wiki link target pointing at `new_rel` in source `dest`, from a page in `from_src`.
fn wiki_target(hub: &Hub, link: &Link, from_src: usize, dest: usize, new_rel: &str, old: (usize, usize)) -> String {
    let orig = &link.target;
    let with_md = is_md(orig);
    let new_stem = stem(new_rel);
    let mut name = if orig.contains('/') {
        strip_md(new_rel).to_string()
    } else if orig.contains(' ') && !orig.contains('-') && new_stem.contains('-') && !new_stem.contains(' ') {
        new_stem.replace('-', " ")
    } else {
        new_stem.to_string()
    };
    if !orig.contains('/') {
        // A bare name must not resolve to some other page with the same name.
        let k = name_key(new_stem);
        let clash = hub.md[dest].same_key(&k).iter().any(|&i| (dest, i) != old && hub.md[dest].pages[i].rel != new_rel);
        if clash {
            name = strip_md(new_rel).to_string();
        }
    }
    if with_md {
        name.push_str(".md");
    }
    let qualified = from_src != dest || link.qualifier.as_deref().is_some_and(|q| hub.qualifier_source(q).is_some());
    if qualified {
        format!("{}:{name}", hub.md[dest].id)
    } else {
        name
    }
}

fn md_dest(link: &Link, from_dir: &str, new_rel: &str) -> String {
    let mut r = relative(from_dir, new_rel);
    if !is_md(&link.target) {
        r = strip_md(&r).to_string();
    }
    if link.angle {
        r
    } else {
        link_encode(&r)
    }
}

/// Convert a Markdown link into a qualified wiki link (cross-source targets).
fn as_wiki(link: &Link, dest_id: &str, name: &str) -> String {
    let h = link.heading.as_ref().map(|h| format!("#{h}")).unwrap_or_default();
    let text = link.text.as_deref().filter(|t| !t.trim().is_empty() && !t.contains('[') && *t != name).map(|t| format!("|{t}")).unwrap_or_default();
    format!("{}[[{dest_id}:{name}{h}{text}]]", if link.embed { "!" } else { "" })
}

fn line_changes(before: &str, after: &str) -> Vec<LineChange> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let mut out = Vec::new();
    if a.len() == b.len() {
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            if x != y {
                out.push(LineChange { line: i + 1, before: x.to_string(), after: y.to_string() });
            }
        }
    } else {
        // Line count changed (inserted lines): show the differing window.
        let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let suf = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count().min(a.len() - pre).min(b.len() - pre);
        out.push(LineChange { line: pre + 1, before: a[pre..a.len() - suf].join("\n"), after: b[pre..b.len() - suf].join("\n") });
    }
    out
}

fn fingerprint(moves: &[FileMove], creates: &[NewFile], edits: &[FileEdit], blocked: &[FileEdit]) -> String {
    let mut s = String::new();
    for m in moves {
        s.push_str(&format!("M{}>{}|{}|{}\n", m.from.id(), m.to.id(), hash(&m.new_text), m.old_hash));
    }
    for c in creates {
        s.push_str(&format!("C{}|{}\n", c.at.id(), hash(&c.text)));
    }
    for e in edits.iter().chain(blocked) {
        s.push_str(&format!("E{}:{}|{}|{}\n", e.source, e.path, hash(&e.new_text), e.old_hash));
    }
    format!("{:016x}", hash(&s))
}

/// Plan a rename/move. Nothing is written.
pub fn plan_rename(hub: &Hub, req: &RenameRequest) -> Result<Plan> {
    let (fs, fp) = hub.lookup(&req.from).ok_or_else(|| Error::NotFound(format!("page {}", req.from.id())))?;
    let dest = hub.md_index(&req.to.source).ok_or_else(|| Error::NotFound(format!("source {}", req.to.source)))?;
    let mut new_rel = safe_rel(&req.to.path).ok_or_else(|| Error::Invalid(format!("\"{}\" is not a path inside the wiki", req.to.path)))?;
    if !is_md(&new_rel) {
        new_rel.push_str(".md");
    }
    let page = hub.page(fs, fp);
    let same_place = dest == fs && new_rel == page.rel;
    if same_place {
        return Err(Error::Invalid("the new name is the same as the old one".into()));
    }
    if let Some(existing) = hub.md[dest].page(&new_rel) {
        if !(dest == fs && existing == fp) {
            return Err(Error::Invalid(format!("{} already exists in {}", new_rel, hub.md[dest].id)));
        }
    }
    let to_abs = hub.md[dest].root.join(&new_rel);
    if to_abs.exists() && !(dest == fs && new_rel.eq_ignore_ascii_case(&page.rel)) {
        return Err(Error::Invalid(format!("{} already exists", to_abs.display())));
    }
    let initiated = [req.from.source.as_str(), req.to.source.as_str()];
    let mut warnings = Vec::new();
    let mut per_file: BTreeMap<(usize, usize), Vec<Splice>> = BTreeMap::new();
    let mut counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let old = (fs, fp);
    let new_dir = dir_of(&new_rel).to_string();
    // 1. Links to the page, everywhere.
    for &e in hub.backlink_edges(fs, fp) {
        let edge = &hub.edges[e];
        let (s, p) = edge.from;
        let pg = hub.page(s, p);
        let link = &pg.links[edge.link];
        if link.kind == LinkKind::Wiki && link.target.is_empty() {
            continue; // [[#Heading]]
        }
        let moving_page = (s, p) == old;
        let from_src_after = if moving_page { dest } else { s };
        let from_dir_after = if moving_page { new_dir.as_str() } else { dir_of(&pg.rel) };
        let edit = match link.kind {
            LinkKind::Wiki => (link.target_start, link.target_end, wiki_target(hub, link, from_src_after, dest, &new_rel, old)),
            LinkKind::Markdown | LinkKind::Reference if from_src_after == dest => (link.target_start, link.target_end, md_dest(link, from_dir_after, &new_rel)),
            LinkKind::Markdown => (link.start, link.end, as_wiki(link, &hub.md[dest].id, stem(&new_rel))),
            LinkKind::Reference => {
                warnings.push(format!("{}:{} line {}: a reference definition cannot point into another wiki; left as is", hub.md[s].id, pg.rel, link.line + 1));
                continue;
            }
        };
        if pg.text.get(edit.0..edit.1) == Some(edit.2.as_str()) {
            continue;
        }
        per_file.entry((s, p)).or_default().push(edit);
        *counts.entry((s, p)).or_default() += 1;
    }
    // 2. The moved page's own relative links (its folder or wiki changes).
    let moving_dir = dir_of(&page.rel) != new_dir || dest != fs;
    if moving_dir {
        for link in &page.links {
            let t = hub.resolve(fs, fp, link);
            if matches!(t, Target::Page(s, p) if (s, p) == old) {
                continue; // self-links handled above
            }
            match (link.kind, t) {
                (LinkKind::Markdown | LinkKind::Reference, Target::Page(ts, tp)) => {
                    let trel = hub.page(ts, tp).rel.clone();
                    let e = if ts == dest {
                        (link.target_start, link.target_end, md_dest(link, &new_dir, &trel))
                    } else if link.kind == LinkKind::Markdown {
                        (link.start, link.end, as_wiki(link, &hub.md[ts].id, stem(&trel)))
                    } else {
                        warnings.push(format!("{} line {}: reference link to {} will break after the move", page.rel, link.line + 1, trel));
                        continue;
                    };
                    if page.text.get(e.0..e.1) != Some(e.2.as_str()) {
                        per_file.entry(old).or_default().push(e);
                        *counts.entry(old).or_default() += 1;
                    }
                }
                (LinkKind::Markdown | LinkKind::Reference, Target::Asset { source, rel }) => {
                    if source == dest {
                        let mut r = relative(&new_dir, &rel);
                        if !link.angle {
                            r = link_encode(&r);
                        }
                        per_file.entry(old).or_default().push((link.target_start, link.target_end, r));
                        *counts.entry(old).or_default() += 1;
                    } else {
                        warnings.push(format!("{} line {}: attachment {} stays in {}; the link will break", page.rel, link.line + 1, rel, hub.md[source].id));
                    }
                }
                (LinkKind::Markdown | LinkKind::Reference, Target::OutsideFile(_)) => {
                    if dest == fs {
                        // Re-point relative to the new folder.
                        let up = "../".repeat(new_dir.split('/').filter(|x| !x.is_empty()).count());
                        let old_up = "../".repeat(dir_of(&page.rel).split('/').filter(|x| !x.is_empty()).count());
                        let raw = link.raw_target(&page.text);
                        if let Some(rest) = raw.strip_prefix(old_up.as_str()) {
                            per_file.entry(old).or_default().push((link.target_start, link.target_end, format!("{up}{rest}")));
                            *counts.entry(old).or_default() += 1;
                        }
                    } else {
                        warnings.push(format!("{} line {}: link to a file outside the wiki will break after the move", page.rel, link.line + 1));
                    }
                }
                (LinkKind::Wiki, Target::Page(ts, _)) if dest != fs && ts == fs && link.qualifier.is_none() => {
                    let raw = link.raw_target(&page.text).to_string();
                    per_file.entry(old).or_default().push((link.target_start, link.target_end, format!("{}:{raw}", hub.md[fs].id)));
                    *counts.entry(old).or_default() += 1;
                }
                _ => {}
            }
        }
    }
    // Build edits.
    let mut edits = Vec::new();
    let mut blocked = Vec::new();
    let mut moved_text = page.text.clone();
    for ((s, p), sp) in per_file {
        let pg = hub.page(s, p);
        let mut new_text = splice(&pg.text, sp);
        if (s, p) == old {
            if req.retitle {
                new_text = retitle(&new_text, page, &new_rel);
            }
            moved_text = new_text;
            continue;
        }
        let src = hub.source_of(s);
        let fe = FileEdit {
            source: hub.md[s].id.clone(),
            source_name: src.map(|x| x.name.clone()).unwrap_or_default(),
            project: hub.project_label(s),
            path: pg.rel.clone(),
            allowed: source_allows(hub, &hub.md[s].id, &initiated),
            links: counts.get(&(s, p)).copied().unwrap_or(0),
            changes: line_changes(&pg.text, &new_text),
            abs: hub.md[s].root.join(&pg.rel),
            old_hash: hash(&pg.text),
            new_text,
        };
        if fe.allowed {
            edits.push(fe);
        } else {
            blocked.push(fe);
        }
    }
    if req.retitle && moved_text == page.text {
        moved_text = retitle(&moved_text, page, &new_rel);
    }
    let to = PageRef::new(&hub.md[dest].id, &new_rel);
    let stub = req.leave_stub.then(|| format!("# {}\n\n> Moved to [[{}:{}]].\n", page.title, hub.md[dest].id, stem(&new_rel)));
    let mv = FileMove { from: req.from.clone(), to: to.clone(), stub, from_abs: hub.md[fs].root.join(&page.rel), to_abs, new_text: moved_text, old_hash: hash(&page.text) };
    for b in &blocked {
        warnings.push(format!("{} link(s) in {} ({}) will break: writes to \"{}\" are not allowed", b.links, b.path, b.source, b.source_name));
    }
    let n_files = edits.len() + 1;
    let n_links: usize = edits.iter().map(|e| e.links).sum();
    let summary = format!(
        "Rename {} → {}: {} link(s) in {} other file(s){}",
        req.from.id(),
        to.id(),
        n_links,
        n_files - 1,
        if blocked.is_empty() { String::new() } else { format!(", {} file(s) blocked", blocked.len()) }
    );
    let moves = vec![mv];
    let fp_ = fingerprint(&moves, &[], &edits, &blocked);
    Ok(Plan { kind: "rename", moves, creates: vec![], edits, blocked, warnings, summary, fingerprint: fp_ })
}

fn retitle(text: &str, page: &crate::page::Page, new_rel: &str) -> String {
    let old_names = [page.name().to_lowercase(), humanize(stem(&page.rel)).to_lowercase(), stem(&page.rel).to_lowercase()];
    let Some(h1) = page.headings.iter().find(|h| h.level == 1) else { return text.to_string() };
    if !old_names.contains(&h1.text.to_lowercase()) {
        return text.to_string();
    }
    let new_title = humanize(stem(new_rel));
    text.lines()
        .enumerate()
        .map(|(i, l)| if i == h1.line { format!("# {new_title}") } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
        + if text.ends_with('\n') { "\n" } else { "" }
}

/// Plan promoting a page to a shared wiki.
pub fn plan_promote(hub: &Hub, req: &PromoteRequest) -> Result<Plan> {
    let (fs, fp) = hub.lookup(&req.page).ok_or_else(|| Error::NotFound(format!("page {}", req.page.id())))?;
    let dest = hub.md_index(&req.dest_source).ok_or_else(|| Error::NotFound(format!("source {}", req.dest_source)))?;
    if dest == fs {
        return Err(Error::Invalid("the page is already in that wiki".into()));
    }
    let page = hub.page(fs, fp);
    let name = format!("{}.md", hub.md[dest].file_name_for(&humanize(stem(&page.rel))));
    let rel = match req.folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => format!("{}/{name}", safe_rel(f).ok_or_else(|| Error::Invalid("bad folder".into()))?),
        None => name,
    };
    match req.mode {
        PromoteMode::Move => {
            let mut p = plan_rename(hub, &RenameRequest { from: req.page.clone(), to: PageRef::new(&req.dest_source, &rel), retitle: false, leave_stub: true })?;
            p.kind = "promote";
            p.summary = format!("Promote (move) {} → {}:{rel}, leaving a stub. {}", req.page.id(), req.dest_source, p.summary);
            Ok(p)
        }
        PromoteMode::Copy => {
            if hub.md[dest].page(&rel).is_some() || hub.md[dest].root.join(&rel).exists() {
                return Err(Error::Invalid(format!("{rel} already exists in {}", req.dest_source)));
            }
            // The copy: same relative-link fixes as a move (computed by a rename plan).
            let mv = plan_rename(hub, &RenameRequest { from: req.page.clone(), to: PageRef::new(&req.dest_source, &rel), retitle: false, leave_stub: false })?;
            let copy_text = mv.moves[0].new_text.clone();
            let at = PageRef::new(&req.dest_source, &rel);
            let note = format!("> Shared copy: [[{}:{}]]", req.dest_source, stem(&rel));
            let mut lines: Vec<&str> = page.text.lines().collect();
            let after = page.headings.iter().find(|h| h.level == 1).map(|h| h.line + 1).unwrap_or(0);
            let ins = if after > 0 { vec!["", note.as_str()] } else { vec![note.as_str(), ""] };
            for (k, l) in ins.into_iter().enumerate() {
                lines.insert((after + k).min(lines.len()), l);
            }
            let new_text = lines.join("\n") + if page.text.ends_with('\n') { "\n" } else { "" };
            let src = hub.source_of(fs);
            let edit = FileEdit {
                source: hub.md[fs].id.clone(),
                source_name: src.map(|x| x.name.clone()).unwrap_or_default(),
                project: hub.project_label(fs),
                path: page.rel.clone(),
                allowed: true,
                links: 0,
                changes: line_changes(&page.text, &new_text),
                abs: hub.md[fs].root.join(&page.rel),
                old_hash: hash(&page.text),
                new_text,
            };
            let creates = vec![NewFile { at: at.clone(), text: copy_text, abs: hub.md[dest].root.join(&rel) }];
            let edits = vec![edit];
            let fp_ = fingerprint(&[], &creates, &edits, &[]);
            Ok(Plan { kind: "promote", moves: vec![], creates, edits, blocked: vec![], warnings: mv.warnings, summary: format!("Promote (copy) {} → {}", req.page.id(), at.id()), fingerprint: fp_ })
        }
    }
}

fn read_hash(p: &std::path::Path) -> Option<u64> {
    std::fs::read(p).ok().map(|b| hash(&String::from_utf8_lossy(&b)))
}

/// Apply a plan after checking that `fingerprint` matches it and that no
/// file changed on disk since it was computed. Blocked edits are skipped.
pub fn apply(plan: &Plan, fingerprint: &str) -> Result<Applied> {
    if plan.fingerprint != fingerprint {
        return Err(Error::Conflict("the wiki changed since the preview; preview again".into()));
    }
    for m in &plan.moves {
        if read_hash(&m.from_abs) != Some(m.old_hash) {
            return Err(Error::Conflict(m.from.id()));
        }
        if m.to_abs.exists() && !m.to_abs.to_string_lossy().eq_ignore_ascii_case(&m.from_abs.to_string_lossy()) {
            return Err(Error::Conflict(format!("{} appeared", m.to.id())));
        }
    }
    for e in &plan.edits {
        if read_hash(&e.abs) != Some(e.old_hash) {
            return Err(Error::Conflict(format!("{}:{}", e.source, e.path)));
        }
    }
    for c in &plan.creates {
        if c.abs.exists() {
            return Err(Error::Conflict(format!("{} appeared", c.at.id())));
        }
    }
    let mut out = Applied { moved: vec![], created: vec![], edited: vec![], skipped: plan.blocked.iter().map(|b| PageRef::new(&b.source, &b.path)).collect() };
    for e in &plan.edits {
        atomic_write(&e.abs, e.new_text.as_bytes())?;
        out.edited.push(PageRef::new(&e.source, &e.path));
    }
    for c in &plan.creates {
        atomic_write(&c.abs, c.text.as_bytes())?;
        out.created.push(c.at.clone());
    }
    for m in &plan.moves {
        let case_only = m.to_abs.to_string_lossy().eq_ignore_ascii_case(&m.from_abs.to_string_lossy());
        if case_only {
            let tmp = m.from_abs.with_extension("mn-wiki-rename");
            std::fs::rename(&m.from_abs, &tmp)?;
            atomic_write(&m.to_abs, m.new_text.as_bytes())?;
            let _ = std::fs::remove_file(&tmp);
        } else {
            atomic_write(&m.to_abs, m.new_text.as_bytes())?;
            match &m.stub {
                Some(s) => atomic_write(&m.from_abs, s.as_bytes())?,
                None => std::fs::remove_file(&m.from_abs)?,
            }
        }
        out.moved.push(m.to.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::testkit::*;
    use crate::registry::{Privacy, Registry, SourceKind};

    fn read(p: &std::path::Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn rename_rewrites_every_link_form() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        write(&w, &[
            ("Old Page.md", "# Old Page\nSelf [[#Intro]] and [[Old Page#Intro]].\n[pic](img/p.png)\n"),
            ("img/p.png", "x"),
            ("A.md", "[[Old Page]] [[old page|alias]] [[Old Page#Intro|x]] ![[Old Page]] [[old-page]]\n`[[Old Page]]` and\n```\n[[Old Page]]\n```\n[md](Old%20Page.md#Intro) [r][1] [nested](<Old Page.md>)\n\n[1]: Old%20Page.md\n"),
            ("sub/B.md", "[up](../Old%20Page.md) [[Old Page]]\n"),
        ]);
        let mut r = Registry::default();
        r.sources.push(source("w", SourceKind::Vault, &w, None, Privacy::Shared, true));
        let mut h = Hub::new(r);
        let plan = plan_rename(&h, &RenameRequest { from: PageRef::new("w", "Old Page.md"), to: PageRef::new("w", "docs/New Name.md"), retitle: true, leave_stub: false }).unwrap();
        let paths: Vec<&str> = plan.edits.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["A.md", "sub/B.md"]);
        assert_eq!(plan.edits[0].links, 8);
        assert!(plan.blocked.is_empty());
        apply(&plan, &plan.fingerprint).unwrap();
        assert_eq!(
            read(&w.join("A.md")),
            "[[New Name]] [[New Name|alias]] [[New Name#Intro|x]] ![[New Name]] [[New Name]]\n`[[Old Page]]` and\n```\n[[Old Page]]\n```\n[md](docs/New%20Name.md#Intro) [r][1] [nested](<docs/New Name.md>)\n\n[1]: docs/New%20Name.md\n"
        );
        assert_eq!(read(&w.join("sub/B.md")), "[up](../docs/New%20Name.md) [[New Name]]\n");
        assert_eq!(read(&w.join("docs/New Name.md")), "# New Name\nSelf [[#Intro]] and [[New Name#Intro]].\n[pic](../img/p.png)\n");
        assert!(!w.join("Old Page.md").exists());
        h.refresh();
        assert!(h.broken.is_empty(), "no links broke: {:?}", crate::checks::broken_links(&h, &crate::View::human(None), None));
    }

    #[test]
    fn github_style_names_and_conflicts() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        write(&w, &[("Home.md", "[[Getting Started]] [Start](Getting-Started.md) [[Read me|Getting-Started]]"), ("Getting-Started.md", "# Getting started"), ("_Sidebar.md", "- [Start](Getting-Started)"), ("x/First-Steps.md", "")]);
        let mut r = Registry::default();
        r.sources.push(source("w", SourceKind::Vault, &w, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let plan = plan_rename(&h, &RenameRequest { from: PageRef::new("w", "Getting-Started.md"), to: PageRef::new("w", "First-Steps.md"), retitle: false, leave_stub: false }).unwrap();
        let home = plan.edits.iter().find(|e| e.path == "Home.md").unwrap();
        // GitHub style: "[[Text|Target]]"; a clash with x/First-Steps.md forces a path form for bare names.
        assert_eq!(home.new_text, "[[First-Steps]] [Start](First-Steps.md) [[Read me|First-Steps]]");
        let side = plan.edits.iter().find(|e| e.path == "_Sidebar.md").unwrap();
        assert_eq!(side.new_text, "- [Start](First-Steps)");
        assert_eq!(side.changes, vec![LineChange { line: 1, before: "- [Start](Getting-Started)".into(), after: "- [Start](First-Steps)".into() }]);
        // A stale fingerprint or a changed file is refused.
        assert!(matches!(apply(&plan, "nope"), Err(Error::Conflict(_))));
        std::fs::write(w.join("Home.md"), "changed").unwrap();
        assert!(matches!(apply(&plan, &plan.fingerprint), Err(Error::Conflict(_))));
        assert!(plan_rename(&h, &RenameRequest { from: PageRef::new("w", "Home.md"), to: PageRef::new("w", "_Sidebar.md"), retitle: false, leave_stub: false }).is_err(), "target exists");
        assert!(plan_rename(&h, &RenameRequest { from: PageRef::new("w", "Home.md"), to: PageRef::new("w", "../escape.md"), retitle: false, leave_stub: false }).is_err());
    }

    #[test]
    fn multi_source_rename_dry_run_respects_write_permission() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        let v = d.path().join("v");
        write(&a, &[("wiki/Motor.md", "# Motor"), ("wiki/Index.md", "[[Motor]]")]);
        write(&b, &[("wiki/Uses.md", "[[a:Motor]] and [[a:Motor#Pins|pins]]")]);
        write(&v, &[("Shared.md", "[[a:Motor]]")]);
        let mut r = Registry::default();
        r.sources.push(source("a", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::Shared, false));
        r.sources.push(source("b", SourceKind::ProjectWiki, &b.join("wiki"), Some(&b), Privacy::Shared, false));
        r.sources.push(source("v", SourceKind::Vault, &v, None, Privacy::Shared, true));
        let h = Hub::new(r);
        let plan = plan_rename(&h, &RenameRequest { from: PageRef::new("a", "Motor.md"), to: PageRef::new("a", "Motor Driver.md"), retitle: false, leave_stub: false }).unwrap();
        let ok: Vec<String> = plan.edits.iter().map(|e| format!("{}:{}", e.source, e.path)).collect();
        let no: Vec<String> = plan.blocked.iter().map(|e| format!("{}:{}", e.source, e.path)).collect();
        assert_eq!(ok, ["a:Index.md", "v:Shared.md"], "own source + vault that allows writes");
        assert_eq!(no, ["b:Uses.md"], "other project without write permission: listed, not applied");
        assert_eq!(plan.blocked[0].new_text, "[[a:Motor Driver]] and [[a:Motor Driver#Pins|pins]]");
        assert!(plan.warnings.iter().any(|w| w.contains("will break")));
        apply(&plan, &plan.fingerprint).unwrap();
        assert_eq!(read(&v.join("Shared.md")), "[[a:Motor Driver]]");
        assert_eq!(read(&b.join("wiki/Uses.md")), "[[a:Motor]] and [[a:Motor#Pins|pins]]", "untouched");
        assert_eq!(read(&a.join("wiki/Index.md")), "[[Motor Driver]]");
    }

    #[test]
    fn promotion_move_and_copy() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let v = d.path().join("v");
        write(&a, &[("wiki/Soldering.md", "# Soldering\nSee [Tips](Tips.md) and [[Tips]].\n"), ("wiki/Tips.md", "# Tips\n[[Soldering]]"), ("wiki/Home.md", "[Solder](Soldering.md)")]);
        write(&v, &[("Index.md", "# Shared")]);
        let mut r = Registry::default();
        r.sources.push(source("a", SourceKind::ProjectWiki, &a.join("wiki"), Some(&a), Privacy::ProjectOnly, false));
        r.sources.push(source("shared", SourceKind::Vault, &v, None, Privacy::Shared, true));
        let mut h = Hub::new(r);
        // Copy first (dry run, then apply).
        let copy = plan_promote(&h, &PromoteRequest { page: PageRef::new("a", "Soldering.md"), dest_source: "shared".into(), folder: Some("howto".into()), mode: PromoteMode::Copy }).unwrap();
        assert_eq!(copy.creates[0].at, PageRef::new("shared", "howto/Soldering.md"));
        assert_eq!(copy.creates[0].text, "# Soldering\nSee [[a:Tips]] and [[a:Tips]].\n");
        apply(&copy, &copy.fingerprint).unwrap();
        assert_eq!(read(&a.join("wiki/Soldering.md")), "# Soldering\n\n> Shared copy: [[shared:Soldering]]\nSee [Tips](Tips.md) and [[Tips]].\n");
        std::fs::remove_dir_all(v.join("howto")).unwrap();
        std::fs::write(a.join("wiki/Soldering.md"), "# Soldering\nSee [Tips](Tips.md) and [[Tips]].\n").unwrap();
        h.refresh();
        // Move: links rewritten to the qualified form, stub left behind.
        let mv = plan_promote(&h, &PromoteRequest { page: PageRef::new("a", "Soldering.md"), dest_source: "shared".into(), folder: None, mode: PromoteMode::Move }).unwrap();
        assert_eq!(mv.kind, "promote");
        apply(&mv, &mv.fingerprint).unwrap();
        assert_eq!(read(&v.join("Soldering.md")), "# Soldering\nSee [[a:Tips]] and [[a:Tips]].\n");
        assert_eq!(read(&a.join("wiki/Soldering.md")), "# Soldering\n\n> Moved to [[shared:Soldering]].\n");
        assert_eq!(read(&a.join("wiki/Tips.md")), "# Tips\n[[shared:Soldering]]");
        assert_eq!(read(&a.join("wiki/Home.md")), "[[shared:Soldering|Solder]]");
    }
}
