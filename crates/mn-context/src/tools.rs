//! Narrowing the tool list for one turn: small models choose badly from a
//! long list, and every schema costs context.

use crate::budget::{Budget, SizeClass};
use crate::intent::Intent;
use crate::text;
use std::collections::HashSet;

/// What `select_tools` needs to know about a tool.
#[derive(Debug, Clone, Copy)]
pub struct ToolBrief<'a> {
    pub name: &'a str,
    pub description: &'a str,
    /// Size of the tool's schema as sent to the model.
    pub schema_tokens: u32,
    /// True for tools that write, flash, delete, commit...
    pub state_changing: bool,
}

fn intent_words(intent: Intent) -> &'static [&'static str] {
    match intent {
        Intent::Code => &["file", "read", "edit", "write", "code", "search", "grep", "symbol", "lsp", "replace", "patch", "lines"],
        Intent::Cad => &["scad", "openscad", "cad", "render", "model", "stl", "mesh", "preview", "3d", "print", "slice"],
        Intent::Notes => &["note", "task", "daily", "markdown", "todo", "link", "tag", "journal"],
        Intent::Electronics => &["kicad", "pcb", "schematic", "bom", "pinout", "datasheet", "netlist", "footprint", "circuit", "scpi", "oscilloscope", "logic"],
        Intent::Build => &["build", "compile", "upload", "flash", "serial", "monitor", "platformio", "pio", "arduino", "firmware", "board", "port"],
        Intent::Inventory => &["inventory", "part", "stock", "bom", "bin", "quantity", "supplier"],
        Intent::Git => &["git", "commit", "diff", "history", "branch", "log", "revert", "status"],
        Intent::Web => &["web", "search", "fetch", "url", "browse", "http", "download", "page"],
        Intent::General => &[],
    }
}

const ACTION_VERBS: &[&str] = &[
    "make", "change", "add", "create", "fix", "write", "update", "set", "delete", "rename", "edit", "flash", "upload", "run", "build", "move",
    "remove", "install", "commit", "replace", "refactor", "implement", "generate", "render", "save", "increase", "decrease", "turn",
];

/// Largest number of tools to offer a model of this class.
pub fn tool_cap(class: SizeClass) -> usize {
    match class {
        SizeClass::Tiny => 6,
        SizeClass::Small => 10,
        SizeClass::Medium => 20,
        SizeClass::Large => usize::MAX,
    }
}

fn score(query_terms: &[text::QTerm], intent: Intent, action: bool, t: &ToolBrief) -> f32 {
    let name: HashSet<String> = text::terms(t.name).into_iter().collect();
    let desc: HashSet<String> = text::terms(t.description).into_iter().collect();
    let mut s = 0.0f32;
    let mut from_desc = 0.0f32;
    for w in intent_words(intent) {
        let w = text::stemmed(w);
        if name.contains(&w) {
            s += 2.0;
        } else if desc.contains(&w) {
            from_desc += 0.75;
        }
    }
    s += from_desc.min(1.5);
    for q in query_terms {
        if name.contains(&q.term) {
            s += 3.0 * q.weight;
        } else if desc.contains(&q.term) {
            s += q.weight;
        }
    }
    // A question rarely needs a tool that changes things.
    if t.state_changing && !action {
        s *= 0.6;
    }
    s
}

/// The tool names to offer this turn, in the order of `tools`.
///
/// `core` names are always included, even past the caps. The rest are ranked
/// by the intent table and by words shared between the query and the tool's
/// name and description, then added while they fit `budget.tools_tokens` and
/// the class cap ([`tool_cap`]). Tiny and Small models only get tools that
/// scored; Medium fills up to its cap; Large gets everything that fits.
pub fn select_tools(query: &str, intent: Intent, tools: &[ToolBrief], budget: &Budget, core: &[&str]) -> Vec<String> {
    let class = budget.class();
    let cap = tool_cap(class);
    let qterms = text::query_terms(query, &[]);
    let lower = query.to_lowercase();
    let action = lower.split(|c: char| !c.is_alphanumeric()).any(|w| ACTION_VERBS.contains(&w));
    let mut chosen = vec![false; tools.len()];
    let mut seen: HashSet<&str> = HashSet::new();
    let mut dup = vec![false; tools.len()];
    let mut used = 0u32;
    let mut count = 0usize;
    for (i, t) in tools.iter().enumerate() {
        if !seen.insert(t.name) {
            dup[i] = true;
        } else if core.contains(&t.name) {
            chosen[i] = true;
            used += t.schema_tokens;
            count += 1;
        }
    }
    let mut ranked: Vec<(f32, usize)> = tools.iter().enumerate().filter(|(i, _)| !chosen[*i] && !dup[*i]).map(|(i, t)| (score(&qterms, intent, action, t), i)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (s, i) in ranked {
        if count >= cap {
            break;
        }
        if s <= 0.0 && matches!(class, SizeClass::Tiny | SizeClass::Small) {
            break;
        }
        if used + tools[i].schema_tokens > budget.tools_tokens {
            continue;
        }
        chosen[i] = true;
        used += tools[i].schema_tokens;
        count += 1;
    }
    tools.iter().enumerate().filter(|(i, _)| chosen[*i]).map(|(_, t)| t.name.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<ToolBrief<'static>> {
        let t = |name, description, state_changing| ToolBrief { name, description, schema_tokens: 60, state_changing };
        vec![
            t("read_file", "Read a file from the project", false),
            t("edit_file", "Replace text in a project file", true),
            t("list_files", "List the files of a folder", false),
            t("search_project", "Search the project for text", false),
            t("scad_render", "Render an OpenSCAD model to a preview image", false),
            t("scad_export_stl", "Export an OpenSCAD model as STL for printing", true),
            t("pio_build", "Compile the firmware with PlatformIO", true),
            t("pio_upload", "Upload (flash) the firmware to the board", true),
            t("serial_monitor", "Read lines from the serial port", false),
            t("note_create", "Create a Markdown note", true),
            t("task_list", "List open tasks from the notes", false),
            t("inventory_search", "Search parts in the inventory by name or value", false),
            t("kicad_bom", "Read the bill of materials of a KiCad schematic", false),
            t("git_diff", "Show uncommitted changes", false),
            t("git_commit", "Commit staged changes", true),
            t("web_search", "Search the web", false),
            t("web_fetch", "Fetch a web page as text", false),
            t("scpi_query", "Send a SCPI query to a bench instrument", false),
        ]
    }

    #[test]
    fn core_always_and_caps_by_class() {
        let all = tools();
        let core = ["read_file", "edit_file"];
        for (window, cap) in [(4096, 6), (8192, 10), (32768, 20)] {
            let b = Budget::for_window(window);
            let got = select_tools("make the lid 2mm taller and render it", Intent::Cad, &all, &b, &core);
            assert!(got.len() <= cap, "{window}: {got:?}");
            assert!(got.contains(&"read_file".to_string()) && got.contains(&"edit_file".to_string()));
            assert!(got.contains(&"scad_render".to_string()), "{window}: {got:?}");
            let order: Vec<usize> = got.iter().map(|n| all.iter().position(|t| t.name == n).unwrap()).collect();
            assert!(order.windows(2).all(|w| w[0] < w[1]), "kept in the caller's order");
            assert_eq!(got, select_tools("make the lid 2mm taller and render it", Intent::Cad, &all, &b, &core));
        }
        assert_eq!(select_tools("anything", Intent::General, &all, &Budget::for_window(200_000), &core).len(), all.len());
    }

    #[test]
    fn ranks_by_intent_and_query() {
        let all = tools();
        let b = Budget::for_window(4096);
        let build = select_tools("upload the firmware to the board", Intent::Build, &all, &b, &["read_file"]);
        assert!(build.contains(&"pio_upload".to_string()) && build.contains(&"pio_build".to_string()), "{build:?}");
        assert!(!build.contains(&"git_commit".to_string()) && !build.contains(&"web_search".to_string()), "{build:?}");
        let notes = select_tools("what's left to do", Intent::Notes, &all, &b, &["read_file"]);
        assert!(notes.contains(&"task_list".to_string()), "{notes:?}");
        // Nothing scores for small talk: only the core tools go out.
        assert_eq!(select_tools("hello", Intent::General, &all, &b, &["read_file"]), ["read_file"]);
    }

    #[test]
    fn fits_the_token_budget_but_keeps_core() {
        let all = tools();
        let mut b = Budget::for_window(8192);
        b.tools_tokens = 130;
        let got = select_tools("search the web for the datasheet", Intent::Web, &all, &b, &["read_file"]);
        assert_eq!(got.len(), 2, "{got:?}");
        b.tools_tokens = 0;
        assert_eq!(select_tools("search the web", Intent::Web, &all, &b, &["read_file", "edit_file"]), ["read_file", "edit_file"]);
        // A question prefers read-only tools over ones that change things.
        b.tools_tokens = 120;
        let q = select_tools("what changed in git", Intent::Git, &all, &b, &["read_file"]);
        assert!(q.contains(&"git_diff".to_string()) && !q.contains(&"git_commit".to_string()), "{q:?}");
    }
}
