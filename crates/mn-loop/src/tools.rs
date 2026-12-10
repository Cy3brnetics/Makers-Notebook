//! The tool interface. Recipes ask for a capability ([`Cap`]); [`ToolMap`]
//! resolves it to whatever the caller offers (the app's tool names first).
//! Every call goes through the caller's [`Tools`], so the guard and the
//! gateway stay in charge of approval, privacy and refusals.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolBrief {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Changes nothing (safe to repeat, result may be reused).
    #[serde(default)]
    pub read_only: bool,
}

impl ToolBrief {
    pub fn new(name: impl Into<String>, read_only: bool) -> Self {
        ToolBrief { name: name.into(), description: String::new(), read_only }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ToolOutcome {
    /// The tool ran. A refusal by the guard or a tool error is `ok: false`
    /// with the reason in `output`.
    pub ok: bool,
    pub output: String,
    /// Project paths the call changed (empty for reads).
    #[serde(default)]
    pub changed: Vec<String>,
}

impl ToolOutcome {
    pub fn ok(output: impl Into<String>) -> Self {
        ToolOutcome { ok: true, output: output.into(), changed: vec![] }
    }
    pub fn err(output: impl Into<String>) -> Self {
        ToolOutcome { ok: false, output: output.into(), changed: vec![] }
    }
    pub fn changed(mut self, path: impl Into<String>) -> Self {
        self.changed.push(path.into());
        self
    }
}

pub trait Tools {
    fn list(&self) -> Vec<ToolBrief>;
    fn call(&self, name: &str, args: &Value) -> ToolOutcome;
}

/// What a recipe needs a tool for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cap {
    Search,
    Read,
    Edit,
    Write,
    Check,
    Calc,
    CadInfo,
    CadCheck,
    CadSet,
    WebSearch,
    WebFetch,
    /// List project files by glob.
    List,
    /// Last results of the project's checks without running them.
    Diagnostics,
    /// Put back an earlier version of a file from local history.
    Restore,
    /// Find symbols (functions, constants, pins, ...) by name in the project index.
    Symbols,
    /// Direct answers from the project index ("which pin is the LED on").
    IndexAnswer,
}

impl Cap {
    /// Tool names that provide this capability, preferred first. The first
    /// name of each is the Maker's Notebook tool.
    pub fn candidates(self) -> &'static [&'static str] {
        match self {
            Cap::Search => &["search_project", "search_files", "search", "grep"],
            Cap::Read => &["read_file_lines", "read_file", "open_file"],
            Cap::Edit => &["edit_file"],
            Cap::Write => &["write_file"],
            Cap::Check => &["run_check", "check", "build"],
            Cap::Calc => &["calc", "calculator", "calculate", "math"],
            Cap::CadInfo => &["cad_info"],
            Cap::CadCheck => &["cad_check", "cad_render", "render_cad", "openscad_render"],
            Cap::CadSet => &["cad_set_parameter"],
            Cap::WebSearch => &["web_search", "search_web"],
            Cap::WebFetch => &["web_fetch", "fetch_url"],
            Cap::List => &["list_project_files", "list_files"],
            Cap::Diagnostics => &["read_diagnostics"],
            Cap::Restore => &["restore_file_version"],
            Cap::Symbols => &["find_symbol"],
            Cap::IndexAnswer => &["project_answer"],
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Cap::Search => "search the project",
            Cap::Read => "read file lines",
            Cap::Edit => "edit a file",
            Cap::Write => "write a file",
            Cap::Check => "run a configured check (build/test)",
            Cap::Calc => "calculator",
            Cap::CadInfo => "inspect a CAD model",
            Cap::CadCheck => "compile/render a CAD model",
            Cap::CadSet => "set a CAD parameter",
            Cap::WebSearch => "search the web",
            Cap::WebFetch => "fetch a web page",
            Cap::List => "list project files",
            Cap::Diagnostics => "read the checks' last diagnostics",
            Cap::Restore => "restore an earlier version of a file",
            Cap::Symbols => "find symbols in the project index",
            Cap::IndexAnswer => "answer from the project index",
        }
    }

    /// Arguments in the shape the preferred tool takes.
    pub fn args(self, tool: &str, a: &BTreeMap<&str, Value>) -> Value {
        let g = |k: &str| a.get(k).cloned().unwrap_or(Value::Null);
        match (self, tool) {
            (Cap::Search, _) => {
                let mut v = json!({"query": g("query")});
                for k in ["glob", "max_results"] {
                    if let Some(x) = a.get(k).filter(|x| !x.is_null()) {
                        v[k] = x.clone();
                    }
                }
                v
            }
            (Cap::Read, "read_file_lines") => json!({"path": g("path"), "start": g("start"), "end": g("end")}),
            (Cap::Read, _) => json!({"path": g("path")}),
            (Cap::Edit, _) => json!({"path": g("path"), "old_text": g("old_text"), "new_text": g("new_text")}),
            (Cap::Write, _) => json!({"path": g("path"), "content": g("content"), "overwrite": true}),
            (Cap::Check, _) => json!({"id": g("id")}),
            (Cap::Calc, "calc") => json!({"op": "eval", "expr": g("expr")}),
            (Cap::Calc, _) => json!({"expr": g("expr")}),
            (Cap::CadInfo | Cap::CadCheck, _) => json!({"path": g("path")}),
            (Cap::CadSet, _) => json!({"path": g("path"), "name": g("name"), "value": g("value")}),
            (Cap::WebSearch, _) => json!({"query": g("query")}),
            (Cap::WebFetch, _) => json!({"url": g("url")}),
            (Cap::List, _) => json!({"glob": g("glob")}),
            (Cap::Diagnostics, _) => json!({}),
            (Cap::Restore, _) => json!({"path": g("path"), "version": g("version")}),
            (Cap::Symbols, _) => json!({"query": g("query")}),
            (Cap::IndexAnswer, _) => json!({"question": g("question")}),
        }
    }
}

/// Capabilities resolved to offered tool names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolMap {
    pub names: BTreeMap<Cap, String>,
}

impl ToolMap {
    pub fn resolve(offered: &[ToolBrief]) -> Self {
        let mut names = BTreeMap::new();
        for cap in ALL_CAPS {
            if let Some(n) = cap.candidates().iter().find(|c| offered.iter().any(|t| t.name == **c)) {
                names.insert(*cap, n.to_string());
            }
        }
        ToolMap { names }
    }
    pub fn get(&self, cap: Cap) -> Option<&str> {
        self.names.get(&cap).map(String::as_str)
    }
    pub fn has(&self, cap: Cap) -> bool {
        self.names.contains_key(&cap)
    }
}

pub const ALL_CAPS: &[Cap] = &[
    Cap::Search,
    Cap::Read,
    Cap::Edit,
    Cap::Write,
    Cap::Check,
    Cap::Calc,
    Cap::CadInfo,
    Cap::CadCheck,
    Cap::CadSet,
    Cap::WebSearch,
    Cap::WebFetch,
    Cap::List,
    Cap::Diagnostics,
    Cap::Restore,
    Cap::Symbols,
    Cap::IndexAnswer,
];
