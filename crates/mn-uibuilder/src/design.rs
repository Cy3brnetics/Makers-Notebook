//! The design document (`ui/<name>.ui.json`).
//!
//! Schema 2 adds routes (page paths with `:params`), a layout shell
//! (header/sidebar/footer slots shared by pages), responsive overrides per
//! node, theme modes and brand hues, and collections (typed records).
//! Schema 1 files load unchanged (everything new has a default).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Design {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub name: String,
    /// The frontend target the editor flags support for (generation can pick any).
    #[serde(default = "default_target")]
    pub target: String,
    /// Optional backend target paired with the frontend (node-express, python-fastapi, rust-axum).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub backend: String,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub state: Vec<StateVar>,
    #[serde(default)]
    pub handlers: Vec<Handler>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<Collection>,
    /// Layout slots shared by pages with `layout: true`: header, sidebar, footer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shell: BTreeMap<String, Node>,
    #[serde(default)]
    pub pages: Vec<Page>,
}

fn schema_version() -> u32 {
    SCHEMA_VERSION
}
fn default_target() -> String {
    "html".into()
}
fn yes() -> bool {
    true
}

pub const SLOTS: &[&str] = &["header", "sidebar", "footer"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    /// neutral | warm | high-contrast | brand (+ legacy dark, light, workshop, contrast, paper)
    #[serde(default = "default_preset")]
    pub preset: String,
    /// light | dark | auto (follows the system); "" = the preset's own
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// brand preset: the hue (0-360) every colour is derived from
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<u16>,
    /// Optional accent override, `#rrggbb`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accent: String,
    /// none | sm | md | lg
    #[serde(default = "default_radius")]
    pub radius: String,
    /// system | rounded | mono
    #[serde(default = "default_font")]
    pub font: String,
}

fn default_preset() -> String {
    "dark".into()
}
fn default_radius() -> String {
    "md".into()
}
fn default_font() -> String {
    "system".into()
}

impl Default for Theme {
    fn default() -> Self {
        Theme { preset: default_preset(), mode: String::new(), hue: None, accent: String::new(), radius: default_radius(), font: default_font() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// How often the page asks the device for its state (device targets / api_base).
    #[serde(default = "default_poll")]
    pub poll_ms: u32,
    /// HTML/Svelte: a device to talk to (e.g. `http://192.168.4.1`); empty = simulate GPIO.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_base: String,
    /// Device targets: the Wi-Fi access point name when station mode fails.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hostname: String,
    /// Websites: the public URL (canonical links, sitemap), e.g. `https://example.com`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site_url: String,
    /// Websites: the default description for pages without their own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Output folder per target, relative to the project (default `ui-out/<name>_<target>`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub out: BTreeMap<String, String>,
}

fn default_poll() -> u32 {
    1000
}

impl Default for Settings {
    fn default() -> Self {
        Settings { poll_ms: default_poll(), api_base: String::new(), hostname: String::new(), site_url: String::new(), description: String::new(), out: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateVar {
    pub name: String,
    /// bool | int | number | string | list (of records) | record
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub default: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Handler {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    pub title: String,
    /// The route: `/`, `/about`, `/items/:id` (params start with `:`). "" = `/<id>` (first page `/`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// Wrap in the layout shell (header/sidebar/footer).
    #[serde(default = "yes")]
    pub layout: bool,
    /// Websites: meta description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Hide from navbars/sidebars/tab bars that list "all pages" (detail pages…).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    pub root: Node,
}

impl Page {
    pub fn new(id: &str, title: &str, root: Node) -> Page {
        Page { id: id.into(), title: title.into(), path: String::new(), layout: true, description: String::new(), hidden: false, root }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub style: BTreeMap<String, String>,
    /// Breakpoint (sm | md | lg) → style-like overrides: direction, columns, hidden, size, width, gap.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub responsive: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// prop → state variable
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, String>,
    /// event → handler id
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub events: BTreeMap<String, String>,
}

/// A typed record collection (a table in the backends).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    /// lower_snake_case plural, e.g. `parts`
    pub name: String,
    #[serde(default)]
    pub label: String,
    pub fields: Vec<Field>,
    /// Records the backends and the local store start with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seed: Vec<BTreeMap<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Field {
    pub name: String,
    /// text | longtext | int | number | bool | date | datetime | email | url | enum | ref
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Numbers: lowest value; text: shortest length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Numbers: highest value; text: longest length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// enum: the choices
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// ref: the collection it points to
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub r#ref: String,
}

impl Field {
    pub fn title(&self) -> String {
        if self.label.is_empty() {
            let s = self.name.replace('_', " ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        } else {
            self.label.clone()
        }
    }
}

impl Collection {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }
    pub fn title(&self) -> String {
        if self.label.is_empty() {
            Field { name: self.name.clone(), ..Default::default() }.title()
        } else {
            self.label.clone()
        }
    }
    /// The field shown as a record's name: the first text-like field, else `id`.
    pub fn title_field(&self) -> String {
        self.fields.iter().find(|f| matches!(f.ty.as_str(), "text" | "email")).map(|f| f.name.clone()).unwrap_or_else(|| "id".into())
    }
}

impl Node {
    pub fn new(id: &str, ty: &str) -> Node {
        Node { id: id.into(), ty: ty.into(), ..Default::default() }
    }

    /// The prop's value: set, else the catalog default, else null.
    pub fn prop(&self, name: &str) -> Value {
        if let Some(v) = self.props.get(name) {
            return v.clone();
        }
        crate::catalog::component(&self.ty).and_then(|c| c.prop(name)).map(|p| p.default.clone()).unwrap_or(Value::Null)
    }

    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Node, usize)) {
        fn go<'a>(n: &'a Node, depth: usize, f: &mut impl FnMut(&'a Node, usize)) {
            f(n, depth);
            for c in &n.children {
                go(c, depth + 1, f);
            }
        }
        go(self, 0, f)
    }
}

impl Design {
    pub fn new(name: &str) -> Design {
        Design {
            schema_version: SCHEMA_VERSION,
            name: name.into(),
            target: default_target(),
            backend: String::new(),
            theme: Theme::default(),
            settings: Settings::default(),
            state: vec![],
            handlers: vec![],
            collections: vec![],
            shell: BTreeMap::new(),
            pages: vec![Page::new("main", "Main", Node::new("page_1", "page"))],
        }
    }

    pub fn from_json(text: &str) -> Result<Design, String> {
        let mut d: Design = serde_json::from_str(text).map_err(|e| format!("not a UI design: {e}"))?;
        if d.schema_version > SCHEMA_VERSION {
            return Err(format!("this design was saved by a newer Maker's Notebook (schema {}, this one reads {SCHEMA_VERSION})", d.schema_version));
        }
        // Renamed target (schema 1).
        if d.target == "python-desktop" {
            d.target = "python-fastapi".into();
        }
        if let Some(o) = d.settings.out.remove("python-desktop") {
            d.settings.out.entry("python-fastapi".into()).or_insert(o);
        }
        d.schema_version = SCHEMA_VERSION;
        Ok(d)
    }

    /// Pretty JSON with a trailing newline (stable for git diffs).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    pub fn var(&self, name: &str) -> Option<&StateVar> {
        self.state.iter().find(|v| v.name == name)
    }
    pub fn handler(&self, id: &str) -> Option<&Handler> {
        self.handlers.iter().find(|h| h.id == id)
    }
    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.name == name)
    }
    pub fn page(&self, id: &str) -> Option<&Page> {
        self.pages.iter().find(|p| p.id == id)
    }

    /// Roots of every tree: page roots, then shell slots.
    pub fn roots(&self) -> Vec<&Node> {
        self.pages.iter().map(|p| &p.root).chain(self.shell.values()).collect()
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        fn go<'a>(n: &'a Node, id: &str) -> Option<&'a Node> {
            if n.id == id {
                return Some(n);
            }
            n.children.iter().find_map(|c| go(c, id))
        }
        self.roots().into_iter().find_map(|r| go(r, id))
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        fn go<'a>(n: &'a mut Node, id: &str) -> Option<&'a mut Node> {
            if n.id == id {
                return Some(n);
            }
            n.children.iter_mut().find_map(|c| go(c, id))
        }
        let Design { pages, shell, .. } = self;
        pages.iter_mut().map(|p| &mut p.root).chain(shell.values_mut()).find_map(|r| go(r, id))
    }

    /// The parent's id and the index of `id` in it.
    pub fn parent_of(&self, id: &str) -> Option<(String, usize)> {
        fn go(n: &Node, id: &str) -> Option<(String, usize)> {
            if let Some(i) = n.children.iter().position(|c| c.id == id) {
                return Some((n.id.clone(), i));
            }
            n.children.iter().find_map(|c| go(c, id))
        }
        self.roots().into_iter().find_map(|r| go(r, id))
    }

    pub fn all_nodes(&self) -> Vec<&Node> {
        let mut v = Vec::new();
        for r in self.roots() {
            r.walk(&mut |n, _| v.push(n));
        }
        v
    }

    /// Is `id` a root (page root or shell slot)?
    pub fn is_root(&self, id: &str) -> bool {
        self.roots().iter().any(|r| r.id == id)
    }

    /// The next free id `<base>_<n>` among nodes, pages, handlers and collections (deterministic).
    pub fn fresh_id(&self, base: &str) -> String {
        let taken: std::collections::BTreeSet<String> = self
            .all_nodes()
            .iter()
            .map(|n| n.id.clone())
            .chain(self.pages.iter().map(|p| p.id.clone()))
            .chain(self.handlers.iter().map(|h| h.id.clone()))
            .collect();
        (1..).map(|n| format!("{base}_{n}")).find(|id| !taken.contains(id)).unwrap_or_default()
    }

    pub fn slug(&self) -> String {
        slug(&self.name)
    }

    /// A page's route: its path, or `/` for the first page and `/<id>` otherwise.
    pub fn route(&self, p: &Page) -> String {
        if !p.path.is_empty() {
            p.path.clone()
        } else if self.pages.first().is_some_and(|f| f.id == p.id) {
            "/".into()
        } else {
            format!("/{}", p.id.replace('_', "-"))
        }
    }
}

/// `:params` of a route.
pub fn route_params(path: &str) -> Vec<String> {
    path.split('/').filter_map(|s| s.strip_prefix(':')).map(str::to_string).collect()
}

/// `My LED panel!` → `my_led_panel`; never empty, starts with a letter.
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('_') && !s.is_empty() {
            s.push('_');
        }
    }
    let s = s.trim_end_matches('_').to_string();
    if s.is_empty() {
        "ui".into()
    } else if s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("ui_{s}")
    } else {
        s
    }
}

/// Identifiers used as C / Python / JS names and DOM ids.
pub fn is_ident(s: &str) -> bool {
    let mut ch = s.chars();
    matches!(ch.next(), Some(c) if c.is_ascii_lowercase() || c == '_') && ch.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && s.len() <= 48
}

/// A valid route: starts with `/`, segments of `a-z0-9-_` or `:param` (lower_snake_case).
pub fn is_route(p: &str) -> bool {
    p.starts_with('/')
        && p.len() <= 120
        && p[1..].split('/').enumerate().all(|(i, s)| {
            (s.is_empty() && (i == 0 || p == "/"))
                || s.strip_prefix(':').map(is_ident).unwrap_or_else(|| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'))
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn routes() {
        assert!(super::is_route("/"));
        assert!(super::is_route("/items/:id"));
        assert!(super::is_route("/about-us"));
        assert!(!super::is_route("about"));
        assert!(!super::is_route("/a//b"));
        assert!(!super::is_route("/a/:Id"));
        assert!(!super::is_route("/<script>"));
        assert_eq!(super::route_params("/a/:id/b/:tab"), vec!["id", "tab"]);
    }
}
