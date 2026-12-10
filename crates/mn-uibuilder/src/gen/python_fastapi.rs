//! Python desktop: FastAPI app serving the shared page and API; GPIO calls go
//! through two functions in user-code regions to fill in for the hardware.

use super::esp32::{num_param, str_param};
use super::micropython::{py_literal, read_assign};
use super::{custom_code, header, indent, side, web, Comment, GenFile, Templates};
use crate::design::{Design, Handler};
use crate::template::{esc_comment, esc_str, raw, vars, Vars};
use serde_json::Value;
use std::sync::OnceLock;

const T: &str = "python-fastapi";

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse(T, include_str!("../../templates/python-fastapi/files.txt")))
}

fn r(id: &str, v: &Vars) -> Result<String, String> {
    tpl().render(id, v, esc_str)
}

fn write_expr(d: &Design, h: &Handler, pwm: bool) -> (String, String) {
    if let Some(var) = h.params.get("var").and_then(Value::as_str).filter(|s| !s.is_empty()).and_then(|n| d.var(n)) {
        let s = format!("state[\"{}\"]", var.name);
        let e = match (var.ty.as_str(), pwm) {
            ("string", false) => format!("truthy({s})"),
            ("string", true) => format!("float({s} or 0)"),
            ("bool", true) => format!("255 if {s} else 0"),
            _ => s,
        };
        return (format!("variable {}", var.name), e);
    }
    match h.params.get("value").filter(|v| !v.is_null()) {
        Some(Value::Bool(b)) => ("a fixed value".into(), if *b { "True" } else { "False" }.into()),
        Some(Value::Number(n)) => ("a fixed value".into(), n.to_string()),
        Some(Value::String(s)) => ("a fixed value".into(), format!("\"{}\"", esc_str(s))),
        _ => ("the event value".into(), if pwm { "float(v or 0)".into() } else { "truthy(v)".into() }),
    }
}

pub fn files(d: &Design, design_path: &str, out: &str, serve: bool) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut state_items = String::new();
    let mut type_items = String::new();
    for v in &d.state {
        let vv = vars([("name", v.name.clone()), ("value", py_literal(v)), ("type", v.ty.clone())]);
        state_items += &r("state.item", &vv)?;
        type_items += &r("type.item", &vv)?;
    }
    let mut defs = String::new();
    let mut items = String::new();
    let mut boot = String::new();
    let mut owned = Vec::new();
    for h in d.handlers.iter().filter(|h| side(d, h, T) == "device" && h.kind != "timer") {
        let pin = (num_param(h, "pin", 0.0) as i64).to_string();
        items += &r("handler.item", &vars([("id", h.id.clone())]))?;
        match h.kind.as_str() {
            "gpio_write" => {
                let pwm = str_param(h, "mode", "digital") == "pwm";
                let (source, expr) = write_expr(d, h, pwm);
                defs += &r("gpio_write", &vars([("id", h.id.clone()), ("pin", pin), ("source", esc_comment(&source)), ("expr", expr), ("pwm", if pwm { "True" } else { "False" }.into())]))?;
                if h.params.get("var").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    boot += &r("boot", &vars([("id", h.id.clone())]))?;
                }
            }
            "gpio_read" => {
                let analog = str_param(h, "mode", "digital") == "analog";
                let raw_expr = format!("gpio_read({pin}, analog={})", if analog { "True" } else { "False" });
                defs += &r("gpio_read", &vars([("id", h.id.clone()), ("pin", pin), ("var", str_param(h, "var", "").to_string()), ("assign", read_assign(d, h, &raw_expr, analog))]))?;
            }
            "custom_code" => {
                let code = custom_code(h, T);
                if !code.trim().is_empty() {
                    owned.push(h.id.clone());
                }
                let body = if code.trim().is_empty() { "    pass\n".to_string() } else { indent(code, "    ") };
                defs += &tpl().render("custom_code", &vars([("id", h.id.clone()), ("code", body)]), raw)?;
            }
            _ => {}
        }
    }
    let mut timers = String::new();
    for h in d.handlers.iter().filter(|h| h.kind == "timer" && side(d, h, T) == "device") {
        timers += &r("timer.item", &vars([("interval", (num_param(h, "interval_ms", 1000.0) as u64).to_string()), ("run", str_param(h, "run", "").to_string())]))?;
    }
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let mut models = String::new();
    let mut routes = String::new();
    for c in &d.collections {
        let fields: String = c
            .fields
            .iter()
            .map(|f| {
                let ty = match f.ty.as_str() {
                    "int" | "ref" => "int",
                    "number" => "float",
                    "bool" => "bool",
                    _ => "str",
                };
                format!("    {}: Optional[{ty}] = None\n", f.name)
            })
            .collect();
        let cv = vars([("name", c.name.clone()), ("pascal", super::common::pascal(&c.name)), ("fields", fields.trim_end().to_string())]);
        models += &r("model", &cv)?;
        routes += &r("routes", &cv)?;
    }
    let av = vars([
        ("serve", if serve { "true".into() } else { String::new() }),
        ("schema", serde_json::to_string(&super::common::schema_json(d)["collections"]).unwrap_or_default()),
        ("models", models),
        ("routes", routes),
        ("header", header(design_path, Comment::Hash)),
        ("title_comment", esc_comment(&name)),
        ("title", name.clone()),
        ("state_items", state_items),
        ("type_items", type_items),
        ("handler_defs", defs),
        ("handler_items", items),
        ("timer_items", timers),
        ("boot_calls", boot),
    ]);
    let mut files = vec![
        GenFile { path: format!("{out}/app.py"), text: r("app.py", &av)?, write_once: false, design_owned: owned },
        GenFile { path: format!("{out}/requirements.txt"), text: r("requirements.txt", &vars([("header", header(design_path, Comment::Hash))]))?, write_once: false, design_owned: vec![] },
    ];
    if serve {
        files.push(GenFile { path: format!("{out}/index.html"), text: web::single_page(d, T, "device", header(design_path, Comment::Html), "")?, write_once: false, design_owned: vec![] });
    }
    if !d.collections.is_empty() {
        files.push(GenFile { path: format!("{out}/seed.json"), text: serde_json::to_string_pretty(&super::common::seed_json(d)).unwrap_or_default() + "\n", write_once: false, design_owned: vec![] });
    }
    let mut notes = vec![format!("Server: cd {out} && pip install -r requirements.txt && python app.py (http://127.0.0.1:8000{})", if serve { "/" } else { "/api/…" })];
    if d.handlers.iter().any(|h| h.kind.starts_with("gpio")) {
        notes.push("GPIO calls go through gpio_write()/gpio_read() at the top of app.py: fill them in for your hardware (kept on regeneration).".into());
    }
    Ok((files, notes))
}
