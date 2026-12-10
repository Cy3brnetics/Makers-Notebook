//! Node backend: Express + better-sqlite3, one set of REST routes per collection.

use super::common::{schema_json, seed_json};
use super::{header, Comment, GenFile, Templates};
use crate::design::Design;
use crate::template::{esc_comment, raw, script_json, vars};
use std::sync::OnceLock;

pub const PORT: u16 = 3001;

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("node-express", include_str!("../../templates/node-express/files.txt")))
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut routes = String::new();
    for c in &d.collections {
        routes += &tpl().render("routes", &vars([("name", c.name.clone())]), raw)?;
    }
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let server = tpl().render(
        "server.js",
        &vars([
            ("header", header(design_path, Comment::Slash)),
            ("title_comment", esc_comment(&name)),
            ("schema", script_json(&schema_json(d)["collections"])),
            ("routes", routes),
            ("port", PORT.to_string()),
        ]),
        raw,
    )?;
    let pkg = tpl().render("package.json", &vars([("slug", d.slug().replace('_', "-")), ("design_path", esc_comment(design_path).replace('"', "'").replace('\\', "/"))]), raw)?;
    // pnpm 11 reads build approvals from here; written once so the user's own settings stay.
    let pnpm = tpl().render("pnpm-workspace.yaml", &vars([("header", header(design_path, Comment::Hash))]), raw)?;
    let files = vec![
        GenFile { path: format!("{out}/server.js"), text: server, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/package.json"), text: pkg, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/pnpm-workspace.yaml"), text: pnpm, write_once: true, design_owned: vec![] },
        GenFile { path: format!("{out}/seed.json"), text: serde_json::to_string_pretty(&seed_json(d)).unwrap_or_default() + "\n", write_once: false, design_owned: vec![] },
    ];
    Ok((
        files,
        vec![
            format!("Server: cd {out} && npm install && npm start (http://127.0.0.1:{PORT}/api/…; set HOST=0.0.0.0 to listen on all interfaces)"),
            "Install scripts: npm 12 and pnpm 11 run dependency install scripts only for listed packages. better-sqlite3 compiles its native binding when installed, so package.json allows it under allowScripts (npm) and pnpm-workspace.yaml under allowBuilds (pnpm); older npm versions ignore the entry.".to_string(),
        ],
    ))
}
