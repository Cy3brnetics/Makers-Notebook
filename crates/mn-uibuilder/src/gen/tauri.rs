//! Tauri 2 desktop app: the React frontend (data mode "tauri") plus a
//! src-tauri shell whose commands store the collections in SQLite.

use super::{axum, binary_file, header, react, Comment, GenFile, Templates};

/// A 32×32 RGBA placeholder icon (replace with `npx tauri icon your-logo.png`).
const ICON_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAASUlEQVR42u3WMQoAIAhAUW/YCTurrQ1puFjo/+AkwhsVoZ8aUzVjAAAIAfasffSmDsDa9QCc6gPw6gG4DQAAAGoB+IgApALoRQt4cTth5wRjdQAAAABJRU5ErkJggg==";
use crate::design::Design;
use crate::template::{esc_comment, esc_str, raw, vars};
use std::sync::OnceLock;

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("tauri-app", include_str!("../../templates/tauri-app/files.txt")))
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let (mut files, _) = react::files(d, design_path, out, None, true)?;
    let h = header(design_path, Comment::Slash);
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let slug = d.slug().replace('_', "-");
    let t = tpl();
    let st = format!("{out}/src-tauri");
    files.extend([
        react::f(format!("{st}/src/main.rs"), t.render("main.rs", &vars([("header", h.clone()), ("title_comment", esc_comment(&name))]), raw)?),
        react::f(format!("{st}/src/data.rs"), axum::data_rs(d, design_path)?),
        react::f(format!("{st}/build.rs"), t.render("build.rs", &vars([("header", h.clone())]), raw)?),
        react::f(format!("{st}/Cargo.toml"), t.render("Cargo.toml", &vars([("header_hash", header(design_path, Comment::Hash)), ("crate_name", format!("{slug}-app"))]), raw)?),
        react::f(format!("{st}/tauri.conf.json"), t.render("tauri.conf.json", &vars([("title_json", esc_str(&name)), ("identifier", format!("com.makersnotebook.{}", d.slug().replace('_', "")))]), raw)?),
        react::f(format!("{st}/capabilities/default.json"), t.render("capabilities.json", &vars([]), raw)?),
        GenFile { write_once: true, ..binary_file(format!("{st}/icons/icon.png"), ICON_PNG_B64) },
    ]);
    let notes = vec![
        format!("Desktop app: cd {out} && npm install && npx tauri dev (needs the Rust toolchain and the Tauri system libraries); npx tauri build makes installers."),
        "Icons: replace the placeholder with npx tauri icon your-logo.png (it is written once and then left alone).".into(),
        "Data: SQLite in the app's data folder, through the uib_list/uib_get/uib_create/uib_update/uib_delete commands in src-tauri/src/main.rs.".into(),
    ];
    Ok((files, notes))
}
