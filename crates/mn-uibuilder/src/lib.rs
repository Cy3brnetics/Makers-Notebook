//! Maker's Notebook UI builder.
//!
//! A design document (`ui/<name>.ui.json`) is a tree of catalog components
//! with state variables, handlers, pages and a theme. People (drag and drop)
//! and models (typed [`ops::Op`]s) edit it; [`gen::generate`] turns it into
//! working code for a target from hand-written templates, never from a model.
//!
//! - [`catalog`]: the hard-coded components (`data/components.txt`), style tokens, themes, handler kinds, targets
//! - [`design`]: the document
//! - [`ops`]: typed edits, validation with nearest-name suggestions, the compact schema and summary for models
//! - [`gen`]: generators per target, preview HTML, plan/write with user-code regions kept
//! - [`starters`]: ready-made designs

pub mod catalog;
pub mod design;
pub mod gen;
pub mod ops;
pub mod regions;
pub mod starters;
pub mod template;

pub use design::Design;
pub use gen::{generate, generate_pair, plan, write, GeneratedProject, Plan};
pub use ops::{apply, apply_all, design_summary, ops_schema, ops_schema_for, parse_ops, validate, validate_for, validate_record, ApplyReport, Op, Problem};
pub use starters::{starters, Starter};

use serde::Serialize;
use std::path::Path;

/// Everything the editor needs to draw palettes and panels.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogView {
    pub components: Vec<catalog::Component>,
    pub targets: Vec<catalog::TargetInfo>,
    pub style: Vec<(String, Vec<String>)>,
    pub themes: Vec<String>,
    pub radii: Vec<String>,
    pub fonts: Vec<String>,
    pub icons: Vec<String>,
    pub handler_kinds: Vec<HandlerKindView>,
    pub state_types: Vec<String>,
    pub backends: Vec<String>,
    pub domains: Vec<(String, String)>,
    pub modes: Vec<String>,
    pub field_types: Vec<String>,
    pub breakpoints: Vec<String>,
    pub responsive: Vec<(String, Vec<String>)>,
    pub slots: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandlerKindView {
    pub kind: String,
    pub about: String,
    /// "name:type", optional names end in `?`.
    pub params: Vec<String>,
}

pub fn catalog_view() -> CatalogView {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    CatalogView {
        components: catalog::catalog().to_vec(),
        targets: catalog::targets(),
        style: catalog::STYLE.iter().map(|(k, v)| (k.to_string(), s(v))).collect(),
        themes: catalog::PRESETS.iter().map(|p| p.id.to_string()).collect(),
        radii: s(catalog::RADII),
        fonts: s(catalog::FONTS),
        icons: s(catalog::ICONS),
        handler_kinds: catalog::HANDLER_KINDS.iter().map(|(k, p, a)| HandlerKindView { kind: k.to_string(), about: a.to_string(), params: s(p) }).collect(),
        state_types: s(catalog::STATE_TYPES),
        backends: s(catalog::BACKENDS),
        domains: catalog::DOMAINS.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        modes: s(catalog::MODES),
        field_types: s(catalog::FIELD_TYPES),
        breakpoints: s(catalog::BREAKPOINTS),
        responsive: catalog::RESPONSIVE.iter().map(|(k, v)| (k.to_string(), s(v))).collect(),
        slots: s(design::SLOTS),
    }
}

/// A new design, empty or from a starter id.
pub fn new_design(name: &str, starter: Option<&str>) -> Result<Design, String> {
    let mut d = match starter.filter(|s| !s.is_empty()) {
        Some(id) => starters().into_iter().find(|s| s.id == id).map(|s| s.design).ok_or_else(|| {
            let names: Vec<String> = starters().into_iter().map(|s| s.id).collect();
            format!("unknown starter {id}; starters: {}", names.join(", "))
        })?,
        None => Design::new(name),
    };
    if !name.trim().is_empty() {
        d.name = name.trim().to_string();
    }
    Ok(d)
}

/// Read a design file from the project.
pub fn load(root: &Path, path: &str) -> Result<Design, String> {
    let full = mn_project::resolve(root, path)?;
    let text = std::fs::read_to_string(&full).map_err(|e| format!("{path}: {e}"))?;
    Design::from_json(&text)
}

/// Save a design file (stable, pretty JSON).
pub fn save(root: &Path, path: &str, d: &Design) -> Result<(), String> {
    if !path.ends_with(".ui.json") {
        return Err("UI designs are saved as <name>.ui.json".into());
    }
    let full = mn_project::resolve(root, path)?;
    if let Some(dir) = full.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    mn_project::atomic_write(&full, d.to_json().as_bytes()).map_err(|e| format!("{path}: {e}"))
}

/// Generate for a target (paired with `backend`, or the design's backend when None) and compare with the files on disk.
pub fn generate_plan(root: &Path, path: &str, d: &Design, target: &str) -> Result<Plan, String> {
    plan(root, &generate(d, target, path)?)
}

/// Generate a frontend + optional backend pair and compare with the files on disk.
pub fn generate_pair_plan(root: &Path, path: &str, d: &Design, target: &str, backend: Option<&str>) -> Result<Plan, String> {
    plan(root, &generate_pair(d, target, backend, path)?)
}

/// Generate for a target and write the new and changed files.
pub fn generate_write(root: &Path, path: &str, d: &Design, target: &str) -> Result<Vec<String>, String> {
    write(root, &generate_plan(root, path, d, target)?)
}

/// Generate a pair and write the new and changed files.
pub fn generate_pair_write(root: &Path, path: &str, d: &Design, target: &str, backend: Option<&str>) -> Result<Vec<String>, String> {
    write(root, &generate_pair_plan(root, path, d, target, backend)?)
}

/// Options for one generation.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GenOptions {
    /// Add container files (Dockerfile, .dockerignore, compose.yaml, …) as
    /// write-once files.
    pub containers: bool,
}

fn generate_with(path: &str, d: &Design, target: &str, backend: Option<&str>, opts: &GenOptions) -> Result<gen::GeneratedProject, String> {
    let backend = backend.filter(|b| !b.is_empty());
    let mut g = match backend {
        Some(_) => gen::generate_pair(d, target, backend, path)?,
        None => gen::generate(d, target, path)?,
    };
    if opts.containers {
        // `generate` may pair with the design's own backend.
        let paired = g.target.split_once('+').map(|(_, b)| b.to_string());
        gen::add_containers(&mut g, d, target, backend.map(str::to_string).or(paired).as_deref());
    }
    Ok(g)
}

/// [`generate_plan`] with options.
pub fn generate_plan_with(root: &Path, path: &str, d: &Design, target: &str, opts: &GenOptions) -> Result<Plan, String> {
    plan(root, &generate_with(path, d, target, None, opts)?)
}

/// [`generate_pair_plan`] with options.
pub fn generate_pair_plan_with(root: &Path, path: &str, d: &Design, target: &str, backend: Option<&str>, opts: &GenOptions) -> Result<Plan, String> {
    plan(root, &generate_with(path, d, target, backend, opts)?)
}

/// [`generate_pair_write`] with options.
pub fn generate_pair_write_with(root: &Path, path: &str, d: &Design, target: &str, backend: Option<&str>, opts: &GenOptions) -> Result<Vec<String>, String> {
    write(root, &generate_pair_plan_with(root, path, d, target, backend, opts)?)
}

/// HTML for the live preview (sandboxed iframe, GPIO simulated, data in memory), opening `page` first.
pub fn preview_html(d: &Design, page: Option<&str>) -> Result<String, String> {
    gen::web::preview(d, page)
}

/// `'sha256-…'` of the preview's only inline script: add it to the app CSP's `script-src`.
pub fn preview_csp_hash() -> String {
    gen::web::preview_csp_hash()
}

#[cfg(test)]
mod tests;
