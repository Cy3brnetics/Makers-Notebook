//! Plugins that develop over time (docs/cad-design.md §8): the MCP tools
//! Blade uses to write and improve plugins, and the user's commands to
//! review proposals, apply or reject them, roll back and give feedback.
//!
//! The rules (ADR 0026 still holds): agents cannot approve; a new or changed
//! plugin is quarantined; applying a proposal is a click in Plugins and is
//! refused when its tests fail or when it asks for capabilities the user did
//! not tick; history and usage live in app data, never in the project; files
//! are signed with provenance as the agent that wrote them.

use super::plugins::PluginManager;
use super::provenance::{self, Actor, Sign};
use super::{AppState, CmdResult};
use mn_mcp::tool::{Safety, ToolError, ToolSpec};
use mn_plugins::evolve::{self, Authorship, BladeSpec, Evolve, Proposal, Suggestion, TestReport, Usage, VersionMeta};
use mn_plugins::{discover, Scope};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

static EVOLVE: OnceLock<Evolve> = OnceLock::new();

fn ev(app: &AppHandle) -> &'static Evolve {
    EVOLVE.get_or_init(|| Evolve::new(app.state::<PluginManager>().data_dir()))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn s(a: &Value, k: &str) -> String {
    a.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Who is making this tool call, for history and signing.
fn author() -> Authorship {
    match provenance::current_actor() {
        Some(a) if a.spec.agent_id().starts_with("human/") => Authorship::human(a.spec.agent_id().trim_start_matches("human/")),
        Some(a) => Authorship { origin: "ai".into(), actor: a.spec.agent_id(), spec: serde_json::to_value(&a.spec).ok() },
        None => Authorship { origin: "ai".into(), actor: "agent (unidentified MCP client)".into(), spec: None },
    }
}

/// The plugin's folder, and its project-relative path when it is a project plugin (for signing).
fn plugin_dir(app: &AppHandle, id: &str) -> Result<(PathBuf, Option<String>), String> {
    let pm = app.state::<PluginManager>();
    pm.refresh(app);
    let (dir, scope) = pm.record_dir(id).ok_or_else(|| format!("no plugin with id {id}"))?;
    let rel = match scope {
        Scope::Project => app.state::<AppState>().root().ok().and_then(|r| dir.strip_prefix(&r).ok().map(|p| p.to_string_lossy().replace('\\', "/"))),
        Scope::User => None,
    };
    Ok((dir, rel))
}

fn sign_files(app: &AppHandle, actor: Option<&Actor>, rel_dir: &str, before: &BTreeMap<String, Vec<u8>>, dir: &Path) {
    let after: BTreeMap<String, Vec<u8>> = discover::files(dir).unwrap_or_default().into_iter().filter_map(|f| std::fs::read(dir.join(&f)).ok().map(|b| (f, b))).collect();
    let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
    names.sort();
    names.dedup();
    for f in names {
        let (b, a) = (before.get(f), after.get(f));
        if b == a {
            continue;
        }
        let path = format!("{rel_dir}/{f}");
        match actor {
            Some(act) => provenance::sign(app, act, Sign::Edit { path: &path, before: b.map(|x| x.as_slice()), after: a.map(|x| x.as_slice()) }),
            None => provenance::sign_edit_current(app, &path, b.map(|x| x.as_slice()), a.map(|x| x.as_slice())),
        }
    }
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    discover::files(dir).unwrap_or_default().into_iter().filter_map(|f| std::fs::read(dir.join(&f)).ok().map(|b| (f, b))).collect()
}

fn terr(e: String) -> ToolError {
    ToolError::Failed(e)
}

fn clip(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        t.to_string()
    } else {
        format!("{}… ({} more characters)", t.chars().take(n).collect::<String>(), t.chars().count() - n)
    }
}

/// Register Blade's plugin tools on the gateway. None of them can approve or apply.
pub fn register_tools(app: &AppHandle) {
    let gw = app.state::<super::mcp::McpState>().gateway.clone();

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_propose",
        "Write a NEW plugin as Blade from the hard-coded scaffold: give id, name, description, kind (column | command | statusbar | tool), capabilities, main_js and tests_js (tests use test(name, fn), assert, assertEqual), and for kind tool a `tool` {name, description, fn, input_schema}. It lands in .maker/plugins/<id>, quarantined: the user reviews the files and the test results and approves it in Plugins. Never approved by this tool.",
        json!({ "type": "object", "required": ["id", "name", "description", "kind", "main_js", "tests_js"], "properties": {
            "id": { "type": "string", "pattern": "^[a-z0-9-]{3,40}$" }, "name": { "type": "string" }, "description": { "type": "string" },
            "kind": { "type": "string", "enum": mn_plugins::scaffold::KINDS },
            "capabilities": { "type": "array", "items": { "type": "string" } },
            "main_js": { "type": "string" }, "tests_js": { "type": "string" }, "readme": { "type": "string" },
            "tool": { "type": "object", "properties": { "name": { "type": "string" }, "description": { "type": "string" }, "fn": { "type": "string" }, "input_schema": { "type": "object" } } } } }),
        Safety::StateChanging,
        move |args| {
            let spec: BladeSpec = serde_json::from_value(args.clone()).map_err(|e| ToolError::InvalidArgs(vec![e.to_string()]))?;
            let root = a.state::<AppState>().root().map_err(terr)?;
            let dest = discover::project_dir(&root).join(&spec.id);
            let files = evolve::propose(&dest, &spec).map_err(terr)?;
            let who = author();
            let v = ev(&a).record_version(&spec.id, &dest, &who, &format!("created by {}: {}", who.actor, spec.description), None).map_err(terr)?;
            let rel = format!(".maker/plugins/{}", spec.id);
            sign_files(&a, None, &rel, &BTreeMap::new(), &dest);
            let tests = evolve::run_tests(&dest);
            a.state::<PluginManager>().refresh(&a);
            Ok(json!({
                "dir": rel, "files": files, "version": v.version, "tests": tests,
                "state": "quarantined",
                "next": if tests.green() { "Tell the user it is ready to review in Plugins (Ctrl+K '); you cannot approve it." } else { "Some tests fail: fix main.js or tests.js with plugin_improve before the user reviews it." },
            }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_improve",
        "Propose ONE small change to a plugin Blade wrote: files maps a path inside the plugin to its whole new text (null deletes it), plus a one-line summary. The change is tested in a scratch copy and saved as a proposal with its diff; the plugin itself does not change until the user applies it in Plugins. Proposals that widen capabilities need the user to tick them.",
        json!({ "type": "object", "required": ["id", "files", "summary"], "properties": {
            "id": { "type": "string" }, "summary": { "type": "string", "maxLength": 300 },
            "files": { "type": "object", "additionalProperties": { "type": ["string", "null"] } } } }),
        Safety::StateChanging,
        move |args| {
            let id = s(&args, "id");
            let (dir, _) = plugin_dir(&a, &id).map_err(terr)?;
            let files: BTreeMap<String, Option<String>> = serde_json::from_value(args.get("files").cloned().unwrap_or(Value::Null)).map_err(|e| ToolError::InvalidArgs(vec![format!("files: {e}")]))?;
            let p = ev(&a).propose_change(&id, &dir, files, &s(&args, "summary"), &author()).map_err(terr)?;
            let _ = a.emit("plugins:proposal", json!({ "id": id, "number": p.number }));
            Ok(json!({
                "proposal": p.number, "tests": p.tests, "widened_capabilities": p.widened_caps, "diff": clip(&p.diff, 6000),
                "next": if p.tests.green() { "Tell the user proposal is ready to review in Plugins." } else { "Its tests fail; send a corrected plugin_improve." },
            }))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_test",
        "Run a plugin's own tests (tests.js) in the sandbox: per-test pass/fail with messages. Network and AI are off in tests.",
        json!({ "type": "object", "required": ["id"], "properties": { "id": { "type": "string" } } }),
        Safety::ReadOnly,
        move |args| {
            let (dir, _) = plugin_dir(&a, &s(&args, "id")).map_err(terr)?;
            Ok(serde_json::to_value(evolve::run_tests(&dir)).unwrap_or(Value::Null))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_suggest",
        "Find ONE small thing to improve in a plugin (failing test, command errors, a disliked command, missing tests, an untested function, a TODO) from its tests and local usage signals. Returns the issue and the exact instruction to follow with plugin_improve.",
        json!({ "type": "object", "required": ["id"], "properties": { "id": { "type": "string" } } }),
        Safety::ReadOnly,
        move |args| {
            let id = s(&args, "id");
            let (dir, _) = plugin_dir(&a, &id).map_err(terr)?;
            Ok(serde_json::to_value(ev(&a).suggest(&id, &dir)).unwrap_or(Value::Null))
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "plugin_get_files",
        "A plugin's files with their text (plugin.json, main.js, tests.js, README, UI), to read before plugin_improve.",
        json!({ "type": "object", "required": ["id"], "properties": { "id": { "type": "string" } } }),
        Safety::ReadOnly,
        move |args| {
            let (dir, _) = plugin_dir(&a, &s(&args, "id")).map_err(terr)?;
            let files: Vec<Value> = discover::files(&dir).unwrap_or_default().into_iter().map(|f| json!({ "path": f, "text": std::fs::read_to_string(dir.join(&f)).ok().map(|t| clip(&t, 20000)) })).collect();
            Ok(json!({ "files": files }))
        },
    ));
}

/// Hourly: plugins whose scheduled suggestion is due get one (no model runs; the user asks Blade to act on it).
pub fn start(app: &AppHandle) {
    register_tools(app);
    let a = app.clone();
    std::thread::Builder::new()
        .name("plugins-suggest".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            let now = now_ms();
            for id in ev(&a).due(now) {
                if let Ok((dir, _)) = plugin_dir(&a, &id) {
                    let sug = ev(&a).suggest(&id, &dir);
                    let _ = ev(&a).mark_suggested(&id, now);
                    if sug.kind != "none" {
                        let _ = ev(&a).set_pending(&id, Some(sug.clone()));
                        let _ = a.emit("plugins:suggestion", json!({ "id": id, "suggestion": sug }));
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(3540));
        })
        .ok();
}

// ------------------------------------------------------------------ commands

#[derive(Serialize)]
pub struct EvolveInfo {
    authored_by_blade: bool,
    history: Vec<VersionMeta>,
    proposals: Vec<Proposal>,
    usage: Usage,
}

#[tauri::command]
pub fn plugin_evolve_info(id: String, app: AppHandle) -> CmdResult<EvolveInfo> {
    let e = ev(&app);
    Ok(EvolveInfo { authored_by_blade: e.authored_by_blade(&id), history: e.history(&id), proposals: e.proposals(&id), usage: e.usage(&id) })
}

#[tauri::command]
pub fn plugin_run_tests(id: String, app: AppHandle) -> CmdResult<TestReport> {
    let (dir, _) = plugin_dir(&app, &id)?;
    Ok(evolve::run_tests(&dir))
}

/// The user applies a proposal. `grant` lists the new capabilities they ticked;
/// if the plugin was approved before, it is approved again with its old
/// capabilities plus exactly those.
#[tauri::command]
pub fn plugin_proposal_apply(id: String, number: u32, grant: Vec<String>, app: AppHandle) -> CmdResult<Proposal> {
    let (dir, rel) = plugin_dir(&app, &id)?;
    let e = ev(&app);
    let p = e.proposals(&id).into_iter().find(|p| p.number == number).ok_or("no such proposal")?;
    let allowed = p.widened_caps.iter().all(|c| grant.contains(c));
    let before = snapshot(&dir);
    let applied = e.apply_proposal(&id, number, &dir, allowed)?;
    if let Some(rel) = rel {
        let actor = applied.author.spec.clone().and_then(|v| serde_json::from_value(v).ok()).map(|spec| Actor::new(spec, Some(format!("plugin-proposal:{id}#{number}"))));
        if let Some(act) = actor {
            sign_files(&app, Some(&act), &rel, &before, &dir);
        } else {
            // No agent key on record (an unidentified client): sign as the human who applied it.
            let ps = app.try_state::<provenance::ProvenanceState>();
            if let (Some(ps), Ok(root)) = (ps, app.state::<AppState>().root()) {
                let human = Actor::human(&ps.human_name(&root), &format!("plugin-proposal:{id}#{number}"));
                sign_files(&app, Some(&human), &rel, &before, &dir);
            }
        }
    }
    let new_caps: Vec<String> = applied.widened_caps.iter().filter(|c| grant.contains(c)).cloned().collect();
    app.state::<PluginManager>().reapprove(&app, &id, &new_caps)?;
    Ok(applied)
}

#[tauri::command]
pub fn plugin_proposal_reject(id: String, number: u32, app: AppHandle) -> CmdResult<Proposal> {
    ev(&app).reject_proposal(&id, number)
}

#[tauri::command]
pub fn plugin_rollback(id: String, version: u32, app: AppHandle, state: State<'_, AppState>) -> CmdResult<VersionMeta> {
    let (dir, rel) = plugin_dir(&app, &id)?;
    let who = state.root().ok().and_then(|r| app.try_state::<provenance::ProvenanceState>().map(|ps| ps.human_name(&r))).unwrap_or_else(|| "user".into());
    let before = snapshot(&dir);
    let v = ev(&app).rollback(&id, version, &dir, &who)?;
    if let (Some(rel), Some(ps), Ok(root)) = (rel, app.try_state::<provenance::ProvenanceState>(), state.root()) {
        let human = Actor::human(&ps.human_name(&root), &format!("plugin-rollback:{id}"));
        sign_files(&app, Some(&human), &rel, &before, &dir);
    }
    app.state::<PluginManager>().refresh(&app);
    Ok(v)
}

#[tauri::command]
pub fn plugin_feedback(id: String, command: String, up: bool, app: AppHandle) {
    ev(&app).feedback(&id, &command, up);
}

#[tauri::command]
pub fn plugin_suggest_now(id: String, app: AppHandle) -> CmdResult<Suggestion> {
    let (dir, _) = plugin_dir(&app, &id)?;
    let e = ev(&app);
    let sug = e.suggest(&id, &dir);
    let _ = e.mark_suggested(&id, now_ms());
    e.set_pending(&id, (sug.kind != "none").then(|| sug.clone()))?;
    Ok(sug)
}

#[tauri::command]
pub fn plugin_schedule(id: String, days: Option<u32>, app: AppHandle) -> CmdResult<()> {
    ev(&app).set_schedule(&id, days)
}

/// Count a plugin command or tool call (local only).
pub fn note_call(app: &AppHandle, id: &str, command: &str, error: Option<&str>) {
    ev(app).bump(id, command, error);
}
