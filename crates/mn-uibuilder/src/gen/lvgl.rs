//! LVGL 9 C: an lv_obj tree per page (screens), theme colours as defines,
//! token styles, variables with setters that update bound widgets, and
//! handlers. Not compile-checked here (no LVGL toolchain): marked unverified.

use super::esp32::{num_param, str_param};
use super::web::{effective, fmt_num, icons, text_of};
use super::{custom_code, header, indent, Comment, GenFile, Templates};
use crate::catalog::{component, px_width};
use crate::design::{Design, Handler, Node, StateVar};
use crate::template::{esc_c, esc_comment, raw, vars, Vars};
use serde_json::Value;
use std::sync::OnceLock;

const T: &str = "lvgl";

fn comps() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse(T, include_str!("../../templates/lvgl/components.txt")))
}
fn files_tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse("lvgl files", include_str!("../../templates/lvgl/files.txt")))
}

fn space(tok: &str) -> i64 {
    match tok {
        "none" => 0,
        "xs" => 4,
        "sm" => 8,
        "lg" => 20,
        "xl" => 32,
        _ => 12,
    }
}

fn hex(c: &str) -> String {
    format!("0x{}", c.trim_start_matches('#'))
}

fn ctype(v: &StateVar) -> &'static str {
    match v.ty.as_str() {
        "bool" => "bool",
        "int" => "int32_t",
        "number" => "float",
        _ => "const char *",
    }
}

/// Token styles for w_<id>.
fn style_lines(n: &Node) -> String {
    let id = &n.id;
    let container = component(&n.ty).is_some_and(|c| c.container);
    let mut s = String::new();
    for (k, v) in &n.style {
        match k.as_str() {
            "gap" => s += &format!("  lv_obj_set_style_pad_row(w_{id}, {0}, 0);\n  lv_obj_set_style_pad_column(w_{id}, {0}, 0);\n", space(v)),
            "padding" => s += &format!("  lv_obj_set_style_pad_all(w_{id}, {}, 0);\n", space(v)),
            "width" => match (v.as_str(), px_width(v)) {
                (_, Some(px)) => s += &format!("  lv_obj_set_width(w_{id}, {px});\n"),
                ("fill", _) => s += &format!("  lv_obj_set_flex_grow(w_{id}, 1);\n"),
                _ => s += &format!("  lv_obj_set_width(w_{id}, LV_SIZE_CONTENT);\n"),
            },
            "bg" if v != "none" => {
                let c = match v.as_str() {
                    "accent" => "UI_ACCENT",
                    "panel" => "UI_PANEL",
                    "danger" => "UI_DANGER",
                    _ => "UI_SURFACE",
                };
                s += &format!("  lv_obj_set_style_bg_opa(w_{id}, LV_OPA_COVER, 0);\n  lv_obj_set_style_bg_color(w_{id}, lv_color_hex({c}), 0);\n");
            }
            "fg" if v != "default" => {
                let c = match v.as_str() {
                    "muted" => "UI_MUTED",
                    "danger" => "UI_DANGER",
                    "on-accent" => "UI_BG",
                    _ => "UI_ACCENT",
                };
                s += &format!("  lv_obj_set_style_text_color(w_{id}, lv_color_hex({c}), 0);\n");
            }
            "border" if v != "none" => s += &format!("  lv_obj_set_style_border_width(w_{id}, {}, 0);\n  lv_obj_set_style_border_color(w_{id}, lv_color_hex(UI_BORDER), 0);\n", if v == "strong" { 2 } else { 1 }),
            "align" | "justify" if container => {
                let f = |t: &str| match t {
                    "center" => "LV_FLEX_ALIGN_CENTER",
                    "end" => "LV_FLEX_ALIGN_END",
                    "between" => "LV_FLEX_ALIGN_SPACE_BETWEEN",
                    _ => "LV_FLEX_ALIGN_START",
                };
                let main = n.style.get("justify").map(|j| f(j)).unwrap_or("LV_FLEX_ALIGN_START");
                let cross = n.style.get("align").map(|a| f(a)).unwrap_or("LV_FLEX_ALIGN_START");
                if k == "align" || !n.style.contains_key("align") {
                    s += &format!("  lv_obj_set_flex_align(w_{id}, {main}, {cross}, {cross});\n");
                }
            }
            _ => {}
        }
    }
    s
}

struct Cx<'a> {
    d: &'a Design,
    objs: Vec<String>,
    series: Vec<String>,
    events: Vec<String>,
}

const EVENTFUL: &[&str] = &["button", "toggle", "checkbox", "slider", "number_input", "text_input", "select", "radio", "form", "modal"];

fn cnum(v: &Value) -> String {
    (v.as_f64().unwrap_or(0.0).round() as i64).to_string()
}

fn node(cx: &mut Cx, n: &Node, parent: &str) -> Result<String, String> {
    let t = comps();
    if !component(&n.ty).is_some_and(|c| c.supports(T)) {
        return t.render("unsupported", &vars([("type", n.ty.clone()), ("id", n.id.clone())]), esc_c);
    }
    let d = cx.d;
    let mut v: Vars = vars([("id", n.id.clone()), ("parent", parent.to_string()), ("style", style_lines(n)), ("type", n.ty.clone())]);
    if let Some(c) = component(&n.ty) {
        for p in &c.props {
            let val = effective(d, n, &p.name);
            v.insert(p.name.clone(), if matches!(p.kind.as_str(), "number" | "int") && p.name != "decimals" { cnum(&val) } else { text_of(&val) });
        }
    }
    let me = format!("w_{}", n.id);
    let mut children = String::new();
    match n.ty.as_str() {
        "grid" => {
            let cols = n.prop("columns").as_i64().unwrap_or(2).max(1);
            for c in &n.children {
                let cell = format!("w_{}_cell", c.id);
                cx.objs.push(cell.clone());
                children += &format!("  {cell} = ui_box({me});\n  lv_obj_set_flex_flow({cell}, LV_FLEX_FLOW_COLUMN);\n  lv_obj_set_width({cell}, lv_pct({}));\n", 100 / cols - 2);
                children += &node(cx, c, &cell)?;
            }
        }
        "tabs" => {
            let labels: Vec<String> = effective(d, n, "labels").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            for (i, c) in n.children.iter().enumerate() {
                let tab = format!("w_{}_tab{i}", n.id);
                let child = node(cx, c, &tab)?;
                let tv = vars([("id", n.id.clone()), ("i", i.to_string()), ("label", labels.get(i).cloned().unwrap_or_else(|| format!("Tab {}", i + 1))), ("child", child)]);
                cx.objs.extend(comps().field("tabs.tab", "objs").split(',').map(|o| o.trim().replace("{{id}}", &n.id).replace("{{i}}", &i.to_string())));
                children += &t.render("tabs.tab", &tv, esc_c)?;
            }
        }
        "modal" => {
            let inner = format!("w_{}_box", n.id);
            for c in &n.children {
                children += &node(cx, c, &inner)?;
            }
        }
        _ => {
            for c in &n.children {
                children += &node(cx, c, &me)?;
            }
        }
    }
    v.insert("children".into(), children);
    let decimals = n.prop("decimals").as_i64();
    match n.ty.as_str() {
        "stack" => {
            v.insert("row".into(), if text_of(&n.prop("direction")) == "row" { "true".into() } else { String::new() });
        }
        "icon" => {
            let name = text_of(&effective(d, n, "name"));
            let sym = icons().field(&name, "lvgl");
            v.insert("symbol".into(), if sym.is_empty() { format!("\"{}\"", esc_c(&name)) } else { sym });
        }
        "spacer" => {
            let s = text_of(&n.prop("size"));
            v.insert("space".into(), if s == "fill" { "1".into() } else { space(&s).to_string() });
            v.insert("fill".into(), if s == "fill" { "true".into() } else { String::new() });
        }
        "button" => {
            let c = match text_of(&n.prop("variant")).as_str() {
                "secondary" => "  lv_obj_set_style_bg_color(w_{id}, lv_color_hex(UI_PANEL), 0);\n",
                "danger" => "  lv_obj_set_style_bg_color(w_{id}, lv_color_hex(UI_DANGER), 0);\n",
                "ghost" => "  lv_obj_set_style_bg_opa(w_{id}, LV_OPA_TRANSP, 0);\n  lv_obj_set_style_text_color(w_{id}_label, lv_color_hex(UI_ACCENT), 0);\n",
                _ => "  lv_obj_set_style_bg_color(w_{id}, lv_color_hex(UI_ACCENT), 0);\n",
            };
            v.insert("variant_style".into(), c.replace("{id}", &n.id));
        }
        "text_input" => {
            v.insert("password".into(), if text_of(&n.prop("kind")) == "password" { "true".into() } else { String::new() });
        }
        "select" | "radio" => {
            let opts: Vec<String> = effective(d, n, "options").as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default();
            let cur = text_of(&effective(d, n, "value"));
            v.insert("selected".into(), opts.iter().position(|o| *o == cur).unwrap_or(0).to_string());
            v.insert("options".into(), opts.join("\n"));
        }
        "gauge" | "readout" => {
            v.insert("value_text".into(), format!("{}{}", fmt_num(&effective(d, n, "value"), decimals), text_of(&n.prop("unit"))));
        }
        "led" => {
            let rgb = match text_of(&n.prop("color")).as_str() {
                "red" => "0xff4d4d",
                "amber" => "0xffb000",
                "blue" => "0x4f9dff",
                _ => "0x3ecf8e",
            };
            v.insert("rgb".into(), rgb.into());
        }
        "chart" => {
            let (min, max) = (n.prop("min").as_f64().unwrap_or(0.0), n.prop("max").as_f64().unwrap_or(0.0));
            v.insert("ranged".into(), if min != max { "true".into() } else { String::new() });
            cx.series.push(n.id.clone());
        }
        "table" => {
            v.insert("columns".into(), text_of(&effective(d, n, "columns")));
        }
        "log" => {
            v.insert("max_len".into(), (n.prop("lines").as_i64().unwrap_or(50) * 64).to_string());
        }
        _ => {}
    }
    for o in t.field(&n.ty, "objs").split(',').map(str::trim).filter(|s| !s.is_empty()) {
        cx.objs.push(o.replace("{{id}}", &n.id));
    }
    if EVENTFUL.contains(&n.ty.as_str()) {
        cx.events.push(n.id.clone());
    }
    t.render(&n.ty, &v, esc_c)
}

/// C expressions for a variable as a number, a bool, and text.
fn var_exprs(v: &StateVar) -> (String, String, String) {
    let s = format!("s_{}", v.name);
    match v.ty.as_str() {
        "bool" => (format!("({s} ? 1 : 0)"), s.clone(), format!("txt_{}()", v.name)),
        "string" => (format!("(int32_t)atol({s})"), format!("ui_truthy({s})"), s.clone()),
        "number" => (format!("(int32_t)lroundf({s})"), format!("({s} != 0)"), format!("txt_{}()", v.name)),
        _ => (s.clone(), format!("({s} != 0)"), format!("txt_{}()", v.name)),
    }
}

/// Statements updating widget `n`'s `prop` from variable `var`.
fn sync_stmt(n: &Node, prop: &str, var: &StateVar) -> String {
    let id = &n.id;
    let (vn, vb, txt) = var_exprs(var);
    let vf = if var.ty == "string" { format!("atof(s_{})", var.name) } else { format!("(double)s_{}", var.name) };
    let dec = n.prop("decimals").as_i64().unwrap_or(0);
    let unit = esc_c(&text_of(&n.prop("unit")));
    let s = match (n.ty.as_str(), prop) {
        ("toggle" | "checkbox", "value") => format!("if ({vb}) lv_obj_add_state(w_{id}, LV_STATE_CHECKED); else lv_obj_remove_state(w_{id}, LV_STATE_CHECKED);"),
        ("button", "disabled") => format!("if ({vb}) lv_obj_add_state(w_{id}, LV_STATE_DISABLED); else lv_obj_remove_state(w_{id}, LV_STATE_DISABLED);"),
        ("slider", "value") => format!("lv_slider_set_value(w_{id}, {vn}, LV_ANIM_OFF);"),
        ("number_input", "value") => format!("lv_spinbox_set_value(w_{id}, {vn});"),
        ("text_input", "value") => format!("if (strcmp(lv_textarea_get_text(w_{id}), {txt}) != 0) lv_textarea_set_text(w_{id}, {txt});"),
        ("select" | "radio", "value") => format!("{{ int32_t i = lv_dropdown_get_option_index(w_{id}, {txt}); if (i >= 0) lv_dropdown_set_selected(w_{id}, (uint32_t)i); }}"),
        ("gauge", "value") => format!("lv_arc_set_value(w_{id}, {vn});\n  lv_label_set_text_fmt(w_{id}_value, \"%.*f%s\", {dec}, {vf}, \"{unit}\");"),
        ("readout", "value") => format!("lv_label_set_text_fmt(w_{id}_value, \"%.*f%s\", {dec}, {vf}, \"{unit}\");"),
        ("progress", "value") => format!("lv_bar_set_value(w_{id}, {vn}, LV_ANIM_OFF);"),
        ("led", "value") => format!("if ({vb}) lv_led_on(w_{id}); else lv_led_off(w_{id});"),
        ("chart", "value") => format!("if (append) lv_chart_set_next_value(w_{id}, ser_{id}, {vn});"),
        ("log", "value") => format!("{{ static char last[UI_STR]; if ({txt}[0] && strcmp(last, {txt}) != 0) {{ snprintf(last, sizeof last, \"%s\", {txt}); lv_textarea_add_text(w_{id}, last); lv_textarea_add_char(w_{id}, '\\n'); }} }}"),
        ("table", "value") => format!("ui_table_fill(w_{id}, \"{}\", {txt});", esc_c(&text_of(&n.prop("columns")))),
        ("modal", "open") => format!("if ({vb}) lv_obj_remove_flag(w_{id}, LV_OBJ_FLAG_HIDDEN); else lv_obj_add_flag(w_{id}, LV_OBJ_FLAG_HIDDEN);"),
        ("heading" | "text", "text") => format!("lv_label_set_text(w_{id}, {txt});"),
        ("checkbox", "label") => format!("lv_checkbox_set_text(w_{id}, {txt});"),
        ("card", "title") => format!("lv_label_set_text(w_{id}_title, {txt});\n  lv_obj_remove_flag(w_{id}_title, LV_OBJ_FLAG_HIDDEN);"),
        ("modal", "title") => format!("lv_label_set_text(w_{id}_title, {txt});"),
        (_, "label") if !matches!(n.ty.as_str(), "icon" | "joystick" | "color_picker" | "file_upload" | "image") => format!("lv_label_set_text(w_{id}_label, {txt});"),
        _ => format!("/* {id}.{prop} is not shown on LVGL */"),
    };
    format!("  {s}\n")
}

/// The event callback for an input: read its value into `v` (and the bound variable), then run the handler.
fn event_def(d: &Design, n: &Node) -> String {
    let id = &n.id;
    let mut s = format!("static void ev_{id}(lv_event_t *e) {{\n  (void)e;\n  char v[UI_STR] = \"\";\n");
    let (src, kind) = match n.ty.as_str() {
        "toggle" | "checkbox" => (format!("lv_obj_has_state(w_{id}, LV_STATE_CHECKED)"), "bool"),
        "slider" => (format!("lv_slider_get_value(w_{id})"), "int"),
        "number_input" => (format!("lv_spinbox_get_value(w_{id})"), "int"),
        "text_input" => (format!("lv_textarea_get_text(w_{id})"), "str"),
        "select" | "radio" => (String::new(), "dropdown"),
        "modal" => ("false".to_string(), "bool"),
        _ => (String::new(), "none"),
    };
    match kind {
        "bool" => s += &format!("  bool b = {src};\n  snprintf(v, sizeof v, \"%d\", b ? 1 : 0);\n"),
        "int" => s += &format!("  int32_t num = {src};\n  snprintf(v, sizeof v, \"%ld\", (long)num);\n"),
        "str" => s += &format!("  snprintf(v, sizeof v, \"%s\", {src});\n"),
        "dropdown" => s += &format!("  lv_dropdown_get_selected_str(w_{id}, v, sizeof v);\n"),
        _ => {}
    }
    if n.ty == "modal" {
        s += &format!("  lv_obj_add_flag(w_{id}, LV_OBJ_FLAG_HIDDEN);\n");
    }
    let prop = match n.ty.as_str() {
        "modal" => "open",
        _ => component(&n.ty).map(|c| c.value.as_str()).unwrap_or_default(),
    };
    if let Some(var) = n.bindings.get(prop).and_then(|b| d.var(b)) {
        let name = &var.name;
        let assign = match (var.ty.as_str(), kind) {
            ("string", _) => format!("snprintf(s_{name}, sizeof s_{name}, \"%s\", v);"),
            ("bool", "bool") => format!("s_{name} = b;"),
            ("bool", "int") => format!("s_{name} = num != 0;"),
            ("bool", _) => format!("s_{name} = ui_truthy(v);"),
            ("int", "bool") => format!("s_{name} = b;"),
            ("int", "int") => format!("s_{name} = num;"),
            ("int", _) => format!("s_{name} = (int32_t)atol(v);"),
            (_, "bool") => format!("s_{name} = b;"),
            (_, "int") => format!("s_{name} = (float)num;"),
            _ => format!("s_{name} = (float)atof(v);"),
        };
        s += &format!("  {assign}\n  ui_sync_{name}(false);\n");
    }
    let ev = match n.ty.as_str() {
        "button" => "click",
        "form" => "submit",
        "modal" => "close",
        _ => "change",
    };
    if let Some(h) = n.events.get(ev).filter(|h| d.handler(h).is_some_and(|h| h.kind != "timer")) {
        s += &format!("  h_{h}(v);\n");
    }
    s + "}\n\n"
}

fn handler_def(d: &Design, h: &Handler, owned: &mut Vec<String>) -> Result<String, String> {
    let id = &h.id;
    let var = h.params.get("var").and_then(Value::as_str).and_then(|n| d.var(n));
    let body = match h.kind.as_str() {
        "custom_code" => {
            let code = custom_code(h, T);
            if !code.trim().is_empty() {
                owned.push(id.clone());
            }
            let body = if code.trim().is_empty() { "  // your code here\n".to_string() } else { indent(code, "  ") };
            return files_tpl().render("custom_code", &vars([("id", id.clone()), ("code", body)]), raw).map(|s| s + "\n");
        }
        "set_state" => match var {
            Some(v) => {
                let n = &v.name;
                let op = str_param(h, "op", if h.params.get("value").is_some_and(|x| !x.is_null()) { "set" } else { "from_event" });
                let step = num_param(h, "step", 1.0);
                let val = h.params.get("value").cloned().unwrap_or(Value::Null);
                let stmt = match (v.ty.as_str(), op) {
                    ("bool", "toggle") => format!("s_{n} = !s_{n};"),
                    ("string", "set") => format!("snprintf(s_{n}, sizeof s_{n}, \"%s\", \"{}\");", esc_c(&text_of(&val))),
                    ("string", _) => format!("snprintf(s_{n}, sizeof s_{n}, \"%s\", v);"),
                    ("bool", "set") => format!("s_{n} = {};", matches!(val, Value::Bool(true)) || matches!(text_of(&val).as_str(), "1" | "true" | "on")),
                    ("bool", _) => format!("s_{n} = ui_truthy(v);"),
                    (_, "inc") => format!("s_{n} += {step};"),
                    (_, "dec") => format!("s_{n} -= {step};"),
                    (_, "set") => format!("s_{n} = {};", val.as_f64().unwrap_or(0.0)),
                    ("int", _) => format!("s_{n} = (int32_t)atol(v);"),
                    _ => format!("s_{n} = (float)atof(v);"),
                };
                format!("  {stmt}\n  ui_sync_{n}(true);\n")
            }
            None => String::new(),
        },
        "navigate" => {
            let page = str_param(h, "page", "");
            match d.pages.iter().find(|p| p.id == page) {
                Some(p) => format!("  lv_screen_load(w_{});\n", p.root.id),
                None => String::new(),
            }
        }
        "gpio_write" => {
            let pwm = str_param(h, "mode", "digital") == "pwm";
            let val = match var {
                Some(v) => var_exprs(v).0,
                None => match h.params.get("value").filter(|x| !x.is_null()) {
                    Some(Value::Bool(b)) => (*b as i32).to_string(),
                    Some(x) => cnum(x),
                    None => "(int32_t)atol(v)".into(),
                },
            };
            format!("  ui_gpio_write({}, {val}, {pwm});\n", num_param(h, "pin", 0.0) as i64)
        }
        "gpio_read" => match var {
            Some(v) => {
                let analog = str_param(h, "mode", "digital") == "analog";
                let (scale, offset) = (num_param(h, "scale", 1.0), num_param(h, "offset", 0.0));
                let raw_expr = format!("ui_gpio_read({}, {analog})", num_param(h, "pin", 0.0) as i64);
                let n = &v.name;
                let stmt = match v.ty.as_str() {
                    "bool" => format!("s_{n} = {raw_expr} {};", if analog { "> 2047" } else { "!= 0" }),
                    "string" => format!("snprintf(s_{n}, sizeof s_{n}, \"%g\", {raw_expr} * {scale:?} + {offset:?});"),
                    "int" => format!("s_{n} = (int32_t)lround({raw_expr} * {scale:?} + {offset:?});"),
                    _ => format!("s_{n} = (float)({raw_expr} * {scale:?} + {offset:?});"),
                };
                format!("  {stmt}\n  ui_sync_{n}(true);\n")
            }
            None => String::new(),
        },
        k => format!("  /* {k} needs a network stack: not available on LVGL; use custom_code */\n"),
    };
    Ok(format!("static void h_{id}(const char *v) {{\n  (void)v;\n{body}}}\n\n"))
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut cx = Cx { d, objs: Vec::new(), series: Vec::new(), events: Vec::new() };
    let mut create = String::new();
    for p in &d.pages {
        create += &node(&mut cx, &p.root, "NULL")?;
    }
    let mut obj_decls: String = cx.objs.iter().map(|o| format!("static lv_obj_t *{o};\n")).collect();
    obj_decls += &cx.series.iter().map(|s| format!("static lv_chart_series_t *ser_{s};\n")).collect::<String>();
    let mut state_decls = String::new();
    let mut api = String::new();
    let mut setters = String::new();
    let mut txt_funcs = String::new();
    let mut sync_funcs = String::new();
    let mut sync_all = String::new();
    let mut protos = String::new();
    for v in &d.state {
        let n = &v.name;
        let def = &v.default;
        state_decls += &match v.ty.as_str() {
            "bool" => format!("static bool s_{n} = {};\n", def.as_bool().unwrap_or(false)),
            "int" => format!("static int32_t s_{n} = {};\n", def.as_i64().unwrap_or(0)),
            "number" => format!("static float s_{n} = {:?}f;\n", def.as_f64().unwrap_or(0.0)),
            _ => format!("static char s_{n}[UI_STR] = \"{}\";\n", esc_c(def.as_str().unwrap_or_default())),
        };
        let ct = ctype(v);
        api += &format!("void ui_set_{n}({ct} v);\n{ct} ui_get_{n}(void);\n");
        setters += &match v.ty.as_str() {
            "string" => format!("void ui_set_{n}(const char *v) {{\n  snprintf(s_{n}, sizeof s_{n}, \"%s\", v ? v : \"\");\n  ui_sync_{n}(true);\n}}\nconst char *ui_get_{n}(void) {{\n  return s_{n};\n}}\n\n"),
            _ => format!("void ui_set_{n}({ct} v) {{\n  s_{n} = v;\n  ui_sync_{n}(true);\n}}\n{ct} ui_get_{n}(void) {{\n  return s_{n};\n}}\n\n"),
        };
        if v.ty != "string" {
            let f = match v.ty.as_str() {
                "bool" => format!("  return s_{n} ? \"on\" : \"off\";\n"),
                "int" => format!("  static char b[24];\n  snprintf(b, sizeof b, \"%ld\", (long)s_{n});\n  return b;\n"),
                _ => format!("  static char b[32];\n  snprintf(b, sizeof b, \"%g\", (double)s_{n});\n  return b;\n"),
            };
            txt_funcs += &format!("static const char *txt_{n}(void) {{\n{f}}}\n\n");
        }
        let mut body = String::new();
        for node in d.all_nodes() {
            if !component(&node.ty).is_some_and(|c| c.supports(T)) {
                continue;
            }
            for (prop, var) in &node.bindings {
                if var == n {
                    body += &sync_stmt(node, prop, v);
                }
            }
        }
        protos += &format!("static void ui_sync_{n}(bool append);\n");
        sync_funcs += &format!("static void ui_sync_{n}(bool append) {{\n  (void)append;\n{body}}}\n\n");
        sync_all += &format!("  ui_sync_{n}(false);\n");
    }
    let mut handler_defs = String::new();
    let mut owned = Vec::new();
    let mut timers = String::new();
    for h in &d.handlers {
        if h.kind == "timer" {
            protos += &format!("static void tm_{}(lv_timer_t *t);\n", h.id);
            handler_defs += &format!("static void tm_{}(lv_timer_t *t) {{\n  (void)t;\n  h_{}(\"\");\n}}\n\n", h.id, str_param(h, "run", ""));
            timers += &format!("  lv_timer_create(tm_{}, {}, NULL);\n", h.id, num_param(h, "interval_ms", 1000.0) as u64);
        } else {
            protos += &format!("static void h_{}(const char *v);\n", h.id);
            handler_defs += &handler_def(d, h, &mut owned)?;
        }
    }
    let mut event_defs = String::new();
    for id in &cx.events {
        protos += &format!("static void ev_{id}(lv_event_t *e);\n");
        if let Some(n) = d.find(id) {
            event_defs += &event_def(d, n);
        }
    }
    let pc = crate::catalog::palette(&d.theme.preset, &d.theme.mode, d.theme.hue);
    let accent = if crate::catalog::is_hex_color(&d.theme.accent) { d.theme.accent.clone() } else { pc[6].clone() };
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let first_root = d.pages.first().map(|p| p.root.id.clone()).unwrap_or_default();
    let cv = vars([
        ("header", header(design_path, Comment::Slash)),
        ("title_comment", esc_comment(&name)),
        ("c_bg", hex(&pc[0])),
        ("c_surface", hex(&pc[1])),
        ("c_panel", hex(&pc[2])),
        ("c_fg", hex(&pc[3])),
        ("c_muted", hex(&pc[4])),
        ("c_border", hex(&pc[5])),
        ("c_accent", hex(&accent)),
        ("c_danger", hex(&pc[10])),
        ("state_decls", state_decls),
        ("obj_decls", obj_decls),
        ("protos", protos),
        ("txt_funcs", txt_funcs),
        ("sync_funcs", sync_funcs),
        ("sync_all", sync_all),
        ("handler_defs", handler_defs),
        ("event_defs", event_defs),
        ("setters", setters),
        ("create", create),
        ("timers", timers),
        ("first_root", first_root),
    ]);
    let files = vec![
        GenFile { path: format!("{out}/ui.h"), text: files_tpl().render("ui.h", &vars([("header", header(design_path, Comment::Slash)), ("title_comment", esc_comment(&name)), ("api", api)]), raw)?, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/ui.c"), text: files_tpl().render("ui.c", &cv, raw)?, write_once: false, design_owned: owned },
    ];
    let notes = vec![
        format!("Add {out}/ui.c and ui.h to an LVGL 9 project; call ui_init() after your display driver is set up."),
        "Fill in ui_gpio_write()/ui_gpio_read() in ui.c for your board; update values from your code with ui_set_<name>().".into(),
        "Not compile-checked by the generator (no LVGL toolchain here).".into(),
    ];
    Ok((files, notes))
}
