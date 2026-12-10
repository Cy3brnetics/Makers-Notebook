//! Working skeletons for new plugins (ADR 0026 §7, `plugin_scaffold`).

use crate::manifest::valid_id;
use serde_json::json;
use std::path::Path;

pub const KINDS: &[&str] = &["column", "command", "statusbar", "tool"];

const UI_HTML: &str = r#"<!doctype html>
<html>
<head>
  <meta charset="utf-8" />
  <script src="/_mn/ui.js"></script>
  <style>
    body { margin: 0; padding: 10px 12px; font: 13px var(--ui-font); color: var(--fg); background: var(--bg); }
    h1 { font: 600 13px var(--ui-font); margin: 0 0 8px; color: var(--fg-dim); }
    .err { color: var(--accent-2); }
  </style>
</head>
<body>
  <h1>__NAME__</h1>
  <div id="out">Loading…</div>
  <script>
    mn.ready(async () => {
      const out = document.getElementById("out");
      try {
        const data = await mn.call("hello", {});
        out.textContent = data.message;
      } catch (e) {
        out.innerHTML = `<p class="err">${e.message}</p>`;
      }
    });
  </script>
</body>
</html>
"#;

/// Write a skeleton for `kind` into `dest` (the plugin folder, which must not exist yet).
pub fn scaffold(dest: &Path, id: &str, name: &str, kind: &str) -> Result<Vec<String>, String> {
    if !valid_id(id) {
        return Err("the id must be 3-40 characters of a-z, 0-9 and -".into());
    }
    if !KINDS.contains(&kind) {
        return Err(format!("kind must be one of {}", KINDS.join(", ")));
    }
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    let name = if name.trim().is_empty() { id } else { name.trim() };
    let short: String = name.chars().filter(|c| !c.is_whitespace()).take(6).collect();
    let icon = "M5 5h14v14H5zM9 9h6v6H9z";
    let (caps, contributes, main_js) = match kind {
        "column" => (
            vec!["cap:ui.column", "cap:ui.commands"],
            json!({
                "columns": [{ "id": "main", "title": name, "ui": "ui/index.html" }],
                "commands": [{ "id": "open", "title": name, "short": short, "icon": icon, "run": "column:main" }]
            }),
            "// Functions here run in the plugin sandbox and are called from ui/index.html with mn.call().\nfunction hello() {\n  return { message: `Hello from ${mn.project.root()}` };\n}\n",
        ),
        "command" => (
            vec!["cap:ui.commands"],
            json!({ "commands": [{ "id": "run", "title": name, "short": short, "icon": icon, "run": "fn:run" }] }),
            "// Runs when the user clicks the rail entry.\nfunction run() {\n  mn.ui.toast(`${mn.project.root()}: it works`, \"ok\");\n}\n",
        ),
        "statusbar" => (
            vec!["cap:ui.statusbar"],
            json!({ "statusbar": [{ "id": "main", "fn": "statusText", "every_s": 10 }] }),
            "// Returns the status-bar text (at most 40 characters).\nfunction statusText() {\n  return `${mn.project.root()}`;\n}\n",
        ),
        _ => (
            vec!["cap:agent.tools"],
            json!({
                "tools": [{
                    "name": "echo",
                    "description": "Echo the input back (replace with something useful).",
                    "fn": "echo",
                    "input_schema": { "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] }
                }]
            }),
            "// Agents see this as the tool plugin_<id>_echo.\nfunction echo(args) {\n  return { echo: args.text };\n}\n",
        ),
    };
    let manifest = json!({
        "id": id,
        "name": name,
        "version": "0.1.0",
        "description": format!("{name}: describe what it does."),
        "capabilities": caps,
        "contributes": contributes
    });
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    let mut put = |rel: &str, text: &str| -> Result<(), String> {
        let p = dest.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, text).map_err(|e| format!("{rel}: {e}"))?;
        written.push(rel.to_string());
        Ok(())
    };
    put("plugin.json", &(serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n"))?;
    put("main.js", main_js)?;
    if kind == "column" {
        put("ui/index.html", &UI_HTML.replace("__NAME__", name))?;
    }
    put("README.md", &format!("# {name}\n\nWhat it does, and why it needs each capability in plugin.json.\n"))?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_validates() {
        let t = tempfile::tempdir().unwrap();
        for kind in KINDS {
            let id = format!("demo-{kind}");
            let dir = t.path().join(&id);
            let files = scaffold(&dir, &id, "Demo thing", kind).unwrap();
            assert!(files.contains(&"plugin.json".to_string()));
            assert_eq!(crate::manifest::validate(&dir), vec![], "{kind}");
        }
        assert!(scaffold(&t.path().join("demo-column"), "demo-column", "x", "column").is_err(), "refuses an existing folder");
        assert!(scaffold(&t.path().join("Bad"), "Bad", "x", "column").is_err());
    }
}
