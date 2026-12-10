//! UI builder (`mn-uibuilder`) commands: thin wrappers, `root` is the open
//! project (see the table in `docs/ui-builder.md`).

use super::{AppState, CmdResult};
use mn_uibuilder::Design;
use serde_json::Value;
use tauri::{AppHandle, State};

#[tauri::command]
pub fn uib_catalog() -> mn_uibuilder::CatalogView {
    mn_uibuilder::catalog_view()
}

#[tauri::command]
pub fn uib_starters() -> Vec<mn_uibuilder::Starter> {
    mn_uibuilder::starters()
}

#[tauri::command]
pub fn uib_new_design(name: String, starter: Option<String>) -> CmdResult<Design> {
    mn_uibuilder::new_design(&name, starter.as_deref())
}

#[tauri::command]
pub fn uib_load(path: String, state: State<'_, AppState>) -> CmdResult<Design> {
    mn_uibuilder::load(&state.root()?, &path)
}

#[tauri::command]
pub fn uib_save(path: String, design: Design, state: State<'_, AppState>) -> CmdResult<()> {
    mn_uibuilder::save(&state.root()?, &path, &design)
}

#[tauri::command]
pub fn uib_apply(design: Design, ops: Value) -> CmdResult<mn_uibuilder::ApplyReport> {
    Ok(mn_uibuilder::apply_all(design, mn_uibuilder::parse_ops(ops)?))
}

#[tauri::command]
pub fn uib_validate(design: Design, target: String) -> Vec<mn_uibuilder::Problem> {
    mn_uibuilder::validate_for(&design, &target)
}

/// `page`: optional page id for multi-page designs (added by the UI builder crate; omit for the first page).
#[tauri::command]
pub fn uib_preview(design: Design, page: Option<String>) -> CmdResult<String> {
    mn_uibuilder::preview_html(&design, page.as_deref())
}

/// `backend`: optional backend target for a UI + backend pair.
#[tauri::command]
/// `containers`: also add the container files (Dockerfile, compose.yaml, …),
/// written once so the user's pins and edits survive regeneration.
pub fn uib_generate(path: String, design: Design, target: String, backend: Option<String>, containers: Option<bool>, state: State<'_, AppState>) -> CmdResult<mn_uibuilder::Plan> {
    let root = state.root()?;
    let opts = mn_uibuilder::GenOptions { containers: containers.unwrap_or(false) };
    mn_uibuilder::generate_pair_plan_with(&root, &path, &design, &target, backend.as_deref().filter(|b| !b.is_empty()), &opts)
}

/// Writes the new and changed files; each is signed as the user's edit (provenance).
#[tauri::command]
pub fn uib_write(path: String, design: Design, target: String, backend: Option<String>, containers: Option<bool>, app: AppHandle, state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let root = state.root()?;
    let opts = mn_uibuilder::GenOptions { containers: containers.unwrap_or(false) };
    let plan = mn_uibuilder::generate_pair_plan_with(&root, &path, &design, &target, backend.as_deref().filter(|b| !b.is_empty()), &opts)?;
    let before: std::collections::HashMap<String, Option<Vec<u8>>> = plan.files.iter().filter(|f| f.status == "new" || f.status == "changed").map(|f| (f.path.clone(), crate::read_for_record(&state, &f.path))).collect();
    let written = mn_uibuilder::write(&root, &plan)?;
    for p in &written {
        if let Some(b) = before.get(p) {
            let after = crate::read_for_record(&state, p);
            crate::provenance::sign_human_edit(&app, "uibuilder", p, b.as_deref(), after.as_deref());
        }
    }
    Ok(written)
}

/// `domain`: optional ops domain (empty = everything).
#[tauri::command]
pub fn uib_ops_schema(domain: Option<String>) -> Value {
    mn_uibuilder::ops_schema_for(domain.as_deref().unwrap_or(""))
}

#[tauri::command]
pub fn uib_summary(design: Design) -> String {
    mn_uibuilder::design_summary(&design)
}

#[cfg(test)]
mod tests {
    /// The preview iframe runs one fixed script, allowed by hash in the app's CSP.
    #[test]
    fn tauri_csp_allows_the_preview_runtime_by_hash() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().expect("a CSP string");
        let hash = mn_uibuilder::preview_csp_hash();
        let script_src = csp.split(';').map(str::trim).find(|d| d.starts_with("script-src")).expect("a script-src directive");
        assert!(script_src.contains(&hash), "add {hash} to script-src in src-tauri/tauri.conf.json (current: {script_src})");
        assert!(script_src.contains("'self'"));
    }
}
