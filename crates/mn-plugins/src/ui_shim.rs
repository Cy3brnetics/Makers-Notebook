//! The UI tier's side of the bridge (ADR 0026 §5): `/_mn/ui.js`, served to
//! every plugin iframe, and the message types the app validates.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// Theme variables sent to plugin UIs (the names documented in api.md).
pub const THEME_VARS: &[&str] = &[
    "--bg", "--panel", "--panel-2", "--fg", "--fg-dim", "--fg-faint", "--accent", "--accent-2", "--border", "--border-strong", "--hover", "--radius",
    "--ui-font", "--mono", "--head-font",
];

pub const UI_JS: &str = r#"(function () {
  "use strict";
  const pending = new Map();
  let nextId = 1;
  let connected = false;
  const readyCbs = [];
  const themeCbs = [];
  const fileCbs = [];
  let currentFile = null;
  function send(msg) { parent.postMessage(Object.assign({ __mn: 1 }, msg), "*"); }
  function request(method, args) {
    return new Promise((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve, reject });
      send({ type: "req", id, method, args });
    });
  }
  function applyTheme(vars) {
    const s = document.documentElement.style;
    for (const k of Object.keys(vars || {})) {
      if (/^--[a-z0-9-]+$/.test(k)) s.setProperty(k, String(vars[k]));
    }
    if (vars && vars["color-scheme"]) s.colorScheme = vars["color-scheme"];
  }
  window.addEventListener("message", (ev) => {
    if (ev.source !== parent) return;
    const m = ev.data;
    if (!m || m.__mn !== 1) return;
    if (m.type === "res") {
      const p = pending.get(m.id);
      if (!p) return;
      pending.delete(m.id);
      if (m.ok) p.resolve(m.value); else p.reject(new Error(m.error || "failed"));
    } else if (m.type === "theme") {
      applyTheme(m.vars);
      if (!connected) {
        connected = true;
        readyCbs.splice(0).forEach((cb) => { try { cb(); } catch (e) { send({ type: "log", line: "ready callback: " + e.message }); } });
      }
      themeCbs.forEach((cb) => cb(m.vars));
    } else if (m.type === "file" && typeof m.path === "string") {
      currentFile = m.path;
      fileCbs.forEach((cb) => { try { cb(m.path); } catch (e) { send({ type: "log", line: "onFile callback: " + e.message }); } });
    }
  });
  const c = (m) => (...a) => request(m, a);
  const str = (x) => (typeof x === "string" ? x : JSON.stringify(x));
  const mn = {
    fs: { read: c("fs.read"), list: (d) => request("fs.list", [d || ""]), write: c("fs.write") },
    http: { fetch: (u, o) => request("http.fetch", [u, o || {}]) },
    ai: { complete: c("ai.complete") },
    inventory: { search: c("inventory.search"), part: c("inventory.part") },
    serial: { tail: (n) => request("serial.tail", [n || 50]) },
    ui: { toast: (t, k) => request("ui.toast", [String(t), k || "info"]), openFile: c("ui.openFile"), openColumn: c("ui.openColumn") },
    storage: { get: c("storage.get"), set: c("storage.set") },
    project: { root: c("project.root"), config: c("project.config") },
    log: (...a) => request("log", [a.map(str).join(" ")]),
    call: (fn, args) => request("call", [fn, args === undefined ? null : args]),
    ready: (cb) => { if (connected) cb(); else readyCbs.push(cb); },
    onTheme: (cb) => { themeCbs.push(cb); },
    file: () => currentFile,
    onFile: (cb) => { fileCbs.push(cb); if (currentFile) cb(currentFile); },
  };
  for (const k of Object.keys(mn)) if (typeof mn[k] === "object") Object.freeze(mn[k]);
  window.mn = Object.freeze(mn);
  window.addEventListener("error", (e) => send({ type: "log", line: "error: " + (e.message || e) + (e.filename ? " (" + e.filename + ":" + e.lineno + ")" : "") }));
  window.addEventListener("unhandledrejection", (e) => send({ type: "log", line: "unhandled rejection: " + ((e.reason && e.reason.message) || e.reason) }));
  const ce = console.error.bind(console);
  console.error = (...a) => { send({ type: "log", line: "console.error: " + a.map(str).join(" ") }); ce(...a); };
  send({ type: "hello" });
})();
"#;

/// A message from a plugin iframe, after the app's checks.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiMessage {
    Hello,
    Req { id: u64, method: String, #[serde(default)] args: Value },
    Log { line: String },
}

/// Parse and size-check a raw message (the frontend passes the JSON it received).
pub fn parse_message(raw: &Value) -> Result<UiMessage, String> {
    let size = raw.to_string().len();
    if size > MAX_MESSAGE_BYTES {
        return Err(format!("message too large ({size} bytes, limit {MAX_MESSAGE_BYTES})"));
    }
    serde_json::from_value(raw.clone()).map_err(|e| format!("bad plugin message: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_limits_messages() {
        assert_eq!(parse_message(&json!({ "__mn": 1, "type": "hello" })).unwrap(), UiMessage::Hello);
        match parse_message(&json!({ "type": "req", "id": 3, "method": "fs.read", "args": ["a"] })).unwrap() {
            UiMessage::Req { id, method, .. } => assert_eq!((id, method.as_str()), (3, "fs.read")),
            m => panic!("{m:?}"),
        }
        assert!(parse_message(&json!({ "type": "nope" })).is_err());
        let big = "x".repeat(MAX_MESSAGE_BYTES + 1);
        assert!(parse_message(&json!({ "type": "log", "line": big })).is_err());
        assert!(UI_JS.contains("window.mn = Object.freeze(mn)"));
    }

    #[test]
    fn file_association_reaches_the_page() {
        // The host posts {type:"file", path} when the column opens a file; the
        // page reads it with mn.file() or is told with mn.onFile(cb).
        assert!(UI_JS.contains(r#"m.type === "file""#));
        assert!(UI_JS.contains("onFile: (cb) =>"));
        assert!(UI_JS.contains("file: () => currentFile"));
    }
}
