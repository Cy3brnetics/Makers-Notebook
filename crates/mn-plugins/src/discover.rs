//! Finding plugins and fingerprinting their contents (ADR 0026 §1, §3).

use crate::manifest::{self, Manifest, ValidationError};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const MAX_FILES: usize = 200;
pub const MAX_FILE_BYTES: u64 = 4 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Project,
    User,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginRecord {
    pub id: String,
    pub scope: Scope,
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
    pub errors: Vec<ValidationError>,
    /// BLAKE3 over sorted relative paths and file bytes; empty when the folder could not be read.
    pub hash: String,
}

/// Relative paths (forward slashes) of every regular file, sorted. Symlinks are skipped.
pub fn files(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) -> Result<(), String> {
        let rd = std::fs::read_dir(d).map_err(|e| format!("{}: {e}", d.display()))?;
        for e in rd.flatten() {
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let p = e.path();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                walk(base, &p, out)?;
            } else if ft.is_file() {
                let rel = p.strip_prefix(base).map_err(|e| e.to_string())?;
                let path = rel.to_str().ok_or("package paths must be UTF-8")?;
                out.push(path.replace(std::path::MAIN_SEPARATOR, "/"));
                if out.len() > MAX_FILES {
                    return Err(format!("more than {MAX_FILES} files"));
                }
            }
        }
        Ok(())
    }
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// Content hash of a plugin folder: any added, removed or changed file changes it.
pub fn hash(dir: &Path) -> Result<String, String> {
    fingerprint(dir, "").map(|(hash, _)| hash)
}

/// Capture the executable bytes from the same read that establishes their approval hash.
pub fn fingerprint(dir: &Path, entry: &str) -> Result<(String, Option<Vec<u8>>), String> {
    let mut code = None;
    let hash = visit_artifact(dir, |rel, bytes| {
        if rel == entry { code = Some(bytes.to_vec()); }
    })?;
    Ok((hash, code))
}

fn visit_artifact(dir: &Path, mut visit: impl FnMut(&str, &[u8])) -> Result<String, String> {
    use std::io::Read;
    let package = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority()).map_err(|e| e.to_string())?;
    let mut h = blake3::Hasher::new();
    for rel in files(dir)? {
        let file = package.open(&rel).map_err(|e| format!("{rel}: {e}"))?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        if len > MAX_FILE_BYTES {
            return Err(format!("{rel} is larger than {} MB", MAX_FILE_BYTES >> 20));
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)
            .map_err(|e| format!("{rel}: {e}"))?;
        if bytes.len() as u64 > MAX_FILE_BYTES { return Err(format!("{rel} exceeds size limit")); }
        h.update(rel.as_bytes());
        h.update(&[0]);
        h.update(&(bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
        visit(&rel, &bytes);
    }
    Ok(h.finalize().to_hex().to_string())
}

#[derive(Debug, Serialize)]
pub struct ReviewFile {
    pub path: String,
    pub bytes: usize,
    pub text: Option<String>,
    pub notice: Option<String>,
}

/// Collect bounded previews during fingerprinting so the UI never reopens a path.
pub fn inspect(record: &PluginRecord) -> Result<Vec<ReviewFile>, String> {
    const PREVIEW: usize = 512 * 1024;
    let mut remaining = 4 * 1024 * 1024;
    let mut files = Vec::new();
    let mut manifest = None;
    let hash = visit_artifact(&record.dir, |path, bytes| {
        if path == manifest::MANIFEST { manifest = serde_json::from_slice(bytes).ok(); }
        let limit = PREVIEW.min(remaining);
        let preview = if bytes.len() > limit || limit == 0 {
            Err("Preview size limit reached")
        } else if path.ends_with(".wasm") {
            let mut buffer = vec![0; limit];
            let mut sink = buffer.as_mut_slice();
            wasmprinter::Config::new().print(bytes, &mut wasmprinter::PrintIoWrite(&mut sink))
                .map_err(|_| "Invalid WebAssembly or WAT exceeds preview limit")
                .map(|_| limit - sink.len())
                .map(|n| { buffer.truncate(n); String::from_utf8(buffer).expect("WAT is UTF-8") })
        } else {
            std::str::from_utf8(bytes).ok().filter(|s| !s.contains('\0')).map(str::to_owned).ok_or("Binary asset")
        };
        let (text, notice) = match preview {
            Ok(s) => { remaining -= s.len(); (Some(s), None) }
            Err(reason) => (None, Some(reason.to_owned())),
        };
        files.push(ReviewFile { path: path.into(), bytes: bytes.len(), text, notice });
    })?;
    if hash != record.hash || manifest != record.manifest {
        return Err("The plugin changed. Reopen its details to review it.".into());
    }
    Ok(files)
}

fn record(dir: PathBuf, scope: Scope) -> PluginRecord {
    let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let manifest = manifest::load(&dir).ok();
    let mut errors = manifest::validate(&dir);
    let hash = match hash(&dir) {
        Ok(h) => h,
        Err(e) => {
            errors.push(ValidationError { path: String::new(), message: e });
            String::new()
        }
    };
    PluginRecord { id: manifest.as_ref().map(|m| m.id.clone()).unwrap_or(folder), scope, dir, manifest, errors, hash }
}

fn scan(root: &Path, scope: Scope) -> Vec<PluginRecord> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.path()).collect();
    dirs.sort();
    dirs.into_iter().filter(|d| d.join(manifest::MANIFEST).is_file()).map(|d| record(d, scope)).collect()
}

/// `<project>/.maker/plugins`
pub fn project_dir(project_root: &Path) -> PathBuf {
    project_root.join(".maker").join("plugins")
}

/// `<app data>/plugins`
pub fn user_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

/// All plugins for the open project; a project plugin hides a user plugin with the same id.
pub fn discover(project_root: Option<&Path>, data_dir: &Path) -> Vec<PluginRecord> {
    let mut out: Vec<PluginRecord> = project_root.map(|r| scan(&project_dir(r), Scope::Project)).unwrap_or_default();
    for u in scan(&user_dir(data_dir), Scope::User) {
        if !out.iter().any(|p| p.id == u.id) {
            out.push(u);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    const MIN: &str = r#"{"id":"demo-one","name":"Demo","version":"0.1.0","capabilities":["cap:ui.statusbar"],"contributes":{"statusbar":[{"id":"s","fn":"s"}]}}"#;
    const MIN_JS: &str = "function s() { return 1 }";

    #[test]
    fn hash_follows_content() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("demo-one");
        write(&d, "plugin.json", MIN);
        write(&d, "main.js", "function s(){}");
        let h1 = hash(&d).unwrap();
        assert_eq!(h1, hash(&d).unwrap());
        write(&d, "main.js", "function s(){ return 1 }");
        let h2 = hash(&d).unwrap();
        assert_ne!(h1, h2);
        write(&d, "ui/extra.css", "");
        assert_ne!(h2, hash(&d).unwrap());
    }

    #[test]
    fn review_discovered_packages_without_activation() {
        let project = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dir = project_dir(project.path()).join("demo-one");
        write(&dir, "plugin.json", MIN);
        write(&dir, "main.js", MIN_JS);
        write(&dir, "ui/note.txt", "nested asset");
        let discover_one = || discover(Some(project.path()), data.path()).remove(0);
        let js = discover_one();
        let preview = inspect(&js).unwrap();
        assert!(preview.iter().any(|f| f.path == "main.js" && f.text.as_deref() == Some(MIN_JS)));
        assert!(preview.iter().any(|f| f.path == "ui/note.txt"));
        write(&dir, "plugin.json", &MIN.replace("{\"id\":", "{\"runtime\":\"wasmtime\",\"id\":"));
        let wat = wast::parser::ParseBuffer::new(r#"(module (func (export "s") (result i32) i32.const 1))"#).unwrap();
        std::fs::write(dir.join("main.wasm"), wast::parser::parse::<wast::Wat>(&wat).unwrap().module.encode().unwrap()).unwrap();
        std::fs::write(dir.join("large.txt"), vec![b'x'; 512 * 1024 + 1]).unwrap();
        assert!(inspect(&js).is_err());
        let wasm = discover_one();
        assert!(wasm.errors.is_empty(), "{:?}", wasm.errors);
        let files = inspect(&wasm).unwrap();
        assert!(files.iter().find(|f| f.path == "large.txt").unwrap().notice.is_some());
        assert!(files.iter().find(|f| f.path == "main.wasm").unwrap().text.as_ref().unwrap().contains("(export \"s\""));
    }

    #[test]
    fn project_overrides_user() {
        let t = tempfile::tempdir().unwrap();
        let proj = t.path().join("proj");
        let data = t.path().join("data");
        for d in [project_dir(&proj).join("demo-one"), user_dir(&data).join("demo-one")] {
            write(&d, "plugin.json", MIN);
            write(&d, "main.js", MIN_JS);
        }
        write(&user_dir(&data).join("other-one"), "plugin.json", &MIN.replace("demo-one", "other-one"));
        write(&user_dir(&data).join("other-one"), "main.js", MIN_JS);
        let all = discover(Some(&proj), &data);
        assert_eq!(all.len(), 2);
        assert_eq!(all.iter().find(|p| p.id == "demo-one").unwrap().scope, Scope::Project);
        assert!(all.iter().all(|p| p.errors.is_empty()), "{all:#?}");
    }
}
