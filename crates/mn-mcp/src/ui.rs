//! Development tools for the app's own interface (self-hosting roadmap, S4):
//! `ui_snapshot`, `ui_send_key`, `ui_open`. They let an agent that changed a
//! component look at the running window. The app implements [`UiHost`] with a
//! round trip to the webview.
//!
//! These are for working on Maker's Notebook itself, so they are not part of
//! the normal tool surface: the app registers them only when [`enabled`] says
//! so (debug builds, or `MN_UI_TOOLS=1` in the environment at start).
//!
//! - `ui_snapshot` is read-only. What it returns passes the privacy firewall:
//!   a column showing a file the policy hides (or an `#encrypted` note) is
//!   reported without its name and text, and known secret formats are masked.
//! - `ui_send_key` and `ui_open` change what the window shows, so they are
//!   state-changing: approved once per tool and session, never unattended.
//!   `ui_send_key` takes the name of a keymap action, not raw keys, and the
//!   actions in [`BLOCKED_ACTIONS`] are refused.

use crate::builtin::ProjectAccess;
use crate::tool::*;
use crate::Gateway;
use mn_privacy::scan::Redactor;
use mn_privacy::Policy;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Environment variable that turns the tools on (`1`, `true`) in a release
/// build, or off (`0`, `false`) in a debug build.
pub const ENV: &str = "MN_UI_TOOLS";
pub const DEFAULT_TEXT: usize = 4000;
pub const MAX_TEXT: usize = 20_000;
const HIDDEN: &str = "[hidden by the privacy firewall]";

/// Keymap actions an agent may not trigger: they reach hardware, run project
/// commands, lock the vault, or open a native dialog nobody is there to answer.
pub const BLOCKED_ACTIONS: [&str; 5] = ["build.upload", "build.verify", "secure.panic", "project.open", "file.new"];

/// Action namespaces an agent may never trigger, whatever is added to them
/// later. Self-upgrade (rebuild, restart, roll back, live session) has no
/// keymap action at all; if one is ever added under these names, it is
/// refused here before it reaches the window.
pub const BLOCKED_PREFIXES: [&str; 4] = ["upgrade.", "selfupgrade.", "restart.", "app."];

/// True when `ui_send_key` must refuse `action`.
pub fn action_blocked(action: &str) -> bool {
    let a = action.to_ascii_lowercase();
    BLOCKED_ACTIONS.contains(&action) || BLOCKED_PREFIXES.iter().any(|p| a.starts_with(p))
}

/// Whether the UI tools are registered: debug builds by default, and the
/// explicit environment setting wins either way.
pub fn enabled(debug_build: bool, env: Option<&str>) -> bool {
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "on" | "yes") => true,
        Some("0" | "false" | "off" | "no") => false,
        _ => debug_build,
    }
}

pub trait UiHost: ProjectAccess {
    /// Ask the running window and wait for its answer. `kind` is `snapshot`
    /// (args: `column`, `max_chars`), `send_key` (`action`) or `open`
    /// (`file`, `line`, `column`). Errors when no window answers in time.
    fn ui_request(&self, kind: &str, args: Value) -> Result<Value, String>;
}

fn fail(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn cap(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_string(), false);
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    (text[..cut].to_string(), true)
}

/// True when a column showing `path` may be described to a tool caller.
fn visible(policy: &Policy, root: &Path, path: &str) -> bool {
    policy.verdict(root, path).allowed
}

/// Hide the name of a column whose file the policy hides. Returns whether it was hidden.
fn mask_column(col: &mut Value, policy: &Policy, root: &Path) -> bool {
    let hidden = col.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty() && !visible(policy, root, p));
    if hidden {
        col["path"] = json!(HIDDEN);
        col["title"] = json!(HIDDEN);
        if col.get("text").is_some() {
            col["text"] = json!(HIDDEN);
        }
    }
    if let Some(below) = col.get_mut("below").filter(|b| b.is_object()) {
        mask_column(below, policy, root);
    }
    hidden
}

/// Apply the privacy firewall to a snapshot from the window.
pub fn sanitize_snapshot(mut snap: Value, policy: &Policy, root: &Path, max_chars: usize) -> Value {
    let mut redactor = Redactor::new(0.0);
    for key in ["columns", "dock_tabs"] {
        for col in snap.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            mask_column(col, policy, root);
        }
    }
    if let Some(col) = snap.get_mut("column").filter(|c| c.is_object()) {
        if !mask_column(col, policy, root) {
            if let Some(text) = col.get("text").and_then(Value::as_str) {
                let (text, cut) = cap(&redactor.scan(text).masked, max_chars);
                let cut = cut || col.get("truncated").and_then(Value::as_bool).unwrap_or(false);
                col["text"] = json!(text);
                col["truncated"] = json!(cut);
            }
        }
    }
    for t in snap.get_mut("toasts").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(text) = t.get("text").and_then(Value::as_str) {
            t["text"] = json!(redactor.scan(text).masked);
        }
    }
    snap
}

/// Register `ui_snapshot`, `ui_send_key` and `ui_open`. Call only when [`enabled`].
pub fn register(gw: &Gateway, host: Arc<dyn UiHost>) {
    let h = host.clone();
    gw.register(ToolSpec::new(
        "ui_snapshot",
        "Development tool: describe the running Maker's Notebook window as text. Returns the interface design id, top bar state, the open columns (index, kind, title, file), which one is focused, dock tabs and visible toasts. With `column`, also the visible text of that column: pass a kind such as \"checks\" or \"settings\", a title or file path, \"focused\", or a 0-based index such as \"2\".",
        json!({"type":"object","additionalProperties":false,
               "properties":{
                 "column":{"type":"string","minLength":1,"maxLength":1024,"description":"Column to read the text of"},
                 "max_chars":{"type":"integer","minimum":200,"maximum":MAX_TEXT,"description":"Cap for the column text (default 4000)"}}}),
        Safety::ReadOnly,
        move |a| {
            let max = a.get("max_chars").and_then(Value::as_u64).map_or(DEFAULT_TEXT, |n| (n as usize).clamp(200, MAX_TEXT));
            let policy = h.privacy_policy().map_err(fail)?;
            let root = h.project_root().map_err(fail)?;
            let mut args = a.clone();
            // The window may send a little more than asked; the cap is applied here.
            args["max_chars"] = json!(max);
            let snap = h.ui_request("snapshot", args).map_err(fail)?;
            Ok(sanitize_snapshot(snap, &policy, &root, max))
        },
    ));

    let h = host.clone();
    gw.register(ToolSpec::new(
        "ui_send_key",
        "Development tool: trigger one of the app's keymap actions by name, as if the user pressed its shortcut (for example \"checks.open\", \"column.focusRight\", \"column.close\", \"design.next\", \"files.toggle\"). Raw keys are not accepted. Actions that flash hardware, run builds, lock the vault or open a system dialog are refused. Returns the columns afterwards. Needs the user's approval once per session.",
        json!({"type":"object","required":["action"],"additionalProperties":false,
               "properties":{"action":{"type":"string","pattern":"^[a-z]+\\.[A-Za-z0-9]+$","maxLength":48,"description":"Keymap action name"}}}),
        Safety::StateChanging,
        move |a| {
            let action = a.get("action").and_then(Value::as_str).unwrap_or("");
            if action_blocked(action) {
                return Err(ToolError::Refused(format!("\"{action}\" cannot be triggered by a tool")));
            }
            let policy = h.privacy_policy().map_err(fail)?;
            let root = h.project_root().map_err(fail)?;
            let snap = h.ui_request("send_key", json!({ "action": action })).map_err(fail)?;
            Ok(sanitize_snapshot(snap, &policy, &root, DEFAULT_TEXT))
        },
    ));

    let h = host;
    gw.register(ToolSpec::new(
        "ui_open",
        "Development tool: open something in the running window. Give `file` (project-relative, optionally with `line`) to open it in the editor, or `column` to open a tool column by kind (for example \"checks\", \"settings\", \"vcs\", \"build\", \"tasks\"). Returns the columns afterwards. Needs the user's approval once per session.",
        json!({"type":"object","additionalProperties":false,
               "properties":{
                 "file":{"type":"string","minLength":1,"maxLength":1024,"description":"Project-relative path"},
                 "line":{"type":"integer","minimum":1,"maximum":10_000_000},
                 "column":{"type":"string","pattern":"^[a-z]+$","maxLength":32,"description":"Kind of a tool column"}}}),
        Safety::StateChanging,
        move |a| {
            let file = a.get("file").and_then(Value::as_str);
            let column = a.get("column").and_then(Value::as_str);
            if file.is_some() == column.is_some() {
                return Err(ToolError::InvalidArgs(vec!["give exactly one of `file` and `column`".into()]));
            }
            let policy = h.privacy_policy().map_err(fail)?;
            let root = h.project_root().map_err(fail)?;
            let mut args = a.clone();
            if let Some(f) = file {
                // Hidden files are not opened for a tool; the path is normalised here.
                let (norm, full) = policy.resolve(&root, f).map_err(|e| ToolError::Refused(e.to_string()))?;
                if !full.is_file() {
                    return Err(ToolError::Failed(format!("{norm} is not a file in the project")));
                }
                if !visible(&policy, &root, &norm) {
                    return Err(ToolError::Refused(format!("{norm} is outside the context boundary")));
                }
                args["file"] = json!(norm);
            }
            let snap = h.ui_request("open", args).map_err(fail)?;
            Ok(sanitize_snapshot(snap, &policy, &root, DEFAULT_TEXT))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApprovalRequest, Approver, Session};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct Yes(AtomicUsize);
    impl Approver for Yes {
        fn request(&self, _: &ApprovalRequest) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            true
        }
    }

    struct Window {
        root: PathBuf,
        seen: Mutex<Vec<(String, Value)>>,
    }
    impl ProjectAccess for Window {
        fn project_root(&self) -> Result<PathBuf, String> {
            Ok(self.root.clone())
        }
        fn privacy_policy(&self) -> Result<Policy, String> {
            Ok(Policy::default())
        }
    }
    fn snapshot() -> Value {
        json!({
            "design": "classic", "project": "demo", "focused": 1,
            "top_bar": {"project": "demo", "toolchain": "none"},
            "columns": [
                {"index": 0, "kind": "editor", "title": "main.rs", "path": "src/main.rs", "focused": false},
                {"index": 1, "kind": "editor", "title": ".env", "path": ".env", "focused": true,
                 "below": {"kind": "editor", "title": "diary.md", "path": "notes/diary.md"}},
                {"index": 2, "kind": "checks", "title": "Checks", "focused": false},
            ],
            "dock_tabs": [{"kind": "editor", "title": "id_rsa", "path": "keys/id_rsa"}],
            "toasts": [{"kind": "ok", "text": "Saved api_key = abcd1234efgh"}],
        })
    }
    impl UiHost for Window {
        fn ui_request(&self, kind: &str, args: Value) -> Result<Value, String> {
            self.seen.lock().unwrap().push((kind.to_string(), args.clone()));
            let mut s = snapshot();
            if kind == "snapshot" {
                match args.get("column").and_then(Value::as_str) {
                    Some("checks") => s["column"] = json!({"index": 2, "kind": "checks", "title": "Checks", "text": format!("npm test passed 1.2 s token: ghp_{} {}", "a".repeat(36), "x".repeat(900)), "truncated": false}),
                    Some("focused") => s["column"] = json!({"index": 1, "kind": "editor", "title": ".env", "path": ".env", "text": "SECRET=1", "truncated": false}),
                    Some("nope") => return Err("no column matches \"nope\"".into()),
                    _ => {}
                }
            }
            Ok(s)
        }
    }

    fn fixture() -> (Gateway, Arc<Window>, Arc<Yes>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        for (p, text) in [("src/main.rs", "fn main() {}\n"), (".env", "SECRET=1\n"), ("notes/diary.md", "#encrypted\nprivate\n"), ("notes/plan.md", "# plan\n"), ("keys/id_rsa", "x\n")] {
            let f = dir.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        let ap = Arc::new(Yes(AtomicUsize::new(0)));
        let gw = Gateway::new(ap.clone());
        gw.set_project(Some(dir.path().to_path_buf()));
        let w = Arc::new(Window { root: dir.path().to_path_buf(), seen: Mutex::default() });
        register(&gw, w.clone());
        (gw, w, ap, dir)
    }

    fn me() -> Session {
        Session::attended("test")
    }

    #[test]
    fn gate() {
        assert!(enabled(true, None) && !enabled(false, None), "debug builds only by default");
        assert!(enabled(false, Some("1")) && enabled(false, Some(" TRUE ")), "explicitly on in a release build");
        assert!(!enabled(true, Some("0")) && !enabled(true, Some("off")), "explicitly off in a debug build");
        assert!(enabled(true, Some("maybe")) && !enabled(false, Some("")), "anything else keeps the default");
    }

    #[test]
    fn snapshot_is_read_only_and_filtered() {
        let (gw, w, ap, _d) = fixture();
        let s = gw.call(&Session::unattended("flow"), "ui_snapshot", json!({})).unwrap();
        assert_eq!(ap.0.load(Ordering::SeqCst), 0, "read-only: no prompt");
        assert_eq!((s["design"].as_str(), s["focused"].as_u64()), (Some("classic"), Some(1)));
        // Allowed file: untouched. Hard-denied file, #encrypted note and a key in the dock: no name.
        assert_eq!(s["columns"][0]["title"], json!("main.rs"));
        assert_eq!((s["columns"][1]["title"].as_str(), s["columns"][1]["path"].as_str()), (Some(HIDDEN), Some(HIDDEN)));
        assert_eq!(s["columns"][1]["below"]["title"], json!(HIDDEN));
        assert_eq!(s["dock_tabs"][0]["path"], json!(HIDDEN));
        assert_eq!(s["columns"][2]["title"], json!("Checks"));
        assert!(!s.to_string().contains("abcd1234efgh") && !s.to_string().contains("diary") && !s.to_string().contains("id_rsa"));
        assert!(s.get("column").is_none());

        // Column text: masked and capped here, whatever the window sent.
        let s = gw.call(&me(), "ui_snapshot", json!({"column":"checks","max_chars":300})).unwrap();
        let text = s["column"]["text"].as_str().unwrap();
        assert!(text.starts_with("npm test passed 1.2 s") && text.len() <= 300 && !text.contains("ghp_aaaa"), "{text}");
        assert_eq!(s["column"]["truncated"], json!(true));
        assert_eq!(w.seen.lock().unwrap().last().unwrap().1, json!({"column":"checks","max_chars":300}));
        // The text of a hidden file never leaves.
        let s = gw.call(&me(), "ui_snapshot", json!({"column":"focused"})).unwrap();
        assert_eq!((s["column"]["text"].as_str(), s["column"]["title"].as_str()), (Some(HIDDEN), Some(HIDDEN)));
        assert!(!s.to_string().contains("SECRET"));
        // The window's own error comes back as the tool's error.
        assert_eq!(gw.call(&me(), "ui_snapshot", json!({"column":"nope"})).unwrap_err().to_string(), "no column matches \"nope\"");
        assert!(matches!(gw.call(&me(), "ui_snapshot", json!({"max_chars":5})), Err(ToolError::InvalidArgs(_))));
    }

    #[test]
    fn send_key_takes_action_names_only() {
        let (gw, w, ap, _d) = fixture();
        for bad in [json!({}), json!({"action":"Ctrl+K V"}), json!({"key":"Enter"}), json!({"action":"checks.open","key":"x"}), json!({"action":"<script>"}), json!({"action":"a.b; c"})] {
            assert!(matches!(gw.call(&me(), "ui_send_key", bad.clone()), Err(ToolError::InvalidArgs(_))), "{bad}");
        }
        for blocked in BLOCKED_ACTIONS {
            assert!(matches!(gw.call(&me(), "ui_send_key", json!({"action": blocked})), Err(ToolError::Refused(_))), "{blocked}");
        }
        // Self-upgrade has no keymap action; these names are refused even if one appears.
        for blocked in ["upgrade.start", "upgrade.rebuild", "upgrade.rollback", "upgrade.switch", "upgrade.live", "selfupgrade.start", "restart.app", "app.restart", "app.exit"] {
            assert!(matches!(gw.call(&me(), "ui_send_key", json!({"action": blocked})), Err(ToolError::Refused(_))), "{blocked}");
        }
        assert!(w.seen.lock().unwrap().is_empty(), "nothing reached the window");

        let s = gw.call(&me(), "ui_send_key", json!({"action":"checks.open"})).unwrap();
        gw.call(&me(), "ui_send_key", json!({"action":"column.focusRight"})).unwrap();
        assert_eq!(ap.0.load(Ordering::SeqCst), 1, "asked once for the tool, then remembered");
        assert_eq!(w.seen.lock().unwrap()[0], ("send_key".to_string(), json!({"action":"checks.open"})));
        assert_eq!(s["columns"][1]["title"], json!(HIDDEN), "the reply is filtered like a snapshot");
        assert!(matches!(gw.call(&Session::unattended("flow"), "ui_send_key", json!({"action":"checks.open"})), Err(ToolError::Refused(_))));
    }

    #[test]
    fn open_checks_the_path_first() {
        let (gw, w, _ap, _d) = fixture();
        for bad in [json!({}), json!({"file":"src/main.rs","column":"checks"}), json!({"column":"Checks!"}), json!({"file":"src/main.rs","line":0})] {
            assert!(matches!(gw.call(&me(), "ui_open", bad.clone()), Err(ToolError::InvalidArgs(_))), "{bad}");
        }
        for hidden in [".env", "keys/id_rsa", "../outside.txt", "/etc/passwd", "notes/diary.md"] {
            assert!(matches!(gw.call(&me(), "ui_open", json!({"file": hidden})), Err(ToolError::Refused(_))), "{hidden}");
        }
        assert!(matches!(gw.call(&me(), "ui_open", json!({"file":"src/missing.rs"})), Err(ToolError::Failed(_))));
        assert!(w.seen.lock().unwrap().is_empty());

        gw.call(&me(), "ui_open", json!({"file":"./src/main.rs","line":3})).unwrap();
        gw.call(&me(), "ui_open", json!({"column":"checks"})).unwrap();
        let seen = w.seen.lock().unwrap();
        assert_eq!(seen[0], ("open".to_string(), json!({"file":"src/main.rs","line":3})));
        assert_eq!(seen[1], ("open".to_string(), json!({"column":"checks"})));
    }
}
