//! MicroPython: plain-socket web server, machine.Pin/PWM/ADC handlers,
//! ticks_ms timers, the page as index.html on the board.

use super::esp32::{num_param, str_param};
use super::{custom_code, header, indent, side, web, Comment, GenFile, Templates};
use crate::design::{Design, Handler, StateVar};
use crate::template::{esc_comment, esc_str, raw, vars, Vars};
use serde_json::Value;
use std::sync::OnceLock;

const T: &str = "micropython";

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse(T, include_str!("../../templates/micropython/files.txt")))
}

pub fn py_literal(v: &StateVar) -> String {
    match v.ty.as_str() {
        "bool" => if v.default.as_bool().unwrap_or(false) { "True" } else { "False" }.into(),
        "int" => v.default.as_i64().unwrap_or(0).to_string(),
        "number" => {
            let f = v.default.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 { format!("{f:.1}") } else { format!("{f}") }
        }
        "list" | "record" => format!("json.loads(\"{}\")", esc_str(&v.default.to_string())),
        _ => format!("\"{}\"", esc_str(v.default.as_str().unwrap_or_default())),
    }
}

fn py_num(f: f64) -> String {
    if f.fract() == 0.0 { format!("{}", f as i64) } else { format!("{f}") }
}

fn max_duty(h: &Handler) -> i64 {
    let bits = num_param(h, "resolution", 8.0).clamp(1.0, 16.0) as u32;
    (1i64 << bits) - 1
}

/// (description, Python expression) for a gpio_write's value.
fn write_source(d: &Design, h: &Handler, pwm: bool) -> (String, String) {
    if let Some(var) = h.params.get("var").and_then(Value::as_str).filter(|s| !s.is_empty()).and_then(|n| d.var(n)) {
        let s = format!("state[\"{}\"]", var.name);
        let e = match (var.ty.as_str(), pwm) {
            ("bool", false) => s.clone(),
            ("bool", true) => format!("{} if {s} else 0", max_duty(h)),
            ("string", false) => format!("truthy({s})"),
            ("string", true) => format!("float({s} or 0)"),
            (_, false) => format!("{s} != 0"),
            (_, true) => format!("round({s})"),
        };
        return (format!("variable {}", var.name), e);
    }
    match h.params.get("value").filter(|v| !v.is_null()) {
        Some(Value::Bool(b)) => ("a fixed value".into(), if pwm { if *b { max_duty(h).to_string() } else { "0".into() } } else { if *b { "True" } else { "False" }.into() }),
        Some(Value::Number(n)) => {
            let f = n.as_f64().unwrap_or(0.0);
            ("a fixed value".into(), if pwm { (f.round() as i64).to_string() } else { if f != 0.0 { "True" } else { "False" }.into() })
        }
        Some(Value::String(s)) => ("a fixed value".into(), if pwm { s.parse::<i64>().unwrap_or(0).to_string() } else { if matches!(s.as_str(), "1" | "true" | "on") { "True" } else { "False" }.into() }),
        _ => ("the event value".into(), if pwm { "float(v or 0)".into() } else { "truthy(v)".into() }),
    }
}

/// The statement storing a gpio_read into its variable. `raw` reads 0/1 or 0-4095.
pub fn read_assign(d: &Design, h: &Handler, raw_expr: &str, analog: bool) -> String {
    let scale = num_param(h, "scale", 1.0);
    let offset = num_param(h, "offset", 0.0);
    let scaled = if scale == 1.0 && offset == 0.0 { raw_expr.to_string() } else { format!("{raw_expr} * {} + {}", py_num(scale), py_num(offset)) };
    let name = h.params.get("var").and_then(Value::as_str).unwrap_or_default();
    match d.var(name).map(|v| v.ty.as_str()) {
        Some("bool") => format!("state[\"{name}\"] = {raw_expr} {}", if analog { "> 2047" } else { "== 1" }),
        Some("int") => format!("state[\"{name}\"] = int(round({scaled}))"),
        Some("number") => format!("state[\"{name}\"] = float({scaled})"),
        Some("string") => format!("state[\"{name}\"] = str({scaled})"),
        _ => "pass".into(),
    }
}

fn r(id: &str, v: &Vars) -> Result<String, String> {
    tpl().render(id, v, esc_str)
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let mut state_items = String::new();
    let mut type_items = String::new();
    for v in &d.state {
        let vv = vars([("name", v.name.clone()), ("value", py_literal(v)), ("type", v.ty.clone())]);
        state_items += &r("state.item", &vv)?;
        type_items += &r("type.item", &vv)?;
    }
    let mut pins = String::new();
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
                let (source, expr) = write_source(d, h, pwm);
                let v = vars([
                    ("id", h.id.clone()),
                    ("pin", pin),
                    ("source", esc_comment(&source)),
                    ("expr", expr),
                    ("freq", (num_param(h, "freq", 5000.0) as i64).to_string()),
                    ("max_duty", max_duty(h).to_string()),
                ]);
                pins += &r(if pwm { "pin.pwm" } else { "pin.out" }, &v)?;
                defs += &r(if pwm { "gpio_write.pwm" } else { "gpio_write.digital" }, &v)?;
                if h.params.get("var").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    boot += &r("boot", &vars([("id", h.id.clone())]))?;
                }
            }
            "gpio_read" => {
                let analog = str_param(h, "mode", "digital") == "analog";
                let pull = match str_param(h, "pull", "none") {
                    "up" => ", Pin.PULL_UP",
                    "down" => ", Pin.PULL_DOWN",
                    _ => "",
                };
                let raw_expr = if analog { format!("(_adc_{}.read_u16() >> 4)", h.id) } else { format!("_in_{}.value()", h.id) };
                let v = vars([("id", h.id.clone()), ("pin", pin), ("pull", pull.into()), ("var", str_param(h, "var", "").to_string()), ("assign", read_assign(d, h, &raw_expr, analog))]);
                pins += &r(if analog { "pin.adc" } else { "pin.in" }, &v)?;
                defs += &r("gpio_read", &v)?;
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
    let ap = if d.settings.hostname.trim().is_empty() { format!("mn-{}", d.slug().replace('_', "-")) } else { d.settings.hostname.trim().to_string() };
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let mv = vars([
        ("header", header(design_path, Comment::Hash)),
        ("title_comment", esc_comment(&name)),
        ("ap_comment", esc_comment(&ap)),
        ("ap_name", ap.clone()),
        ("state_items", state_items),
        ("type_items", type_items),
        ("pin_setup", pins),
        ("handler_defs", defs),
        ("handler_items", items),
        ("timer_items", timers),
        ("boot_calls", boot),
    ]);
    let page = web::single_page(d, T, "device", header(design_path, Comment::Html), "")?;
    let files = vec![
        GenFile { path: format!("{out}/main.py"), text: r("main.py", &mv)?, write_once: false, design_owned: owned },
        GenFile { path: format!("{out}/index.html"), text: page, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/secrets.py"), text: r("secrets.py", &vars([("header", header(design_path, Comment::Hash))]))?, write_once: true, design_owned: vec![] },
    ];
    let notes = vec![
        format!("Put your Wi-Fi in {out}/secrets.py (written once, never overwritten)."),
        format!("Copy the three files to the board: mpremote cp {out}/main.py {out}/secrets.py {out}/index.html : then reset it."),
        format!("Open the address printed on the REPL, or join the Wi-Fi \"{ap}\" and open http://192.168.4.1/. No extra modules are needed."),
    ];
    Ok((files, notes))
}
