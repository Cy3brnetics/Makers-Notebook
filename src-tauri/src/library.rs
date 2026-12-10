//! The Library column (ADR 0029): CAD parts from the installed OpenSCAD
//! libraries, code snippets and PlatformIO packages, and Obsidian-style notes.

use super::{err, AppState, CmdResult};
use mn_library::notes::{self, Ctx};
use mn_library::{pio, scad, snippets};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Manager};

type PartsCache = HashMap<PathBuf, (u64, Arc<Vec<scad::Part>>)>;

#[derive(Default)]
pub struct LibraryState {
    /// Library folder → (stamp, parts).
    parts: Mutex<PartsCache>,
}

fn root(app: &AppHandle) -> CmdResult<PathBuf> {
    app.state::<AppState>().root()
}

fn project_name(app: &AppHandle) -> String {
    root(app).ok().and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// A cheap change stamp for a library folder: the newest modification time two levels deep.
fn stamp(dir: &Path) -> u64 {
    let mut newest = 0u64;
    for e in walkdir::WalkDir::new(dir).max_depth(2).into_iter().flatten() {
        if let Some(t) = e.metadata().ok().and_then(|m| m.modified().ok()) {
            newest = newest.max(t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
        }
    }
    newest
}

/// Every installed library folder, the project's own copies first.
fn library_folders(app: &AppHandle) -> Vec<PathBuf> {
    let r = root(app).ok();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in super::cad::library_dirs(app, r.as_deref()) {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut libs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect();
        libs.sort();
        for l in libs {
            let name = l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if seen.insert(name) {
                out.push(l);
            }
        }
    }
    out
}

fn indexed(app: &AppHandle, folder: &Path) -> Arc<Vec<scad::Part>> {
    let st = app.state::<LibraryState>();
    let s = stamp(folder);
    if let Some((old, parts)) = st.parts.lock().unwrap().get(folder) {
        if *old == s {
            return parts.clone();
        }
    }
    let parts = Arc::new(scad::index_library(folder));
    st.parts.lock().unwrap().insert(folder.to_path_buf(), (s, parts.clone()));
    parts
}

// ------------------------------------------------------------------ CAD parts

#[tauri::command]
pub async fn library_scad_parts(app: AppHandle, query: String, lib: Option<String>, category: Option<String>) -> CmdResult<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let folders = library_folders(&app);
        let mut all: Vec<scad::Part> = Vec::new();
        let mut libs = Vec::new();
        for f in &folders {
            let parts = indexed(&app, f);
            libs.push(json!({ "dir": f.file_name().map(|n| n.to_string_lossy().into_owned()), "count": parts.len(), "location": f }));
            all.extend(parts.iter().cloned());
        }
        let hits: Vec<&scad::Part> = scad::search_in(&all, &query, lib.as_deref(), category.as_deref(), 150);
        let scoped: Vec<scad::Part> = match lib.as_deref().filter(|l| !l.is_empty()) {
            Some(l) => all.iter().filter(|p| p.lib == l).cloned().collect(),
            None => all.clone(),
        };
        let categories: Vec<Value> = scad::category_counts(&scoped).into_iter().map(|(name, count)| json!({ "name": name, "count": count })).collect();
        let parts: Vec<Value> = hits.iter().map(|p| { let mut v = json!(p); v["category"] = json!(scad::category(p)); v }).collect();
        Ok(json!({ "libs": libs, "parts": parts, "total": all.len(), "categories": categories }))
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
struct FeaturedView {
    #[serde(flatten)]
    f: scad::Featured,
    installed: bool,
    lib_name: String,
}

#[tauri::command]
pub fn library_scad_featured(app: AppHandle, query: String) -> Vec<Value> {
    let folders: Vec<String> = library_folders(&app).iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    let all = scad::featured();
    scad::search_featured(&all, &query)
        .into_iter()
        .map(|f| {
            let cat = super::cad::CATALOG.iter().find(|c| c.id == f.lib);
            let installed = cat.is_some_and(|c| folders.iter().any(|d| d == c.dir));
            serde_json::to_value(FeaturedView { f: f.clone(), installed, lib_name: cat.map(|c| c.name.to_string()).unwrap_or_else(|| f.lib.clone()) }).unwrap_or_default()
        })
        .collect()
}

/// Render a part to a PNG with the native OpenSCAD (cached by content).
#[tauri::command]
pub async fn library_scad_preview(app: AppHandle, includes: Vec<String>, code: String) -> CmdResult<String> {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let dirs: Vec<PathBuf> = super::cad::library_dirs(&app, root(&app).ok().as_deref());
    let cache = app.path().app_data_dir().map_err(err)?.join("library").join("previews");
    let source = format!("{}\n\n{}", includes.join("\n"), code);
    let key: String = Sha256::digest(source.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect();
    let png = cache.join(format!("{key}.png"));
    if !png.is_file() {
        let png2 = png.clone();
        tauri::async_runtime::spawn_blocking(move || -> CmdResult<()> {
            std::fs::create_dir_all(png2.parent().unwrap()).map_err(err)?;
            let tmp = png2.with_extension("scad");
            std::fs::write(&tmp, &source).map_err(err)?;
            let path = std::env::join_paths(&dirs).map_err(err)?;
            let mut child = std::process::Command::new("openscad")
                .args(["-o"])
                .arg(&png2)
                .args(["--imgsize=480,360", "--viewall", "--autocenter", "--colorscheme=Tomorrow", "--projection=p"])
                .arg(&tmp)
                .env("OPENSCADPATH", path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|_| "previews need OpenSCAD installed (openscad on PATH); inserting works without it".to_string())?;
            let deadline = std::time::Instant::now() + Duration::from_secs(120);
            let status = loop {
                if let Some(s) = child.try_wait().map_err(err)? {
                    break s;
                }
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = std::fs::remove_file(&tmp);
                    return Err("the preview took longer than 2 minutes".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            let _ = std::fs::remove_file(&tmp);
            if !status.success() || !png2.is_file() {
                let mut e = String::new();
                if let Some(mut s) = child.stderr.take() {
                    use std::io::Read;
                    let _ = s.read_to_string(&mut e);
                }
                let line = e.lines().find(|l| l.contains("ERROR")).unwrap_or("OpenSCAD could not render it").to_string();
                return Err(line);
            }
            Ok(())
        })
        .await
        .map_err(err)??;
    }
    let bytes = std::fs::read(&png).map_err(err)?;
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// A new model under `cad/` with the part in it; returns its project path.
#[tauri::command]
pub fn library_new_scad(app: AppHandle, name: String, includes: Vec<String>, code: String) -> CmdResult<String> {
    let root = root(&app)?;
    let base: String = notes::file_name(&name).replace(' ', "_").to_lowercase();
    let dir = root.join("cad");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let mut path = dir.join(format!("{base}.scad"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}_{n}.scad"));
        n += 1;
    }
    std::fs::write(&path, format!("{}\n\n{}", includes.join("\n"), code.trim_end()) + "\n").map_err(err)?;
    Ok(rel(&root, &path))
}

/// An `include`/`use` target in the project's OpenSCAD files that nothing provides.
#[derive(Serialize, Debug)]
pub struct MissingInclude {
    /// The path between `<` and `>`.
    pub include: String,
    /// Project files that use it.
    pub files: Vec<String>,
    /// The catalog library that would provide it (installable from the Library/CAD columns).
    pub lib: Option<String>,
    pub lib_name: Option<String>,
}

/// The `include <…>` / `use <…>` targets of an OpenSCAD file, comments skipped.
fn include_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let mut t = line.trim();
        if in_block {
            match t.find("*/") {
                Some(i) => {
                    in_block = false;
                    t = t[i + 2..].trim();
                }
                None => continue,
            }
        }
        if t.starts_with("/*") {
            match t.find("*/") {
                Some(i) => t = t[i + 2..].trim(),
                None => {
                    in_block = true;
                    continue;
                }
            }
        }
        let rest = t.strip_prefix("include").or_else(|| t.strip_prefix("use"));
        if let Some(p) = rest.and_then(|r| r.trim_start().strip_prefix('<')).and_then(|r| r.split_once('>')).map(|(p, _)| p.trim()) {
            if !p.is_empty() {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// Every include target in the project's `.scad` files that resolves neither
/// next to the including file nor in any of `search` (OpenSCAD's own rules).
fn unresolved_includes(root: &Path, search: &[PathBuf]) -> Vec<MissingInclude> {
    let mut map: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut files = 0;
    let mut it = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(Ok(e)) = it.next() {
        let r = rel(root, e.path());
        if e.file_type().is_dir() {
            if e.depth() > 0 && (mn_keys::manifest::skipped(&r) || e.file_name().to_string_lossy().starts_with('.')) {
                it.skip_current_dir();
            }
            continue;
        }
        if !r.to_ascii_lowercase().ends_with(".scad") {
            continue;
        }
        files += 1;
        if files > 5000 {
            break;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let here = e.path().parent().unwrap_or(root);
        for inc in include_targets(&text) {
            let p = Path::new(&inc);
            let found = if p.is_absolute() { p.is_file() } else { here.join(p).is_file() || search.iter().any(|d| d.join(p).is_file()) };
            if !found {
                let v = map.entry(inc).or_default();
                if !v.contains(&r) {
                    v.push(r.clone());
                }
            }
        }
    }
    map.into_iter()
        .map(|(include, mut files)| {
            files.sort();
            let first = include.split(['/', '\\']).next().unwrap_or("");
            let cat = super::cad::CATALOG.iter().find(|c| c.dir == first);
            MissingInclude { include, files, lib: cat.map(|c| c.id.to_string()), lib_name: cat.map(|c| c.name.to_string()) }
        })
        .collect()
}

/// Where OpenSCAD looks for libraries: the app's folders, `OPENSCADPATH`
/// and the system-wide library folders (MCAD ships with many packages).
fn openscad_search_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut v = super::cad::library_dirs(app, root(app).ok().as_deref());
    if let Some(p) = std::env::var_os("OPENSCADPATH") {
        v.extend(std::env::split_paths(&p));
    }
    v.push(PathBuf::from("/usr/share/openscad/libraries"));
    v.push(PathBuf::from("/usr/local/share/openscad/libraries"));
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join("Documents/OpenSCAD/libraries"));
    }
    v.into_iter().filter(|p| p.is_dir()).collect()
}

/// Includes in the project's OpenSCAD files that no installed library provides.
#[tauri::command]
pub async fn library_missing_includes(app: AppHandle) -> CmdResult<Vec<MissingInclude>> {
    let root = root(&app)?;
    let dirs = openscad_search_dirs(&app);
    tauri::async_runtime::spawn_blocking(move || unresolved_includes(&root, &dirs)).await.map_err(err)
}

// ------------------------------------------------------------------ code

#[tauri::command]
pub fn library_snippets(query: String, lang: Option<String>) -> Vec<snippets::Snippet> {
    let all = snippets::all();
    snippets::search(&all, &query, lang.as_deref()).into_iter().cloned().collect()
}

#[tauri::command]
pub async fn library_pio_search(query: String) -> CmdResult<Vec<pio::PioLib>> {
    if query.trim().is_empty() {
        return Ok(vec![]);
    }
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(err)?;
    let r = client.get(pio::search_url(&query, 1)).send().await.map_err(|e| format!("PlatformIO registry: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("PlatformIO registry: HTTP {}", r.status()));
    }
    pio::parse_search(&r.text().await.map_err(err)?)
}

#[tauri::command]
pub fn library_pio_envs(app: AppHandle) -> CmdResult<Value> {
    let root = root(&app)?;
    let ini = root.join("platformio.ini");
    let Ok(text) = std::fs::read_to_string(&ini) else { return Ok(json!({ "file": null, "envs": [] })) };
    let envs: Vec<String> = text.lines().filter_map(|l| l.trim().strip_prefix("[env:").and_then(|r| r.strip_suffix(']')).map(|e| e.trim().to_string())).collect();
    Ok(json!({ "file": "platformio.ini", "envs": envs }))
}

#[tauri::command]
pub fn library_pio_add(app: AppHandle, spec: String, env: Option<String>) -> CmdResult<String> {
    let root = root(&app)?;
    let ini = root.join("platformio.ini");
    let text = std::fs::read_to_string(&ini).map_err(|_| "this project has no platformio.ini (start one with the PlatformIO ESP32 starter)".to_string())?;
    let new = pio::add_lib_dep(&text, env.as_deref().filter(|e| !e.is_empty()), &spec)?;
    std::fs::write(&ini, new).map_err(err)?;
    Ok(format!("Added {spec} to platformio.ini; PlatformIO downloads it on the next build"))
}

#[tauri::command]
pub fn project_templates() -> Vec<Value> {
    mn_project::TEMPLATES.iter().map(|(id, name, about)| json!({ "id": id, "name": name, "about": about })).collect()
}

// ------------------------------------------------------------------ notes

#[tauri::command]
pub fn notes_templates(app: AppHandle) -> Vec<notes::NoteTemplate> {
    notes::all_templates(root(&app).ok().as_deref())
}

#[tauri::command]
pub fn notes_template_preview(app: AppHandle, id: String, title: String) -> CmdResult<String> {
    let t = notes::find(&id, root(&app).ok().as_deref()).ok_or("unknown template")?;
    let title = if title.trim().is_empty() { t.title.clone() } else { title };
    Ok(notes::expand(&t.body, &Ctx::now(&title, &project_name(&app))))
}

#[tauri::command]
pub fn notes_create(app: AppHandle, id: String, title: String, folder: Option<String>) -> CmdResult<Value> {
    let root = root(&app)?;
    let t = notes::find(&id, Some(&root)).ok_or("unknown template")?;
    let (path, existed) = notes::create(&root, &t, &title, folder.as_deref(), &Ctx::now(&title, &project_name(&app)))?;
    Ok(json!({ "path": path, "existed": existed }))
}

/// Today's daily note, created from the daily template the first time.
#[tauri::command]
pub fn notes_daily(app: AppHandle) -> CmdResult<Value> {
    notes_create(app, "daily".into(), String::new(), None)
}

#[tauri::command]
pub fn notes_frameworks() -> Vec<notes::Framework> {
    notes::frameworks()
}

#[tauri::command]
pub fn notes_framework_apply(app: AppHandle, id: String) -> CmdResult<Vec<String>> {
    let root = root(&app)?;
    notes::apply_framework(&root, &id, &Ctx::now("", &project_name(&app)))
}

/// Every `#tag` and frontmatter tag in the project's notes.
#[tauri::command]
pub async fn notes_tags(app: AppHandle) -> CmdResult<Vec<Value>> {
    let root = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut map: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
        let mut files = 0;
        let mut it = walkdir::WalkDir::new(&root).follow_links(false).into_iter();
        while let Some(Ok(e)) = it.next() {
            let r = rel(&root, e.path());
            if e.file_type().is_dir() {
                if e.depth() > 0 && (mn_keys::manifest::skipped(&r) || e.file_name().to_string_lossy().starts_with('.') && r != ".maker") {
                    it.skip_current_dir();
                }
                continue;
            }
            if !r.ends_with(".md") || r.starts_with(".maker/note-templates/") || r.starts_with("templates/") {
                continue;
            }
            files += 1;
            if files > 5000 {
                break;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let mut seen = std::collections::HashSet::new();
            for (tag, line) in notes::tags(&text) {
                let key = tag.to_lowercase();
                if seen.insert(key.clone()) {
                    map.entry(key).or_default().push(json!({ "file": r, "line": line }));
                }
            }
        }
        let mut v: Vec<Value> = map.into_iter().map(|(tag, notes)| json!({ "tag": tag, "count": notes.len(), "notes": notes })).collect();
        v.sort_by(|a, b| b["count"].as_u64().cmp(&a["count"].as_u64()).then(a["tag"].as_str().cmp(&b["tag"].as_str())));
        Ok(v)
    })
    .await
    .map_err(err)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_targets_skip_comments_and_read_both_forms() {
        let text = "// include <Old/gone.scad>\ninclude <BOSL2/std.scad>\n  use<MCAD/gears.scad> // note\n/* use <x/y.scad> */\ncube(1);\n";
        assert_eq!(include_targets(text), vec!["BOSL2/std.scad".to_string(), "MCAD/gears.scad".to_string()]);
    }

    #[test]
    fn unresolved_lists_only_what_no_folder_provides() {
        let proj = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        let root = proj.path();
        std::fs::create_dir_all(root.join("cad/parts")).unwrap();
        std::fs::create_dir_all(lib.path().join("MCAD")).unwrap();
        std::fs::write(lib.path().join("MCAD/gears.scad"), "").unwrap();
        std::fs::write(root.join("cad/parts/bracket.scad"), "").unwrap();
        std::fs::write(root.join("cad/a.scad"), "include <BOSL2/std.scad>\nuse <MCAD/gears.scad>\ninclude <parts/bracket.scad>\n").unwrap();
        std::fs::write(root.join("cad/b.scad"), "include <BOSL2/std.scad>\nuse <nowhere/thing.scad>\n").unwrap();
        // Hidden folders (copies of libraries, trash) are not the project's own sources.
        std::fs::create_dir_all(root.join(".maker/trash")).unwrap();
        std::fs::write(root.join(".maker/trash/c.scad"), "include <Hidden/x.scad>\n").unwrap();

        let got = unresolved_includes(root, &[lib.path().to_path_buf()]);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].include, "BOSL2/std.scad");
        assert_eq!(got[0].files, vec!["cad/a.scad".to_string(), "cad/b.scad".to_string()]);
        assert_eq!(got[0].lib.as_deref(), Some("bosl2"));
        assert_eq!(got[0].lib_name.as_deref(), Some("BOSL2"));
        assert_eq!(got[1].include, "nowhere/thing.scad");
        assert_eq!(got[1].lib, None);
    }
}
