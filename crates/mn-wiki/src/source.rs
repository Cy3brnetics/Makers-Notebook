//! A folder of Markdown pages: scanning (cached by mtime), privacy verdicts
//! and name resolution inside the folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use mn_privacy::Policy;

use crate::page::{Page, Verdict};
use crate::registry::LinkStyle;
use crate::util::{dir_of, join_norm, mtime_secs, name_key, now_secs, rel_of, strip_md};

pub const MAX_PAGES: usize = 20_000;
pub const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 16;
const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "__pycache__", "venv"];

/// The privacy policy of the project a source belongs to, and where the
/// source sits inside it (`docs/wiki/`), so pages are checked by their
/// project-relative path.
#[derive(Debug, Clone)]
pub struct PolicyCtx {
    pub policy: Policy,
    pub prefix: String,
}

impl PolicyCtx {
    pub fn verdict(&self, rel: &str) -> Verdict {
        let full = format!("{}{}", self.prefix, rel);
        match self.policy.check_rel(&full) {
            Err(r) => Verdict::Denied(r.to_string()),
            Ok(_) if self.policy.is_local_only(&full) => Verdict::LocalOnly,
            Ok(_) => Verdict::Allowed,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MdSource {
    pub id: String,
    pub root: PathBuf,
    pub github: bool,
    pub pages: Vec<Page>,
    /// Lowercased paths of non-Markdown files (images, PDFs …).
    pub assets: HashSet<String>,
    /// Asset file name (lowercase) → paths, for Obsidian-style `![[photo.png]]`.
    asset_names: HashMap<String, Vec<String>>,
    by_rel: HashMap<String, usize>,
    by_key: HashMap<String, Vec<usize>>,
    by_alias: HashMap<String, Vec<usize>>,
    /// Files left out (too large, unreadable, over the page cap), with why.
    pub skipped: Vec<(String, String)>,
    pub indexed_at: u64,
    pub truncated: bool,
}

struct Found {
    md: Vec<(String, PathBuf)>,
    assets: Vec<String>,
    truncated: bool,
}

fn walk(root: &Path) -> Found {
    let mut f = Found { md: Vec::new(), assets: Vec::new(), truncated: false };
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((p, depth + 1));
                }
            } else if ft.is_file() {
                let rel = rel_of(root, &p);
                if crate::util::is_md(&name) {
                    if f.md.len() >= MAX_PAGES {
                        f.truncated = true;
                        continue;
                    }
                    f.md.push((rel, p));
                } else if f.assets.len() < MAX_PAGES * 4 {
                    f.assets.push(rel);
                }
            }
        }
    }
    f.md.sort();
    f
}

/// GitHub wiki conventions: `_Sidebar.md`, `_Footer.md`, or `Home.md` with hyphenated names.
pub fn looks_github(pages: &[(String, PathBuf)]) -> bool {
    let top: Vec<&str> = pages.iter().map(|(r, _)| r.as_str()).filter(|r| !r.contains('/')).collect();
    let has = |n: &str| top.iter().any(|r| r.eq_ignore_ascii_case(n));
    has("_Sidebar.md") || has("_Footer.md") || (has("Home.md") && !top.iter().any(|r| r.contains(' ')))
}

impl MdSource {
    /// Scan `root`. Pages whose mtime and size match `prev` are reused.
    pub fn load(id: &str, root: &Path, style: LinkStyle, policy: &PolicyCtx, prev: Option<&MdSource>) -> MdSource {
        let found = walk(root);
        let github = match style {
            LinkStyle::Github => true,
            LinkStyle::Obsidian => false,
            LinkStyle::Auto => looks_github(&found.md),
        };
        let reuse: HashMap<&str, &Page> = prev.filter(|p| p.github == github).map(|p| p.pages.iter().map(|x| (x.rel.as_str(), x)).collect()).unwrap_or_default();
        let mut pages = Vec::with_capacity(found.md.len());
        let mut skipped = Vec::new();
        for (rel, abs) in found.md {
            let Ok(meta) = std::fs::metadata(&abs) else { continue };
            let mtime = mtime_secs(&abs);
            if meta.len() > MAX_PAGE_BYTES {
                skipped.push((rel, format!("larger than {} MB", MAX_PAGE_BYTES >> 20)));
                continue;
            }
            let verdict = policy.verdict(&rel);
            if let Some(p) = reuse.get(rel.as_str()) {
                if p.mtime == mtime && p.size == meta.len() {
                    let mut p = (*p).clone();
                    if p.verdict != Verdict::Encrypted {
                        p.verdict = verdict;
                    }
                    pages.push(p);
                    continue;
                }
            }
            let bytes = match std::fs::read(&abs) {
                Ok(b) => b,
                Err(e) => {
                    skipped.push((rel, e.to_string()));
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if mn_privacy::has_encrypted_tag(&text) {
                // Never parse or keep the text of encrypted notes.
                let mut p = Page::new(rel, String::new(), mtime, github, Verdict::Encrypted);
                p.size = meta.len();
                pages.push(p);
                continue;
            }
            let mut p = Page::new(rel, text, mtime, github, verdict);
            p.size = meta.len();
            pages.push(p);
        }
        let mut s = MdSource {
            id: id.to_string(),
            root: root.to_path_buf(),
            github,
            pages,
            assets: found.assets.iter().map(|a| a.to_lowercase()).collect(),
            asset_names: HashMap::new(),
            by_rel: HashMap::new(),
            by_key: HashMap::new(),
            by_alias: HashMap::new(),
            skipped,
            indexed_at: now_secs(),
            truncated: found.truncated,
        };
        for a in &found.assets {
            let name = a.rsplit('/').next().unwrap_or(a).to_lowercase();
            s.asset_names.entry(name).or_default().push(a.clone());
        }
        s.reindex();
        s
    }

    /// Build a source from in-memory pages (tests, previews).
    pub fn from_pages(id: &str, root: &Path, github: bool, pages: Vec<Page>) -> MdSource {
        let mut s = MdSource {
            id: id.into(),
            root: root.into(),
            github,
            pages,
            assets: HashSet::new(),
            asset_names: HashMap::new(),
            by_rel: HashMap::new(),
            by_key: HashMap::new(),
            by_alias: HashMap::new(),
            skipped: vec![],
            indexed_at: now_secs(),
            truncated: false,
        };
        s.reindex();
        s
    }

    pub fn reindex(&mut self) {
        self.by_rel.clear();
        self.by_key.clear();
        self.by_alias.clear();
        for (i, p) in self.pages.iter().enumerate() {
            self.by_rel.insert(p.rel.to_lowercase(), i);
            self.by_key.entry(name_key(crate::util::stem(&p.rel))).or_default().push(i);
            for a in &p.aliases {
                self.by_alias.entry(name_key(a)).or_default().push(i);
            }
        }
    }

    pub fn page(&self, rel: &str) -> Option<usize> {
        self.by_rel.get(&rel.to_lowercase()).copied()
    }

    fn best(&self, cands: &[usize], from_dir: &str) -> Option<usize> {
        cands.iter().copied().min_by_key(|&i| {
            let r = &self.pages[i].rel;
            (dir_of(r) != from_dir, r.matches('/').count(), r.clone())
        })
    }

    /// Resolve a wiki-link target (`Page`, `Page Name`, `folder/Page`, `Page.md`).
    pub fn find(&self, target: &str, from_dir: &str) -> Option<usize> {
        let t = target.trim().trim_start_matches("./").trim_start_matches('/');
        if t.is_empty() {
            return None;
        }
        let bare = strip_md(t);
        if let Some(j) = join_norm(from_dir, bare) {
            if let Some(i) = self.page(&format!("{j}.md")) {
                return Some(i);
            }
        }
        if let Some(i) = self.page(&format!("{bare}.md")) {
            return Some(i);
        }
        if !bare.contains('/') {
            let k = name_key(bare);
            if let Some(c) = self.by_key.get(&k) {
                return self.best(c, from_dir);
            }
            return self.by_alias.get(&k).and_then(|c| self.best(c, from_dir));
        }
        // `folder/Page Name` → `folder/Page-Name.md`, at any depth.
        let k = name_key(bare);
        let cands: Vec<usize> = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                let pk = name_key(strip_md(&p.rel));
                pk == k || pk.ends_with(&format!("/{k}"))
            })
            .map(|(i, _)| i)
            .collect();
        self.best(&cands, from_dir)
    }

    /// Other pages sharing a page's name key (ambiguous bare wiki links).
    pub fn same_key(&self, key: &str) -> &[usize] {
        self.by_key.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// An attachment by path (relative to `from_dir`) or, Obsidian-style, by unique file name.
    pub fn find_asset(&self, target: &str, from_dir: &str) -> Option<String> {
        let t = target.trim().trim_start_matches("./");
        if let Some(j) = join_norm(from_dir, t) {
            if self.assets.contains(&j.to_lowercase()) {
                return Some(j);
            }
        }
        if self.assets.contains(&t.to_lowercase()) {
            return Some(t.to_string());
        }
        if !t.contains('/') {
            return self.asset_names.get(&t.to_lowercase()).and_then(|v| v.iter().min_by_key(|p| p.matches('/').count()).cloned());
        }
        None
    }

    pub fn home(&self) -> Option<usize> {
        ["Home.md", "index.md", "README.md", "Readme.md"].iter().find_map(|n| self.page(n))
    }
    pub fn sidebar(&self) -> Option<usize> {
        self.page("_Sidebar.md")
    }
    pub fn footer(&self) -> Option<usize> {
        self.page("_Footer.md")
    }

    /// Special pages that are never orphans.
    pub fn is_special(&self, i: usize) -> bool {
        let r = &self.pages[i].rel;
        let name = r.rsplit('/').next().unwrap_or(r);
        name.starts_with('_') || Some(i) == self.home()
    }

    /// File name for a new page titled `title` in this source's style.
    pub fn file_name_for(&self, title: &str) -> String {
        let n = mn_library::notes::file_name(title);
        if self.github {
            n.replace(' ', "-")
        } else {
            n
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(github: bool, pages: &[(&str, &str)]) -> MdSource {
        MdSource::from_pages("t", Path::new("/x"), github, pages.iter().map(|(r, t)| Page::new(r.to_string(), t.to_string(), 0, github, Verdict::Allowed)).collect())
    }

    #[test]
    fn resolves_names_paths_aliases() {
        let s = src(true, &[("Home.md", ""), ("Getting-Started.md", ""), ("parts/Motor Driver.md", "---\naliases: [H-bridge]\n---\n"), ("archive/plan.md", ""), ("plan.md", "")]);
        let rel = |i: Option<usize>| i.map(|i| s.pages[i].rel.clone());
        assert_eq!(rel(s.find("Getting Started", "")).unwrap(), "Getting-Started.md");
        assert_eq!(rel(s.find("getting-started", "")).unwrap(), "Getting-Started.md");
        assert_eq!(rel(s.find("motor driver", "")).unwrap(), "parts/Motor Driver.md");
        assert_eq!(rel(s.find("H-bridge", "")).unwrap(), "parts/Motor Driver.md");
        assert_eq!(rel(s.find("plan", "")).unwrap(), "plan.md");
        assert_eq!(rel(s.find("plan", "archive")).unwrap(), "archive/plan.md", "same folder wins");
        assert_eq!(rel(s.find("archive/plan.md", "")).unwrap(), "archive/plan.md");
        assert_eq!(rel(s.find("parts/Motor-Driver", "")).unwrap(), "parts/Motor Driver.md");
        assert!(s.find("nope", "").is_none());
        assert_eq!(s.file_name_for("New Page"), "New-Page");
    }

    #[test]
    fn scans_folder_with_policy() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("docs/wiki");
        std::fs::create_dir_all(w.join("private")).unwrap();
        std::fs::create_dir_all(w.join(".hidden")).unwrap();
        std::fs::write(w.join("Home.md"), "# Home\n[[Secret]]").unwrap();
        std::fs::write(w.join("_Sidebar.md"), "- [Home](Home.md)").unwrap();
        std::fs::write(w.join("private/Secret.md"), "# Secret").unwrap();
        std::fs::write(w.join("Vault.md"), "#encrypted\nsecret words").unwrap();
        std::fs::write(w.join(".hidden/x.md"), "x").unwrap();
        std::fs::write(w.join("pic.png"), [0u8; 4]).unwrap();
        let policy = Policy::from_boundary(&mn_privacy::Boundary { allow: vec![], deny: vec!["docs/wiki/private/".into()] }).unwrap();
        let ctx = PolicyCtx { policy, prefix: "docs/wiki/".into() };
        let s = MdSource::load("w", &w, LinkStyle::Auto, &ctx, None);
        assert!(s.github);
        let rels: Vec<_> = s.pages.iter().map(|p| p.rel.as_str()).collect();
        assert_eq!(rels, ["Home.md", "Vault.md", "_Sidebar.md", "private/Secret.md"]);
        assert!(matches!(s.pages[3].verdict, Verdict::Denied(_)));
        assert_eq!(s.pages[1].verdict, Verdict::Encrypted);
        assert!(s.pages[1].text.is_empty(), "encrypted text is not kept");
        assert!(s.assets.contains("pic.png"));
        assert_eq!(s.find_asset("pic.png", "private").unwrap(), "pic.png");
        let again = MdSource::load("w", &w, LinkStyle::Auto, &ctx, Some(&s));
        assert_eq!(again.pages.len(), 4);
    }
}
