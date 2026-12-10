//! Phase 2–3 commands: Cleanup Workbench, File Engine tools, calendar and
//! maintenance, and the template engine. Domain logic lives in the crates;
//! this module only resolves paths inside the project and forwards.

use super::{atomic_write, err, resolve, AppState, CmdResult};
use mn_file_engine as fe;
use mn_file_tools as ft;
use mn_template as tpl;
use mn_workbench as wb;
use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use tauri::State;

/// Largest archive entry the preview will load into memory.
const PREVIEW_MAX: u64 = 16 << 20;

// ---------------------------------------------------------------- workbench

#[tauri::command]
pub fn wb_apply(text: String, transform: wb::Transform) -> CmdResult<String> {
    wb::apply(&text, &transform).map_err(err)
}

#[tauri::command]
pub fn wb_hashes(text: String) -> wb::Hashes {
    wb::hashes(text.as_bytes())
}

#[tauri::command]
pub fn wb_radix(input: String, base: u32) -> CmdResult<wb::Radix> {
    wb::radix(&input, base).map_err(err)
}

#[tauri::command]
pub fn wb_regex(text: String, pattern: String) -> CmdResult<Vec<wb::RegexMatch>> {
    wb::regex_matches(&text, &pattern, 2000).map_err(err)
}

#[tauri::command]
pub fn wb_regex_replace(text: String, pattern: String, replacement: String) -> CmdResult<String> {
    wb::regex_replace(&text, &pattern, &replacement).map_err(err)
}

#[tauri::command]
pub async fn wb_format(text: String, formatter: wb::Formatter, hint: String) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || wb::format_external(&text, formatter, &hint))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn wb_formatters() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        use wb::Formatter::*;
        json!({
            "clang_format": ClangFormat.available(),
            "rustfmt": Rustfmt.available(),
            "ruff": Ruff.available(),
            "shfmt": Shfmt.available(),
        })
    })
    .await
    .unwrap_or(Value::Null)
}

// ---------------------------------------------------------------- file tools

#[tauri::command]
pub fn ft_archive_list(path: String, state: State<'_, AppState>) -> CmdResult<Value> {
    let full = resolve(&state.root()?, &path)?;
    let (kind, entries) = ft::list_archive(&full).map_err(err)?;
    Ok(json!({ "kind": kind, "entries": entries }))
}

#[derive(Serialize)]
pub struct EntryPreview {
    size: usize,
    kind: &'static str,
    text: Option<String>,
    hex: Vec<ft::HexRow>,
    entropy: f64,
}

#[tauri::command]
pub fn ft_archive_preview(path: String, entry: String, state: State<'_, AppState>) -> CmdResult<EntryPreview> {
    let full = resolve(&state.root()?, &path)?;
    let bytes = ft::read_entry(&full, &entry, PREVIEW_MAX).map_err(err)?;
    let (profile, text) = fe::profile(&bytes);
    Ok(EntryPreview {
        size: bytes.len(),
        kind: profile.kind.mime(),
        hex: if text.is_some() { vec![] } else { ft::hex_rows(&bytes[..bytes.len().min(4096)], 0, 16) },
        text,
        entropy: fe::shannon_entropy(&bytes),
    })
}

#[tauri::command]
pub fn ft_hex(path: String, offset: u64, rows: usize, state: State<'_, AppState>) -> CmdResult<ft::HexPage> {
    let full = resolve(&state.root()?, &path)?;
    ft::hex_page(&full, offset, rows.min(4096), 16).map_err(err)
}

#[tauri::command]
pub fn ft_inspect(path: String, offset: u64, state: State<'_, AppState>) -> CmdResult<ft::TypeView> {
    let full = resolve(&state.root()?, &path)?;
    ft::inspect_at(&full, offset).map_err(err)
}

#[tauri::command]
pub async fn ft_entropy(path: String, state: State<'_, AppState>) -> CmdResult<Vec<f64>> {
    let full = resolve(&state.root()?, &path)?;
    tauri::async_runtime::spawn_blocking(move || ft::entropy_graph(&full, 512)).await.map_err(err)?.map_err(err)
}

#[tauri::command]
pub async fn ft_diff(a: String, b: String, state: State<'_, AppState>) -> CmdResult<ft::BinaryDiff> {
    let root = state.root()?;
    let (fa, fb) = (resolve(&root, &a)?, resolve(&root, &b)?);
    tauri::async_runtime::spawn_blocking(move || ft::binary_diff(&fa, &fb, 1000)).await.map_err(err)?.map_err(err)
}

#[tauri::command]
pub async fn ft_grid(path: String, offset: usize, limit: usize, state: State<'_, AppState>) -> CmdResult<ft::GridPage> {
    let full = resolve(&state.root()?, &path)?;
    let lower = path.to_lowercase();
    tauri::async_runtime::spawn_blocking(move || {
        if lower.ends_with(".parquet") {
            ft::parquet_page(&full, offset, limit).map_err(err)
        } else if lower.ends_with(".json") || lower.ends_with(".ndjson") || lower.ends_with(".jsonl") {
            let text = fs::read_to_string(&full).map_err(err)?;
            ft::json_grid(&text, offset, limit).map_err(err)
        } else {
            let delim = if lower.ends_with(".tsv") { Some(b'\t') } else { None };
            ft::csv_page(&full, delim, offset, limit).map_err(err)
        }
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------- calendar

const MAINTENANCE_FILE: &str = ".maker/maintenance.json";

fn load_schedule(root: &std::path::Path) -> CmdResult<mn_planner::Schedule> {
    match fs::read_to_string(root.join(MAINTENANCE_FILE)) {
        Ok(t) => mn_planner::Schedule::from_json(&t).map_err(err),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(mn_planner::Schedule::defaults()),
        Err(e) => Err(err(e)),
    }
}

fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

#[tauri::command]
pub async fn calendar_month(year: i32, month: u32, state: State<'_, AppState>) -> CmdResult<Value> {
    let root = state.root()?;
    let tasks = super::project_tasks(state).await?;
    let weeks = mn_planner::month_grid(year, month).ok_or("invalid month")?;
    let schedule = load_schedule(&root)?;
    let today = today();
    let mut entries = mn_planner::entries_from_tasks(&tasks);
    entries.extend(schedule.entries(today));
    let mut import_warnings = Vec::new();
    if let Ok(t) = fs::read_to_string(root.join("calendar-import.ics")) {
        let imported = mn_planner::ics::import(&t);
        entries.extend(imported.entries);
        import_warnings = imported.warnings;
    }
    let overdue: Vec<_> = mn_planner::overdue(&entries, today).into_iter().cloned().collect();
    let (first, last) = (weeks[0][0], weeks[weeks.len() - 1][6]);
    entries.retain(|e| e.date >= first && e.start.unwrap_or(e.date) <= last);
    Ok(json!({
        "today": today,
        "weeks": weeks,
        "entries": entries,
        "overdue": overdue,
        "maintenance": schedule.due(today),
        "import_warnings": import_warnings,
        "agenda": mn_planner::agenda(&mn_planner::entries_from_tasks(&tasks), today, 14)
            .into_iter()
            .map(|(d, es)| json!({ "date": d, "entries": es }))
            .collect::<Vec<_>>(),
    }))
}

#[tauri::command]
pub fn maintenance_done(id: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let mut s = load_schedule(&root)?;
    s.mark_done(&id, today()).map_err(err)?;
    fs::create_dir_all(root.join(".maker")).map_err(err)?;
    atomic_write(&root.join(MAINTENANCE_FILE), s.to_json().as_bytes()).map_err(err)
}

// ---------------------------------------------------------------- templates

const TEMPLATE_DIR: &str = ".maker/templates";

#[derive(Serialize)]
pub struct TemplateInfo {
    id: String,
    title: String,
    description: String,
    builtin: bool,
}

#[tauri::command]
pub fn tpl_list(state: State<'_, AppState>) -> CmdResult<Vec<TemplateInfo>> {
    let mut out: Vec<TemplateInfo> = tpl::builtin::BUILTINS
        .iter()
        .map(|b| TemplateInfo { id: b.id.into(), title: b.title.into(), description: b.description.into(), builtin: true })
        .collect();
    if let Ok(rd) = fs::read_dir(state.root()?.join(TEMPLATE_DIR)) {
        let mut user: Vec<_> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".j2") || n.ends_with(".jinja") || n.ends_with(".md"))
            .collect();
        user.sort();
        out.extend(user.into_iter().map(|n| TemplateInfo {
            id: format!("{TEMPLATE_DIR}/{n}"),
            title: n.clone(),
            description: "Project template".into(),
            builtin: false,
        }));
    }
    Ok(out)
}

#[tauri::command]
pub fn tpl_source(id: String, state: State<'_, AppState>) -> CmdResult<String> {
    if let Some(b) = tpl::builtin::get(&id) {
        return Ok(b.source.to_string());
    }
    if !id.starts_with(TEMPLATE_DIR) {
        return Err(format!("unknown template {id}"));
    }
    fs::read_to_string(resolve(&state.root()?, &id)?).map_err(err)
}

#[tauri::command]
pub async fn tpl_render(
    source: String,
    inputs: serde_json::Map<String, Value>,
    dry_run: bool,
    state: State<'_, AppState>,
    ai: State<'_, crate::ai::AiManager>,
) -> CmdResult<Result<tpl::Rendered, tpl::TemplateError>> {
    let (root, cfg) = {
        let project = state.project.lock().unwrap();
        let project = project.as_ref().ok_or_else(|| "no project is open".to_string())?;
        (project.root.clone(), project.config.clone())
    };
    let provider = if dry_run { None } else { ai.template_provider(&state, tokio::runtime::Handle::current()) };
    let name = if cfg.project_name.trim().is_empty() {
        root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        cfg.project_name.clone()
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut o = tpl::Options::new(&root);
        o.context.insert("date".into(), json!({"iso": chrono::Utc::now().date_naive().to_string()}));
        if let Ok(repo) = git2::Repository::open(&root) {
            if let Ok(head) = repo.head().and_then(|head| head.peel_to_commit()) {
                o.context.insert("git".into(), json!({"sha": head.id().to_string()}));
                o.context.insert("author".into(), json!({"email": head.author().email().unwrap_or("")}));
            }
        }
        o.inputs = inputs;
        o.dry_run = dry_run;
        if let Some(p) = provider {
            o.provider = p;
        }
        o.context.insert(
            "project".into(),
            json!({
                "name": name,
                "version": cfg.version,
                "description": cfg.description,
                "tags": cfg.tags,
                "fqbn": cfg.build.fqbn,
                "baud": cfg.serial.baud,
            }),
        );
        // Template errors are data for the playground, not command failures.
        let policy = mn_privacy::Policy::from_ai_config(cfg.extra.get("ai"))
            .map_err(|e| tpl::TemplateError { message: e.to_string(), line: None })?;
        tpl::render_with_policy(&source, o, policy)
    })
    .await
    .map_err(err)
}

// ---------------------------------------------------------------- notes

/// Every Markdown note in the project (path, text), skipping encrypted notes.
fn all_notes(root: &std::path::Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !name.starts_with('.') && !["node_modules", "target", "dist", "build"].contains(&name.as_str()) {
                    stack.push(e.path());
                }
            } else if ft.is_file() && name.to_lowercase().ends_with(".md") {
                let Ok(text) = fs::read_to_string(e.path()) else { continue };
                if text.contains("#encrypted") {
                    continue;
                }
                let rel = e.path().strip_prefix(root).unwrap_or(&e.path()).to_string_lossy().replace('\\', "/");
                out.push((rel, text));
            }
        }
    }
    out
}

#[tauri::command]
pub async fn md_backlinks(path: String, state: State<'_, AppState>) -> CmdResult<Vec<mn_markdown::links::Backlink>> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || Ok(mn_markdown::links::backlinks(&path, &all_notes(&root)))).await.map_err(err)?
}

/// Resolve a `[[wiki link]]` target to a note path, if one exists.
#[tauri::command]
pub async fn md_resolve(target: String, state: State<'_, AppState>) -> CmdResult<Option<String>> {
    let root = state.root()?;
    tauri::async_runtime::spawn_blocking(move || {
        let names: Vec<String> = all_notes(&root).into_iter().map(|(p, _)| p).collect();
        Ok(mn_markdown::links::resolve(&target, &names).cloned())
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------- projects

/// Create a project folder from a template. `parent` comes from the folder
/// picker; the new folder must not exist.
#[tauri::command]
pub fn project_create(parent: String, name: String, template: String, git: bool) -> CmdResult<String> {
    let clean = mn_project::clean_name(&name)?;
    let parent = std::path::PathBuf::from(parent);
    if !parent.is_absolute() || !parent.is_dir() {
        return Err("pick an existing parent folder".into());
    }
    let root = parent.join(&clean);
    if root.exists() {
        return Err(format!("{} already exists", root.display()));
    }
    let files = mn_project::template_files(&clean, &template, git);
    for (rel, text) in &files {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("has parent")).map_err(err)?;
        fs::write(&p, text).map_err(err)?;
    }
    if git {
        mn_vcs::adapter::init(&root, mn_vcs::adapter::Engine::Git).map_err(err)?;
    }
    Ok(root.to_string_lossy().into_owned())
}

const WORKSPACE: &str = ".maker/workspace.json";

/// Saved column layout for the open project (`.maker/workspace.json`).
#[tauri::command]
pub fn workspace_load(state: State<'_, AppState>) -> CmdResult<Option<Value>> {
    match fs::read_to_string(state.root()?.join(WORKSPACE)) {
        Ok(t) => Ok(serde_json::from_str(&t).ok()),
        Err(_) => Ok(None),
    }
}

/// Written directly (no local-history entry, no file events): it changes
/// whenever a column opens or closes.
#[tauri::command]
pub fn workspace_save(layout: Value, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let text = serde_json::to_string_pretty(&layout).map_err(err)? + "\n";
    if text.len() > 256 * 1024 {
        return Err("workspace layout too large".into());
    }
    fs::create_dir_all(root.join(".maker")).map_err(err)?;
    atomic_write(&root.join(WORKSPACE), text.as_bytes()).map_err(err)
}
