//! ESP32 Arduino sketch: WebServer + the web UI in flash + a JSON API, with
//! GPIO/PWM/ADC handlers and millis() timers in C++.

use super::{custom_code, header, indent, side, web, Comment, GenFile, Templates};
use crate::design::{Design, Handler, StateVar};
use crate::template::{esc_c, esc_comment, raw, vars, Vars};
use serde_json::Value;
use std::sync::OnceLock;

const T: &str = "esp32-arduino";

fn tpl() -> &'static Templates {
    static X: OnceLock<Templates> = OnceLock::new();
    X.get_or_init(|| Templates::parse(T, include_str!("../../templates/esp32-arduino/files.txt")))
}

pub fn c_literal(v: &StateVar) -> String {
    match v.ty.as_str() {
        "bool" => v.default.as_bool().unwrap_or(false).to_string(),
        "int" => v.default.as_i64().unwrap_or(0).to_string(),
        "number" => {
            let f = v.default.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 { format!("{f:.1}") } else { format!("{f}") }
        }
        _ => v.default.as_str().unwrap_or_default().to_string(),
    }
}

pub fn num_param(h: &Handler, k: &str, def: f64) -> f64 {
    h.params.get(k).and_then(Value::as_f64).unwrap_or(def)
}
pub fn str_param<'a>(h: &'a Handler, k: &str, def: &'a str) -> &'a str {
    h.params.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(def)
}
fn c_num(f: f64) -> String {
    if f.fract() == 0.0 { format!("{f:.1}") } else { format!("{f}") }
}

/// Where a gpio_write gets its value: (description, C expression).
fn write_source(d: &Design, h: &Handler, pwm: bool) -> (String, String) {
    if let Some(var) = h.params.get("var").and_then(Value::as_str).filter(|s| !s.is_empty()).and_then(|n| d.var(n)) {
        let s = format!("s_{}", var.name);
        let e = match (var.ty.as_str(), pwm) {
            ("bool", false) => s.clone(),
            ("bool", true) => format!("{s} ? {} : 0", max_duty(h)),
            ("string", false) => format!("truthy({s})"),
            ("string", true) => format!("{s}.toInt()"),
            ("number", true) => format!("(long)lroundf({s})"),
            (_, false) => format!("{s} != 0"),
            (_, true) => format!("(long){s}"),
        };
        return (format!("variable {}", var.name), e);
    }
    match h.params.get("value").filter(|v| !v.is_null()) {
        Some(Value::Bool(b)) => ("a fixed value".into(), if pwm { if *b { max_duty(h).to_string() } else { "0".into() } } else { b.to_string() }),
        Some(Value::Number(n)) => ("a fixed value".into(), if pwm { (n.as_f64().unwrap_or(0.0).round() as i64).to_string() } else { (n.as_f64().unwrap_or(0.0) != 0.0).to_string() }),
        Some(Value::String(s)) => ("a fixed value".into(), if pwm { s.parse::<i64>().unwrap_or(0).to_string() } else { matches!(s.as_str(), "1" | "true" | "on").to_string() }),
        _ => ("the event value".into(), if pwm { "v.toInt()".into() } else { "truthy(v)".into() }),
    }
}

fn max_duty(h: &Handler) -> i64 {
    let bits = num_param(h, "resolution", 8.0).clamp(1.0, 16.0) as u32;
    (1i64 << bits) - 1
}

fn read_assign(d: &Design, h: &Handler) -> String {
    let pin = num_param(h, "pin", 0.0) as i64;
    let analog = str_param(h, "mode", "digital") == "analog";
    let raw_expr = if analog { format!("analogRead({pin})") } else { format!("digitalRead({pin})") };
    let scale = num_param(h, "scale", 1.0);
    let offset = num_param(h, "offset", 0.0);
    let scaled = if scale == 1.0 && offset == 0.0 { raw_expr.clone() } else { format!("{raw_expr} * {} + {}", c_num(scale), c_num(offset)) };
    let name = h.params.get("var").and_then(Value::as_str).unwrap_or_default();
    match d.var(name).map(|v| v.ty.as_str()) {
        Some("bool") => format!("s_{name} = {raw_expr} {};", if analog { "> 2047" } else { "== HIGH" }),
        Some("int") => format!("s_{name} = (long)lround({scaled});"),
        Some("number") => format!("s_{name} = (float)({scaled});"),
        Some("string") => format!("s_{name} = String({scaled});"),
        _ => String::new(),
    }
}

fn r(id: &str, v: &Vars) -> Result<String, String> {
    tpl().render(id, v, esc_c)
}

pub fn files(d: &Design, design_path: &str, out: &str) -> Result<(Vec<GenFile>, Vec<String>), String> {
    let sketch = out.rsplit('/').next().unwrap_or("ui").to_string();
    let mut state_decls = String::new();
    let mut json_body = String::new();
    let mut set_body = String::new();
    for (i, v) in d.state.iter().enumerate() {
        let vv = vars([("name", v.name.clone()), ("value", c_literal(v)), ("comma", if i == 0 { String::new() } else { ",".into() })]);
        state_decls += &r(&format!("state.{}", v.ty), &vv)?;
        json_body += &r(&format!("json.{}", v.ty), &vv)?;
        set_body += &r(&format!("set.{}", v.ty), &vv)?;
    }
    let device: Vec<&Handler> = d.handlers.iter().filter(|h| side(d, h, T) == "device" && h.kind != "timer").collect();
    let mut protos = String::new();
    let mut defs = String::new();
    let mut run_body = String::new();
    let mut pin_setup = String::new();
    let mut boot = String::new();
    let mut owned = Vec::new();
    let mut outputs = std::collections::BTreeSet::new();
    for h in &device {
        let idv = vars([("id", h.id.clone())]);
        protos += &r("proto", &idv)?;
        run_body += &r("run", &idv)?;
        let pin = num_param(h, "pin", 0.0) as i64;
        match h.kind.as_str() {
            "gpio_write" => {
                let pwm = str_param(h, "mode", "digital") == "pwm";
                let (source, expr) = write_source(d, h, pwm);
                let freq = num_param(h, "freq", 5000.0) as i64;
                let res = num_param(h, "resolution", 8.0).clamp(1.0, 16.0) as i64;
                let v = vars([
                    ("id", h.id.clone()),
                    ("pin", pin.to_string()),
                    ("source", esc_comment(&source)),
                    ("expr", expr),
                    ("freq", freq.to_string()),
                    ("resolution", res.to_string()),
                    ("max_duty", max_duty(h).to_string()),
                ]);
                defs += &r(if pwm { "gpio_write.pwm" } else { "gpio_write.digital" }, &v)?;
                if outputs.insert(pin) {
                    pin_setup += &r(if pwm { "setup.pwm" } else { "setup.output" }, &v)?;
                }
                if h.params.get("var").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    boot += &r("boot", &idv)?;
                }
            }
            "gpio_read" => {
                let analog = str_param(h, "mode", "digital") == "analog";
                let mode = match str_param(h, "pull", "none") {
                    "up" => "INPUT_PULLUP",
                    "down" => "INPUT_PULLDOWN",
                    _ => "INPUT",
                };
                let v = vars([("id", h.id.clone()), ("pin", pin.to_string()), ("var", str_param(h, "var", "").to_string()), ("assign", read_assign(d, h)), ("mode", mode.into())]);
                defs += &r(if analog { "gpio_read.analog" } else { "gpio_read.digital" }, &v)?;
                if !analog && outputs.insert(pin) {
                    pin_setup += &r("setup.input", &v)?;
                }
            }
            "custom_code" => {
                let code = custom_code(h, T);
                if !code.trim().is_empty() {
                    owned.push(h.id.clone());
                }
                let body = if code.trim().is_empty() { "  // your code here\n".to_string() } else { indent(code, "  ") };
                defs += &tpl().render("custom_code", &vars([("id", h.id.clone()), ("code", body)]), raw)?;
            }
            _ => {}
        }
        defs += "\n";
    }
    let mut timer_decls = String::new();
    let mut timer_body = String::new();
    for h in d.handlers.iter().filter(|h| h.kind == "timer" && side(d, h, T) == "device") {
        let v = vars([("id", h.id.clone()), ("interval", (num_param(h, "interval_ms", 1000.0) as u64).to_string()), ("run", str_param(h, "run", "").to_string())]);
        timer_decls += &r("timer.decl", &v)?;
        timer_body += &r("timer.check", &v)?;
    }
    let html = web::single_page(d, T, "device", header(design_path, Comment::Html), "")?;
    if html.contains(")MNUI\"") {
        return Err("the page contains the raw-string delimiter )MNUI\"".into());
    }
    let ap = if d.settings.hostname.trim().is_empty() { format!("mn-{}", d.slug().replace('_', "-")) } else { d.settings.hostname.trim().to_string() };
    let name = if d.name.is_empty() { "UI".to_string() } else { d.name.clone() };
    let sv = vars([
        ("header", header(design_path, Comment::Slash)),
        ("title_comment", esc_comment(&name)),
        ("ap_comment", esc_comment(&ap)),
        ("ap_name", ap.clone()),
        ("state_decls", state_decls),
        ("timer_decls", timer_decls),
        ("protos", protos),
        ("json_body", json_body),
        ("set_body", set_body),
        ("handler_defs", defs),
        ("run_body", run_body),
        ("pin_setup", pin_setup),
        ("boot_writes", boot),
        ("timer_body", timer_body),
    ]);
    let files = vec![
        GenFile { path: format!("{out}/{sketch}.ino"), text: r("sketch", &sv)?, write_once: false, design_owned: owned },
        GenFile { path: format!("{out}/ui_html.h"), text: tpl().render("ui_html.h", &vars([("header", header(design_path, Comment::Slash)), ("html", html)]), raw)?, write_once: false, design_owned: vec![] },
        GenFile { path: format!("{out}/secrets.h"), text: r("secrets.h", &vars([("header", header(design_path, Comment::Slash))]))?, write_once: true, design_owned: vec![] },
    ];
    let notes = vec![
        format!("Put your Wi-Fi name and password in {out}/secrets.h (written once, never overwritten; keep it out of git)."),
        format!("Build and upload from the Boards column, or: arduino-cli compile --fqbn esp32:esp32:esp32 {out}"),
        format!("Then open the address printed on the serial monitor (115200 baud), or join the Wi-Fi \"{ap}\" and open http://192.168.4.1/."),
    ];
    Ok((files, notes))
}
