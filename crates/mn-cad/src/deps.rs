//! Collect every file a `.scad` model pulls in with `include <…>` / `use <…>`
//! (and `import("…")` for meshes), so the sandboxed WASM engine can be given
//! exactly those files. Resolution follows OpenSCAD: the including file's
//! directory first, then each library directory.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 64 << 20;

#[derive(Debug, Clone, Serialize, Default)]
pub struct Bundle {
    /// Virtual path (as the engine sees it) to file bytes.
    #[serde(skip)]
    pub files: BTreeMap<String, Vec<u8>>,
    /// Virtual path of the main file.
    pub main: String,
    pub unresolved: Vec<String>,
    pub total_bytes: u64,
}

fn refs(text: &str) -> Vec<(bool, String)> {
    // (is_scad, target)
    let re = regex::Regex::new(r#"(?ms)//[^\n]*|/\*.*?(?:\*/|$)|"(?:\\.|[^"\\])*"|\b(?:include|use)\s*<([^>\n]+)>|\bimport\s*\(\s*(?:file\s*=\s*)?"([^"\n]+)""#).expect("valid regex");
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        if let Some(m) = c.get(1) {
            out.push((true, m.as_str().trim().to_string()));
        } else if let Some(m) = c.get(2) {
            out.push((false, m.as_str().trim().to_string()));
        }
    }
    out
}

fn clean(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

mod revision;
pub use revision::collect_revision;

/// `project` files appear under `/project/…`; library `n` under `/lib{n}/…`.
/// Resolution never leaves its root, so `../../etc/passwd` is unresolved.
pub fn collect(project: &Path, main_rel: &str, libraries: &[PathBuf]) -> Bundle {
    collect_inner(project, main_rel, None, libraries)
}

/// Like [`collect`], but the main file's text is given (it need not exist on
/// disk), so its own includes are followed: the design workspace renders
/// each part from a snippet placed at a virtual path beside the design.
pub fn collect_text(project: &Path, main_rel: &str, main_text: &str, libraries: &[PathBuf]) -> Bundle {
    collect_inner(project, main_rel, Some(main_text.as_bytes()), libraries)
}

fn collect_inner(project: &Path, main_rel: &str, main_text: Option<&[u8]>, libraries: &[PathBuf]) -> Bundle {
    let mut b = Bundle::default();
    let roots: Vec<(String, PathBuf)> = std::iter::once(("/project".to_string(), project.to_path_buf()))
        .chain(libraries.iter().enumerate().map(|(i, p)| (format!("/lib{i}"), p.clone())))
        .collect();
    // Stack of (root index, path relative to root).
    let Some(main) = clean(Path::new(main_rel)) else {
        b.unresolved.push(main_rel.to_string());
        return b;
    };
    b.main = format!("/project/{}", main.to_string_lossy());
    let mut stack = vec![(0usize, main)];
    while let Some((ri, rel)) = stack.pop() {
        let key = format!("{}/{}", roots[ri].0, rel.to_string_lossy());
        if b.files.contains_key(&key) {
            continue;
        }
        if b.files.len() >= MAX_FILES || b.total_bytes > MAX_BYTES {
            b.unresolved.push(format!("{key} (bundle limit reached)"));
            break;
        }
        let given = match main_text {
            Some(t) if ri == 0 && format!("/project/{}", rel.to_string_lossy()) == b.main => Some(t.to_vec()),
            _ => None,
        };
        let Some(bytes) = given.or_else(|| std::fs::read(roots[ri].1.join(&rel)).ok()) else {
            b.unresolved.push(key);
            continue;
        };
        b.total_bytes += bytes.len() as u64;
        let is_scad = rel.extension().is_some_and(|e| e == "scad");
        if is_scad {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let dir = rel.parent().map(Path::to_path_buf).unwrap_or_default();
            for (_, target) in refs(&text) {
                // Same directory (same root) first, then each library root.
                let mut found = None;
                if let Some(c) = clean(&dir.join(&target)) {
                    if roots[ri].1.join(&c).is_file() {
                        found = Some((ri, c));
                    }
                }
                if found.is_none() {
                    if let Some(c) = clean(Path::new(&target)) {
                        found = (1..roots.len()).find(|&li| roots[li].1.join(&c).is_file()).map(|li| (li, c));
                    }
                }
                match found {
                    Some(f) => stack.push(f),
                    None => b.unresolved.push(target),
                }
            }
        }
        b.files.insert(key, bytes);
    }
    b.unresolved.sort();
    b.unresolved.dedup();
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path, rel: &str, t: &str) {
        let f = p.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }

    #[test]
    fn given_main_text_need_not_exist_and_its_includes_are_followed() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        w(proj.path(), "cad/parts/bracket.scad", "module bracket(){}\n");
        w(lib.path(), "BOSL2/std.scad", "module cuboid(){}\n");
        let b = collect_text(proj.path(), "cad/.blade-part.scad", "include <BOSL2/std.scad>\nuse <parts/bracket.scad>\nbracket();\n", &[lib.path().to_path_buf()]);
        let keys: Vec<_> = b.files.keys().cloned().collect();
        assert_eq!(keys, ["/lib0/BOSL2/std.scad", "/project/cad/.blade-part.scad", "/project/cad/parts/bracket.scad"]);
        assert!(b.unresolved.is_empty(), "{:?}", b.unresolved);
        assert!(!proj.path().join("cad/.blade-part.scad").exists());
    }

    #[test]
    fn follows_includes_libraries_and_imports() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        w(proj.path(), "cad/case.scad", "include <parts/lid.scad>\nuse <BOSL2/std.scad>\nimport(\"logo.stl\");\ninclude <missing.scad>\ninclude <../../../etc/passwd>\n");
        w(proj.path(), "cad/parts/lid.scad", "use <../common.scad>\n");
        w(proj.path(), "cad/common.scad", "module c(){}\n");
        w(proj.path(), "cad/logo.stl", "solid x\nendsolid x\n");
        w(lib.path(), "BOSL2/std.scad", "include <BOSL2/shapes.scad>\n");
        w(lib.path(), "BOSL2/shapes.scad", "module cuboid(){}\n");
        let b = collect(proj.path(), "cad/case.scad", &[lib.path().to_path_buf()]);
        let keys: Vec<_> = b.files.keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "/lib0/BOSL2/shapes.scad",
                "/lib0/BOSL2/std.scad",
                "/project/cad/case.scad",
                "/project/cad/common.scad",
                "/project/cad/logo.stl",
                "/project/cad/parts/lid.scad",
            ]
        );
        assert_eq!(b.main, "/project/cad/case.scad");
        assert_eq!(b.unresolved, ["../../../etc/passwd", "missing.scad"]);
    }
}
