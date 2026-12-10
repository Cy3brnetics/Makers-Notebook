//! Vue 3 (Vite + TypeScript + Vue Router): single-file page components that
//! instantiate the hand-written library (`templates/vue/lib.ts`).

use super::common::pascal;
use super::react::{self, prop_attrs};
use super::web::{self, style_classes};
use super::{header, Comment, GenFile, Templates};
use crate::catalog::component;
use crate::design::{Design, Node};
use crate::template::{esc_comment, esc_html, raw, script_json, vars};
use std::sync::OnceLock;

pub const LIB: &str = include_str!("../../templates/vue/lib.ts");

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("vue", include_str!("../../templates/vue/files.txt")))
}

/// A JS expression as a Vue attribute value (HTML-escaped; Vue decodes it).
fn ex(js: &str) -> String {
    esc_html(js)
}

fn node(d: &Design, n: &Node, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let Some(c) = component(&n.ty).filter(|c| c.supports("vue")) else {
        out.push_str(&format!("{pad}<!-- {} {} is not available for this target -->\n", esc_html(&n.ty), n.id));
        return;
    };
    let name = format!("Mn.Mn{}", pascal(&n.ty));
    let mut attrs = vec![format!("id=\"{}\"", n.id)];
    let (cls, width) = style_classes(n);
    if !cls.is_empty() {
        attrs.push(format!("cls=\"{}\"", esc_html(&cls)));
    }
    if let Some(px) = width.strip_prefix(" style=\"width:").and_then(|w| w.strip_suffix('"')) {
        attrs.push(format!(":style=\"{}\"", ex(&format!("{{ width: \"{px}\" }}"))));
    }
    attrs.extend(prop_attrs(
        d,
        n,
        c,
        |var| format!("ui.{var}"),
        |p, var| format!(":set_{p}=\"{}\"", ex(&format!("(v: unknown) => set(\"{var}\", v)"))),
        |e, h| format!(":on_{e}=\"{}\"", ex(&format!("(v: unknown) => run(\"{h}\", v)"))),
        |p, l| format!(":{p}=\"{}\"", ex(l)),
    ));
    let open = format!("{pad}<{name} {}", attrs.join(" "));
    if n.children.is_empty() {
        out.push_str(&format!("{open} />\n"));
    } else {
        out.push_str(&format!("{open}>\n"));
        for ch in &n.children {
            node(d, ch, depth + 1, out);
        }
        out.push_str(&format!("{pad}</{name}>\n"));
    }
}

pub fn files(d: &Design, design_path: &str, out: &str, backend: Option<&str>) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let h = header(design_path, Comment::Slash);
    let hh = header(design_path, Comment::Html);
    let t = tpl();
    let mut files = Vec::new();
    let mut routes = String::new();
    for p in &d.pages {
        let comp = react::component_name(&p.id);
        routes += &format!("    {{ path: \"{}\", component: () => import(\"./pages/{comp}.vue\"), meta: {{ layout: {} }} }},\n", d.route(p), p.layout);
        let mut body = String::new();
        node(d, &p.root, 1, &mut body);
        files.push(react::f(format!("{out}/src/pages/{comp}.vue"), t.render("page.vue", &vars([("header_html", hh.clone()), ("title_comment", esc_comment(&p.title)), ("route", d.route(p)), ("template", body)]), raw)?));
    }
    let slot = |name: &str, tag: &str, extra: &str, depth: usize| -> String {
        let Some(n) = d.shell.get(name) else { return String::new() };
        let pad = "  ".repeat(depth);
        let mut s = String::new();
        node(d, n, depth + 1, &mut s);
        format!("{pad}<{tag} v-if=\"layout\" class=\"mn-shell-{name}\"{extra}>\n{s}{pad}</{tag}>\n")
    };
    let (state_type, types, defaults) = react::state_parts(d);
    let (custom_s, owned) = react::custom(d, "vue")?;
    let mode = react::data_mode(d, backend, false);
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    files.extend([
        react::f(format!("{out}/package.json"), t.render("package.json", &vars([("slug", d.slug().replace('_', "-"))]), raw)?),
        react::f(format!("{out}/vite.config.ts"), t.render("vite.config.ts", &vars([("header", h.clone()), ("proxy", react::backend_port(backend))]), raw)?),
        react::f(format!("{out}/tsconfig.json"), t.render("tsconfig.json", &vars([]), raw)?),
        react::f(format!("{out}/src/env.d.ts"), t.render("env.d.ts", &vars([("header", h.clone())]), raw)?),
        react::f(format!("{out}/index.html"), t.render("index.html", &vars([("header_html", hh.clone()), ("title", name)]), esc_html)?),
        react::f(format!("{out}/src/main.ts"), t.render("main.ts", &vars([("header", h.clone())]), raw)?),
        react::f(format!("{out}/src/router.ts"), t.render("router.ts", &vars([("header", h.clone()), ("routes", routes)]), raw)?),
        react::f(
            format!("{out}/src/App.vue"),
            t.render("App.vue", &vars([("header_html", hh.clone()), ("header_slot", slot("header", "header", "", 2)), ("sidebar_slot", slot("sidebar", "aside", " aria-label=\"Sidebar\"", 3)), ("footer_slot", slot("footer", "footer", "", 2))]), raw)?,
        ),
        react::f(format!("{out}/src/ui/state.ts"), t.render("state.ts", &vars([("header", h.clone()), ("state_type", state_type), ("types", script_json(&types)), ("defaults", script_json(&defaults))]), raw)?),
        GenFile { path: format!("{out}/src/ui/handlers.ts"), text: react::handlers_ts(d, "vue", &h, custom_s, "", "")?, write_once: false, design_owned: owned },
        react::f(format!("{out}/src/ui/lib.ts"), format!("{h}\n{LIB}")),
        react::f(format!("{out}/src/ui/ui.css"), format!("{}\n{}", header(design_path, Comment::Css), web::css(d))),
    ]);
    files.extend(react::shared_ts(d, out, &h, mode, false)?);
    let notes = vec![
        format!("Frontend: cd {out} && npm install && npm run dev (http://localhost:5173); npm run build makes dist/."),
        if mode == "rest" { "Data: the paired backend at /api (Vite proxies it in development).".into() } else { "Data: kept in the browser (localStorage), starting from the seed records.".into() },
    ];
    Ok((files, notes))
}
