//! Phase 7 CAD commands. Rendering runs in the OpenSCAD WASM worker in the
//! UI (ADR 0005) or, optionally, the native `openscad` CLI here. Geometry,
//! customizer and G-code parsing are in `crates/mn-cad`.

use super::{atomic_write, err, resolve, AppState, CmdResult};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use mn_cad::gcode::Bed;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use tauri::{AppHandle, Manager, State};

pub(crate) struct LibInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// Folder name the library expects (`include <BOSL2/std.scad>`).
    pub dir: &'static str,
    pub url: &'static str,
    pub about: &'static str,
}

pub(crate) const CATALOG: &[LibInfo] = &[
    LibInfo { id: "bosl2", name: "BOSL2", dir: "BOSL2", url: "https://github.com/BelfrySCAD/BOSL2", about: "Shapes, attachments, rounding, threads, gears" },
    LibInfo { id: "nopscadlib", name: "NopSCADlib", dir: "NopSCADlib", url: "https://github.com/nophead/NopSCADlib", about: "Vitamins (screws, PCBs, displays) and printed parts" },
    LibInfo { id: "round-anything", name: "Round-Anything", dir: "Round-Anything", url: "https://github.com/Irev-Dev/Round-Anything", about: "polyRound, fillets and radii" },
    LibInfo { id: "gridfinity", name: "Gridfinity Rebuilt", dir: "gridfinity-rebuilt-openscad", url: "https://github.com/kennetek/gridfinity-rebuilt-openscad", about: "Gridfinity bins and baseplates" },
    LibInfo { id: "yapp", name: "YAPP_Box", dir: "YAPP_Box", url: "https://github.com/mrWheel/YAPP_Box", about: "Parametric project boxes for PCBs" },
    LibInfo { id: "catchnhole", name: "Catch'n'Hole", dir: "catchnhole", url: "https://github.com/mmalecki/catchnhole", about: "Nut catches and bolt holes" },
    LibInfo { id: "mcad", name: "MCAD", dir: "MCAD", url: "https://github.com/openscad/MCAD", about: "Classic mechanical parts library" },
    LibInfo { id: "threads-scad", name: "threads-scad", dir: "threads-scad", url: "https://github.com/rcolyer/threads-scad", about: "Printable metric threads, bolts, nuts and tapped holes (CC0)" },
    LibInfo { id: "smooth-prim", name: "smooth-prim", dir: "smooth-prim", url: "https://github.com/rcolyer/smooth-prim", about: "Rounded cubes, cylinders and hollow boxes (CC0)" },
    LibInfo { id: "lasercut", name: "lasercut", dir: "lasercut", url: "https://github.com/bmsleight/lasercut", about: "Finger-jointed laser-cut boxes, flattened to DXF (BSD-2)" },
];

/// Where libraries are looked up, most specific first: the project's
/// `.maker/libraries`, the app's library dir (Library Manager installs),
/// and OpenSCAD's own user library dir if it exists.
pub(crate) fn library_dirs(app: &AppHandle, root: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(r) = root {
        v.push(r.join(".maker").join("libraries"));
    }
    v.push(managed_dir(app));
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join(".local/share/OpenSCAD/libraries"));
    }
    v.into_iter().filter(|p| p.is_dir()).collect()
}

pub(crate) fn managed_dir(app: &AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook")).join("openscad-libraries")
}

fn bed(state: &AppState) -> Bed {
    state
        .config()
        .ok()
        .and_then(|c| c.extra.get("cad").and_then(|v| v.get("bed")).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn native_openscad() -> Option<(String, String)> {
    let out = Command::new("openscad").arg("--version").output().ok()?;
    let v = String::from_utf8_lossy(&out.stderr).trim().to_string() + String::from_utf8_lossy(&out.stdout).trim();
    Some(("openscad".into(), v))
}

#[tauri::command]
pub async fn cad_info(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root().ok();
    let bed = bed(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let dirs = library_dirs(&app, root.as_deref());
        let libs: Vec<Value> = CATALOG
            .iter()
            .map(|l| {
                let at = dirs.iter().find(|d| d.join(l.dir).is_dir());
                json!({ "id": l.id, "name": l.name, "dir": l.dir, "url": l.url, "about": l.about,
                        "installed": at.is_some(), "location": at.map(|d| d.join(l.dir).to_string_lossy().into_owned()) })
            })
            .collect();
        Ok(json!({
            "libraries": libs,
            "library_dirs": dirs,
            "managed_dir": managed_dir(&app),
            "native": native_openscad().map(|(p, v)| json!({ "path": p, "version": v })),
            "bed": bed,
        }))
    })
    .await
    .map_err(err)?
}

/// Clone a catalog library into the app's library dir.
#[tauri::command]
pub async fn cad_library_install(id: String, app: AppHandle) -> CmdResult<String> {
    let lib = CATALOG.iter().find(|l| l.id == id).ok_or("unknown library")?;
    let dest_root = managed_dir(&app);
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&dest_root).map_err(err)?;
        let dest = dest_root.join(lib.dir);
        if dest.exists() {
            return Ok(dest.to_string_lossy().into_owned());
        }
        let out = Command::new("git").args(["clone", "--depth", "1", "--quiet", lib.url]).arg(&dest).output().map_err(|e| format!("git: {e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&dest);
            return Err(format!("git clone failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(dest.to_string_lossy().into_owned())
    })
    .await
    .map_err(err)?
}

/// Copy `src` to `dst` recursively, leaving out `.git` and symlinks.
fn copy_tree(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<u64> {
    let mut n = 0;
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        let ft = e.file_type()?;
        if ft.is_dir() {
            n += copy_tree(&e.path(), &dst.join(&name))?;
        } else if ft.is_file() {
            std::fs::copy(e.path(), dst.join(&name))?;
            n += 1;
        }
    }
    Ok(n)
}

fn installed_at(app: &AppHandle, root: Option<&std::path::Path>, dir: &str) -> Option<PathBuf> {
    library_dirs(app, root).into_iter().map(|d| d.join(dir)).find(|p| p.is_dir())
}

/// Copy an installed library into the project's `.maker/libraries`, so the
/// project renders offline and on other machines (and can be committed).
#[tauri::command]
pub async fn cad_library_vendor(id: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<String> {
    let lib = CATALOG.iter().find(|l| l.id == id).ok_or("unknown library")?;
    let root = state.root()?;
    let dest = root.join(".maker").join("libraries").join(lib.dir);
    if dest.exists() {
        return Err(format!("{} is already in this project", lib.name));
    }
    let src = library_dirs(&app, None).into_iter().map(|d| d.join(lib.dir)).find(|p| p.is_dir()).ok_or(format!("install {} first", lib.name))?;
    let n = tauri::async_runtime::spawn_blocking(move || copy_tree(&src, &dest)).await.map_err(err)?.map_err(err)?;
    Ok(format!("{n} files copied into .maker/libraries/{}", lib.dir))
}

/// Pack every installed catalog library (without `.git`) into a `.tar.zst`
/// in the project, for moving to a machine without internet access.
#[tauri::command]
pub async fn cad_library_export(dest: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<String> {
    let root = state.root()?;
    let out = resolve(&root, dest.trim())?;
    if !out.to_string_lossy().ends_with(".tar.zst") {
        return Err("the bundle name must end in .tar.zst".into());
    }
    let libs: Vec<(String, PathBuf)> = CATALOG.iter().filter_map(|l| installed_at(&app, None, l.dir).map(|p| (l.dir.to_string(), p))).collect();
    if libs.is_empty() {
        return Err("no libraries are installed".into());
    }
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<String> {
        if let Some(d) = out.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        let tmp = out.with_extension("part");
        let f = std::fs::File::create(&tmp).map_err(err)?;
        let enc = zstd::stream::write::Encoder::new(f, 10).map_err(err)?.auto_finish();
        let mut t = tar::Builder::new(enc);
        t.follow_symlinks(false);
        let mut files = 0u64;
        fn add(t: &mut tar::Builder<impl std::io::Write>, base: &std::path::Path, rel: &std::path::Path, files: &mut u64) -> std::io::Result<()> {
            for e in std::fs::read_dir(base.join(rel))? {
                let e = e?;
                if e.file_name() == ".git" {
                    continue;
                }
                let r = rel.join(e.file_name());
                let ft = e.file_type()?;
                if ft.is_dir() {
                    add(t, base, &r, files)?;
                } else if ft.is_file() {
                    t.append_path_with_name(e.path(), &r)?;
                    *files += 1;
                }
            }
            Ok(())
        }
        for (dir, path) in &libs {
            let base = path.parent().unwrap();
            add(&mut t, base, std::path::Path::new(dir), &mut files).map_err(err)?;
        }
        t.into_inner().map_err(err)?;
        std::fs::rename(&tmp, &out).map_err(err)?;
        Ok(format!("{} libraries, {files} files: {}", libs.len(), libs.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join(", ")))
    })
    .await
    .map_err(err)?
}

/// Install libraries from a bundle (`.tar.zst`, `.tar.gz`, `.zip` …) in the
/// project into the app's library dir. Existing libraries are kept; paths
/// that escape the archive are refused.
#[tauri::command]
pub async fn cad_library_import(src: String, app: AppHandle, state: State<'_, AppState>) -> CmdResult<String> {
    let bundle = resolve(&state.root()?, src.trim())?;
    let dest_root = managed_dir(&app);
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<String> {
        std::fs::create_dir_all(&dest_root).map_err(err)?;
        let tmp = dest_root.join(format!(".import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        mn_transfer::extract::extract(&bundle, &tmp).map_err(err)?;
        let (mut added, mut kept) = (Vec::new(), Vec::new());
        for e in std::fs::read_dir(&tmp).map_err(err)?.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let target = dest_root.join(&name);
            if target.exists() {
                kept.push(name);
            } else {
                std::fs::rename(e.path(), &target).map_err(err)?;
                added.push(name);
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        if added.is_empty() && kept.is_empty() {
            return Err("the bundle has no library folders".into());
        }
        Ok(format!("installed {}{}", if added.is_empty() { "nothing new".to_string() } else { added.join(", ") }, if kept.is_empty() { String::new() } else { format!("; already present: {}", kept.join(", ")) }))
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn cad_params(source: String) -> Vec<mn_cad::customizer::Param> {
    mn_cad::customizer::parse(&source)
}

#[tauri::command]
pub fn cad_defines(source: String, values: serde_json::Map<String, Value>) -> Vec<String> {
    mn_cad::customizer::define_args(&mn_cad::customizer::parse(&source), &values)
}

static SYMBOLS: std::sync::OnceLock<mn_cad::symbols::Indexer> = std::sync::OnceLock::new();

/// Modules, functions and variables visible in a `.scad` file for editor
/// autocomplete and hover: its own (unsaved `source` if given) plus everything
/// it includes or uses. Library files are cached by mtime.
#[tauri::command]
pub async fn cad_symbols(path: String, source: Option<String>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<mn_cad::symbols::Index> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let libs = library_dirs(&app, Some(&root));
        let text = match source {
            Some(s) => s,
            None => String::from_utf8_lossy(&std::fs::read(&full).map_err(err)?).into_owned(),
        };
        Ok(SYMBOLS.get_or_init(mn_cad::symbols::Indexer::new).index(&full, &text, &libs))
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct BundleFile {
    path: String,
    data: String,
}

/// Files the engine needs for `path`: the model, its includes, and library
/// files (mapped under `/libraries`). `source` overrides the saved model text.
#[tauri::command]
pub async fn cad_bundle(path: String, source: Option<String>, historical: Option<bool>, rev: Option<String>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let historical = historical.unwrap_or(false);
    if !historical { resolve(&root, &path)?; }
    tauri::async_runtime::spawn_blocking(move || {
        // With `source`, its own includes are followed (the file need not exist: design parts).
        let b = if historical {
            super::vcs::scad_revision(&root, &path, rev.as_deref(), &library_dirs(&app, None))?
        } else {
            let libs = library_dirs(&app, Some(&root));
            match &source {
                Some(text) => mn_cad::deps::collect_text(&root, &path, text, &libs),
                None => mn_cad::deps::collect(&root, &path, &libs),
            }
        };
        let mut files = Vec::with_capacity(b.files.len());
        for (k, data) in &b.files {
            // /lib{n}/X -> /libraries/X (OpenSCAD's built-in library path in WASM).
            let mapped = match k.strip_prefix("/lib").and_then(|r| r.split_once('/')) {
                Some((n, rest)) if n.chars().all(|c| c.is_ascii_digit()) => format!("/libraries/{rest}"),
                _ => k.clone(),
            };
            files.push(BundleFile { path: mapped, data: B64.encode(data) });
        }
        Ok(json!({ "main": b.main, "files": files, "unresolved": b.unresolved, "total_bytes": b.total_bytes }))
    })
    .await
    .map_err(err)?
}

fn mesh_reply(m: &mn_cad::mesh::Mesh, bed: &Bed) -> Value {
    let s = m.stats();
    json!({ "stats": s, "positions": B64.encode(m.position_bytes()), "bed": bed, "issues": mn_cad::gcode::check_mesh(s.min, s.max, bed) })
}

/// Parse engine output (STL bytes, base64) into viewport data and stats.
#[tauri::command]
pub async fn cad_mesh(stl: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let bed = bed(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = B64.decode(stl).map_err(err)?;
        let m = mn_cad::mesh::parse_stl(&bytes).map_err(err)?;
        Ok(mesh_reply(&m, &bed))
    })
    .await
    .map_err(err)?
}

/// Load an STL, OBJ or 3MF file from the project.
#[tauri::command]
pub async fn mesh_file(path: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let full = resolve(&state.root()?, &path)?;
    let bed = bed(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = std::fs::read(&full).map_err(err)?;
        let m = mn_cad::mesh::parse_any(&path, &bytes).map_err(err)?;
        Ok(mesh_reply(&m, &bed))
    })
    .await
    .map_err(err)?
}

/// Largest STEP file the in-app OpenCASCADE engine will take (mirrors `STEP_MAX_BYTES` in the UI).
const STEP_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Raw bytes of a project STEP file for the WASM engine, refusing oversized files.
#[tauri::command]
pub async fn step_read(path: String, state: State<'_, AppState>) -> CmdResult<tauri::ipc::Response> {
    let full = resolve(&state.root()?, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let len = std::fs::metadata(&full).map_err(err)?.len();
        if len > STEP_MAX_BYTES {
            return Err(format!(
                "STEP file is {:.1} MiB; the in-app STEP engine is limited to {} MiB. Export an STL or 3MF from your CAD tool instead.",
                len as f64 / 1048576.0,
                STEP_MAX_BYTES / 1048576
            ));
        }
        Ok(tauri::ipc::Response::new(std::fs::read(&full).map_err(err)?))
    })
    .await
    .map_err(err)?
}

/// Stats, bed check and viewport data for triangle positions tessellated in the UI (STEP).
#[tauri::command]
pub async fn mesh_from_positions(positions: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let bed = bed(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = B64.decode(positions).map_err(err)?;
        let floats: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        if floats.is_empty() || !floats.len().is_multiple_of(9) {
            return Err("tessellated mesh is empty or malformed".to_string());
        }
        Ok(mesh_reply(&mn_cad::mesh::Mesh { positions: floats }, &bed))
    })
    .await
    .map_err(err)?
}

/// Export the rendered mesh: `.stl` (binary) or `.3mf` with metadata.
#[tauri::command]
pub async fn cad_export(out: String, positions: String, metadata: Vec<(String, String)>, state: State<'_, AppState>) -> CmdResult<u64> {
    let full = resolve(&state.root()?, &out)?;
    tauri::async_runtime::spawn_blocking(move || {
        let raw = B64.decode(positions).map_err(err)?;
        let positions: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
        if !positions.len().is_multiple_of(9) {
            return Err("position data is not whole triangles".into());
        }
        let mesh = mn_cad::mesh::Mesh { positions };
        let bytes = if out.to_lowercase().ends_with(".3mf") {
            mn_cad::mesh::write_3mf(&mesh, &metadata).map_err(err)?
        } else {
            let mut b = vec![0u8; 80];
            b[..22].copy_from_slice(b"Maker's Notebook (STL)");
            b.extend((mesh.triangles() as u32).to_le_bytes());
            for t in mesh.positions.as_chunks::<9>().0 {
                b.extend([0u8; 12]);
                for f in t {
                    b.extend(f.to_le_bytes());
                }
                b.extend([0u8; 2]);
            }
            b
        };
        if let Some(d) = full.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        atomic_write(&full, &bytes).map_err(err)?;
        Ok(bytes.len() as u64)
    })
    .await
    .map_err(err)?
}

/// Render with the native `openscad` CLI (optional engine).
#[tauri::command]
pub async fn cad_render_native(path: String, defines: Vec<String>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    if defines.chunks(2).any(|c| c.first().map(String::as_str) != Some("-D")) {
        return Err("only -D definitions are allowed".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let tmp = std::env::temp_dir().join(format!("mn-render-{}-{}.stl", std::process::id(), super::now_secs()));
        let libs: Vec<String> = library_dirs(&app, Some(&root)).iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let t = std::time::Instant::now();
        let out = Command::new("openscad")
            .arg("-o")
            .arg(&tmp)
            .args(&defines)
            .arg(&full)
            .env("OPENSCADPATH", libs.join(":"))
            .current_dir(full.parent().unwrap_or(&root))
            .output()
            .map_err(|e| format!("openscad: {e}"))?;
        let ms = t.elapsed().as_millis() as u64;
        let log = String::from_utf8_lossy(&out.stderr).into_owned();
        let stl = std::fs::read(&tmp).ok();
        let _ = std::fs::remove_file(&tmp);
        Ok(json!({ "ok": out.status.success() && stl.is_some(), "ms": ms, "log": log, "stl": stl.map(|b| B64.encode(b)) }))
    })
    .await
    .map_err(err)?
}

/// Parse a G-code file into layers for the toolpath inspector.
#[tauri::command]
pub async fn gcode_load(path: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let full = resolve(&state.root()?, &path)?;
    let bed = bed(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let text = std::fs::read_to_string(&full).map_err(err)?;
        let tp = mn_cad::gcode::parse(&text);
        let mut extrude: Vec<u8> = Vec::new();
        let mut travel: Vec<u8> = Vec::new();
        let mut layers = Vec::with_capacity(tp.layers.len());
        for l in &tp.layers {
            let (eo, to) = (extrude.len() / 4, travel.len() / 4);
            extrude.extend(l.extrude.iter().flat_map(|f| f.to_le_bytes()));
            travel.extend(l.travel.iter().flat_map(|f| f.to_le_bytes()));
            let packed = |values: &[f32]| B64.encode(values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
            layers.push(json!({ "speed": packed(&l.speed), "flow": packed(&l.flow), "retractions": packed(&l.retractions), "z": l.z, "extrude_mm": l.extrude_mm, "e_off": eo, "e_len": l.extrude.len(), "t_off": to, "t_len": l.travel.len() }));
        }
        Ok(json!({
            "layers": layers,
            "extrude": B64.encode(extrude),
            "travel": B64.encode(travel),
            "min": tp.min, "max": tp.max,
            "filament_mm": tp.filament_mm,
            "estimated_s": tp.estimated_s,
            "metadata": tp.metadata,
            "moves": tp.moves,
            "warnings": tp.warnings,
            "issues": mn_cad::gcode::check_bounds(&tp, &bed),
            "bed": bed,
        }))
    })
    .await
    .map_err(err)?
}

// ------------------------------------------------------------ Box studio

/// Install the bundled `mn_box.scad` into the app's library dir (startup).
pub fn install_box_library(app: &AppHandle) {
    if let Err(e) = mn_cad::boxlib::install(&managed_dir(app)) {
        eprintln!("mn_box library: {e}");
    }
}

/// Write a Box studio file: create it, or replace only its parameter block.
#[tauri::command]
pub fn box_save(path: String, params: mn_cad::boxlib::BoxParams, title: Option<String>, state: State<'_, AppState>, app: AppHandle) -> CmdResult<String> {
    params.validate()?;
    install_box_library(&app);
    let root = state.root()?;
    if !path.to_lowercase().ends_with(".scad") {
        return Err("the file must end in .scad".into());
    }
    let full = super::resolve(&root, &path)?;
    if let Some(dir) = full.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let text = match std::fs::read_to_string(&full) {
        Ok(old) => mn_cad::boxlib::update(&old, &params).ok_or(format!("{path} is not a Box studio file (no parameter block)"))?,
        Err(_) => mn_cad::boxlib::generate(&params, title.as_deref().unwrap_or("Box")),
    };
    super::write_file_impl(&state, &path, &text, "utf-8", "lf")?;
    Ok(path)
}

/// Parameters of a Box studio file, `None` if it is not one.
#[tauri::command]
pub fn box_load(path: String, state: State<'_, AppState>) -> CmdResult<Option<mn_cad::boxlib::BoxParams>> {
    let full = super::resolve(&state.root()?, &path)?;
    Ok(std::fs::read_to_string(full).ok().and_then(|t| mn_cad::boxlib::parse(&t)))
}
