//! The hard-coded component catalog (`data/components.txt`), style tokens,
//! theme presets, handler kinds and targets.

use serde::Serialize;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// One entry of the embedded text files: `%%% id`, `key: value` lines, `---`, then the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub id: String,
    pub fields: Vec<(String, String)>,
    pub body: String,
}

impl Block {
    pub fn get(&self, k: &str) -> String {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default()
    }
    pub fn all(&self, k: &str) -> Vec<String> {
        self.fields.iter().filter(|(key, _)| key == k).map(|(_, v)| v.clone()).collect()
    }
    pub fn list(&self, k: &str) -> Vec<String> {
        split_list(&self.get(k))
    }
}

pub fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Parse `%%% id` blocks. Lines starting with `#` before the first block are comments.
/// A block without a `---` line has no body; with one, the body keeps its text verbatim.
/// A block being read: id, fields, and the body once `---` was seen.
type Partial = (String, Vec<(String, String)>, Option<String>);

pub fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    let flush = |cur: &mut Option<Partial>, out: &mut Vec<Block>| {
        if let Some((id, fields, body)) = cur.take() {
            let body = body.map(|b| b.trim_end_matches('\n').to_string() + "\n").unwrap_or_default();
            out.push(Block { id, fields, body });
        }
    };
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if let Some(id) = bare.strip_prefix("%%% ") {
            flush(&mut cur, &mut out);
            cur = Some((id.trim().to_string(), Vec::new(), None));
            continue;
        }
        let Some((_, fields, body)) = cur.as_mut() else { continue };
        match body {
            Some(b) => b.push_str(line),
            None if bare == "---" => *body = Some(String::new()),
            None => {
                if let Some((k, v)) = bare.split_once(':') {
                    if !k.trim().is_empty() && !k.contains(' ') {
                        fields.push((k.trim().to_string(), v.trim().to_string()));
                    }
                }
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Every frontend target (what the pages are built with).
pub const TARGETS: &[&str] = &["html", "website-static", "react", "vue", "svelte", "sveltekit", "tauri-app", "esp32-arduino", "micropython", "python-fastapi", "lvgl"];
/// Backends that serve the collections as a REST API (paired with a frontend).
pub const BACKENDS: &[&str] = &["node-express", "python-fastapi", "rust-axum"];
/// Targets plus backend-only ones (keys allowed in custom code).
pub const ALL_TARGETS: &[&str] = &["html", "website-static", "react", "vue", "svelte", "sveltekit", "tauri-app", "esp32-arduino", "micropython", "python-fastapi", "lvgl", "node-express", "rust-axum"];
/// Every browser target.
pub const WEB_TARGETS: &[&str] = &["html", "website-static", "react", "vue", "svelte", "sveltekit", "tauri-app", "esp32-arduino", "micropython", "python-fastapi"];
/// Browser targets that are not microcontrollers.
pub const SITE_TARGETS: &[&str] = &["html", "website-static", "react", "vue", "svelte", "sveltekit", "tauri-app", "python-fastapi"];
/// Site targets with live data (no static website).
pub const APP_TARGETS: &[&str] = &["html", "react", "vue", "svelte", "sveltekit", "tauri-app", "python-fastapi"];
/// Targets that run on a microcontroller.
pub const DEVICE_TARGETS: &[&str] = &["esp32-arduino", "micropython", "lvgl"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TargetInfo {
    pub id: &'static str,
    pub title: &'static str,
    /// website | webapp | app | device | backend
    pub family: &'static str,
    pub about: &'static str,
    /// How the output has been verified.
    pub verified: &'static str,
    /// Runs gpio_* handlers on real hardware (else simulated or forwarded to a device).
    pub device: bool,
    /// Can be paired with a backend target.
    pub pairs: bool,
}

pub fn targets() -> Vec<TargetInfo> {
    vec![
        TargetInfo { id: "html", title: "HTML app (one page)", family: "webapp", about: "One HTML page with hash routes, plain CSS and JavaScript and the builder's small runtime. Data in the browser (localStorage) or a paired backend; GPIO simulated or forwarded to a device (settings.api_base).", verified: "HTML structure + escaping tests; runs in Chromium", device: false, pairs: true },
        TargetInfo { id: "website-static", title: "Static website", family: "website", about: "A multi-page static site: one HTML file per page, shared CSS, SEO meta, sitemap, landmarks; the runtime only on pages that need interactivity. Collection lists are rendered from the seed data.", verified: "HTML structure + escaping tests", device: false, pairs: false },
        TargetInfo { id: "react", title: "React (Vite + TS)", family: "webapp", about: "Vite + React + TypeScript with React Router: a hand-written component library, one file per page, a typed API client.", verified: "tsc --noEmit (strict) against minimal stand-in React types", device: false, pairs: true },
        TargetInfo { id: "vue", title: "Vue 3 (Vite + TS)", family: "webapp", about: "Vite + Vue 3 single-file components with Vue Router, a hand-written component library and a typed API client.", verified: "script parts with tsc (stand-in Vue types); templates unverified (no @vue/compiler-sfc here)", device: false, pairs: true },
        TargetInfo { id: "svelte", title: "Svelte 5 (embed)", family: "webapp", about: "UiApp.svelte (runes) with in-app page switching, a state module and handlers: drop into an existing Svelte app.", verified: "svelte compiler", device: false, pairs: true },
        TargetInfo { id: "sveltekit", title: "SvelteKit", family: "webapp", about: "A SvelteKit project: file routes (src/routes/…/+page.svelte, [id] params), a +layout.svelte shell, adapter-static so it also builds to a static site.", verified: "svelte compiler (pages, layout, parts)", device: false, pairs: true },
        TargetInfo { id: "tauri-app", title: "Desktop app (Tauri)", family: "app", about: "The React frontend in a Tauri 2 shell; collections are stored in SQLite by Rust commands (no server).", verified: "frontend: tsc like react; src-tauri: cargo check --offline (when run with MN_UIB_TAURI=1)", device: false, pairs: false },
        TargetInfo { id: "esp32-arduino", title: "ESP32 (Arduino)", family: "device", about: "An Arduino sketch: the built-in WebServer serves the page from flash plus a small JSON API; GPIO, PWM, ADC and timers run on the chip.", verified: "compiled with arduino-cli (esp32:esp32:esp32, core 3.3)", device: true, pairs: false },
        TargetInfo { id: "micropython", title: "MicroPython", family: "device", about: "main.py with a plain socket web server (no extra modules), machine.Pin/PWM/ADC handlers, and index.html on the board's filesystem.", verified: "python3 -m py_compile", device: true, pairs: false },
        TargetInfo { id: "python-fastapi", title: "Python (FastAPI)", family: "backend", about: "FastAPI + SQLite: pydantic models and REST endpoints from the collections, a seed file, the device-style state API, and (as a frontend) the HTML app served at /.", verified: "python3 -m py_compile", device: true, pairs: true },
        TargetInfo { id: "lvgl", title: "LVGL (C)", family: "device", about: "LVGL 9 C code for MCU displays: an lv_obj tree with styles from the theme tokens and event callbacks into handler functions.", verified: "unverified against LVGL (C syntax checked with a stand-in header)", device: true, pairs: false },
        TargetInfo { id: "node-express", title: "Node (Express)", family: "backend", about: "Express + better-sqlite3: REST endpoints per collection with validation from the field rules, a schema, and a seed file.", verified: "node --check", device: false, pairs: false },
        TargetInfo { id: "rust-axum", title: "Rust (Axum)", family: "backend", about: "Axum + rusqlite: REST endpoints per collection with validation, serde types, a schema and a seed.", verified: "cargo check --offline (MN_UIB_AXUM=1)", device: false, pairs: false },
    ]
}

pub fn target_info(id: &str) -> Option<TargetInfo> {
    targets().into_iter().find(|t| t.id == id)
}

/// Domains, for starters and the per-domain ops schema.
pub const DOMAINS: &[(&str, &str)] = &[("website", "Website"), ("webapp", "Web app"), ("app", "Desktop/Mobile app"), ("device", "Device (ESP32/MCU)")];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PropSpec {
    pub name: String,
    /// string | text | number | int | bool | color | list | icon | enum
    pub kind: String,
    pub options: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub default: Value,
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Component {
    pub id: String,
    pub title: String,
    pub group: String,
    pub about: String,
    pub container: bool,
    pub props: Vec<PropSpec>,
    /// The prop that is two-way when bound (inputs); empty for display components.
    pub value: String,
    pub events: Vec<String>,
    pub targets: Vec<String>,
    pub a11y: String,
}

impl Component {
    pub fn prop(&self, name: &str) -> Option<&PropSpec> {
        self.props.iter().find(|p| p.name == name)
    }
    pub fn supports(&self, target: &str) -> bool {
        self.targets.iter().any(|t| t == target)
    }
}

pub const ICONS: &[&str] = &["power", "wifi", "bolt", "thermometer", "droplet", "sun", "fan", "warning", "check", "close", "play", "stop", "up", "down", "left", "right", "home", "plus", "minus", "info", "battery", "bell"];

fn parse_prop(line: &str) -> PropSpec {
    let parts: Vec<String> = line.replace("\\|", "\u{1}").split('|').map(|p| p.trim().replace('\u{1}', "|")).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let name = parts.first().copied().unwrap_or_default().to_string();
    let ty = parts.get(1).copied().unwrap_or("string");
    let def = parts.get(2).copied().unwrap_or_default();
    let about = parts.get(3).copied().unwrap_or_default().to_string();
    let (kind, inner) = match ty.split_once('(') {
        Some((k, rest)) => (k.to_string(), rest.trim_end_matches(')').to_string()),
        None => (ty.to_string(), String::new()),
    };
    let mut options = Vec::new();
    let (mut min, mut max) = (None, None);
    if kind == "enum" {
        options = split_list(&inner);
    } else if let Some((a, b)) = inner.split_once("..") {
        min = a.trim().parse().ok();
        max = b.trim().parse().ok();
    }
    if kind == "icon" {
        options = ICONS.iter().map(|s| s.to_string()).collect();
    }
    let default = match kind.as_str() {
        "bool" => Value::Bool(def == "true"),
        "number" => def.parse::<f64>().map(num).unwrap_or(json!(0)),
        "int" => json!(def.parse::<i64>().unwrap_or(0)),
        "list" | "pages" | "fields" => json!(split_list(def)),
        "records" => json!([]),
        "record" => json!({}),
        "text" => Value::String(def.replace("\\n", "\n")),
        _ => Value::String(def.to_string()),
    };
    PropSpec { name, kind, options, min, max, default, about }
}

/// A JSON number that stays an integer when it is one (so output is stable and tidy).
pub fn num(f: f64) -> Value {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

fn parse_catalog() -> Vec<Component> {
    blocks(include_str!("../data/components.txt"))
        .into_iter()
        .map(|b| {
            let mut targets = Vec::new();
            for t in b.list("targets") {
                match t.as_str() {
                    "web" => targets.extend(WEB_TARGETS.iter().map(|s| s.to_string())),
                    "site" => targets.extend(SITE_TARGETS.iter().map(|s| s.to_string())),
                    "app" => targets.extend(APP_TARGETS.iter().map(|s| s.to_string())),
                    _ => targets.push(t),
                }
            }
            targets.dedup();
            Component {
                title: b.get("title"),
                group: b.get("group"),
                about: b.get("about"),
                container: b.get("container") == "yes",
                props: b.all("prop").iter().map(|l| parse_prop(l)).collect(),
                value: b.get("value"),
                events: b.list("events"),
                targets,
                a11y: b.get("a11y"),
                id: b.id,
            }
        })
        .collect()
}

pub fn catalog() -> &'static [Component] {
    static C: OnceLock<Vec<Component>> = OnceLock::new();
    C.get_or_init(parse_catalog)
}

pub fn component(id: &str) -> Option<&'static Component> {
    catalog().iter().find(|c| c.id == id)
}

/// Style keys and their allowed tokens. `width` also takes `<n>px` (16..=2000).
pub const STYLE: &[(&str, &[&str])] = &[
    ("gap", &["none", "xs", "sm", "md", "lg", "xl"]),
    ("padding", &["none", "xs", "sm", "md", "lg", "xl"]),
    ("align", &["start", "center", "end", "stretch"]),
    ("justify", &["start", "center", "end", "between"]),
    ("width", &["fill", "hug"]),
    ("bg", &["none", "surface", "panel", "accent", "ok", "warn", "danger"]),
    ("fg", &["default", "muted", "accent", "ok", "warn", "danger", "on-accent"]),
    ("size", &["xs", "sm", "md", "lg", "xl", "xxl"]),
    ("border", &["none", "subtle", "strong"]),
];

pub fn style_tokens(key: &str) -> Option<&'static [&'static str]> {
    STYLE.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// `<n>px` widths in range, as the number.
pub fn px_width(v: &str) -> Option<u32> {
    v.strip_suffix("px").and_then(|n| n.parse::<u32>().ok()).filter(|n| (16..=2000).contains(n))
}

pub struct Preset {
    pub id: &'static str,
    /// light | dark: the mode used when the design does not pick one
    pub mode: &'static str,
    /// bg, surface, panel, fg, muted, border, accent, on_accent, ok, warn, danger
    pub dark: [&'static str; 11],
    pub light: [&'static str; 11],
}

const DARK: [&str; 11] = ["#111418", "#1a1f26", "#232a33", "#e6e9ee", "#9aa4b2", "#2f3843", "#4f9dff", "#06121f", "#3ecf8e", "#f5b83d", "#ff5d5d"];
const LIGHT: [&str; 11] = ["#f5f6f8", "#ffffff", "#eceff3", "#1b1f24", "#5d6673", "#d5dae1", "#1f6feb", "#ffffff", "#1a7f37", "#9a6700", "#cf222e"];

pub const PRESETS: &[Preset] = &[
    Preset { id: "neutral", mode: "light", dark: ["#121314", "#1b1c1e", "#25272a", "#ececec", "#a0a3a8", "#33363a", "#5b8def", "#ffffff", "#3fb27f", "#e0a43a", "#ef5b5b"], light: ["#f7f7f8", "#ffffff", "#efeff1", "#18181b", "#5f6066", "#dcdce0", "#3b6fd8", "#ffffff", "#1f8a55", "#a26a00", "#c9302c"] },
    Preset { id: "warm", mode: "light", dark: ["#17120e", "#211a14", "#2c231b", "#f3e9dc", "#bba894", "#3e3226", "#f08a4b", "#1b0d03", "#7fbf6a", "#f2c14e", "#ef6f5e"], light: ["#fbf6f0", "#fffdf9", "#f3ebe0", "#2b2118", "#6e5f50", "#e3d6c5", "#c8551b", "#ffffff", "#3d7a32", "#9a6400", "#b3261e"] },
    Preset { id: "high-contrast", mode: "dark", dark: ["#000000", "#000000", "#0d0d0d", "#ffffff", "#e6e6e6", "#ffffff", "#ffff00", "#000000", "#00ff66", "#ffcc00", "#ff4040"], light: ["#ffffff", "#ffffff", "#f0f0f0", "#000000", "#1a1a1a", "#000000", "#0000cc", "#ffffff", "#006b2e", "#7a4f00", "#b00000"] },
    Preset { id: "brand", mode: "light", dark: DARK, light: LIGHT },
    Preset { id: "dark", mode: "dark", dark: DARK, light: LIGHT },
    Preset { id: "light", mode: "light", dark: DARK, light: LIGHT },
    Preset { id: "workshop", mode: "dark", dark: ["#16130f", "#211c16", "#2b241c", "#f1e6d2", "#b3a58c", "#3d3427", "#ffb000", "#1a1200", "#7fd36b", "#ffcc4d", "#ff6b4a"], light: ["#fbf7ef", "#fffdf8", "#f2ebdc", "#2b2418", "#6b5f49", "#e2d7c2", "#a86a00", "#ffffff", "#3c7a3c", "#8a5a00", "#b3261e"] },
    Preset { id: "contrast", mode: "dark", dark: ["#000000", "#000000", "#101010", "#ffffff", "#e0e0e0", "#ffffff", "#ffff00", "#000000", "#00ff66", "#ffcc00", "#ff4040"], light: ["#ffffff", "#ffffff", "#f0f0f0", "#000000", "#1a1a1a", "#000000", "#0000cc", "#ffffff", "#006b2e", "#7a4f00", "#b00000"] },
    Preset { id: "paper", mode: "light", dark: ["#1d1b17", "#262420", "#302d28", "#efe9dc", "#b0a894", "#45403a", "#e07a4e", "#1a0d06", "#7fb77f", "#e0b04e", "#ef6f5e"], light: ["#fbf8f1", "#fffdf8", "#f1ece0", "#2d2a24", "#6f685b", "#ddd5c4", "#b4532a", "#ffffff", "#3c7a3c", "#a86d00", "#b3261e"] },
];

/// `hsl(h, s%, l%)` as `#rrggbb`.
pub fn hsl(h: f64, s: f64, l: f64) -> String {
    let (s, l) = (s / 100.0, l / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", to(r), to(g), to(b))
}

/// The colours for a theme: (light set, dark set); None where the mode leaves it out.
pub fn theme_colors(preset_id: &str, mode: &str, hue: Option<u16>) -> (Option<[String; 11]>, Option<[String; 11]>) {
    let p = preset(preset_id);
    let own = |a: &[&str; 11]| a.map(|c| c.to_string());
    let (mut light, mut dark) = (own(&p.light), own(&p.dark));
    if p.id == "brand" {
        let h = hue.unwrap_or(220) as f64;
        light = [hsl(h, 30.0, 97.0), "#ffffff".into(), hsl(h, 25.0, 93.0), hsl(h, 30.0, 12.0), hsl(h, 10.0, 38.0), hsl(h, 20.0, 85.0), hsl(h, 70.0, 42.0), "#ffffff".into(), "#1f8a55".into(), "#a26a00".into(), "#c9302c".into()];
        dark = [hsl(h, 25.0, 8.0), hsl(h, 22.0, 12.0), hsl(h, 20.0, 16.0), hsl(h, 20.0, 92.0), hsl(h, 12.0, 65.0), hsl(h, 18.0, 24.0), hsl(h, 80.0, 65.0), hsl(h, 60.0, 8.0), "#3fb27f".into(), "#e0a43a".into(), "#ef5b5b".into()];
    }
    match if mode.is_empty() { p.mode } else { mode } {
        "light" => (Some(light), None),
        "dark" => (None, Some(dark)),
        _ => (Some(light), Some(dark)),
    }
}

/// One colour set for targets without light/dark switching (auto picks the preset's own mode).
pub fn palette(preset_id: &str, mode: &str, hue: Option<u16>) -> [String; 11] {
    let mode = if mode == "auto" { preset(preset_id).mode } else { mode };
    let (l, d) = theme_colors(preset_id, mode, hue);
    d.or(l).unwrap_or_else(|| DARK.map(|c| c.to_string()))
}

pub const MODES: &[&str] = &["light", "dark", "auto"];

pub const RADII: &[&str] = &["none", "sm", "md", "lg"];
pub const FONTS: &[&str] = &["system", "rounded", "mono"];

pub fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[4])
}

pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Handler kinds: (kind, params with "name:type" and a `?` for optional, about).
pub const HANDLER_KINDS: &[(&str, &[&str], &str)] = &[
    ("set_state", &["var:var", "op?:enum(set,toggle,inc,dec,from_event)", "value?:any", "step?:number"], "Change a state variable in the UI (and on the device when there is one)."),
    ("navigate", &["page:page", "params?:mapping"], "Open another page; params maps the page's :params to state variables (e.g. {\"id\": \"selected_id\"})."),
    ("http_call", &["method?:enum(GET,POST)", "url:string", "var?:var", "body_var?:var"], "Fetch a URL from the browser; the response text goes into var."),
    ("fetch_json", &["url:string", "var:var", "path?:string", "map?:mapping"], "GET JSON from an external API into var: path picks a part (data.items), map renames fields ({\"title\": \"name.first\"})."),
    ("ws_send", &["url:string", "var?:var"], "Send {handler, value, state} as JSON over a WebSocket; messages {\"set\":{…}} received back update state."),
    ("crud", &["collection:collection", "action:enum(list,get,create,update,delete)", "var?:var", "record_var?:var", "id_var?:var", "id_param?:string"], "Records of a collection: list into var, get by id (id_var or the route's id_param), create/update record_var, delete by id."),
    ("validate", &["collection:collection", "record_var:var", "errors_var?:var"], "Check a record against the collection's field rules; the messages go into errors_var (empty = valid)."),
    ("toast", &["message:string", "tone?:enum(info,ok,warn,danger)"], "Show a short message in the toast area."),
    ("auth_login", &["email_var?:var", "password_var?:var", "user_var?:var", "then?:page"], "Sign in with the stub provider (accepts anyone with a password of 4+ characters). Replace the marked integration point with your auth service."),
    ("auth_logout", &["user_var?:var", "then?:page"], "Sign out (stub provider)."),
    ("gpio_write", &["pin:pin", "mode?:enum(digital,pwm)", "var?:var", "value?:any", "freq?:int", "resolution?:int"], "Drive a pin from a variable (or the event value, or a fixed value): digital on/off or PWM duty."),
    ("gpio_read", &["pin:pin", "mode?:enum(digital,analog)", "var:var", "pull?:enum(none,up,down)", "scale?:number", "offset?:number"], "Read a pin into a variable: digital 0/1 or analog (ESP32 0-4095) times scale plus offset."),
    ("timer", &["interval_ms:int", "run:handler"], "Run another handler every interval_ms (on the device when that handler runs there)."),
    ("custom_code", &["code?:map"], "Your own code per target (code.esp32-arduino, code.react …), placed in a user-code region."),
];

/// Handler kinds that need a browser app with data (not microcontrollers).
pub const APP_KINDS: &[&str] = &["crud", "validate", "toast", "auth_login", "auth_logout", "fetch_json"];

pub fn handler_kind(kind: &str) -> Option<&'static [&'static str]> {
    HANDLER_KINDS.iter().find(|(k, _, _)| *k == kind).map(|(_, p, _)| *p)
}

/// Kinds that run on a device (when the target has one).
pub fn device_kind(kind: &str) -> bool {
    matches!(kind, "gpio_write" | "gpio_read" | "custom_code")
}

pub const STATE_TYPES: &[&str] = &["bool", "int", "number", "string", "list", "record"];

/// Collection field types.
pub const FIELD_TYPES: &[&str] = &["text", "longtext", "int", "number", "bool", "date", "datetime", "email", "url", "enum", "ref"];

/// Responsive breakpoints and the keys they may override (values are tokens).
pub const BREAKPOINTS: &[&str] = &["sm", "md", "lg"];
pub const RESPONSIVE: &[(&str, &[&str])] = &[
    ("direction", &["row", "column"]),
    ("columns", &["1", "2", "3", "4", "5", "6"]),
    ("hidden", &["true", "false"]),
    ("size", &["xs", "sm", "md", "lg", "xl", "xxl"]),
    ("width", &["fill", "hug"]),
    ("gap", &["none", "xs", "sm", "md", "lg", "xl"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_parses_completely() {
        let c = catalog();
        assert!(c.len() >= 70, "{} components", c.len());
        let mut ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), c.len(), "duplicate component ids");
        for comp in c {
            assert!(!comp.title.is_empty() && !comp.group.is_empty() && !comp.about.is_empty(), "{}", comp.id);
            assert!(!comp.targets.is_empty(), "{}", comp.id);
            for t in &comp.targets {
                assert!(TARGETS.contains(&t.as_str()), "{}: unknown target {t}", comp.id);
            }
            if !comp.value.is_empty() {
                assert!(comp.prop(&comp.value).is_some(), "{}: value prop missing", comp.id);
            }
            for p in &comp.props {
                assert!(["string", "text", "number", "int", "bool", "color", "list", "icon", "enum", "page", "pages", "collection", "field", "fields", "records", "record"].contains(&p.kind.as_str()), "{}.{}", comp.id, p.name);
                if p.kind == "enum" {
                    assert!(p.options.contains(&p.default.as_str().unwrap_or_default().to_string()), "{}.{} default not an option", comp.id, p.name);
                }
            }
        }
        let s = component("slider").unwrap();
        assert_eq!(s.value, "value");
        assert_eq!(s.prop("max").unwrap().default, json!(100));
        assert_eq!(component("grid").unwrap().prop("columns").unwrap().max, Some(6.0));
        assert_eq!(component("select").unwrap().prop("options").unwrap().default, json!(["Off", "Low", "High"]));
        assert!(!component("file_upload").unwrap().supports("esp32-arduino"));
        assert!(component("data_table").unwrap().supports("website-static") && !component("data_table").unwrap().supports("micropython"));
        assert!(!component("collection_form").unwrap().supports("website-static"));
        assert!(component("feature_grid").unwrap().prop("items").unwrap().default.as_str().unwrap().contains("bolt | Fast"));
        assert_eq!(hsl(0.0, 100.0, 50.0), "#ff0000");
        assert!(theme_colors("neutral", "auto", None).1.is_some());
        assert!(component("button").unwrap().supports("lvgl"));
    }

    #[test]
    fn blocks_keep_bodies_verbatim() {
        let b = blocks("# comment\n%%% a\nx: 1\n---\n  line {{y}}\n\n=== not a block\n%%% b\n");
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].get("x"), "1");
        assert_eq!(b[0].body, "  line {{y}}\n\n=== not a block\n");
        assert_eq!(b[1].body, "");
    }
}
