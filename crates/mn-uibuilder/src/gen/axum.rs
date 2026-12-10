//! Rust backend: Axum + rusqlite, one route pair per collection, the schema as Rust constants.

use super::common::seed_json;
use super::{header, Comment, GenFile, Templates};
use crate::design::Design;
use crate::template::{esc_comment, esc_str, raw, vars};
use std::sync::OnceLock;

pub const PORT: u16 = 3002;

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("rust-axum", include_str!("../../templates/rust-axum/files.txt")))
}

fn opt(v: Option<f64>) -> String {
    match v {
        Some(f) => format!("Some({f:?})"),
        None => "None".into(),
    }
}

/// `src/data.rs`: the schema as constants plus validation and SQLite helpers (shared with tauri-app).
pub fn data_rs(d: &Design, design_path: &str) -> Result<String, String> {
    let mut schema = String::new();
    for c in &d.collections {
        let fields: Vec<String> = c
            .fields
            .iter()
            .map(|f| {
                let opts: Vec<String> = f.options.iter().map(|o| format!("\"{}\"", esc_str(o))).collect();
                format!("            Field {{ name: \"{}\", ty: \"{}\", required: {}, min: {}, max: {}, options: &[{}] }},\n", f.name, f.ty, f.required, opt(f.min), opt(f.max), opts.join(", "))
            })
            .collect();
        schema += &format!("    Coll {{\n        name: \"{}\",\n        fields: &[\n{}        ],\n    }},\n", c.name, fields.concat());
    }
    tpl().render("data.rs", &vars([("header", header(design_path, Comment::Slash)), ("schema", schema)]), raw)
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut routes = String::new();
    for c in &d.collections {
        routes += tpl().render("routes", &vars([("name", c.name.clone())]), raw)?.trim_end_matches('\n');
        routes += "\n";
    }
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let main = tpl().render(
        "main.rs",
        &vars([("header", header(design_path, Comment::Slash)), ("title_comment", esc_comment(&name)), ("routes", routes.trim_end().to_string()), ("port", PORT.to_string())]),
        raw,
    )?;
    let cargo = tpl().render("Cargo.toml", &vars([("header", header(design_path, Comment::Hash)), ("crate_name", format!("{}-server", d.slug().replace('_', "-")))]), raw)?;
    let files = vec![
        GenFile { path: format!("{out}/src/main.rs"), text: main, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/src/data.rs"), text: data_rs(d, design_path)?, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/Cargo.toml"), text: cargo, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/seed.json"), text: serde_json::to_string_pretty(&seed_json(d)).unwrap_or_default() + "\n", write_once: false, design_owned: vec![] },
    ];
    Ok((files, vec![format!("Server: cd {out} && cargo run (http://127.0.0.1:{PORT}/api/…)")]))
}
