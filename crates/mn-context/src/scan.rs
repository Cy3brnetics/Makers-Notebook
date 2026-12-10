//! The cached project scan: a stat-only file list refreshed on every plan,
//! and a per-file analysis (terms, symbols, tasks, references) that is
//! computed once and reused until the file's size or mtime changes.

use crate::outline::{self, Lang, Sym};
use crate::text;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// Files larger than this are never read.
pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 12;
const MAX_TERMS_PER_FILE: usize = 4000;

/// Directories never entered, at any depth. Dot-directories are skipped too
/// (which covers `.git`, `.maker`, `.pio`, `.venv`).
const SKIP_DIRS: &[&str] = &["node_modules", "target", "build", "dist", "venv", "__pycache__"];

const BINARY_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "icns", "tif", "tiff", "pdf", "zip", "gz", "tgz", "tar", "xz", "bz2", "7z",
    "rar", "bin", "elf", "o", "a", "so", "dll", "exe", "dylib", "stl", "3mf", "step", "stp", "wasm", "ttf", "otf", "woff", "woff2",
    "mp3", "mp4", "wav", "ogg", "mov", "avi", "mkv", "sqlite", "sqlite3", "db", "pyc", "class", "jar", "uf2", "dfu", "hex", "blend",
    "f3d", "fcstd", "xlsx", "docx", "pptx", "odt", "ods", "kdbx",
];

/// Text that is not worth reading for a prompt (generated or huge).
const OPAQUE_EXT: &[&str] = &["lock", "map", "svg", "gcode", "gco", "dxf", "obj", "ply", "log"];
const OPAQUE_NAMES: &[&str] = &["package-lock.json", "yarn.lock", "pnpm-lock.yaml", "cargo.lock", "poetry.lock", "fp-info-cache"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileClass {
    Text,
    Binary,
    Opaque,
    TooLarge,
}

/// What reading a file told us.
#[derive(Debug, Default)]
pub(crate) struct Analysis {
    pub tokens: u32,
    pub lines: u32,
    /// Stemmed body terms and their counts.
    pub body: HashMap<Box<str>, u16>,
    pub body_len: u32,
    pub syms: Vec<Sym>,
    /// Terms of symbol names and headings.
    pub sym_terms: HashSet<Box<str>>,
    pub refs: Vec<String>,
    pub tasks: Vec<(u32, String)>,
    /// Set when the content must not be used: "binary" or "privacy policy" (`#encrypted`).
    pub refused: Option<&'static str>,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub size: u64,
    pub mtime_ns: u128,
    pub class: FileClass,
    pub path_terms: Vec<Box<str>>,
    pub analysis: Option<Arc<Analysis>>,
    seen: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Project {
    pub files: BTreeMap<String, Entry>,
    /// True when the walk stopped at `MAX_FILES`.
    pub truncated: bool,
}

fn classify(rel: &str, size: u64) -> FileClass {
    let lower = rel.to_ascii_lowercase();
    let name = crate::intent::file_name(&lower);
    let ext = crate::intent::ext_of(&lower);
    if BINARY_EXT.contains(&ext) {
        FileClass::Binary
    } else if size > MAX_FILE_BYTES {
        FileClass::TooLarge
    } else if OPAQUE_EXT.contains(&ext) || OPAQUE_NAMES.contains(&name) || name.contains(".min.") {
        FileClass::Opaque
    } else {
        FileClass::Text
    }
}

fn path_terms(rel: &str) -> Vec<Box<str>> {
    let mut out: Vec<Box<str>> = Vec::new();
    text::for_terms(rel, |_, st| {
        if !out.iter().any(|t| &**t == st) {
            out.push(st.into());
        }
    });
    out
}

impl Project {
    /// Re-list the project: stat every file, drop analyses of changed files,
    /// forget files that are gone. Reads no file content.
    pub fn refresh(&mut self, root: &Path) {
        for e in self.files.values_mut() {
            e.seen = false;
        }
        self.truncated = false;
        let walk = walkdir::WalkDir::new(root).follow_links(false).max_depth(MAX_DEPTH).sort_by_file_name().into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            !(e.file_type().is_dir() && (name.starts_with('.') || SKIP_DIRS.contains(&name.as_ref())))
        });
        let mut count = 0usize;
        for ent in walk.flatten() {
            // Symlinks are skipped: they can point outside the project.
            if !ent.file_type().is_file() {
                continue;
            }
            let Ok(relp) = ent.path().strip_prefix(root) else { continue };
            let rel = relp.to_string_lossy().replace('\\', "/");
            let Ok(meta) = ent.metadata() else { continue };
            count += 1;
            if count > MAX_FILES {
                self.truncated = true;
                break;
            }
            let size = meta.len();
            let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            match self.files.get_mut(&rel) {
                Some(e) => {
                    if e.size != size || e.mtime_ns != mtime_ns {
                        e.size = size;
                        e.mtime_ns = mtime_ns;
                        e.class = classify(&rel, size);
                        e.analysis = None;
                    }
                    e.seen = true;
                }
                None => {
                    let e = Entry { size, mtime_ns, class: classify(&rel, size), path_terms: path_terms(&rel), analysis: None, seen: true };
                    self.files.insert(rel, e);
                }
            }
        }
        self.files.retain(|_, e| e.seen);
    }

    /// Re-stat one path (after [`crate::Engine::invalidate`]): add, update or forget it.
    pub fn restat(&mut self, root: &Path, rel: &str) {
        let skipped = rel.split('/').rev().skip(1).any(|d| d.starts_with('.') || SKIP_DIRS.contains(&d));
        let meta = std::fs::symlink_metadata(root.join(rel)).ok().filter(|m| m.is_file() && m.len() < u64::MAX);
        let Some(meta) = meta.filter(|_| !skipped) else {
            self.files.remove(rel);
            return;
        };
        let size = meta.len();
        let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
        let e = Entry { size, mtime_ns, class: classify(rel, size), path_terms: path_terms(rel), analysis: None, seen: true };
        self.files.insert(rel.to_string(), e);
    }

    /// Read and analyse `rel` if that has not been done since it last changed.
    pub fn ensure_analysis(&mut self, root: &Path, rel: &str) {
        let Some(e) = self.files.get_mut(rel) else { return };
        if e.analysis.is_some() || e.class != FileClass::Text {
            return;
        }
        let a = match std::fs::read(root.join(rel)) {
            Ok(bytes) => analyse_bytes(rel, &bytes),
            Err(_) => Analysis { refused: Some("unreadable"), ..Default::default() },
        };
        e.analysis = Some(Arc::new(a));
    }
}

fn analyse_bytes(rel: &str, bytes: &[u8]) -> Analysis {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Analysis { refused: Some("too large"), ..Default::default() };
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Analysis { refused: Some("binary"), ..Default::default() };
    }
    let text = String::from_utf8_lossy(bytes);
    if mn_privacy::has_encrypted_tag(&text) {
        return Analysis { refused: Some("privacy policy"), ..Default::default() };
    }
    analyse(rel, &text)
}

/// Analyse text as if it were the file `rel` (also used for unsaved editor text).
pub(crate) fn analyse(rel: &str, text: &str) -> Analysis {
    let lines: Vec<&str> = text.split('\n').collect();
    let lang = outline::lang_of(rel);
    let syms = outline::symbols(&lines, lang);
    let mut sym_terms: HashSet<Box<str>> = HashSet::new();
    for s in &syms {
        text::for_terms(&s.name, |_, st| {
            if !sym_terms.contains(st) {
                sym_terms.insert(st.into());
            }
        });
    }
    let mut body: HashMap<Box<str>, u16> = HashMap::new();
    let mut body_len = 0u32;
    text::for_terms(text, |_, st| {
        body_len += 1;
        if let Some(c) = body.get_mut(st) {
            *c = c.saturating_add(1);
        } else if body.len() < MAX_TERMS_PER_FILE {
            body.insert(st.into(), 1);
        }
    });
    Analysis {
        tokens: mn_privacy::estimate_tokens(text),
        lines: lines.len() as u32 - u32::from(text.ends_with('\n')),
        body,
        body_len,
        syms,
        sym_terms,
        refs: outline::refs(&lines, lang),
        tasks: if lang == Lang::Markdown { outline::tasks(&lines) } else { Vec::new() },
        refused: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_and_skips() {
        let d = tempfile::tempdir().unwrap();
        for (p, body) in [("src/main.cpp", "void setup() {\n}\n"), (".git/config", "x"), ("node_modules/a/b.js", "x"), (".pio/build/x.o", "x"), (".maker/ai/log.json", "{}"), ("target/debug/a", "x"), ("pic.png", "x"), ("Cargo.lock", "x")] {
            let f = d.path().join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, body).unwrap();
        }
        let mut p = Project::default();
        p.refresh(d.path());
        let names: Vec<&str> = p.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["Cargo.lock", "pic.png", "src/main.cpp"]);
        assert_eq!(p.files["pic.png"].class, FileClass::Binary);
        assert_eq!(p.files["Cargo.lock"].class, FileClass::Opaque);
        p.ensure_analysis(d.path(), "pic.png");
        assert!(p.files["pic.png"].analysis.is_none(), "binaries are never read");
        p.ensure_analysis(d.path(), "src/main.cpp");
        let a = p.files["src/main.cpp"].analysis.clone().unwrap();
        assert_eq!((a.lines, a.syms.len()), (2, 1));
        // Unchanged files keep their analysis; changed ones lose it; deleted ones go.
        p.refresh(d.path());
        assert!(p.files["src/main.cpp"].analysis.is_some());
        fs::write(d.path().join("src/main.cpp"), "void setup() {\n}\nvoid loop() {\n}\n").unwrap();
        fs::remove_file(d.path().join("pic.png")).unwrap();
        p.refresh(d.path());
        assert!(p.files["src/main.cpp"].analysis.is_none());
        assert!(!p.files.contains_key("pic.png"));
    }

    #[test]
    fn nul_bytes_and_encrypted_notes_are_refused() {
        assert_eq!(analyse_bytes("a.dat", b"ab\0cd").refused, Some("binary"));
        assert_eq!(analyse_bytes("n.md", b"secret\n#encrypted\n").refused, Some("privacy policy"));
        assert_eq!(analyse_bytes("n.md", b"# hi\n").refused, None);
    }
}
