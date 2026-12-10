//! The browser UI shared by html, website-static, esp32-arduino,
//! micropython and python-fastapi (and the live preview): markup from
//! `templates/html/components.txt`, the hand-written runtime, the shared
//! custom elements (`templates/web/mn-elements.js`) and CSS.

use super::common::{self, nav_pages};
use super::{custom_code, header, side, Comment, GenFile, Templates};
use crate::catalog::{self, component, px_width};
use crate::design::{route_params, Design, Node, Page};
use crate::template::{esc_html, esc_str, raw, script_json, vars, Vars};
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

pub const RUNTIME_JS: &str = include_str!("../../templates/html/runtime.js");
pub const ELEMENTS_JS: &str = include_str!("../../templates/web/mn-elements.js");
pub const BASE_CSS: &str = include_str!("../../templates/html/base.css");
pub const APP_CSS: &str = include_str!("../../templates/web/app.css");

pub fn templates() -> &'static Templates {
    static T: OnceLock<Templates> = OnceLock::new();
    T.get_or_init(|| Templates::parse("html", include_str!("../../templates/html/components.txt")))
}
fn files_tpl() -> &'static Templates {
    static T: OnceLock<Templates> = OnceLock::new();
    T.get_or_init(|| Templates::parse("html files", include_str!("../../templates/html/files.txt")))
}
pub fn icons() -> &'static Templates {
    static T: OnceLock<Templates> = OnceLock::new();
    T.get_or_init(|| Templates::parse("icons", include_str!("../../templates/html/icons.txt")))
}

/// The runtime script for a page: the runtime, plus the custom elements when used.
pub fn runtime_js(with_elements: bool) -> String {
    if with_elements {
        format!("{RUNTIME_JS}{ELEMENTS_JS}")
    } else {
        RUNTIME_JS.to_string()
    }
}

/// A value as display text: bools are "true"/"" (so template sections work), lists are joined.
pub fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true".into() } else { String::new() },
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(","),
        Value::Object(_) => String::new(),
    }
}

/// The value a prop starts with: the bound variable's default, else the prop.
pub fn effective(d: &Design, n: &Node, prop: &str) -> Value {
    if let Some(var) = n.bindings.get(prop).and_then(|v| d.var(v)) {
        let def = var.default.clone();
        let kind = component(&n.ty).and_then(|c| c.prop(prop)).map(|p| p.kind.clone()).unwrap_or_default();
        return match (kind.as_str(), def) {
            ("list" | "pages" | "fields", Value::String(s)) => json!(catalog::split_list(&s)),
            (_, v) => v,
        };
    }
    n.prop(prop)
}

pub fn fmt_num(v: &Value, decimals: Option<i64>) -> String {
    match (v.as_f64(), decimals) {
        (Some(f), Some(dp)) => format!("{:.*}", dp.clamp(0, 6) as usize, f),
        _ => text_of(v),
    }
}

/// Token classes (including responsive overrides) and the width attribute for a node.
pub fn style_classes(n: &Node) -> (String, String) {
    let container = component(&n.ty).is_some_and(|c| c.container);
    let mut cls = Vec::new();
    let mut attrs = String::new();
    for (k, v) in &n.style {
        match k.as_str() {
            "gap" => cls.push(format!("mn-gap-{v}")),
            "padding" => cls.push(format!("mn-pad-{v}")),
            "align" if container => cls.push(format!("mn-align-{v}")),
            "align" => cls.push(format!("mn-self-{v}")),
            "justify" => cls.push(format!("mn-justify-{v}")),
            "width" => match px_width(v) {
                Some(px) => {
                    cls.push("mn-w-px".into());
                    attrs = format!(" style=\"width:{px}px\"");
                }
                None => cls.push(format!("mn-w-{v}")),
            },
            "bg" if v != "none" => cls.push(format!("mn-bg-{v}")),
            "fg" if v != "default" => cls.push(format!("mn-fg-{v}")),
            "size" => cls.push(format!("mn-size-{v}")),
            "border" => cls.push(format!("mn-border-{v}")),
            _ => {}
        }
    }
    for (bp, m) in &n.responsive {
        for (k, v) in m {
            cls.push(format!("mn-{bp}-{k}-{v}"));
        }
    }
    (cls.join(" "), attrs)
}

/// CSS for the responsive tokens: sm ≤ 640px < md ≤ 1024px < lg.
pub fn responsive_css() -> String {
    let mut s = String::from("/* responsive tokens */\n");
    for (bp, q) in [("sm", "(max-width: 640px)"), ("md", "(min-width: 641px) and (max-width: 1024px)"), ("lg", "(min-width: 1025px)")] {
        s += &format!("@media {q} {{\n");
        s += &format!("  .mn-stack.mn-{bp}-direction-row {{ flex-direction: row; flex-wrap: wrap; align-items: center; }}\n  .mn-stack.mn-{bp}-direction-column, .mn-{bp}-direction-column {{ flex-direction: column; align-items: stretch; }}\n");
        for c in 1..=6 {
            s += &format!("  .mn-grid.mn-{bp}-columns-{c} {{ grid-template-columns: repeat({c}, minmax(0, 1fr)); }}\n");
        }
        s += &format!("  .mn-{bp}-hidden-true {{ display: none !important; }}\n");
        for (t, px) in [("xs", 11), ("sm", 13), ("md", 16), ("lg", 20), ("xl", 26), ("xxl", 34)] {
            s += &format!("  .mn-{bp}-size-{t} {{ font-size: {px}px; }}\n");
        }
        s += &format!("  .mn-{bp}-width-fill {{ flex: 1 1 0; align-self: stretch; width: auto; min-width: 0; }}\n  .mn-{bp}-width-hug {{ flex: 0 0 auto; align-self: flex-start; width: fit-content; }}\n");
        for (t, v) in [("none", "0"), ("xs", "var(--mn-s-xs)"), ("sm", "var(--mn-s-sm)"), ("md", "var(--mn-s-md)"), ("lg", "var(--mn-s-lg)"), ("xl", "var(--mn-s-xl)")] {
            s += &format!("  .mn-{bp}-gap-{t} {{ gap: {v}; }}\n");
        }
        s += "}\n";
    }
    s
}

/// Vars for any node: id, cls, attrs and every prop's effective value as text.
pub fn base_vars(d: &Design, n: &Node) -> Vars {
    let (cls, attrs) = style_classes(n);
    let mut v = vars([("id", n.id.clone()), ("cls", cls), ("attrs", attrs), ("type", n.ty.clone())]);
    if let Some(c) = component(&n.ty) {
        for p in &c.props {
            v.insert(p.name.clone(), text_of(&effective(d, n, &p.name)));
        }
    }
    v
}

pub fn safe_src(s: &str) -> String {
    let t = s.trim().to_ascii_lowercase();
    if t.starts_with("javascript:") || t.starts_with("data:text/html") || t.starts_with("vbscript:") {
        String::new()
    } else {
        s.to_string()
    }
}

/// How links between pages are written.
#[derive(Clone, Copy, PartialEq)]
pub enum Links<'a> {
    /// One page app: `#/route`.
    Hash,
    /// Static site: relative file paths from this page's route.
    Static(&'a str),
}

/// `/` → `index.html`, `/about/team` → `about/team/index.html`.
pub fn static_file(route: &str) -> String {
    let r = route.trim_matches('/');
    if r.is_empty() {
        "index.html".into()
    } else {
        format!("{r}/index.html")
    }
}

/// `../` per directory level of a route.
pub fn up(route: &str) -> String {
    "../".repeat(route.trim_matches('/').split('/').filter(|s| !s.is_empty()).count())
}

pub struct Ctx<'a> {
    pub d: &'a Design,
    pub target: &'a str,
    pub links: Links<'a>,
    /// The page being rendered (for aria-current); "" in one-page apps.
    pub page: &'a str,
}

impl Ctx<'_> {
    /// (href, data-goto) for a page.
    fn href(&self, page_id: &str) -> (String, String) {
        let Some(p) = self.d.page(page_id) else { return ("#".into(), String::new()) };
        let route = self.d.route(p);
        if !route_params(&route).is_empty() {
            return ("#".into(), p.id.clone());
        }
        match self.links {
            Links::Hash => (format!("#{route}"), p.id.clone()),
            Links::Static(from) => (format!("{}{}", up(from), static_file(&route)), String::new()),
        }
    }
}

fn icon_svg(name: &str) -> String {
    icons().body(name).unwrap_or_default().trim_end().to_string()
}

/// Lines of `a | b | c` (escaped bars `\|` are not used in data).
fn bar_lines(s: &str) -> Vec<Vec<String>> {
    s.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('|').map(|x| x.trim().to_string()).collect()).collect()
}

fn node_html(cx: &Ctx, n: &Node, page: Option<(&str, bool)>) -> Result<String, String> {
    let t = templates();
    let supported = component(&n.ty).is_some_and(|c| c.supports(cx.target));
    if !supported {
        return t.render("unsupported", &vars([("type", n.ty.clone()), ("id", n.id.clone())]), esc_html);
    }
    let d = cx.d;
    let mut v = base_vars(d, n);
    let mut children = String::new();
    if n.ty != "tabs" && n.ty != "accordion" {
        for c in &n.children {
            children += &node_html(cx, c, None)?;
        }
    }
    v.insert("children".into(), children);
    let num = |p: &str| effective(d, n, p).as_f64().unwrap_or(0.0);
    let s = |p: &str| text_of(&effective(d, n, p));
    let decimals = n.prop("decimals").as_i64();
    let on = |b: bool| if b { "true".to_string() } else { String::new() };
    let coll = d.collection(&s("collection"));
    let seed = coll.map(common::seed_rows).unwrap_or_default();
    match n.ty.as_str() {
        "page" => {
            let (pid, first) = page.unwrap_or(("main", true));
            v.insert("page_id".into(), pid.into());
            v.insert("first".into(), on(first));
        }
        "card" => {
            let has = !s("title").is_empty() || n.bindings.contains_key("title");
            v.insert("has_title".into(), on(has));
        }
        "tabs" | "accordion" => {
            let labels: Vec<String> = effective(d, n, "labels").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let mut buttons = String::new();
            let mut panels = String::new();
            for (i, c) in n.children.iter().enumerate() {
                let label = labels.get(i).cloned().unwrap_or_else(|| format!("{} {}", if n.ty == "tabs" { "Tab" } else { "Panel" }, i + 1));
                let first = i == 0;
                if n.ty == "tabs" {
                    buttons += t
                        .render("tabs.tab", &vars([("id", n.id.clone()), ("i", i.to_string()), ("label", label), ("selected", first.to_string()), ("tabindex", if first { "0" } else { "-1" }.into())]), esc_html)?
                        .trim_end();
                    panels += &t.render("tabs.panel", &vars([("id", n.id.clone()), ("i", i.to_string()), ("first", on(first)), ("child", node_html(cx, c, None)?)]), esc_html)?;
                } else {
                    panels += &t.render("accordion.item", &vars([("id", n.id.clone()), ("i", i.to_string()), ("label", label), ("open", first.to_string()), ("first", on(first)), ("child", node_html(cx, c, None)?)]), esc_html)?;
                }
            }
            v.insert("tab_buttons".into(), buttons);
            v.insert("panels".into(), panels);
        }
        "icon" => {
            v.insert("svg".into(), icon_svg(&s("name")));
        }
        "image" => {
            v.insert("src".into(), safe_src(&s("src")));
        }
        "select" | "radio" => {
            let cur = s("value");
            let opts: Vec<String> = effective(d, n, "options").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let tpl = format!("{}.option", n.ty);
            let mut html = String::new();
            for o in opts {
                let sel = on(o == cur);
                html += &t.render(&tpl, &vars([("id", n.id.clone()), ("value", o), ("selected", sel)]), esc_html)?;
            }
            v.insert("options_html".into(), html);
        }
        "toggle" => {
            v.insert("checked".into(), effective(d, n, "value").as_bool().unwrap_or(false).to_string());
        }
        "gauge" => {
            let (min, max, val) = (num("min"), num("max"), num("value"));
            let pct = if max == min { 0.0 } else { ((val - min) / (max - min)).clamp(0.0, 1.0) * 100.0 };
            v.insert("pct".into(), format!("{pct:.1}"));
            v.insert("value_text".into(), fmt_num(&effective(d, n, "value"), decimals));
        }
        "readout" => {
            v.insert("value_text".into(), fmt_num(&effective(d, n, "value"), decimals));
        }
        "progress" => {
            let max = num("max");
            v.insert("pct_text".into(), format!("{}%", if max == 0.0 { 0.0 } else { (num("value") / max * 100.0).round() }));
        }
        "led" => {
            v.insert("on_text".into(), if effective(d, n, "value").as_bool().unwrap_or(false) { "on" } else { "off" }.into());
        }
        "joystick" => {
            v.insert("is_stick".into(), on(s("mode") == "stick"));
            v.insert("xy".into(), format!("{}, {}", num("x").round(), num("y").round()));
        }
        "table" => {
            let cols: Vec<String> = effective(d, n, "columns").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let mut head = String::new();
            for c in cols {
                head += t.render("table.th", &vars([("v", c)]), esc_html)?.trim_end();
            }
            let mut rows = String::new();
            for line in s("value").lines().filter(|l| !l.trim().is_empty()) {
                let mut cells = String::new();
                for cell in line.split(',') {
                    cells += t.render("table.td", &vars([("v", cell.trim().to_string())]), esc_html)?.trim_end();
                }
                rows += t.render("table.tr", &vars([("cells", cells)]), esc_html)?.trim_end();
            }
            v.insert("head".into(), head);
            v.insert("rows".into(), rows);
        }
        "navbar" | "sidebar_nav" | "tab_bar" | "footer" => {
            let icons_list: Vec<String> = n.prop("icons").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let pages = if n.ty == "footer" {
                n.prop("pages").as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter_map(|id| d.page(id)).collect()).unwrap_or_default()
            } else {
                nav_pages(d, n)
            };
            let mut links = String::new();
            for (i, p) in pages.iter().enumerate() {
                let (href, goto) = cx.href(&p.id);
                let mut lv = vars([("href", href), ("page", goto), ("title", p.title.clone()), ("current", on(cx.page == p.id))]);
                if n.ty == "tab_bar" {
                    lv.insert("svg".into(), icon_svg(icons_list.get(i).map(String::as_str).unwrap_or("home")));
                    links += t.render("tabbar.link", &lv, esc_html)?.trim_end();
                } else {
                    links += t.render("nav.link", &lv, esc_html)?.trim_end();
                }
            }
            v.insert("has_links".into(), on(!links.is_empty()));
            v.insert("links".into(), links);
            let (home, home_goto) = d.pages.first().map(|p| cx.href(&p.id)).unwrap_or_else(|| ("#".into(), String::new()));
            v.insert("home".into(), home);
            v.insert("home_goto".into(), home_goto);
            v.insert("aria".into(), if s("title").is_empty() { "Sections".into() } else { s("title") });
        }
        "breadcrumb" => {
            let chosen: Vec<&Page> = n.prop("pages").as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter_map(|id| d.page(id)).collect()).unwrap_or_default();
            let mut trail: Vec<&Page> = if chosen.is_empty() { d.pages.first().into_iter().collect() } else { chosen };
            if let Some(cur) = d.page(cx.page) {
                if trail.last().is_none_or(|l| l.id != cur.id) {
                    trail.push(cur);
                }
            }
            let mut crumbs = String::new();
            for (i, p) in trail.iter().enumerate() {
                if i + 1 == trail.len() {
                    crumbs += t.render("crumb.last", &vars([("title", p.title.clone())]), esc_html)?.trim_end();
                } else {
                    let (href, goto) = cx.href(&p.id);
                    crumbs += t.render("crumb", &vars([("href", href), ("page", goto), ("title", p.title.clone())]), esc_html)?.trim_end();
                }
            }
            v.insert("crumbs".into(), crumbs);
        }
        "link" => {
            let page = s("page");
            let (href, goto, external) = if !page.is_empty() {
                let (h, g) = cx.href(&page);
                (h, g, false)
            } else {
                let u = safe_src(&s("url"));
                let ext = u.starts_with("http");
                (if u.is_empty() { "#".into() } else { u }, String::new(), ext)
            };
            v.insert("href".into(), href);
            v.insert("goto".into(), goto);
            v.insert("external".into(), on(external));
        }
        "stepper" => {
            let cur = num("value") as i64;
            let mut steps = String::new();
            for (i, st) in effective(d, n, "steps").as_array().cloned().unwrap_or_default().iter().enumerate() {
                steps += t.render("stepper.step", &vars([("n", (i + 1).to_string()), ("label", text_of(st)), ("done", on((i as i64) < cur)), ("current", on(i as i64 == cur))]), esc_html)?.trim_end();
            }
            v.insert("steps".into(), steps);
        }
        "hero" => {
            let (href, goto) = if s("cta_page").is_empty() { ("#".to_string(), String::new()) } else { cx.href(&s("cta_page")) };
            v.insert("cta_href".into(), href);
            v.insert("cta_goto".into(), goto);
            v.insert("image".into(), safe_src(&s("image")));
        }
        "feature_grid" => {
            let mut html = String::new();
            for parts in bar_lines(&s("items")) {
                let get = |i: usize| parts.get(i).cloned().unwrap_or_default();
                let icon = if catalog::ICONS.contains(&get(0).as_str()) { get(0) } else { "check".into() };
                html += t.render("feature", &vars([("svg", icon_svg(&icon)), ("title", get(1)), ("text", get(2))]), esc_html)?.trim_end();
            }
            v.insert("items_html".into(), html);
        }
        "pricing_table" => {
            let mut html = String::new();
            let hi = s("highlight");
            for parts in bar_lines(&s("plans")) {
                let get = |i: usize| parts.get(i).cloned().unwrap_or_default();
                let mut feats = String::new();
                for f in get(2).split(';').map(str::trim).filter(|f| !f.is_empty()) {
                    feats += t.render("li", &vars([("v", f.to_string())]), esc_html)?.trim_end();
                }
                html += t.render("plan", &vars([("name", get(0)), ("price", get(1)), ("features", feats), ("hi", on(get(0) == hi))]), esc_html)?.trim_end();
            }
            v.insert("plans_html".into(), html);
        }
        "stat_tile" => {
            v.insert("arrow".into(), match s("trend").as_str() {
                "up" => "▲",
                "down" => "▼",
                _ => "▬",
            }.into());
        }
        "avatar" => {
            v.insert("src".into(), safe_src(&s("src")));
            v.insert("initials".into(), common::initials(&s("name")));
        }
        "alert" => {
            v.insert("role".into(), if matches!(s("tone").as_str(), "warn" | "danger") { "alert" } else { "status" }.into());
        }
        "empty_state" => {
            v.insert("svg".into(), icon_svg(&s("icon")));
        }
        "markdown" => {
            v.insert("md_html".into(), common::markdown(&s("text")));
        }
        "video_embed" => {
            let (iframe, url) = common::video(&s("src"));
            v.insert("iframe".into(), on(iframe));
            v.insert("embed".into(), url);
        }
        "map_placeholder" => {
            let (lat, lon) = (num("lat"), num("lon"));
            v.insert("osm".into(), format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=15/{lat}/{lon}"));
        }
        "bar_chart" => {
            v.insert("svg".into(), common::bar_svg(&s("data"), &s("label")));
        }
        "pie_chart" => {
            v.insert("svg".into(), common::pie_svg(&s("data"), &s("label")));
        }
        "list" => {
            let mut rows = String::new();
            if let Some(c) = coll {
                let tf = if s("title_field").is_empty() { c.title_field() } else { s("title_field") };
                for r in &seed {
                    rows += t.render("list.row", &vars([("title", common::cell(&r[&tf])), ("sub", if s("subtitle_field").is_empty() { String::new() } else { common::cell(&r[s("subtitle_field").as_str()]) })]), esc_html)?.trim_end();
                }
            } else {
                for l in s("items").lines().filter(|l| !l.trim().is_empty()) {
                    rows += t.render("list.row", &vars([("title", l.trim().to_string()), ("sub", String::new())]), esc_html)?.trim_end();
                }
            }
            v.insert("rows_html".into(), rows);
        }
        "list_item" => {
            let (href, goto) = if s("link_to").is_empty() { (String::new(), String::new()) } else { cx.href(&s("link_to")) };
            v.insert("href".into(), href);
            v.insert("goto".into(), goto);
            v.insert("svg".into(), icon_svg(&s("icon")));
        }
        "card_grid" => {
            let mut rows = String::new();
            if let Some(c) = coll {
                let tf = if s("title_field").is_empty() { c.title_field() } else { s("title_field") };
                for r in &seed {
                    let pick = |f: String| if f.is_empty() { String::new() } else { common::cell(&r[f.as_str()]) };
                    rows += t.render("card.row", &vars([("title", common::cell(&r[&tf])), ("text", pick(s("text_field"))), ("img", safe_src(&pick(s("image_field"))))]), esc_html)?.trim_end();
                }
            }
            v.insert("rows_html".into(), rows);
        }
        "data_table" => {
            let mut head = String::new();
            let mut rows = String::new();
            if let Some(c) = coll {
                let chosen: Vec<String> = n.prop("columns").as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let cols: Vec<String> = if chosen.is_empty() { c.fields.iter().map(|f| f.name.clone()).collect() } else { chosen };
                for col in &cols {
                    let title = c.field(col).map(|f| f.title()).unwrap_or_else(|| col.clone());
                    head += t.render("table.th", &vars([("v", title)]), esc_html)?.trim_end();
                }
                let size = n.prop("page_size").as_u64().unwrap_or(10) as usize;
                for r in seed.iter().take(size) {
                    let mut cells = String::new();
                    for col in &cols {
                        cells += t.render("table.td", &vars([("v", common::cell(&r[col.as_str()]))]), esc_html)?.trim_end();
                    }
                    rows += t.render("table.tr", &vars([("cells", cells)]), esc_html)?.trim_end();
                }
            }
            v.insert("head".into(), head);
            v.insert("rows_html".into(), rows);
            v.insert("searchable_s".into(), n.prop("searchable").as_bool().unwrap_or(true).to_string());
        }
        "login_form" => {
            v.insert("signup_s".into(), n.prop("signup").as_bool().unwrap_or(false).to_string());
        }
        _ => {}
    }
    t.render(&n.ty, &v, esc_html)
}

/// Does the design have its own navigation (so no automatic page switcher)?
fn has_nav(d: &Design) -> bool {
    !d.shell.is_empty() || d.all_nodes().iter().any(|n| matches!(n.ty.as_str(), "navbar" | "sidebar_nav" | "tab_bar"))
}

/// The page body: the automatic page switcher (designs without their own nav), the shell and the pages.
pub fn body_markup(cx: &Ctx, pages: &[&Page], remote: bool) -> Result<String, String> {
    let d = cx.d;
    let mut nav = String::new();
    if d.pages.len() > 1 && !has_nav(d) && cx.links == Links::Hash {
        for (i, p) in d.pages.iter().enumerate() {
            nav += templates().render("nav.button", &vars([("page", p.id.clone()), ("title", p.title.clone()), ("current", if i == 0 { "page" } else { "false" }.into())]), esc_html)?.trim_end();
        }
    }
    let mut main = String::new();
    for p in pages {
        let first = cx.links != Links::Hash || d.pages.first().is_some_and(|f| f.id == p.id);
        main += &node_html(cx, &p.root, Some((&p.id, first)))?;
    }
    let slot = |name: &str| -> Result<String, String> { d.shell.get(name).map(|n| node_html(cx, n, None)).unwrap_or(Ok(String::new())) };
    let v = vars([
        ("topbar", if !nav.is_empty() || remote { "true".into() } else { String::new() }),
        ("nav", nav),
        ("remote", if remote { "true".into() } else { String::new() }),
        ("header", slot("header")?),
        ("sidebar", slot("sidebar")?),
        ("footer", slot("footer")?),
        ("main", main),
    ]);
    files_tpl().render("body", &v, esc_html)
}

/// `:root` variables for the theme (light, dark, or both following the system).
pub fn theme_css(d: &Design) -> String {
    let (light, dark) = catalog::theme_colors(&d.theme.preset, &d.theme.mode, d.theme.hue);
    let accent = catalog::is_hex_color(&d.theme.accent).then(|| d.theme.accent.clone());
    let radius = match d.theme.radius.as_str() {
        "none" => "0",
        "sm" => "4px",
        "lg" => "14px",
        _ => "8px",
    };
    let font = match d.theme.font.as_str() {
        "mono" => "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
        "rounded" => "ui-rounded, \"SF Pro Rounded\", \"Nunito\", system-ui, sans-serif",
        _ => "system-ui, -apple-system, \"Segoe UI\", Roboto, sans-serif",
    };
    let colors = |c: &[String; 11], scheme: &str| {
        format!(
            "  color-scheme: {scheme};\n  --mn-bg: {};\n  --mn-surface: {};\n  --mn-panel: {};\n  --mn-fg: {};\n  --mn-muted: {};\n  --mn-border: {};\n  --mn-accent: {};\n  --mn-on-accent: {};\n  --mn-ok: {};\n  --mn-warn: {};\n  --mn-danger: {};\n",
            c[0], c[1], c[2], c[3], c[4], c[5], accent.clone().unwrap_or_else(|| c[6].clone()), c[7], c[8], c[9], c[10]
        )
    };
    let common = format!("  --mn-radius: {radius};\n  --mn-font: {font};\n  --mn-s-xs: 4px;\n  --mn-s-sm: 8px;\n  --mn-s-md: 12px;\n  --mn-s-lg: 20px;\n  --mn-s-xl: 32px;\n");
    match (light, dark) {
        (Some(l), Some(dk)) => format!(":root {{\n{}{common}}}\n@media (prefers-color-scheme: dark) {{\n  :root {{\n{}  }}\n}}\n", colors(&l, "light"), colors(&dk, "dark").replace("\n  ", "\n    ").replacen("  ", "    ", 1)),
        (Some(c), None) => format!(":root {{\n{}{common}}}\n", colors(&c, "light")),
        (None, Some(c)) => format!(":root {{\n{}{common}}}\n", colors(&c, "dark")),
        (None, None) => String::new(),
    }
}

pub fn css(d: &Design) -> String {
    theme_css(d) + BASE_CSS + APP_CSS + &responsive_css()
}

/// Every prop with its effective value.
fn resolved_props(d: &Design, n: &Node) -> Map<String, Value> {
    component(&n.ty).map(|c| c.props.iter().map(|p| (p.name.clone(), effective(d, n, &p.name))).collect()).unwrap_or_default()
}

const WIRED: &[&str] = &[
    "tabs", "modal", "number_input", "joystick", "form", "chart", "accordion", "navbar", "menu", "pagination", "chip", "alert", "hero", "empty_state", "pricing_table", "list", "card_grid", "data_table", "kanban_column", "collection_form", "login_form", "calendar_month", "list_item",
];

/// Components that need the custom elements script.
pub const ELEMENT_TYPES: &[&str] = &["menu", "pagination", "markdown", "bar_chart", "pie_chart", "calendar_month", "list", "card_grid", "data_table", "kanban_column", "collection_form", "record_detail", "login_form"];

pub fn uses_elements(d: &Design, target: &str) -> bool {
    d.all_nodes().iter().any(|n| ELEMENT_TYPES.contains(&n.ty.as_str()) && component(&n.ty).is_some_and(|c| c.supports(target)))
}

/// Where collection data lives: local (browser storage), rest (a backend at base), seed (read-only), none.
#[derive(Clone)]
pub struct DataMode {
    pub mode: &'static str,
    pub base: String,
}

/// The page's JSON config read by the runtime.
pub fn config(d: &Design, target: &str, backend: &str, data: &DataMode, router: &str, page: &str) -> Value {
    let mut types = Map::new();
    let mut st = Map::new();
    for v in &d.state {
        types.insert(v.name.clone(), json!(v.ty));
        st.insert(v.name.clone(), v.default.clone());
    }
    let mut handlers = Map::new();
    for h in &d.handlers {
        let params: Map<String, Value> = h.params.iter().filter(|(k, _)| *k != "code").map(|(k, v)| (k.clone(), v.clone())).collect();
        handlers.insert(h.id.clone(), json!({ "kind": h.kind, "side": side(d, h, target), "params": params }));
    }
    let mut nodes = Map::new();
    for n in d.all_nodes() {
        if !component(&n.ty).is_some_and(|c| c.supports(target)) {
            continue;
        }
        if n.bindings.is_empty() && n.events.is_empty() && !WIRED.contains(&n.ty.as_str()) {
            continue;
        }
        let mut o = json!({ "t": n.ty, "p": resolved_props(d, n) });
        if !n.bindings.is_empty() {
            o["b"] = json!(n.bindings);
        }
        if !n.events.is_empty() {
            o["e"] = json!(n.events);
        }
        nodes.insert(n.id.clone(), o);
    }
    let mut cfg = json!({
        "backend": backend,
        "api_base": if backend == "remote" { d.settings.api_base.trim_end_matches('/') } else { "" },
        "poll_ms": d.settings.poll_ms.max(200),
        "types": types,
        "state": st,
        "handlers": handlers,
        "nodes": nodes,
    });
    if d.pages.len() > 1 || !d.collections.is_empty() || router == "static" {
        cfg["router"] = json!(router);
        cfg["routes"] = common::routes_json(d);
        cfg["app"] = json!(d.slug());
        if !page.is_empty() {
            cfg["page"] = json!(page);
        }
    }
    if !d.collections.is_empty() && data.mode != "none" {
        let mut dj = json!({ "mode": data.mode, "base": data.base, "schema": common::schema_json(d) });
        if data.mode == "local" || data.mode == "seed" {
            dj["seed"] = common::seed_json(d);
        }
        cfg["data"] = dj;
    }
    cfg
}

pub fn title(d: &Design) -> String {
    if d.name.trim().is_empty() {
        d.pages.first().map(|p| p.title.clone()).unwrap_or_else(|| "UI".into())
    } else {
        d.name.clone()
    }
}

fn data_mode(d: &Design, target: &str, backend: Option<&str>) -> DataMode {
    if d.collections.is_empty() || catalog::DEVICE_TARGETS.contains(&target) {
        return DataMode { mode: "none", base: String::new() };
    }
    match (target, backend) {
        ("website-static", _) => DataMode { mode: "seed", base: String::new() },
        ("python-fastapi", _) | (_, Some(_)) => DataMode { mode: "rest", base: "/api".into() },
        _ => DataMode { mode: "local", base: String::new() },
    }
}

/// One self-contained HTML page (CSS and JS inline) with every page of the design, hash-routed.
pub fn single_page(d: &Design, target: &str, backend: &str, header_text: String, app_js: &str) -> Result<String, String> {
    let remote = backend != "sim";
    let cx = Ctx { d, target, links: Links::Hash, page: "" };
    let pages: Vec<&Page> = d.pages.iter().collect();
    let dm = data_mode(d, target, None);
    let elements = uses_elements(d, target) || target == "html";
    let v = vars([
        ("header", header_text),
        ("title", title(d)),
        ("body", body_markup(&cx, &pages, remote)?),
        ("sim", if remote { String::new() } else { "true".into() }),
        ("config", script_json(&config(d, target, backend, &dm, "hash", ""))),
        ("css", css(d)),
        ("runtime", runtime_js(elements)),
        ("app_js", app_js.replace("</script", "<\\/script").replace("<!--", "<\\!--")),
    ]);
    files_tpl().render("single.html", &v, esc_html)
}

/// app.js: custom_code handlers for the browser, the auth integration point, in user-code regions.
pub fn app_js(d: &Design, target: &str, header_text: String) -> Result<(String, Vec<String>), String> {
    let mut custom = String::new();
    let mut owned = Vec::new();
    for h in d.handlers.iter().filter(|h| h.kind == "custom_code" && side(d, h, target) == "client") {
        let code = custom_code(h, target);
        if !code.trim().is_empty() {
            owned.push(h.id.clone());
        }
        let body = if code.trim().is_empty() { "    // your code here\n".to_string() } else { super::indent(code, "    ") };
        custom += &files_tpl().render("app.custom", &vars([("id", h.id.clone()), ("code", body)]), esc_str)?;
    }
    let text = files_tpl().render("app.js", &vars([("header", header_text), ("custom", custom)]), raw)?;
    Ok((text, owned))
}

/// The live preview: one page, GPIO simulated, data in memory, nothing fetched.
/// `start` opens that page first.
pub fn preview(d: &Design, start: Option<&str>) -> Result<String, String> {
    let html = single_page(d, "html", "sim", "<!-- Maker's Notebook UI builder preview -->".into(), "")?;
    let html = html.replace("\"mode\":\"local\"", "\"mode\":\"memory\"");
    Ok(match start.filter(|s| d.page(s).is_some() && crate::design::is_ident(s)) {
        Some(s) => html.replacen("\"backend\":", &format!("\"start\":\"{s}\",\"backend\":"), 1),
        None => html,
    })
}

/// The CSP source (`'sha256-…'`) of the preview's one inline script, for the
/// app's `script-src` (srcdoc iframes inherit the parent's CSP).
pub fn preview_csp_hash() -> String {
    use base64::Engine;
    use sha2::Digest;
    let script = format!("\n{}", runtime_js(true));
    format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(script.as_bytes())))
}

fn file(path: String, text: String) -> GenFile {
    GenFile { path, text, write_once: false, design_owned: vec![] }
}

/// The html target: index.html (all pages, hash routes), style.css, mn-runtime.js, app.js.
pub fn html_files(d: &Design, design_path: &str, out: &str, backend: Option<&str>) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let device = if d.settings.api_base.trim().is_empty() { "sim" } else { "remote" };
    let cx = Ctx { d, target: "html", links: Links::Hash, page: "" };
    let pages: Vec<&Page> = d.pages.iter().collect();
    let dm = data_mode(d, "html", backend);
    let v = vars([
        ("header", header(design_path, Comment::Html)),
        ("title", title(d)),
        ("description", d.settings.description.clone()),
        ("body", body_markup(&cx, &pages, device == "remote")?),
        ("sim", if device == "remote" { String::new() } else { "true".into() }),
        ("config", script_json(&config(d, "html", device, &dm, "hash", ""))),
        ("prefix", String::new()),
        ("scripts", "true".into()),
        ("app", "true".into()),
        ("canonical", String::new()),
    ]);
    let index = files_tpl().render("page.html", &v, esc_html)?;
    let (app, owned) = app_js(d, "html", header(design_path, Comment::Slash))?;
    let files = vec![
        file(format!("{out}/index.html"), index),
        file(format!("{out}/style.css"), format!("{}\n{}", header(design_path, Comment::Css), css(d))),
        file(format!("{out}/mn-runtime.js"), format!("{}\n{}", header(design_path, Comment::Slash), runtime_js(true))),
        GenFile { path: format!("{out}/app.js"), text: app, write_once: false, design_owned: owned },
    ];
    let mut notes = vec![format!("Open {out}/index.html in a browser, or serve the folder (python3 -m http.server -d {out}).")];
    notes.push(match dm.mode {
        "rest" => "Collections are read and written through the paired backend at /api (run it, then open the page it serves or proxy /api).".into(),
        "local" => "Collections are kept in the browser (localStorage), starting from the seed records.".into(),
        _ => if device == "sim" { "GPIO handlers are simulated (see the log in the corner). Set settings.api_base to a device's address to drive it instead.".into() } else { format!("Talks to the device at {} using the builder's JSON API.", d.settings.api_base) },
    });
    Ok((files, notes))
}

/// Does this static page need the runtime (bindings, events or interactive components)?
fn page_needs_js(d: &Design, p: &Page) -> bool {
    let mut need = false;
    for root in std::iter::once(&p.root).chain(if p.layout { d.shell.values().collect::<Vec<_>>() } else { vec![] }) {
        root.walk(&mut |n, _| {
            let prerendered = matches!(n.ty.as_str(), "markdown" | "bar_chart" | "pie_chart") || (matches!(n.ty.as_str(), "list" | "card_grid") && n.prop("link_to").as_str().unwrap_or_default().is_empty());
            need |= !n.bindings.is_empty() || !n.events.is_empty() || matches!(n.ty.as_str(), "tabs" | "accordion" | "modal" | "navbar" | "number_input" | "joystick" | "chart" | "toast_area") || (ELEMENT_TYPES.contains(&n.ty.as_str()) && !prerendered);
        });
    }
    need
}

/// website-static: one HTML file per page (routes without params), shared CSS/JS, sitemap and robots.txt.
pub fn website_files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut sitemap = Vec::new();
    let site = d.settings.site_url.trim().trim_end_matches('/').to_string();
    let mut any_js = false;
    let mut skipped = Vec::new();
    for p in &d.pages {
        let route = d.route(p);
        if !route_params(&route).is_empty() {
            skipped.push(route.clone());
            continue;
        }
        let mut one = d.clone();
        if !p.layout {
            one.shell.clear();
        }
        let cx = Ctx { d: &one, target: "website-static", links: Links::Static(&route), page: &p.id };
        let needs = page_needs_js(d, p);
        any_js |= needs;
        let canonical = if site.is_empty() { String::new() } else { format!("{site}{}", if route == "/" { "/".to_string() } else { format!("{route}/") }) };
        if !canonical.is_empty() {
            sitemap.push(canonical.clone());
        }
        let desc = if p.description.is_empty() { d.settings.description.clone() } else { p.description.clone() };
        let v = vars([
            ("header", header(design_path, Comment::Html)),
            ("title", if d.pages.first().is_some_and(|f| f.id == p.id) { title(d) } else { format!("{} · {}", p.title, title(d)) }),
            ("description", desc),
            ("body", body_markup(&cx, &[p], false)?),
            ("sim", String::new()),
            ("config", if needs { script_json(&config(&one, "website-static", "sim", &data_mode(d, "website-static", None), "static", &p.id)) } else { String::new() }),
            ("prefix", up(&route)),
            ("scripts", if needs { "true".into() } else { String::new() }),
            ("app", if needs { "true".into() } else { String::new() }),
            ("canonical", canonical),
        ]);
        files.push(file(format!("{out}/{}", static_file(&route)), files_tpl().render("page.html", &v, esc_html)?));
    }
    files.push(file(format!("{out}/style.css"), format!("{}\n{}", header(design_path, Comment::Css), css(d))));
    if any_js {
        files.push(file(format!("{out}/mn-runtime.js"), format!("{}\n{}", header(design_path, Comment::Slash), runtime_js(true))));
        let (app, owned) = app_js(d, "website-static", header(design_path, Comment::Slash))?;
        files.push(GenFile { path: format!("{out}/app.js"), text: app, write_once: false, design_owned: owned });
    }
    let robots = if site.is_empty() { "User-agent: *\nAllow: /\n".to_string() } else { format!("User-agent: *\nAllow: /\nSitemap: {site}/sitemap.xml\n") };
    files.push(file(format!("{out}/robots.txt"), format!("{}\n{robots}", header(design_path, Comment::Hash))));
    if !sitemap.is_empty() {
        let urls: String = sitemap.iter().map(|u| format!("  <url><loc>{}</loc></url>\n", esc_html(u))).collect();
        files.push(file(format!("{out}/sitemap.xml"), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{urls}</urlset>\n", header(design_path, Comment::Html))));
    }
    let mut notes = vec![format!("Open {out}/index.html, or upload the folder to any static host (GitHub Pages, Netlify, an S3 bucket).")];
    if site.is_empty() {
        notes.push("Set settings.site_url to add canonical links and a sitemap.".into());
    }
    if !skipped.is_empty() {
        notes.push(format!("Pages with route params are not generated for a static site: {}", skipped.join(", ")));
    }
    Ok((files, notes))
}
