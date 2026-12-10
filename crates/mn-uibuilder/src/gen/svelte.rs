//! Svelte 5 (runes): UiApp.svelte + a state module + handlers + helper parts.

use super::common::pascal;
use super::web::{effective, style_classes, text_of};
use super::{custom_code, header, indent, web, Comment, GenFile, Templates};
use crate::catalog::component;
use crate::design::{Design, Node};
use crate::template::{esc_comment, esc_str, esc_svelte, raw, script_json, vars, Vars};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::OnceLock;

const T: &str = "svelte";

fn comps() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse(T, include_str!("../../templates/svelte/components.txt")))
}
fn files_tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("svelte files", include_str!("../../templates/svelte/files.txt")))
}
fn parts() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("svelte parts", include_str!("../../templates/svelte/parts.txt")))
}

const PARTS: &[(&str, &str)] = &[("gauge", "Gauge"), ("chart", "Chart"), ("log", "Log"), ("joystick", "Joystick")];

/// Props an input writes back.
fn writable(n: &Node) -> Vec<String> {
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

fn js(v: &Value) -> String {
    script_json(v)
}

struct Cx<'a> {
    d: &'a Design,
    loc: Map<String, Value>,
    used: BTreeSet<&'static str>,
    used2: BTreeSet<String>,
    elements: bool,
    target: &'static str,
}

fn node_vars(cx: &mut Cx, n: &Node) -> Vars {
    let d = cx.d;
    let (cls, attrs) = style_classes(n);
    let mut v = vars([("id", n.id.clone()), ("cls", cls), ("attrs", attrs), ("type", n.ty.clone())]);
    let Some(c) = component(&n.ty) else { return v };
    let w = writable(n);
    for p in &c.props {
        let name = &p.name;
        v.insert(name.clone(), text_of(&n.prop(name)));
        let (j, a, t) = if let Some(var) = n.bindings.get(name).filter(|b| d.var(b).is_some()) {
            let e = if p.kind == "list" { format!("split(ui.{var})") } else { format!("ui.{var}") };
            (e.clone(), format!("{{{e}}}"), format!("{{{e}}}"))
        } else if w.contains(name) {
            let key = format!("{}_{}", n.id, name);
            cx.loc.insert(key.clone(), effective(d, n, name));
            let e = format!("loc.{key}");
            (e.clone(), format!("{{{e}}}"), format!("{{{e}}}"))
        } else {
            let val = effective(d, n, name);
            let val = if n.ty == "image" && name == "src" && text_of(&val).trim().to_ascii_lowercase().starts_with("javascript:") { json!("") } else { val };
            let a = match &val {
                Value::String(s) => format!("\"{}\"", esc_svelte(s)),
                other => format!("{{{}}}", js(other)),
            };
            (js(&val), a, esc_svelte(&text_of(&val)))
        };
        v.insert(format!("j_{name}"), j);
        v.insert(format!("a_{name}"), a);
        v.insert(format!("t_{name}"), t);
        if w.contains(name) {
            let (commit, local) = match n.bindings.get(name).filter(|b| d.var(b).is_some()) {
                Some(var) => (format!("set(\"{var}\", v); "), format!("local(\"{var}\", v); ")),
                None => (format!("loc.{}_{} = v; ", n.id, name), format!("loc.{}_{} = v; ", n.id, name)),
            };
            v.insert(format!("commit_{name}"), commit);
            v.insert(format!("local_{name}"), local);
        }
    }
    for e in &c.events {
        let h = n.events.get(e).filter(|h| d.handler(h).is_some()).cloned().unwrap_or_default();
        v.insert(format!("run_{e}"), if h.is_empty() { String::new() } else { format!("run(\"{h}\", v); ") });
        v.insert(format!("on_{e}"), h);
    }
    v
}

fn parts2() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("svelte parts2", include_str!("../../templates/svelte/parts2.txt")))
}

/// Components rendered by the shared custom elements, and their tag.
fn element_tag(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "menu" => "mn-menu",
        "pagination" => "mn-pagination",
        "markdown" => "mn-markdown",
        "bar_chart" => "mn-bar-chart",
        "pie_chart" => "mn-pie-chart",
        "calendar_month" => "mn-calendar",
        "list" => "mn-list",
        "card_grid" => "mn-card-grid",
        "data_table" => "mn-data-table",
        "kanban_column" => "mn-kanban",
        "collection_form" => "mn-record-form",
        "record_detail" => "mn-record-detail",
        "login_form" => "mn-login-form",
        _ => return None,
    })
}

/// Props given to the element as properties (the rest are attributes).
const PROPERTIES: &[(&str, &str)] = &[("rows", "rows"), ("record", "record"), ("markdown.text", "text"), ("bar_chart.data", "data"), ("pie_chart.data", "data"), ("collection_form.value", "value")];

fn element_markup(cx: &mut Cx, n: &Node, c: &crate::catalog::Component, tag: &str) -> String {
    cx.elements = true;
    let d = cx.d;
    let (cls, attrs) = style_classes(n);
    let mut out = format!("<{tag} id=\"{}\" class=\"{}\"{attrs}", n.id, esc_svelte(&cls));
    for p in &c.props {
        let prop_name = PROPERTIES.iter().find(|(k, _)| *k == p.name || *k == format!("{}.{}", n.ty, p.name)).map(|(_, v)| *v);
        if matches!(p.name.as_str(), "link_to" | "then") {
            continue;
        }
        let bound = n.bindings.get(&p.name).filter(|v| d.var(v).is_some());
        let key = prop_name.map(str::to_string).unwrap_or_else(|| p.name.replace('_', "-"));
        if let Some(var) = bound {
            out += &format!(" {key}={{ui.{var}}}");
            continue;
        }
        let v = effective(d, n, &p.name);
        if prop_name.is_some() {
            if !(v.is_null() || v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(Map::is_empty)) {
                out += &format!(" {key}={{{}}}", js(&v));
            }
            continue;
        }
        if n.ty == "list" && p.name == "items" {
            if text_of(&n.prop("collection")).is_empty() {
                let rows: Vec<Value> = text_of(&v).lines().filter(|l| !l.trim().is_empty()).enumerate().map(|(i, l)| json!({ "id": i + 1, "title": l.trim() })).collect();
                out += &format!(" rows={{{}}} title-field=\"title\"", js(&Value::Array(rows)));
            }
            continue;
        }
        let text = match &v {
            Value::Bool(b) => b.to_string(),
            other => text_of(other),
        };
        if n.ty == "list" && p.name == "title_field" && text.is_empty() && text_of(&n.prop("collection")).is_empty() {
            continue;
        }
        out += &format!(" {key}=\"{}\"", esc_svelte(&text));
    }
    let ev = |e: &str| n.events.get(e).filter(|h| d.handler(h).is_some()).map(|h| format!("run(\"{h}\", e.detail); ")).unwrap_or_default();
    let set_value = |prop: &str| n.bindings.get(prop).filter(|v| d.var(v).is_some()).map(|v| format!("set(\"{v}\", e.detail); ")).unwrap_or_default();
    let link = text_of(&n.prop("link_to"));
    let nav = if link.is_empty() { String::new() } else { format!("go(\"{link}\", {{ id: e.detail && e.detail.id }}); ") };
    let then = text_of(&n.prop("then"));
    let then_nav = if then.is_empty() { String::new() } else { format!("go(\"{then}\", {{ id: e.detail && e.detail.id }}); ") };
    let mut handlers = String::new();
    match n.ty.as_str() {
        "menu" | "list" | "card_grid" | "data_table" | "kanban_column" => {
            let body = format!("{}{nav}", ev("select"));
            if !body.is_empty() {
                handlers += &format!(" onmn-select={{(e) => {{ {body}}}}}");
            }
        }
        "pagination" | "calendar_month" => {
            let body = format!("{}{}", set_value("value"), ev("change"));
            if !body.is_empty() {
                handlers += &format!(" onmn-change={{(e) => {{ {body}}}}}");
            }
        }
        "collection_form" | "login_form" => {
            let body = format!("{}{}{then_nav}", set_value("value"), ev("submit"));
            if !body.is_empty() {
                handlers += &format!(" onmn-submit={{(e) => {{ {body}}}}}");
            }
        }
        _ => {}
    }
    out + &handlers + &format!("></{tag}>\n")
}

fn part_markup(cx: &mut Cx, n: &Node, c: &crate::catalog::Component) -> String {
    let d = cx.d;
    let name = pascal(&n.ty);
    cx.used2.insert(name.clone());
    if matches!(n.ty.as_str(), "tab_bar" | "feature_grid" | "empty_state" | "list_item") {
        cx.used2.insert("Icon".into());
    }
    let (cls, attrs) = style_classes(n);
    let mut a = vec![format!("id=\"{}\"", n.id)];
    if !cls.is_empty() {
        a.push(format!("cls=\"{}\"", esc_svelte(&cls)));
    }
    if let Some(px) = attrs.strip_prefix(" style=\"width:").and_then(|w| w.strip_suffix('"')) {
        a.push(format!("style=\"width:{px}\""));
    }
    a.extend(super::react::prop_attrs(d, n, c, |var| format!("ui.{var}"), |p, var| format!("set_{p}={{(v) => set(\"{var}\", v)}}"), |e, h| format!("on_{e}={{(v) => run(\"{h}\", v)}}"), |p, l| format!("{p}={{{l}}}")));
    format!("<Mn{name} {} />\n", a.join(" "))
}

fn node(cx: &mut Cx, n: &Node, page: Option<&str>) -> Result<String, String> {
    let t = comps();
    let target = cx.target;
    let Some(c) = component(&n.ty).filter(|c| c.supports(target)) else {
        return t.render("unsupported", &vars([("type", n.ty.clone()), ("id", n.id.clone())]), esc_svelte);
    };
    if let Some(tag) = element_tag(&n.ty) {
        return Ok(element_markup(cx, n, c, tag));
    }
    if !t.has(&n.ty) {
        return Ok(part_markup(cx, n, c));
    }
    if let Some((_, part)) = PARTS.iter().find(|(ty, _)| *ty == n.ty) {
        cx.used.insert(part);
    }
    let mut v = node_vars(cx, n);
    let mut children = String::new();
    if n.ty != "tabs" && n.ty != "accordion" {
        for ch in &n.children {
            children += &node(cx, ch, None)?;
        }
    }
    v.insert("children".into(), children);
    match n.ty.as_str() {
        "page" => {
            v.insert("page_id".into(), page.unwrap_or("main").into());
            v.insert("kit".into(), if target == "sveltekit" { "true".into() } else { String::new() });
        }
        "card" => {
            let has = !text_of(&effective(cx.d, n, "title")).is_empty() || n.bindings.contains_key("title");
            v.insert("has_title".into(), if has { "true".into() } else { String::new() });
        }
        "tabs" | "accordion" => {
            let labels: Vec<String> = effective(cx.d, n, "labels").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let (mut buttons, mut panels) = (String::new(), String::new());
            for (i, ch) in n.children.iter().enumerate() {
                let label = labels.get(i).cloned().unwrap_or_else(|| format!("{} {}", if n.ty == "tabs" { "Tab" } else { "Panel" }, i + 1));
                let child = node(cx, ch, None)?;
                if n.ty == "tabs" {
                    buttons += t.render("tabs.tab", &vars([("id", n.id.clone()), ("i", i.to_string()), ("label", label)]), esc_svelte)?.trim_end();
                    panels += &t.render("tabs.panel", &vars([("id", n.id.clone()), ("i", i.to_string()), ("child", child)]), esc_svelte)?;
                } else {
                    panels += &t.render("accordion.item", &vars([("id", n.id.clone()), ("i", i.to_string()), ("label", label), ("child", child)]), esc_svelte)?;
                }
            }
            v.insert("tab_buttons".into(), buttons);
            v.insert("panels".into(), panels);
        }
        "icon" => {
            let name = text_of(&n.prop("name"));
            v.insert("svg".into(), web::icons().body(&name).unwrap_or_default().trim_end().replace("\"/>", "\" />"));
        }
        _ => {}
    }
    t.render(&n.ty, &v, esc_svelte)
}

fn icons_js(h: &str) -> String {
    let names: Vec<&str> = crate::catalog::ICONS.to_vec();
    format!("{h}\n// The builder's own static SVG paths.\nexport const ICONS = {};\nexport const ICON_NAMES = {};\n", super::react::icons_ts(), js(&json!(names)))
}

/// Files every Svelte flavour shares: state, handlers, api, routes, css, parts, icons, elements.
fn common_files(cx: &Cx, d: &Design, design_path: &str, lib: &str, backend: Option<&str>, kit: bool) -> Result<Vec<GenFile>, String> {
    let hs = header(design_path, Comment::Slash);
    let mut types = Map::new();
    let mut defaults = Map::new();
    for v in &d.state {
        types.insert(v.name.clone(), json!(v.ty));
        defaults.insert(v.name.clone(), v.default.clone());
    }
    let state = files_tpl().render(
        "ui-state.svelte.js",
        &vars([
            ("header", hs.clone()),
            ("api_base", d.settings.api_base.trim().trim_end_matches('/').to_string()),
            ("poll_ms", d.settings.poll_ms.max(200).to_string()),
            ("types", js(&Value::Object(types))),
            ("defaults", js(&Value::Object(defaults))),
            ("first_page", d.pages.first().map(|p| p.id.clone()).unwrap_or_default()),
        ]),
        esc_str,
    )?;
    let mut custom = String::new();
    let mut owned = Vec::new();
    for h in d.handlers.iter().filter(|h| h.kind == "custom_code") {
        let code = custom_code(h, cx.target);
        if !code.trim().is_empty() {
            owned.push(h.id.clone());
        }
        let body = if code.trim().is_empty() { "    // your code here\n".to_string() } else { indent(code, "    ") };
        custom += &files_tpl().render("custom", &vars([("id", h.id.clone()), ("code", body)]), raw)?;
    }
    let handlers_js = files_tpl().render("ui-handlers.js", &vars([("header", hs.clone()), ("handlers", js(&super::react::handlers_json(d, cx.target))), ("custom", custom)]), raw)?;
    let mode = if backend.is_some() { "rest" } else { "local" };
    let api = files_tpl().render(
        "ui-api.js",
        &vars([
            ("header", hs.clone()),
            ("mode_comment", if mode == "rest" { "a REST backend at VITE_API_BASE (default /api).".into() } else { "the browser's localStorage, starting from the seed records.".to_string() }),
            ("schema", js(&super::common::schema_json(d))),
            ("seed", js(&super::common::seed_json(d))),
            ("mode", mode.into()),
            ("slug", d.slug()),
        ]),
        raw,
    )?;
    let routes = files_tpl().render(if kit { "ui-routes.kit.js" } else { "ui-routes.svelte.js" }, &vars([("header", hs.clone()), ("pages", js(&super::react::pages_json(d)))]), raw)?;
    let g = |path: String, text: String| GenFile { path, text, write_once: false, design_owned: vec![] };
    let mut files = vec![
        g(format!("{lib}/ui-state.svelte.js"), state),
        GenFile { path: format!("{lib}/ui-handlers.js"), text: handlers_js, write_once: false, design_owned: owned },
        g(format!("{lib}/ui-api.js"), api),
        g(format!("{lib}/ui-routes.js"), routes),
        g(format!("{lib}/ui.css"), format!("{}\n{}", header(design_path, Comment::Css), web::css(d))),
    ];
    for p in &cx.used {
        files.push(g(format!("{lib}/parts/{p}.svelte"), format!("{}\n{}", header(design_path, Comment::Html), parts().body(&format!("{p}.svelte"))?)));
    }
    for p in &cx.used2 {
        files.push(g(format!("{lib}/parts/{p}.svelte"), format!("{}\n{}", header(design_path, Comment::Html), parts2().body(&format!("{p}.svelte"))?)));
    }
    if cx.used2.contains("Icon") {
        files.push(g(format!("{lib}/parts/icons.js"), icons_js(&hs)));
    }
    if cx.elements {
        files.push(g(format!("{lib}/mn-elements.js"), format!("{hs}\n{}", web::ELEMENTS_JS)));
    }
    Ok(files)
}

fn part_imports(cx: &Cx, base: &str) -> String {
    let mut s: String = cx.used.iter().map(|p| format!("  import {p} from \"{base}/parts/{p}.svelte\";\n")).collect();
    s += &cx.used2.iter().filter(|p| *p != "Icon").map(|p| format!("  import Mn{p} from \"{base}/parts/{p}.svelte\";\n")).collect::<String>();
    if cx.elements {
        s += &format!("  import \"{base}/mn-elements.js\";\n");
    }
    s
}

fn slot_markup(cx: &mut Cx, name: &str, tag: &str, extra: &str, cond: &str) -> Result<String, String> {
    let Some(n) = cx.d.shell.get(name) else { return Ok(String::new()) };
    let inner = node(cx, n, None)?;
    Ok(format!("{{#if {cond}}}<{tag} class=\"mn-shell-{name}\"{extra}>\n{inner}</{tag}>{{/if}}\n"))
}

pub fn files(d: &Design, design_path: &str, out: &str, backend: Option<&str>) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut cx = Cx { d, loc: Map::new(), used: BTreeSet::new(), used2: BTreeSet::new(), elements: false, target: T };
    let has_nav = !d.shell.is_empty() || d.all_nodes().iter().any(|n| matches!(n.ty.as_str(), "navbar" | "sidebar_nav" | "tab_bar"));
    let mut nav = String::new();
    if d.pages.len() > 1 && !has_nav {
        for p in &d.pages {
            nav += comps().render("nav.button", &vars([("page", p.id.clone()), ("title", p.title.clone())]), esc_svelte)?.trim_end();
        }
    }
    let mut pages = String::new();
    for p in &d.pages {
        pages += &node(&mut cx, &p.root, Some(&p.id))?;
    }
    let layout_cond = {
        let no: Vec<String> = d.pages.iter().filter(|p| !p.layout).map(|p| format!("nav.page !== \"{}\"", p.id)).collect();
        if no.is_empty() { "true".to_string() } else { no.join(" && ") }
    };
    let shell_header = slot_markup(&mut cx, "header", "header", "", &layout_cond)?;
    let shell_sidebar = slot_markup(&mut cx, "sidebar", "aside", " aria-label=\"Sidebar\"", &layout_cond)?;
    let shell_footer = slot_markup(&mut cx, "footer", "footer", "", &layout_cond)?;
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let remote = !d.settings.api_base.trim().is_empty();
    let app = files_tpl().render(
        "UiApp.svelte",
        &vars([
            ("header", header(design_path, Comment::Html)),
            ("title_comment", esc_comment(&name)),
            ("imports", part_imports(&cx, ".")),
            ("loc", js(&Value::Object(cx.loc.clone()))),
            ("topbar", if !nav.is_empty() || remote { "true".into() } else { String::new() }),
            ("nav", nav),
            ("pages", pages),
            ("shell_header", shell_header),
            ("shell_sidebar", shell_sidebar),
            ("shell_footer", shell_footer),
        ]),
        esc_svelte,
    )?;
    let mut files = vec![GenFile { path: format!("{out}/UiApp.svelte"), text: app, write_once: false, design_owned: vec![] }];
    files.extend(common_files(&cx, d, design_path, out, backend, false)?);
    let notes = vec![
        format!("Copy {out} into a Svelte 5 project (Vite) and mount it: import UiApp from \"./{}/UiApp.svelte\"; mount(UiApp, {{ target: document.body }}).", out.rsplit('/').next().unwrap_or(out)),
        if backend.is_some() { "Data: the paired backend at /api (proxy it from your dev server).".into() } else if remote { format!("It talks to the device at {} (the ESP32/MicroPython/Python output of this design).", d.settings.api_base) } else { "GPIO handlers are simulated; data is kept in the browser. Set settings.api_base to drive a device.".into() },
    ];
    Ok((files, notes))
}

/// `/items/:id` → `items/[id]`.
fn kit_dir(route: &str) -> String {
    route.trim_matches('/').split('/').filter(|s| !s.is_empty()).map(|s| s.strip_prefix(':').map(|p| format!("[{p}]")).unwrap_or_else(|| s.to_string())).collect::<Vec<_>>().join("/")
}

/// SvelteKit project: file routes, a +layout.svelte shell, adapter-static (SPA fallback).
pub fn kit_files(d: &Design, design_path: &str, out: &str, backend: Option<&str>) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let hh = header(design_path, Comment::Html);
    let hs = header(design_path, Comment::Slash);
    let lib = format!("{out}/src/lib/mnui");
    let mut files = Vec::new();
    let mut cx_all = Cx { d, loc: Map::new(), used: BTreeSet::new(), used2: BTreeSet::new(), elements: false, target: "sveltekit" };
    for p in &d.pages {
        let mut cx = Cx { d, loc: Map::new(), used: BTreeSet::new(), used2: BTreeSet::new(), elements: false, target: "sveltekit" };
        let markup = node(&mut cx, &p.root, Some(&p.id))?;
        let dir = kit_dir(&d.route(p));
        let path = if dir.is_empty() { format!("{out}/src/routes/+page.svelte") } else { format!("{out}/src/routes/{dir}/+page.svelte") };
        let text = files_tpl().render(
            "kit.page",
            &vars([("header", hh.clone()), ("title", p.title.clone()), ("description", if p.description.is_empty() { d.settings.description.clone() } else { p.description.clone() }), ("imports", part_imports(&cx, "$lib/mnui")), ("loc", js(&Value::Object(cx.loc.clone()))), ("markup", markup)]),
            esc_svelte,
        )?;
        files.push(GenFile { path, text, write_once: false, design_owned: vec![] });
        cx_all.used.extend(cx.used);
        cx_all.used2.extend(cx.used2);
        cx_all.elements |= cx.elements;
    }
    let mut cx = Cx { d, loc: Map::new(), used: BTreeSet::new(), used2: BTreeSet::new(), elements: false, target: "sveltekit" };
    let no_layout: Vec<String> = d.pages.iter().filter(|p| !p.layout).map(|p| js(&json!(d.route(p)))).collect();
    let cond = if no_layout.is_empty() { "true".to_string() } else { "layout".to_string() };
    let header_s = slot_markup(&mut cx, "header", "header", "", &cond)?;
    let sidebar_s = slot_markup(&mut cx, "sidebar", "aside", " aria-label=\"Sidebar\"", &cond)?;
    let footer_s = slot_markup(&mut cx, "footer", "footer", "", &cond)?;
    let layout = files_tpl().render(
        "kit.layout",
        &vars([
            ("header", hh.clone()),
            ("imports", part_imports(&cx, "$lib/mnui")),
            ("loc", js(&Value::Object(cx.loc.clone()))),
            ("no_layout", js(&Value::Array(d.pages.iter().filter(|p| !p.layout).map(|p| json!(d.route(p))).collect()))),
            ("shell_header", header_s),
            ("shell_sidebar", sidebar_s),
            ("shell_footer", footer_s),
        ]),
        esc_svelte,
    )?;
    cx_all.used.extend(cx.used.clone());
    cx_all.used2.extend(cx.used2.clone());
    cx_all.elements |= cx.elements;
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let port = super::react::backend_port(backend);
    let g = |path: String, text: String| GenFile { path, text, write_once: false, design_owned: vec![] };
    files.extend([
        g(format!("{out}/src/routes/+layout.svelte"), layout),
        g(format!("{out}/src/routes/+layout.js"), format!("{hs}\n// A client-rendered app that also builds to static files (adapter-static, SPA fallback).\nexport const ssr = false;\nexport const prerender = false;\n")),
        g(format!("{out}/src/app.html"), files_tpl().render("kit.app.html", &vars([("header", hh.clone()), ("title", name)]), esc_svelte)?),
        g(format!("{out}/svelte.config.js"), files_tpl().render("kit.svelte.config.js", &vars([("header", hs.clone())]), raw)?),
        g(format!("{out}/vite.config.js"), files_tpl().render("kit.vite.config.js", &vars([("header", hs.clone()), ("proxy", port)]), raw)?),
        g(format!("{out}/package.json"), files_tpl().render("kit.package.json", &vars([("slug", d.slug().replace('_', "-"))]), raw)?),
    ]);
    files.extend(common_files(&cx_all, d, design_path, &lib, backend, true)?);
    let _ = no_layout;
    let notes = vec![
        format!("Frontend: cd {out} && npm install && npm run dev (http://localhost:5173); npm run build writes a static build/ folder."),
        if backend.is_some() { "Data: the paired backend at /api (Vite proxies it in development).".into() } else { "Data: kept in the browser (localStorage), starting from the seed records.".into() },
    ];
    Ok((files, notes))
}
