//! Wiki manager and offline wiki viewer (`mn-wiki`): one `WikiService`
//! (managed as `Arc<WikiService>`), one thin command per row of the table in
//! `docs/wiki-manager.md`, and the AI tools from `mn_wiki::tools::specs()`.
//!
//! Commands run on a blocking thread and return the service's types as JSON
//! (same shapes the doc lists).

use super::{AppState, CmdResult};
use mn_mcp::{Gateway, Safety, ToolError, ToolSpec};
use mn_wiki::graph::GraphFilter;
use mn_wiki::hub::PageRef;
use mn_wiki::index::IndexKind;
use mn_wiki::registry::{NewSource, SourcePatch};
use mn_wiki::rename::{PromoteRequest, RenameRequest};
use mn_wiki::search::Scope;
use mn_wiki::service::WikiService;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

type Svc<'a> = State<'a, Arc<WikiService>>;

async fn run<T: Serialize + Send + 'static>(svc: &Svc<'_>, f: impl FnOnce(&WikiService) -> Result<T, String> + Send + 'static) -> CmdResult<Value> {
    let svc = svc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || f(&svc).and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())))
        .await
        .map_err(|e| e.to_string())?
}

fn ok<T>(v: T) -> Result<T, String> {
    Ok(v)
}

fn w<T>(r: mn_wiki::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn wiki_sources(project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.sources(project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_discover(projects: Vec<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.discover(projects))).await
}

#[tauri::command]
pub async fn wiki_add_source(source: NewSource, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.add_source(source))).await
}

#[tauri::command]
pub async fn wiki_remove_source(id: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.remove_source(&id))).await
}

#[tauri::command]
pub async fn wiki_update_source(id: String, patch: SourcePatch, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.update_source(&id, patch))).await
}

#[tauri::command]
pub async fn wiki_refresh(source: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.refresh(source.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_include(project: String, source: String, page: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.include(&project, &source, &page))).await
}

#[tauri::command]
pub async fn wiki_exclude(project: String, source: String, page: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.exclude(&project, &source, &page))).await
}

#[tauri::command]
pub async fn wiki_includes(project: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.includes(&project))).await
}

#[tauri::command]
pub async fn wiki_tree(project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.tree(project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_page(source: String, path: String, project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.page(&source, &path, project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_resolve_link(source: String, path: String, target: String, wiki: bool, project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.resolve_link(&source, &path, &target, wiki, project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_search(query: String, scope: Scope, project: Option<String>, limit: usize, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.search(&query, scope, project.as_deref(), limit))).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // one argument per field the panel sends
pub async fn wiki_related(page: Option<PageRef>, title: String, text: String, project: Option<String>, budget: usize, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.related(page, &title, &text, project.as_deref(), budget))).await
}

#[tauri::command]
pub async fn wiki_context_preview(query: String, project: Option<String>, budget: usize, allow: Vec<String>, cloud: bool, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.cross_context(&query, project.as_deref(), budget, &allow, cloud))).await
}

#[tauri::command]
pub async fn wiki_checks(source: Option<String>, project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.checks(source.as_deref(), project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_graph(filter: GraphFilter, project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.graph(filter, project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_templates(project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| ok(s.templates(project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_create_page(source: String, title: String, template: Option<String>, folder: Option<String>, dry_run: bool, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.create_page(&source, &title, template.as_deref(), folder.as_deref(), dry_run))).await
}

#[tauri::command]
pub async fn wiki_rename_preview(req: RenameRequest, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.rename_preview(&req))).await
}

#[tauri::command]
pub async fn wiki_rename_apply(req: RenameRequest, fingerprint: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.rename_apply(&req, &fingerprint))).await
}

#[tauri::command]
pub async fn wiki_promote_preview(req: PromoteRequest, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.promote_preview(&req))).await
}

#[tauri::command]
pub async fn wiki_promote_apply(req: PromoteRequest, fingerprint: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.promote_apply(&req, &fingerprint))).await
}

#[tauri::command]
pub async fn wiki_index_page(source: String, kind: IndexKind, path: Option<String>, write: bool, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.index_page(&source, kind, path.as_deref(), write))).await
}

#[tauri::command]
pub async fn wiki_insert_toc(source: String, path: String, write: bool, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.insert_toc(&source, &path, write))).await
}

#[tauri::command]
pub async fn wiki_export_site(source: String, out_dir: String, project: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.export_site(&source, &out_dir, project.as_deref()))).await
}

#[tauri::command]
pub async fn wiki_git_status(source: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.git_status(&source))).await
}

#[tauri::command]
pub async fn wiki_git_connect(dir: String, url: String, name: Option<String>, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.git_connect(&dir, &url, name, None))).await
}

#[tauri::command]
pub async fn wiki_git_pull(source: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.git_pull(&source, None))).await
}

#[tauri::command]
pub async fn wiki_git_push(source: String, message: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.git_push(&source, &message, None))).await
}

#[tauri::command]
pub async fn zim_info(source: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.zim_info(&source))).await
}

#[tauri::command]
pub async fn zim_search(source: String, query: String, limit: usize, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.zim_search(&source, &query, limit))).await
}

#[tauri::command]
pub async fn zim_article(source: String, path: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.zim_article(&source, &path))).await
}

#[tauri::command]
pub async fn zim_markdown(source: String, path: String, svc: Svc<'_>) -> CmdResult<Value> {
    run(&svc, move |s| w(s.zim_markdown(&source, &path))).await
}

// ----------------------------------------------------------------- tools

fn name_safety(name: &str) -> &'static str {
    mn_wiki::tools::specs().into_iter().find(|s| s.name == name).map(|s| s.safety).unwrap_or("state_changing")
}

pub fn safety_of(s: &str) -> Safety {
    if s == "read_only" {
        Safety::ReadOnly
    } else {
        Safety::StateChanging
    }
}

/// The AI tools of `mn_wiki::tools`, run for the open project. Whether the
/// model is a cloud model comes from the chat loop ([`crate::tooldest`]);
/// local-only pages are dropped for cloud models by the service.
pub fn register_tools(app: &AppHandle, gw: &Gateway) {
    for spec in mn_wiki::tools::specs() {
        let a = app.clone();
        let name = spec.name;
        gw.register(
            ToolSpec::new(spec.name, spec.description, spec.schema.clone(), safety_of(spec.safety), move |args| {
                let root = a.state::<AppState>().root().ok();
                let project = root.as_ref().map(|r| r.to_string_lossy().into_owned());
                let svc = a.state::<Arc<WikiService>>().inner().clone();
                // Provenance: a real write (not a dry run) by an agent is signed file by file.
                let writes = safety_of(name_safety(name)) != Safety::ReadOnly && args.get("dry_run").and_then(serde_json::Value::as_bool) == Some(false);
                let watch = match (&root, writes && crate::provenance::current_actor().is_some()) {
                    (Some(r), true) => {
                        let dirs: Vec<std::path::PathBuf> = svc.sources(project.as_deref()).into_iter().filter(|s| s.allow_writes).map(|s| std::path::PathBuf::from(s.path)).collect();
                        crate::provenance::snapshot_files(r, &dirs, 5000, 64 << 20).map(|b| (r.clone(), dirs, b))
                    }
                    _ => None,
                };
                let out = svc.tool(name, &args, project.as_deref(), crate::tooldest::is_cloud()).map_err(ToolError::Failed);
                if let (Some((r, dirs, before)), true) = (watch, out.is_ok()) {
                    if let Some(after) = crate::provenance::snapshot_files(&r, &dirs, 5000, 64 << 20) {
                        for (path, b, af) in crate::provenance::snapshot_changes(&before, &after) {
                            crate::provenance::sign_edit_current(&a, path, b, af);
                        }
                    }
                }
                out
            })
            .group("wiki"),
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_wiki_tool_maps_to_a_known_safety() {
        let specs = mn_wiki::tools::specs();
        assert!(specs.iter().any(|s| s.name == "wiki_search"));
        for s in specs {
            assert!(matches!(s.safety, "read_only" | "state_changing"), "{}", s.name);
            assert_eq!(super::safety_of(s.safety) == mn_mcp::Safety::ReadOnly, s.safety == "read_only");
        }
    }
}
