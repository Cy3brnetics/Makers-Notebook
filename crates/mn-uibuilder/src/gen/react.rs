//! React (Vite + TypeScript + React Router): every node becomes an
//! instantiation of the hand-written library (`templates/react/lib.tsx`);
//! bound props read the store, inputs write back through `set_<prop>`,
//! events run handlers through `on_<event>`.

use super::common::{pascal, routes_json, schema_json, seed_json};
use super::web::{self, effective, style_classes};
use super::{custom_code, header, indent, side, Comment, GenFile, Templates};
use crate::catalog::{component, Component};
use crate::design::{Design, Node};
use crate::template::{esc_comment, esc_html, esc_str, raw, script_json, vars};
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

pub const LIB: &str = include_str!("../../templates/react/lib.tsx");

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("react", include_str!("../../templates/react/files.txt")))
}

/// Props an input writes back (same list for every framework).
pub fn writable(n: &Node) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(c) = component(&n.ty) {
        if !c.value.is_empty() {
            v.push(c.value.clone());
        }
    }
    match n.ty.as_str() {
        "joystick" => v.push("y".into()),
        "modal" => v.push("open".into()),
        _ => {}
    }
    v
}

/// A JS literal for a value (safe inside TSX/Vue expressions).
pub fn lit(v: &Value) -> String {
    script_json(v)
}

/// The TS type of a state variable.
pub fn ts_type(ty: &str) -> &'static str {
    match ty {
        "bool" => "boolean",
        "int" | "number" => "number",
        "list" => "Record<string, unknown>[]",
        "record" => "Record<string, unknown>",
        _ => "string",
    }
}

pub fn field_ts(ty: &str) -> &'static str {
    match ty {
        "int" | "number" | "ref" => "number",
        "bool" => "boolean",
        _ => "string",
    }
}

fn jsx(d: &Design, n: &Node, depth: usize, target: &str, out: &mut String) {
    let pad = "  ".repeat(depth);
    let Some(c) = component(&n.ty).filter(|c| c.supports(target)) else {
        out.push_str(&format!("{pad}{{/* {} {} is not available for this target */}}\n", esc_comment(&n.ty).replace("*/", ""), n.id));
        return;
    };
    let name = format!("Mn.Mn{}", pascal(&n.ty));
    let mut attrs = vec![format!("id=\"{}\"", n.id)];
    let (cls, width) = style_classes(n);
    if !cls.is_empty() {
        attrs.push(format!("cls=\"{}\"", esc_html(&cls)));
    }
    if let Some(px) = width.strip_prefix(" style=\"width:").and_then(|w| w.strip_suffix("\"")) {
        attrs.push(format!("style={{{{ width: \"{px}\" }}}}"));
    }
    attrs.extend(prop_attrs(d, n, c, |var| format!("ui.{var}"), |p, var| format!("set_{p}={{(v: unknown) => set(\"{var}\", v)}}"), |e, h| format!("on_{e}={{(v: unknown) => run(\"{h}\", v)}}"), |p, l| format!("{p}={{{l}}}")));
    let open = format!("{pad}<{name} {}", attrs.join(" "));
    if n.children.is_empty() {
        out.push_str(&format!("{open} />\n"));
    } else {
        out.push_str(&format!("{open}>\n"));
        for ch in &n.children {
            jsx(d, ch, depth + 1, target, out);
        }
        out.push_str(&format!("{pad}</{name}>\n"));
    }
}

/// Attributes for a node's props, bindings and events, in a framework's syntax.
pub fn prop_attrs(d: &Design, n: &Node, c: &Component, bound: impl Fn(&str) -> String, setter: impl Fn(&str, &str) -> String, event: impl Fn(&str, &str) -> String, attr: impl Fn(&str, &str) -> String) -> Vec<String> {
    let mut out = Vec::new();
    let w = writable(n);
    for p in &c.props {
        if let Some(var) = n.bindings.get(&p.name).filter(|v| d.var(v).is_some()) {
            out.push(attr(&p.name, &bound(var)));
            if w.contains(&p.name) {
                out.push(setter(&p.name, var));
            }
            continue;
        }
        let v = effective(d, n, &p.name);
        if v.is_null() || (p.kind == "records" && v.as_array().is_some_and(Vec::is_empty)) || (p.kind == "record" && v.as_object().is_some_and(Map::is_empty)) {
            continue;
        }
        out.push(attr(&p.name, &lit(&v)));
    }
    for e in &c.events {
        if let Some(h) = n.events.get(e).filter(|h| d.handler(h).is_some()) {
            out.push(event(e, h));
        }
    }
    out
}

pub fn component_name(page_id: &str) -> String {
    format!("{}Page", pascal(page_id))
}

/// The custom code region object for the handlers file.
pub fn custom(d: &Design, target: &str) -> Result<(String, Vec<String>), String> {
    let mut s = String::new();
    let mut owned = Vec::new();
    for h in d.handlers.iter().filter(|h| h.kind == "custom_code") {
        let code = custom_code(h, target);
        if !code.trim().is_empty() {
            owned.push(h.id.clone());
        }
        let body = if code.trim().is_empty() { "    // your code here\n".to_string() } else { indent(code, "    ") };
        s += &tpl().render("custom", &vars([("id", h.id.clone()), ("code", body)]), raw)?;
    }
    Ok((s, owned))
}

pub fn handlers_ts(d: &Design, target: &str, h: &str, custom_s: String, fw_import: &str, use_page: &str) -> Result<String, String> {
    tpl().render("handlers.ts", &vars([("header", h.to_string()), ("handlers", script_json(&handlers_json(d, target))), ("custom", custom_s), ("fw_import", fw_import.into()), ("use_page", use_page.into())]), raw)
}

/// The shared TS modules (device, schema, api, icons, custom elements) for React, Vue and the Tauri app.
pub fn shared_ts(d: &Design, out: &str, h: &str, mode: &str, tauri: bool) -> Result<Vec<GenFile>, String> {
    let t = tpl();
    let tauri_flag = if tauri { "true".to_string() } else { String::new() };
    let mode_comment = match mode {
        "rest" => "a REST backend at VITE_API_BASE (default /api, proxied by Vite in development).",
        "tauri" => "the desktop app's Rust commands (SQLite).",
        _ => "the browser's localStorage, starting from the seed records.",
    };
    Ok(vec![
        f(format!("{out}/src/ui/device.ts"), t.render("device.ts", &vars([("header", h.to_string()), ("api_base", d.settings.api_base.trim().trim_end_matches('/').to_string()), ("poll_ms", d.settings.poll_ms.max(200).to_string())]), esc_str)?),
        f(format!("{out}/src/ui/schema.ts"), t.render("schema.ts", &vars([("header", h.to_string()), ("schema", script_json(&schema_json(d))), ("seed", script_json(&seed_json(d))), ("pages", script_json(&pages_json(d)))]), raw)?),
        f(
            format!("{out}/src/ui/api.ts"),
            t.render("api.ts", &vars([("header", h.to_string()), ("mode", mode.into()), ("mode_comment", mode_comment.into()), ("slug", d.slug()), ("tauri", tauri_flag), ("typed", typed_api(d, t)?)]), raw)?,
        ),
        f(format!("{out}/src/ui/icons.ts"), format!("{h}\nexport const ICONS: Record<string, string> = {};\n", icons_ts())),
        f(format!("{out}/src/ui/mn-elements.js"), format!("{h}\n{}", web::ELEMENTS_JS)),
        f(format!("{out}/src/ui/mn-elements.d.ts"), format!("{h}\n// Side-effect module: defines the mn-* custom elements.\nexport {{}};\n")),
    ])
}

pub fn handlers_json(d: &Design, target: &str) -> Value {
    let mut m = Map::new();
    for h in &d.handlers {
        let params: Map<String, Value> = h.params.iter().filter(|(k, _)| *k != "code").map(|(k, v)| (k.clone(), v.clone())).collect();
        m.insert(h.id.clone(), json!({ "kind": h.kind, "side": side(d, h, target), "params": params }));
    }
    Value::Object(m)
}

pub fn icons_ts() -> String {
    let mut m = Map::new();
    for name in crate::catalog::ICONS {
        m.insert(name.to_string(), json!(web::icons().body(name).unwrap_or_default().trim_end()));
    }
    script_json(&Value::Object(m))
}

/// Pages for the client routers: id, title, path, layout, hidden.
pub fn pages_json(d: &Design) -> Value {
    Value::Array(d.pages.iter().map(|p| json!({ "id": p.id, "title": p.title, "path": d.route(p), "layout": p.layout, "hidden": p.hidden })).collect())
}

/// Typed collection helpers for the API client.
pub fn typed_api(d: &Design, typed_tpl: &Templates) -> Result<String, String> {
    let mut s = String::new();
    for c in &d.collections {
        let fields: String = c.fields.iter().map(|f| format!("  {}?: {} | null;\n", f.name, field_ts(&f.ty))).collect();
        s += &typed_tpl.render("typed", &vars([("name", c.name.clone()), ("type_name", record_type(&c.name)), ("fields", fields)]), raw)?;
    }
    Ok(s)
}

/// `parts` → `Part`, `categories` → `Category`, `stock` → `StockRecord`.
pub fn record_type(coll: &str) -> String {
    let p = pascal(coll);
    if let Some(stem) = p.strip_suffix("ies") {
        format!("{stem}y")
    } else if p.ends_with('s') && !p.ends_with("ss") && p.len() > 1 {
        p[..p.len() - 1].to_string()
    } else {
        format!("{p}Record")
    }
}

pub fn state_parts(d: &Design) -> (String, Value, Value) {
    let ty: String = d.state.iter().map(|v| format!("  {}: {};\n", v.name, ts_type(&v.ty))).collect();
    let types: Map<String, Value> = d.state.iter().map(|v| (v.name.clone(), json!(v.ty))).collect();
    let defaults: Map<String, Value> = d.state.iter().map(|v| (v.name.clone(), v.default.clone())).collect();
    (ty, Value::Object(types), Value::Object(defaults))
}

pub fn data_mode(d: &Design, backend: Option<&str>, tauri: bool) -> &'static str {
    if tauri && !d.collections.is_empty() {
        "tauri"
    } else if backend.is_some() {
        "rest"
    } else {
        "local"
    }
}

pub fn backend_port(backend: Option<&str>) -> String {
    match backend {
        Some("node-express") => super::express::PORT.to_string(),
        Some("rust-axum") => super::axum::PORT.to_string(),
        Some("python-fastapi") => "8000".into(),
        _ => String::new(),
    }
}

pub fn f(path: String, text: String) -> GenFile {
    GenFile { path, text, write_once: false, design_owned: vec![] }
}

/// The React project. `tauri` = the frontend of the tauri-app target.
pub fn files(d: &Design, design_path: &str, out: &str, backend: Option<&str>, tauri: bool) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let target = if tauri { "tauri-app" } else { "react" };
    let h = header(design_path, Comment::Slash);
    let t = tpl();
    let mut files = Vec::new();
    let mut imports = String::new();
    let mut routes = String::new();
    for p in &d.pages {
        let comp = component_name(&p.id);
        imports += &format!("import {comp} from \"./pages/{comp}\";\n");
        routes += &format!("            <Route path=\"{}\" element={{<{comp} />}} />\n", d.route(p));
        let mut body = String::new();
        jsx(d, &p.root, 2, target, &mut body);
        files.push(f(
            format!("{out}/src/pages/{comp}.tsx"),
            t.render("page.tsx", &vars([("header", h.clone()), ("title_comment", esc_comment(&p.title)), ("route", d.route(p)), ("component", comp), ("jsx", body)]), raw)?,
        ));
    }
    let slot = |name: &str, tag: &str, extra: &str, depth: usize| -> String {
        let Some(n) = d.shell.get(name) else { return String::new() };
        let pad = "  ".repeat(depth);
        let mut s = String::new();
        jsx(d, n, depth + 1, target, &mut s);
        format!("{pad}{{layout && (\n{pad}  <{tag} className=\"mn-shell-{name}\"{extra}>\n{s}{pad}  </{tag}>\n{pad})}}\n")
    };
    let (state_type, types, defaults) = state_parts(d);
    let (custom_s, owned) = custom(d, target)?;
    let mode = data_mode(d, backend, tauri);
    let tauri_flag = if tauri { "true".to_string() } else { String::new() };
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    files.extend([
        f(format!("{out}/package.json"), t.render("package.json", &vars([("slug", d.slug().replace('_', "-")), ("tauri", tauri_flag)]), raw)?),
        f(format!("{out}/vite.config.ts"), t.render("vite.config.ts", &vars([("header", h.clone()), ("proxy", backend_port(backend))]), raw)?),
        f(format!("{out}/tsconfig.json"), t.render("tsconfig.json", &vars([]), raw)?),
        f(format!("{out}/index.html"), t.render("index.html", &vars([("header_html", header(design_path, Comment::Html)), ("title", name)]), esc_html)?),
        f(format!("{out}/src/main.tsx"), t.render("main.tsx", &vars([("header", h.clone())]), raw)?),
        f(
            format!("{out}/src/App.tsx"),
            t.render(
                "App.tsx",
                &vars([("header", h.clone()), ("page_imports", imports), ("routes", routes), ("header_slot", slot("header", "header", "", 3)), ("sidebar_slot", slot("sidebar", "aside", " aria-label=\"Sidebar\"", 4)), ("footer_slot", slot("footer", "footer", "", 3))]),
                raw,
            )?,
        ),
        f(format!("{out}/src/ui/state.ts"), t.render("state.ts", &vars([("header", h.clone()), ("state_type", state_type), ("types", script_json(&types)), ("defaults", script_json(&defaults))]), raw)?),
        GenFile { path: format!("{out}/src/ui/handlers.ts"), text: handlers_ts(d, target, &h, custom_s, "import { useEffect } from \"react\";\n", "  useEffect(() => {\n    params = ps;\n  });\n")?, write_once: false, design_owned: owned },
        f(format!("{out}/src/ui/lib.tsx"), format!("{h}\n{LIB}")),
        f(format!("{out}/src/ui/ui.css"), format!("{}\n{}", header(design_path, Comment::Css), web::css(d))),
    ]);
    files.extend(shared_ts(d, out, &h, mode, tauri)?);
    let _ = routes_json;
    let notes = if tauri {
        vec![]
    } else {
        vec![
            format!("Frontend: cd {out} && npm install && npm run dev (http://localhost:5173); npm run build makes dist/."),
            match mode {
                "rest" => "Data: the paired backend at /api (Vite proxies it in development).".into(),
                _ => "Data: kept in the browser (localStorage), starting from the seed records.".into(),
            },
        ]
    };
    Ok((files, notes))
}
