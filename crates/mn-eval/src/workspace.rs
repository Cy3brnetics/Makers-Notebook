//! A fresh copy of the fixture project per task, so tools really run.

use regex::Regex;
use std::path::{Component, Path, PathBuf};

pub fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let ft = e.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_dir(&src, &dst)?;
        } else if ft.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
        }
    }
    Ok(())
}

/// A work folder `<base>/<label>-<n>` holding a copy of `fixture`.
pub struct Workspace {
    pub dir: PathBuf,
}

impl Workspace {
    pub fn create(fixture: &Path, base: &Path, label: &str) -> Result<Workspace, String> {
        let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let mut n = 0;
        let dir = loop {
            let d = base.join(format!("{safe}-{n}"));
            if !d.exists() {
                break d;
            }
            n += 1;
        };
        copy_dir(fixture, &dir)?;
        Ok(Workspace { dir })
    }

    pub fn remove(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn safe_rel(p: &str) -> Option<PathBuf> {
    let path = Path::new(p.trim());
    if p.trim().is_empty() || path.is_absolute() {
        return None;
    }
    if path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let s = p.trim();
    if s.starts_with(".maker") || s.starts_with(".git") {
        return None;
    }
    Some(path.to_path_buf())
}

/// The chat's file-change convention (`src-tauri` SYSTEM_PROMPT): a fenced
/// block whose info string carries `path=...`, or whose first line is
/// `// file: ...`, holds the complete new file. The eval accepts every such
/// block, as a user would after review. Returns the paths written.
pub fn apply_file_blocks(answer: &str, root: &Path) -> Vec<String> {
    let fence = Regex::new(r"(?ms)^```([^\n]*)\n(.*?)^```").unwrap();
    let info_path = Regex::new(r"path=([^\s`]+)").unwrap();
    let first_line = Regex::new(r"^\s*(?://|#|<!--)\s*file:\s*([^\s>]+)").unwrap();
    let mut out = Vec::new();
    for c in fence.captures_iter(answer) {
        let (info, body) = (&c[1], &c[2]);
        let (path, body) = if let Some(p) = info_path.captures(info) {
            (p[1].to_string(), body.to_string())
        } else if let Some(p) = body.lines().next().and_then(|l| first_line.captures(l)) {
            (p[1].to_string(), body.split_once('\n').map(|x| x.1).unwrap_or("").to_string())
        } else {
            continue;
        };
        let Some(rel) = safe_rel(&path) else { continue };
        let full = root.join(&rel);
        if let Some(parent) = full.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&full, body).is_ok() {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    out
}
