//! Phase 6 version-control commands. Paths from the UI are project-relative;
//! they are mapped to the owning route before reaching an engine.

use super::{err, resolve, AppState, CmdResult};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use mn_events::Topic;
use mn_vcs::adapter::{self, CommitScope, Engine, Vcs};
use mn_vcs::routing::{self, Route, Routing};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use tauri::State;

fn load(root: &Path) -> CmdResult<Routing> {
    Routing::load(root).map_err(err)
}

fn route<'a>(r: &'a Routing, path: &str) -> CmdResult<&'a Route> {
    r.routes.iter().find(|x| x.path == path).ok_or_else(|| format!("no route {path:?}"))
}

fn open(root: &Path, r: &Routing, path: &str) -> CmdResult<Box<dyn Vcs>> {
    r.open(root, route(r, path)?).map_err(err)
}

/// Project-relative path to route-relative.
fn to_route(route: &str, p: &str) -> CmdResult<String> {
    if route.is_empty() {
        return Ok(p.to_string());
    }
    p.strip_prefix(&format!("{route}/")).map(String::from).ok_or_else(|| format!("{p} is not inside route {route}"))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

fn have(tool: &str, arg: &str) -> bool {
    std::process::Command::new(tool).arg(arg).output().is_ok()
}

#[tauri::command]
pub async fn vcs_routes(state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    blocking(move || {
        let r = load(&root)?;
        let configured = root.join(routing::FILE).is_file();
        let routes: Vec<Value> = r
            .routes
            .iter()
            .map(|x| json!({ "path": x.path, "engine": x.engine, "exists": adapter::Engine::detect(&r.dir(&root, x)) == Some(x.engine) }))
            .collect();
        Ok(json!({
            "routes": routes,
            "configured": configured,
            "tools": {
                "git": true,
                "jj": have("jj", "--version"),
                "fossil": have("fossil", "version"),
                "mercurial": std::process::Command::new(mn_vcs::hg::tool_for(mn_vcs::hg::Flavor::Mercurial)).arg("--version").output().map(|o| o.status.success()).unwrap_or(false),
                "sapling": mn_vcs::hg::check_sapling(&mn_vcs::hg::tool_for(mn_vcs::hg::Flavor::Sapling)).is_ok(),
            },
        }))
    })
    .await
}

/// Save the routing file and create missing repositories and isolation rules.
#[tauri::command]
pub async fn vcs_set_routes(routes: Vec<Route>, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    super::backups::snapshot_now(&state, "auto-before-routes")?;
    blocking(move || {
        let r = Routing { routes }.validated().map_err(err)?;
        r.ensure(&root).map_err(err)?;
        r.save(&root).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn vcs_changes(state: State<'_, AppState>) -> CmdResult<Vec<routing::RouteChanges>> {
    let root = state.root()?;
    blocking(move || Ok(routing::changes_all(&root, &load(&root)?))).await
}

#[derive(Serialize)]
pub struct History {
    commits: Vec<adapter::Commit>,
    graph: Vec<mn_vcs::graph::Row>,
}

#[tauri::command]
pub async fn vcs_log(route: String, limit: usize, state: State<'_, AppState>) -> CmdResult<History> {
    let root = state.root()?;
    blocking(move || {
        let commits = open(&root, &load(&root)?, &route)?.log(limit.clamp(1, 2000)).map_err(err)?;
        let graph = mn_vcs::graph::layout(&commits);
        Ok(History { commits, graph })
    })
    .await
}

/// Mercurial/Sapling smartlog: draft work, bookmarks and the checkout.
#[tauri::command]
pub async fn vcs_smartlog(route: String, limit: usize, state: State<'_, AppState>) -> CmdResult<History> {
    let root = state.root()?;
    blocking(move || {
        let commits = open(&root, &load(&root)?, &route)?.smartlog(limit.clamp(1, 500)).map_err(err)?;
        let graph = mn_vcs::graph::layout(&commits);
        Ok(History { commits, graph })
    })
    .await
}

/// Subversion / Perforce exclusive locks for the project (none for other systems).
#[tauri::command]
pub async fn vcs_locks(state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    blocking(move || match mn_vcs::locks::Locks::detect(&root) {
        None => Ok(json!({ "system": null, "locks": [], "needs_lock": [] })),
        Some(l) => {
            let st = l.state().map_err(err)?;
            Ok(json!({ "system": l.system, "locks": st.locks, "needs_lock": st.needs_lock }))
        }
    })
    .await
}

#[tauri::command]
pub async fn vcs_lock(paths: Vec<String>, comment: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || mn_vcs::locks::Locks::detect(&root).ok_or("this project is not a Subversion or Perforce workspace")?.lock(&paths, &comment).map_err(err)).await
}

#[tauri::command]
pub async fn vcs_unlock(paths: Vec<String>, force: bool, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || mn_vcs::locks::Locks::detect(&root).ok_or("this project is not a Subversion or Perforce workspace")?.unlock(&paths, force).map_err(err)).await
}

#[tauri::command]
pub async fn vcs_diff(route: String, path: Option<String>, staged: bool, state: State<'_, AppState>) -> CmdResult<Vec<mn_vcs::diff::FileDiff>> {
    let root = state.root()?;
    blocking(move || {
        let r = load(&root)?;
        let v = open(&root, &r, &route)?;
        let rel = path.map(|p| to_route(&route, &p)).transpose()?;
        let mut d = v.diff(rel.as_deref(), staged).map_err(err)?;
        for f in &mut d {
            if !route.is_empty() {
                f.path = format!("{route}/{}", f.path);
            }
        }
        Ok(d)
    })
    .await
}

#[tauri::command]
pub async fn vcs_stage(route: String, paths: Vec<String>, unstage: bool, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || {
        let v = open(&root, &load(&root)?, &route)?;
        let rel: Vec<String> = paths.iter().map(|p| to_route(&route, p)).collect::<CmdResult<_>>()?;
        if unstage { v.unstage(&rel) } else { v.stage(&rel) }.map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn vcs_commit(route: String, message: String, scope: CommitScope, state: State<'_, AppState>) -> CmdResult<String> {
    let root = state.root()?;
    let r2 = route.clone();
    let id = blocking(move || {
        let v = open(&root, &load(&root)?, &route)?;
        let scope = match scope {
            CommitScope::Paths { paths } => CommitScope::Paths {
                paths: paths.iter().map(|p| to_route(&route, p)).collect::<CmdResult<_>>()?,
            },
            s => s,
        };
        v.commit(&message, &scope).map_err(err)
    })
    .await?;
    state.publish(Topic::VcsCommit, "vcs", json!({ "route": r2, "commit": id }));
    Ok(id)
}

#[tauri::command]
pub async fn vcs_commit_all(message: String, state: State<'_, AppState>) -> CmdResult<Vec<routing::CoordinatedCommit>> {
    let root = state.root()?;
    let res = blocking(move || routing::commit_all(&root, &load(&root)?, &message).map_err(err)).await?;
    for c in &res {
        if let routing::RouteResult::Committed { id } = &c.result {
            state.publish(Topic::VcsCommit, "vcs", json!({ "route": c.route.path, "engine": c.route.engine, "commit": id }));
        }
    }
    Ok(res)
}

#[tauri::command]
pub async fn vcs_branches(route: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    blocking(move || {
        let v = open(&root, &load(&root)?, &route)?;
        let branches = v.branches().map_err(err)?;
        let stashes = v.stash_list().map_err(err)?;
        let operations = v.operations(30).map_err(err)?;
        Ok(json!({ "engine": v.engine(), "branches": branches, "stashes": stashes, "operations": operations }))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RepoOp {
    CreateBranch { name: String },
    SwitchBranch { name: String },
    StashPush { message: String },
    StashPop { index: usize },
    Undo,
}

#[tauri::command]
pub async fn vcs_op(route: String, op: RepoOp, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let switched = match &op {
        RepoOp::SwitchBranch { name } => Some(name.clone()),
        _ => None,
    };
    let r2 = route.clone();
    // Branch switches, undo and stash pop rewrite the working copy: take a
    // snapshot first so it can be recovered.
    let risky = match &op {
        RepoOp::SwitchBranch { .. } => Some("auto-before-switch"),
        RepoOp::Undo => Some("auto-before-undo"),
        RepoOp::StashPop { .. } => Some("auto-before-stash-pop"),
        _ => None,
    };
    if let Some(label) = risky {
        super::backups::snapshot_now(&state, label)?;
    }
    blocking(move || {
        let v = open(&root, &load(&root)?, &route)?;
        match op {
            RepoOp::CreateBranch { name } => v.create_branch(&name),
            RepoOp::SwitchBranch { name } => v.switch_branch(&name),
            RepoOp::StashPush { message } => v.stash_push(&message),
            RepoOp::StashPop { index } => v.stash_pop(index),
            RepoOp::Undo => v.undo(),
        }
        .map_err(err)
    })
    .await?;
    if let Some(b) = switched {
        state.publish(Topic::VcsBranchSwitch, "vcs", json!({ "route": r2, "branch": b }));
    }
    Ok(())
}

/// Create a repository at the project root (no routing file needed).
#[tauri::command]
pub async fn vcs_init(engine: Engine, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || adapter::init(&root, engine).map_err(err)).await
}

// ------------------------------------------------- file revisions & mesh diff

/// Open the engine owning a project-relative file; returns it with the
/// route path and the engine-relative file path.
fn open_for_file(root: &Path, path: &str) -> CmdResult<(Box<dyn Vcs>, String, String)> {
    let r = load(root)?;
    let route = r.route_for(path).ok_or_else(|| format!("{path} is not under version control"))?.clone();
    let rel = to_route(&route.path, path.trim_matches('/'))?;
    let v = r.open(root, &route).map_err(err)?;
    Ok((v, route.path, rel))
}

#[derive(Serialize)]
pub struct FileHistory {
    route: String,
    engine: Engine,
    commits: Vec<adapter::Commit>,
}

/// Recent revisions that changed a project file, newest first. The engine is
/// chosen by path routing.
#[tauri::command]
pub async fn vcs_file_history(path: String, limit: usize, state: State<'_, AppState>) -> CmdResult<FileHistory> {
    let root = state.root()?;
    blocking(move || {
        let (v, route, rel) = open_for_file(&root, &path)?;
        let commits = v.file_history(&rel, limit.clamp(1, 200)).map_err(err)?;
        Ok(FileHistory { route, engine: v.engine(), commits })
    })
    .await
}

#[derive(Serialize)]
pub struct FileAt {
    route: String,
    engine: Engine,
    /// False when the file did not exist at that revision.
    exists: bool,
    /// File bytes, base64.
    data: Option<String>,
}

fn read_at(root: &Path, path: &str, rev: Option<&str>) -> CmdResult<(FileAt, Option<Vec<u8>>)> {
    let (v, route, rel) = open_for_file(root, path)?;
    let bytes = v.file_at(&rel, rev).map_err(err)?;
    let at = FileAt { route, engine: v.engine(), exists: bytes.is_some(), data: bytes.as_ref().map(|b| B64.encode(b)) };
    Ok((at, bytes))
}

/// A file's bytes at a revision. `rev` of `None` is the commit the working
/// copy is based on (Git `HEAD`, jj `@-`, Fossil `current`).
#[tauri::command]
pub async fn vcs_file_at(path: String, rev: Option<String>, state: State<'_, AppState>) -> CmdResult<FileAt> {
    let root = state.root()?;
    blocking(move || Ok(read_at(&root, &path, rev.as_deref())?.0)).await
}

#[derive(Serialize)]
pub struct MeshDiffReply {
    summary: mn_cad::meshdiff::MeshDiff,
    /// Little-endian f32 triangle soups, base64.
    old: String,
    new: String,
    /// Triangles only in the old / only in the new version.
    removed: String,
    added: String,
}

fn mesh_diff_reply(old: &mn_cad::mesh::Mesh, new: &mn_cad::mesh::Mesh, with_meshes: bool) -> MeshDiffReply {
    let summary = mn_cad::meshdiff::diff(old, new);
    let (rem, add) = mn_cad::meshdiff::changed_regions(old, new, summary.epsilon);
    let enc = |m: &mn_cad::mesh::Mesh| B64.encode(m.position_bytes());
    MeshDiffReply {
        old: if with_meshes { enc(old) } else { String::new() },
        new: if with_meshes { enc(new) } else { String::new() },
        removed: enc(&rem),
        added: enc(&add),
        summary,
    }
}

fn mesh_from_b64(data: &str) -> CmdResult<mn_cad::mesh::Mesh> {
    let bytes = B64.decode(data).map_err(err)?;
    if bytes.len() % 36 != 0 {
        return Err("mesh data is not whole triangles".into());
    }
    Ok(mn_cad::mesh::Mesh { positions: bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect() })
}

/// Diff an STL/OBJ/3MF file in the working tree against a revision of itself.
#[tauri::command]
pub async fn mesh_diff_rev(path: String, rev: Option<String>, state: State<'_, AppState>) -> CmdResult<MeshDiffReply> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    blocking(move || {
        let (_, old) = read_at(&root, &path, rev.as_deref())?;
        let old = old.ok_or_else(|| format!("{path} does not exist at that revision"))?;
        let old = mn_cad::mesh::parse_any(&path, &old).map_err(err)?;
        let new = mn_cad::mesh::parse_any(&path, &std::fs::read(&full).map_err(err)?).map_err(err)?;
        Ok(mesh_diff_reply(&old, &new, true))
    })
    .await
}

/// Diff two triangle soups (base64 f32) the UI already has, e.g. two
/// OpenSCAD renders. `old`/`new` in the reply are left empty.
#[tauri::command]
pub async fn mesh_diff_positions(old: String, new: String) -> CmdResult<MeshDiffReply> {
    blocking(move || Ok(mesh_diff_reply(&mesh_from_b64(&old)?, &mesh_from_b64(&new)?, false))).await
}

// ------------------------------------------------- KiCad visual diff

#[derive(Serialize)]
pub struct KicadReply {
    kind: mn_kicad::DocKind,
    svg: String,
    /// x0, y0, x1, y1 in mm.
    bounds: [f64; 4],
    /// Layers present in either version (for the layer filter).
    layers: Vec<String>,
    /// `None` when only rendering the current file.
    summary: Option<mn_kicad::Summary>,
    /// Footprints / symbols for click-to-probe (empty in a diff).
    parts: Vec<mn_kicad::probe::Part>,
    /// Board copper by net, for highlighting a probed part's nets (empty in a diff).
    copper: Vec<mn_kicad::probe::Copper>,
}

fn kicad_opts(layers: Option<Vec<String>>) -> mn_kicad::RenderOpts {
    mn_kicad::RenderOpts { layers: layers.unwrap_or_default(), ..Default::default() }
}

fn kicad_layers(docs: &[&mn_kicad::Doc]) -> Vec<String> {
    let mut v: Vec<String> = docs.iter().flat_map(|d| d.layers()).collect();
    v.sort();
    v.dedup();
    v
}

/// Render a `.kicad_pcb` / `.kicad_sch` file in the working tree to SVG.
#[tauri::command]
pub async fn kicad_render(path: String, layers: Option<Vec<String>>, state: State<'_, AppState>) -> CmdResult<KicadReply> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    blocking(move || {
        let doc = mn_kicad::parse_file(&path, &std::fs::read(&full).map_err(err)?).map_err(err)?;
        let r = mn_kicad::render_doc(&doc, &kicad_opts(layers));
        Ok(KicadReply { kind: doc.kind, svg: r.svg, bounds: r.bounds, layers: kicad_layers(&[&doc]), summary: None, parts: mn_kicad::probe::parts(&doc), copper: mn_kicad::probe::copper(&doc) })
    })
    .await
}

/// Diff a KiCad file in the working tree against a revision of itself; the
/// engine is chosen by path routing, like `mesh_diff_rev`.
#[tauri::command]
pub async fn kicad_diff_rev(path: String, rev: Option<String>, layers: Option<Vec<String>>, state: State<'_, AppState>) -> CmdResult<KicadReply> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    blocking(move || {
        let (_, old) = read_at(&root, &path, rev.as_deref())?;
        let old = old.ok_or_else(|| format!("{path} does not exist at that revision"))?;
        let old = mn_kicad::parse_file(&path, &old).map_err(err)?;
        let new = mn_kicad::parse_file(&path, &std::fs::read(&full).map_err(err)?).map_err(err)?;
        let summary = mn_kicad::diff(&old, &new);
        let r = mn_kicad::render_diff(&old, &new, &kicad_opts(layers));
        Ok(KicadReply { kind: new.kind, svg: r.svg, bounds: r.bounds, layers: kicad_layers(&[&old, &new]), summary: Some(summary), parts: vec![], copper: vec![] })
    })
    .await
}

/// Grouped BOM from a schematic. With `save`, also write it as CSV to that project path.
#[tauri::command]
pub async fn kicad_bom(path: String, save: Option<String>, state: State<'_, AppState>) -> CmdResult<serde_json::Value> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    let out = match save.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(resolve(&root, s)?),
        None => None,
    };
    blocking(move || {
        let doc = mn_kicad::parse_file(&path, &std::fs::read(&full).map_err(err)?).map_err(err)?;
        if doc.kind != mn_kicad::DocKind::Sch {
            return Err("a BOM comes from the schematic (.kicad_sch)".into());
        }
        let lines = mn_kicad::probe::bom(&doc);
        if let Some(o) = &out {
            if let Some(d) = o.parent() {
                std::fs::create_dir_all(d).map_err(err)?;
            }
            std::fs::write(o, mn_kicad::probe::bom_csv(&lines)).map_err(err)?;
        }
        Ok(serde_json::json!({ "lines": lines, "saved": save }))
    })
    .await
}

// ------------------------------------------------- remotes, tags, merges

use mn_vcs::remote::{self as vr, Side, SyncOp};

fn engine_dir(root: &Path, route_path: &str) -> CmdResult<(Engine, std::path::PathBuf)> {
    let r = load(root)?;
    let rt = route(&r, route_path)?;
    Ok((rt.engine, r.dir(root, rt)))
}

#[derive(Serialize)]
pub struct RemoteView {
    name: String,
    url: String,
    /// A vault key is bound to this URL.
    key: bool,
}

#[tauri::command]
pub async fn vcs_remotes(route: String, state: State<'_, AppState>, rs: State<'_, super::remote::RemoteState>) -> CmdResult<Vec<RemoteView>> {
    let root = state.root()?;
    let list = blocking(move || {
        let (e, dir) = engine_dir(&root, &route)?;
        vr::remotes(e, &dir).map_err(err)
    })
    .await?;
    Ok(list.into_iter().map(|r| RemoteView { key: rs.git_key(&r.url).is_some(), name: r.name, url: r.url }).collect())
}

#[tauri::command]
pub async fn vcs_remote_set(route: String, name: String, url: Option<String>, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || {
        let (e, dir) = engine_dir(&root, &route)?;
        match url {
            Some(u) => vr::add_remote(e, &dir, &name, u.trim()),
            None => vr::remove_remote(e, &dir, &name),
        }
        .map_err(err)
    })
    .await
}

/// Fetch, pull or push. A vault key bound to the remote's URL (`git:<url>`) is used when the vault is unlocked.
#[tauri::command]
pub async fn vcs_sync(route: String, op: SyncOp, remote: Option<String>, branch: Option<String>, state: State<'_, AppState>, rs: State<'_, super::remote::RemoteState>) -> CmdResult<String> {
    let root = state.root()?;
    let (e, dir) = engine_dir(&root, &route)?;
    let url = {
        let (e2, d2) = (e, dir.clone());
        let name = remote.clone();
        blocking(move || Ok(vr::remotes(e2, &d2).unwrap_or_default().into_iter().find(|r| name.as_deref().is_none_or(|n| n == r.name)).map(|r| r.url))).await?
    };
    let key = url.as_deref().and_then(|u| rs.git_key(u));
    let out = blocking(move || vr::sync(e, &dir, op, remote.as_deref(), branch.as_deref(), key.as_deref().map(|k| k.as_str())).map_err(err)).await?;
    if op == SyncOp::Push {
        state.publish(Topic::VcsPush, "vcs", json!({ "route": route }));
    }
    Ok(out)
}

#[tauri::command]
pub async fn vcs_tags(route: String, state: State<'_, AppState>) -> CmdResult<Vec<vr::Tag>> {
    let root = state.root()?;
    blocking(move || {
        let (e, dir) = engine_dir(&root, &route)?;
        vr::tags(e, &dir).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn vcs_tag(route: String, name: String, message: String, push_to: Option<String>, state: State<'_, AppState>, rs: State<'_, super::remote::RemoteState>) -> CmdResult<()> {
    let root = state.root()?;
    let (e, dir) = engine_dir(&root, &route)?;
    let key = match &push_to {
        Some(r) => {
            let (e2, d2, r2) = (e, dir.clone(), r.clone());
            let url = blocking(move || Ok(vr::remotes(e2, &d2).unwrap_or_default().into_iter().find(|x| x.name == r2).map(|x| x.url))).await?;
            url.and_then(|u| rs.git_key(&u))
        }
        None => None,
    };
    let n = name.clone();
    blocking(move || {
        vr::create_tag(e, &dir, &n, &message, None).map_err(err)?;
        if let Some(r) = push_to {
            vr::push_tag(e, &dir, &r, &n, key.as_deref().map(|k| k.as_str())).map_err(err)?;
        }
        Ok(())
    })
    .await?;
    state.publish(Topic::VcsTag, "vcs", json!({ "route": route, "tag": name }));
    Ok(())
}

#[derive(Serialize)]
pub struct ConflictState {
    in_progress: bool,
    files: Vec<String>,
}

#[tauri::command]
pub async fn vcs_conflicts(route: String, state: State<'_, AppState>) -> CmdResult<ConflictState> {
    let root = state.root()?;
    blocking(move || {
        let (e, dir) = engine_dir(&root, &route)?;
        Ok(ConflictState { in_progress: vr::merge_in_progress(e, &dir), files: vr::conflicts(e, &dir).map_err(err)? })
    })
    .await
}

/// Merge a branch into the current one. Takes a snapshot first.
#[tauri::command]
pub async fn vcs_merge(route: String, branch: String, state: State<'_, AppState>) -> CmdResult<vr::MergeOutcome> {
    let root = state.root()?;
    super::backups::snapshot_now(&state, "auto-before-merge")?;
    let r2 = route.clone();
    let out = blocking(move || {
        let (e, dir) = engine_dir(&root, &r2)?;
        vr::merge(e, &dir, &branch).map_err(err)
    })
    .await?;
    if !out.conflicts.is_empty() {
        state.publish(Topic::VcsConflict, "vcs", json!({ "route": route, "files": out.conflicts }));
    }
    Ok(out)
}

/// `action`: ours | theirs | resolved | abort. `path` is project-relative (ignored for abort).
#[tauri::command]
pub async fn vcs_resolve(route: String, path: Option<String>, action: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    blocking(move || {
        let (e, dir) = engine_dir(&root, &route)?;
        let rel = || -> CmdResult<String> { to_route(&route, path.as_deref().ok_or("which file?")?) };
        match action.as_str() {
            "ours" => vr::take_side(e, &dir, &rel()?, Side::Ours),
            "theirs" => vr::take_side(e, &dir, &rel()?, Side::Theirs),
            "resolved" => vr::mark_resolved(e, &dir, &rel()?),
            "abort" => vr::abort_merge(e, &dir),
            other => return Err(format!("unknown action '{other}'")),
        }
        .map_err(err)
    })
    .await
}
