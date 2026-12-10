//! Tools for the project's named checks (self-hosting roadmap, S4), so an
//! agent can verify its own work: `list_checks`, `run_check`,
//! `read_diagnostics`. The app implements [`ChecksHost`]; this crate does not
//! know how a check runs.
//!
//! ## Why `run_check` asks for approval
//!
//! `run_check` takes an id, never a command: it can only start a command line
//! that is in the project config the app has loaded. That is not enough to
//! make it a read-only tool, because the command comes from a file in the
//! project and an agent that can edit files could change it. So the tool is
//! state-changing: the first run of each check in a session shows the user
//! the exact command line, the approval covers that one check (tool + id)
//! until the usual idle timeout or a project switch, unattended sessions are
//! refused, and every run is in the audit log. The host must take the command
//! from the config it has in memory (loaded on project open or saved from
//! Settings), not from the file on disk at call time.
//!
//! ## Privacy
//!
//! Results leave through the same firewall as file tools: diagnostics for a
//! file the policy hides are dropped and counted, and known secret formats in
//! messages and in the output tail are masked.

use crate::builtin::ProjectAccess;
use crate::tool::*;
use crate::Gateway;
use mn_privacy::scan::Redactor;
use mn_privacy::Policy;
use serde_json::{json, Map, Value};
use std::sync::Arc;

pub const DEFAULT_DIAGNOSTICS: usize = 100;
pub const MAX_DIAGNOSTICS: usize = 500;
/// Output tail returned to a tool caller.
pub const MAX_TAIL_BYTES: usize = 8 * 1024;
const ID_PATTERN: &str = "^[A-Za-z0-9_][A-Za-z0-9_.-]{0,47}$";

/// A configured check, as the user saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckInfo {
    pub id: String,
    pub label: String,
    pub command: String,
    /// Project-relative working directory (`.` for the root).
    pub cwd: String,
    pub timeout_secs: u64,
}

pub trait ChecksHost: ProjectAccess {
    /// The checks in the loaded project config (not re-read from disk).
    fn checks(&self) -> Result<Vec<CheckInfo>, String>;
    /// Run a configured check and block until it ends. The value is the
    /// result object: `id`, `label`, `command`, `cwd`, `status`, `exit_code`,
    /// `duration_ms`, `started_ms`, `finished_ms`, `errors`, `warnings`,
    /// `diagnostics` (`severity`, `message`, `file`, `line`, `column`),
    /// `output_tail`, `output_truncated`, `error`.
    fn run_check(&self, id: &str) -> Result<Value, String>;
    /// Last result of every check that ran this session (same objects).
    fn check_results(&self) -> Result<Vec<Value>, String>;
    /// Ids of the checks running now.
    fn checks_running(&self) -> Result<Vec<String>, String>;
}

fn fail(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn tail(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_string(), false);
    }
    let mut cut = text.len() - max;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    // Start on a whole line.
    let rest = &text[cut..];
    let rest = rest.split_once('\n').map_or(rest, |(_, r)| r);
    (rest.to_string(), true)
}

/// What a tool caller may see of a result: diagnostics filtered by the
/// privacy policy (errors first, at most `max`), secrets masked, output tail
/// shortened (or left out).
pub fn sanitize(result: &Value, policy: &Policy, max: usize, with_output: bool) -> Value {
    let mut out = Map::new();
    for k in ["id", "label", "command", "cwd", "status", "exit_code", "duration_ms", "started_ms", "finished_ms", "errors", "warnings", "error"] {
        if let Some(v) = result.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    // One redactor for the whole result: the same secret gets the same placeholder.
    let mut redactor = Redactor::new(0.0);
    let mut kept = Vec::new();
    let mut hidden = 0usize;
    for d in result.get("diagnostics").and_then(Value::as_array).into_iter().flatten() {
        let file = d.get("file").and_then(Value::as_str);
        if file.is_some_and(|f| !policy.permits(f)) {
            hidden += 1;
            continue;
        }
        let mut d = d.clone();
        if let Some(m) = d.get("message").and_then(Value::as_str) {
            d["message"] = json!(redactor.scan(m).masked);
        }
        kept.push(d);
    }
    let rank = |d: &Value| match d.get("severity").and_then(Value::as_str) {
        Some("error") => 0,
        Some("warning") => 1,
        _ => 2,
    };
    kept.sort_by_key(rank);
    let omitted = kept.len().saturating_sub(max);
    kept.truncate(max);
    out.insert("diagnostics".into(), Value::Array(kept));
    if omitted > 0 {
        out.insert("diagnostics_omitted".into(), json!(omitted));
    }
    if hidden > 0 {
        out.insert("diagnostics_hidden_by_privacy_policy".into(), json!(hidden));
    }
    if with_output {
        let text = result.get("output_tail").and_then(Value::as_str).unwrap_or("");
        let (text, cut) = tail(text, MAX_TAIL_BYTES);
        out.insert("output_tail".into(), json!(redactor.scan(&text).masked));
        out.insert("output_truncated".into(), json!(cut || result.get("output_truncated").and_then(Value::as_bool).unwrap_or(false)));
    }
    Value::Object(out)
}

fn max_diagnostics(a: &Value) -> usize {
    a.get("max_diagnostics").and_then(Value::as_u64).map_or(DEFAULT_DIAGNOSTICS, |n| (n as usize).clamp(1, MAX_DIAGNOSTICS))
}

fn unknown(id: &str, checks: &[CheckInfo]) -> ToolError {
    let ids: Vec<&str> = checks.iter().map(|c| c.id.as_str()).collect();
    if ids.is_empty() {
        ToolError::Failed("this project has no checks; the user adds them in the Checks column".into())
    } else {
        ToolError::Failed(format!("no check with id \"{id}\"; configured: {}", ids.join(", ")))
    }
}

/// Register `list_checks`, `run_check` and `read_diagnostics`.
pub fn register(gw: &Gateway, host: Arc<dyn ChecksHost>) {
    let h = host.clone();
    gw.register(ToolSpec::new(
        "list_checks",
        "List the project's named checks (type check, tests, lints) the user has configured: id, label, command line, working directory, whether one is running, and a summary of its last result this session. Run one with run_check.",
        json!({"type":"object","additionalProperties":false,"properties":{}}),
        Safety::ReadOnly,
        move |_| {
            let running = h.checks_running().map_err(fail)?;
            let results = h.check_results().map_err(fail)?;
            let checks: Vec<Value> = h
                .checks()
                .map_err(fail)?
                .into_iter()
                .map(|c| {
                    let last = results.iter().find(|r| r.get("id").and_then(Value::as_str) == Some(&c.id)).map(|r| {
                        json!({"status": r["status"], "exit_code": r["exit_code"], "duration_ms": r["duration_ms"],
                               "finished_ms": r["finished_ms"], "errors": r["errors"], "warnings": r["warnings"]})
                    });
                    json!({"id": c.id, "label": c.label, "command": c.command, "cwd": c.cwd, "timeout_secs": c.timeout_secs,
                           "running": running.contains(&c.id), "last": last})
                })
                .collect();
            Ok(json!({"checks": checks}))
        },
    ));

    let h = host.clone();
    let hd = host.clone();
    gw.register(
        ToolSpec::new(
            "run_check",
            "Run one of the project's configured checks by id (see list_checks) and wait for it. Returns status (passed, failed, timed_out, cancelled, error), exit code, duration, diagnostics with file, line and column, and the end of the output. It runs only the command line saved for that id; it cannot run anything else. Needs the user's approval once per check and session.",
            json!({"type":"object","required":["id"],"additionalProperties":false,
                   "properties":{
                     "id":{"type":"string","pattern":ID_PATTERN,"description":"Id of a configured check"},
                     "max_diagnostics":{"type":"integer","minimum":1,"maximum":MAX_DIAGNOSTICS,"description":"Default 100; errors come first"}}}),
            Safety::StateChanging,
            move |a| {
                let id = a.get("id").and_then(Value::as_str).unwrap_or("");
                let checks = h.checks().map_err(fail)?;
                if !checks.iter().any(|c| c.id == id) {
                    return Err(unknown(id, &checks));
                }
                let policy = h.privacy_policy().map_err(fail)?;
                let result = h.run_check(id).map_err(fail)?;
                Ok(sanitize(&result, &policy, max_diagnostics(&a), true))
            },
        )
        // Approval is per check: "run_check on test" does not cover "run_check on deploy".
        .device_arg("id")
        .describe(move |a| {
            let id = a.get("id").and_then(Value::as_str)?;
            let c = hd.checks().ok()?.into_iter().find(|c| c.id == id)?;
            Some(if c.cwd == "." { format!("$ {}", c.command) } else { format!("$ {}\n(in {})", c.command, c.cwd) })
        }),
    );

    let h = host;
    gw.register(ToolSpec::new(
        "read_diagnostics",
        "Last result of the project's checks this session, without running anything: status, exit code, duration and diagnostics (file, line, column, message) per check, plus which checks are running and which have not run yet. Pass an id for one check; set include_output for the end of its output.",
        json!({"type":"object","additionalProperties":false,
               "properties":{
                 "id":{"type":"string","pattern":ID_PATTERN},
                 "max_diagnostics":{"type":"integer","minimum":1,"maximum":MAX_DIAGNOSTICS,"description":"Per check; default 100"},
                 "include_output":{"type":"boolean","description":"Also return the end of each check's output (default false)"}}}),
        Safety::ReadOnly,
        move |a| {
            let only = a.get("id").and_then(Value::as_str);
            let checks = h.checks().map_err(fail)?;
            if let Some(id) = only {
                if !checks.iter().any(|c| c.id == id) {
                    return Err(unknown(id, &checks));
                }
            }
            let policy = h.privacy_policy().map_err(fail)?;
            let with_output = a.get("include_output").and_then(Value::as_bool).unwrap_or(false);
            let max = max_diagnostics(&a);
            let all = h.check_results().map_err(fail)?;
            let id_of = |r: &Value| r.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            // Results of checks that are still configured, in config order.
            let mut results = Vec::new();
            let mut not_run = Vec::new();
            for c in checks.iter().filter(|c| only.is_none_or(|id| id == c.id)) {
                match all.iter().find(|r| id_of(r) == c.id) {
                    Some(r) => results.push(sanitize(r, &policy, max, with_output)),
                    None => not_run.push(c.id.clone()),
                }
            }
            let running: Vec<String> = h.checks_running().map_err(fail)?.into_iter().filter(|id| only.is_none_or(|o| o == id)).collect();
            let passed = !results.is_empty() && not_run.is_empty() && running.is_empty() && results.iter().all(|r| r["status"] == "passed");
            Ok(json!({"results": results, "running": running, "not_run": not_run, "all_passed": passed}))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApprovalRequest, Approver, Session};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Prompt {
        answer: AtomicBool,
        asked: Mutex<Vec<(String, Option<String>, String)>>,
    }
    impl Approver for Prompt {
        fn request(&self, r: &ApprovalRequest) -> bool {
            self.asked.lock().unwrap().push((r.tool.clone(), r.device.clone(), r.summary.clone()));
            self.answer.load(Ordering::SeqCst)
        }
    }

    struct Host {
        root: PathBuf,
        checks: Mutex<Vec<CheckInfo>>,
        results: Mutex<Vec<Value>>,
        ran: AtomicUsize,
    }
    impl ProjectAccess for Host {
        fn project_root(&self) -> Result<PathBuf, String> {
            Ok(self.root.clone())
        }
        fn privacy_policy(&self) -> Result<Policy, String> {
            Ok(Policy::default())
        }
    }
    fn result(id: &str, status: &str, diagnostics: Value, output: &str) -> Value {
        json!({"id": id, "label": id, "command": format!("run {id}"), "cwd": ".", "status": status, "exit_code": if status == "passed" { 0 } else { 1 },
               "duration_ms": 12, "started_ms": 1000, "finished_ms": 1012, "errors": 0, "warnings": 0,
               "diagnostics": diagnostics, "output_tail": output, "output_truncated": false, "error": null, "internal": "not passed on"})
    }
    impl ChecksHost for Host {
        fn checks(&self) -> Result<Vec<CheckInfo>, String> {
            Ok(self.checks.lock().unwrap().clone())
        }
        fn run_check(&self, id: &str) -> Result<Value, String> {
            self.ran.fetch_add(1, Ordering::SeqCst);
            let r = result(
                id,
                "failed",
                json!([
                    {"severity":"warning","message":"unused","file":"src/a.ts","line":1,"column":2},
                    {"severity":"error","message":"wrong token = hunter2secret","file":"src/b.ts","line":3,"column":4},
                    {"severity":"error","message":"leaks a key","file":".env","line":1,"column":1},
                    {"severity":"error","message":"in a dependency","file":"/home/u/.cargo/registry/x.rs","line":9,"column":9},
                    {"severity":"error","message":"no location","file":null,"line":null,"column":null},
                ]),
                "building\nexport OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz012345\nFAILED\n",
            );
            self.results.lock().unwrap().retain(|x| x["id"] != id);
            self.results.lock().unwrap().push(r.clone());
            Ok(r)
        }
        fn check_results(&self) -> Result<Vec<Value>, String> {
            Ok(self.results.lock().unwrap().clone())
        }
        fn checks_running(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
    }

    fn info(id: &str, command: &str, cwd: &str) -> CheckInfo {
        CheckInfo { id: id.into(), label: command.into(), command: command.into(), cwd: cwd.into(), timeout_secs: 600 }
    }

    struct Fx {
        gw: Gateway,
        ap: Arc<Prompt>,
        host: Arc<Host>,
        _dir: tempfile::TempDir,
    }

    fn fixture(answer: bool) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let ap = Arc::new(Prompt::default());
        ap.answer.store(answer, Ordering::SeqCst);
        let gw = Gateway::new(ap.clone());
        gw.set_project(Some(dir.path().to_path_buf()));
        let host = Arc::new(Host {
            root: dir.path().to_path_buf(),
            checks: Mutex::new(vec![info("test", "npm test", "."), info("clippy", "cargo clippy --workspace", "crates")]),
            results: Mutex::default(),
            ran: AtomicUsize::new(0),
        });
        register(&gw, host.clone());
        Fx { gw, ap, host, _dir: dir }
    }

    fn me() -> Session {
        Session::attended("test")
    }

    #[test]
    fn tools_are_registered_with_the_right_safety() {
        let f = fixture(true);
        let tools = f.gw.tools();
        let safety = |n: &str| tools.iter().find(|t| t.name == n).unwrap().safety;
        assert_eq!(safety("list_checks"), Safety::ReadOnly);
        assert_eq!(safety("read_diagnostics"), Safety::ReadOnly);
        assert_eq!(safety("run_check"), Safety::StateChanging);
        // The schema has no way to pass a command.
        let schema = &tools.iter().find(|t| t.name == "run_check").unwrap().input_schema;
        assert_eq!(schema["additionalProperties"], json!(false));
        assert_eq!(schema["properties"].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "max_diagnostics"]);
    }

    #[test]
    fn run_check_refuses_anything_but_a_configured_id() {
        let f = fixture(true);
        for bad in [
            json!({}),
            json!({"id":"test","command":"rm -rf /"}),
            json!({"command":"rm -rf /"}),
            json!({"id":"test; rm -rf /"}),
            json!({"id":"$(reboot)"}),
            json!({"id":"../x"}),
            json!({"id":""}),
            json!({"id":["test"]}),
        ] {
            assert!(matches!(f.gw.call(&me(), "run_check", bad.clone()), Err(ToolError::InvalidArgs(_))), "{bad}");
        }
        assert!(f.ap.asked.lock().unwrap().is_empty(), "invalid calls never reach the prompt");
        // A well-formed id that is not configured: approved by the scripted user, then refused by the tool.
        let e = f.gw.call(&me(), "run_check", json!({"id":"deploy"})).unwrap_err();
        assert_eq!(e.to_string(), "no check with id \"deploy\"; configured: test, clippy");
        assert_eq!(f.host.ran.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn run_check_asks_once_per_check_and_shows_the_command() {
        let f = fixture(false);
        assert!(matches!(f.gw.call(&me(), "run_check", json!({"id":"test"})), Err(ToolError::NotApproved(_))));
        assert_eq!(f.host.ran.load(Ordering::SeqCst), 0, "declined: nothing ran");
        assert_eq!(f.ap.asked.lock().unwrap()[0], ("run_check".to_string(), Some("test".to_string()), "$ npm test".to_string()));

        f.ap.answer.store(true, Ordering::SeqCst);
        f.gw.call(&me(), "run_check", json!({"id":"test"})).unwrap();
        f.gw.call(&me(), "run_check", json!({"id":"test"})).unwrap();
        assert_eq!(f.ap.asked.lock().unwrap().len(), 2, "one decline, one approval; the rerun reuses it");
        // Another check is another approval, and the prompt names its directory.
        f.gw.call(&me(), "run_check", json!({"id":"clippy"})).unwrap();
        assert_eq!(f.ap.asked.lock().unwrap()[2], ("run_check".to_string(), Some("clippy".to_string()), "$ cargo clippy --workspace\n(in crates)".to_string()));
        assert_eq!(f.host.ran.load(Ordering::SeqCst), 3);

        // Never from an unattended session, approved or not.
        assert!(matches!(f.gw.call(&Session::unattended("schedule"), "run_check", json!({"id":"test"})), Err(ToolError::Refused(_))));
        assert_eq!(f.host.ran.load(Ordering::SeqCst), 3);
        // Read-only tools never ask.
        f.gw.call(&Session::unattended("schedule"), "list_checks", json!({})).unwrap();
        f.gw.call(&me(), "read_diagnostics", json!({})).unwrap();
        assert_eq!(f.ap.asked.lock().unwrap().len(), 3);

        // Every run is in the audit log, with the check id as the device.
        let log = f.gw.audit_log(100);
        let runs: Vec<_> = log.iter().filter(|r| r.tool == "run_check" && r.status == "ok").collect();
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[2].device.as_deref(), Some("clippy"));
        assert!(log.iter().any(|r| r.tool == "run_check" && r.decision == "approval_denied"));
    }

    #[test]
    fn results_pass_the_privacy_firewall() {
        let f = fixture(true);
        let r = f.gw.call(&me(), "run_check", json!({"id":"test"})).unwrap();
        assert_eq!((r["status"].as_str(), r["exit_code"].as_i64(), r["command"].as_str()), (Some("failed"), Some(1), Some("run test")));
        assert!(r.get("internal").is_none(), "only the documented fields leave");
        // Hidden: the .env diagnostic and the one outside the project. Errors first.
        let d = r["diagnostics"].as_array().unwrap();
        assert_eq!(d.iter().map(|x| x["file"].as_str().unwrap_or("-")).collect::<Vec<_>>(), ["src/b.ts", "-", "src/a.ts"]);
        assert_eq!(r["diagnostics_hidden_by_privacy_policy"], json!(2));
        let text = r.to_string();
        assert!(!text.contains("hunter2secret") && !text.contains("sk-proj-abcdefghijklmnop"), "{text}");
        assert!(r["output_tail"].as_str().unwrap().contains("[REDACTED:") && r["output_tail"].as_str().unwrap().contains("FAILED"));
        assert!(d[0]["message"].as_str().unwrap().starts_with("wrong "));

        // max_diagnostics keeps the errors.
        let r = f.gw.call(&me(), "run_check", json!({"id":"test","max_diagnostics":1})).unwrap();
        assert_eq!(r["diagnostics"].as_array().unwrap().len(), 1);
        assert_eq!((r["diagnostics"][0]["severity"].as_str(), r["diagnostics_omitted"].as_u64()), (Some("error"), Some(2)));
    }

    #[test]
    fn list_and_read() {
        let f = fixture(true);
        let l = f.gw.call(&me(), "list_checks", json!({})).unwrap();
        assert_eq!(l["checks"].as_array().unwrap().len(), 2);
        assert_eq!(l["checks"][1], json!({"id":"clippy","label":"cargo clippy --workspace","command":"cargo clippy --workspace","cwd":"crates","timeout_secs":600,"running":false,"last":null}));

        let r = f.gw.call(&me(), "read_diagnostics", json!({})).unwrap();
        assert_eq!(r, json!({"results":[],"running":[],"not_run":["test","clippy"],"all_passed":false}));

        f.gw.call(&me(), "run_check", json!({"id":"test"})).unwrap();
        f.host.results.lock().unwrap().push(result("clippy", "passed", json!([]), "ok\n"));
        // A result of a check that was removed from the config is not reported.
        f.host.results.lock().unwrap().push(result("gone", "failed", json!([]), ""));

        let l = f.gw.call(&me(), "list_checks", json!({})).unwrap();
        assert_eq!(l["checks"][0]["last"], json!({"status":"failed","exit_code":1,"duration_ms":12,"finished_ms":1012,"errors":0,"warnings":0}));

        let r = f.gw.call(&me(), "read_diagnostics", json!({})).unwrap();
        assert_eq!(r["results"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect::<Vec<_>>(), ["test", "clippy"]);
        assert_eq!((r["all_passed"].as_bool(), r["not_run"].as_array().unwrap().len()), (Some(false), 0));
        assert!(r["results"][0].get("output_tail").is_none(), "output only on request");
        assert_eq!(r["results"][0]["diagnostics_hidden_by_privacy_policy"], json!(2));

        let one = f.gw.call(&me(), "read_diagnostics", json!({"id":"clippy","include_output":true})).unwrap();
        assert_eq!(one["results"].as_array().unwrap().len(), 1);
        assert_eq!((one["results"][0]["output_tail"].as_str(), one["all_passed"].as_bool()), (Some("ok\n"), Some(true)));
        assert!(f.gw.call(&me(), "read_diagnostics", json!({"id":"nope"})).is_err());

        // No checks configured.
        f.host.checks.lock().unwrap().clear();
        assert_eq!(f.gw.call(&me(), "list_checks", json!({})).unwrap(), json!({"checks":[]}));
        assert!(f.gw.call(&me(), "run_check", json!({"id":"test"})).unwrap_err().to_string().contains("no checks"));
    }

    /// The real runner behind the tools: the contract between `mn_checks::CheckResult`
    /// (as JSON) and what the tools pass on.
    #[cfg(unix)]
    mod with_the_real_runner {
        use super::*;
        use mn_checks::Runner;
        use mn_config::Check;

        struct Real {
            root: PathBuf,
            checks: Vec<Check>,
            runner: Runner,
        }
        impl ProjectAccess for Real {
            fn project_root(&self) -> Result<PathBuf, String> {
                Ok(self.root.clone())
            }
            fn privacy_policy(&self) -> Result<Policy, String> {
                Ok(Policy::default())
            }
        }
        impl ChecksHost for Real {
            fn checks(&self) -> Result<Vec<CheckInfo>, String> {
                Ok(self.checks.iter().map(|c| CheckInfo { id: c.id.clone(), label: c.title().into(), command: c.command.clone(), cwd: c.dir().into(), timeout_secs: c.timeout().as_secs() }).collect())
            }
            fn run_check(&self, id: &str) -> Result<Value, String> {
                let c = self.checks.iter().find(|c| c.id == id).ok_or("unknown")?;
                let env: Vec<_> = std::env::vars_os().filter(|(k, _)| k == "PATH").collect();
                let r = self.runner.run(&self.root, c, &env, &|_| {}).map_err(|e| e.to_string())?;
                serde_json::to_value(r).map_err(|e| e.to_string())
            }
            fn check_results(&self) -> Result<Vec<Value>, String> {
                Ok(self.runner.results().iter().map(|r| serde_json::to_value(r).unwrap()).collect())
            }
            fn checks_running(&self) -> Result<Vec<String>, String> {
                Ok(self.runner.running().into_iter().map(|r| r.id).collect())
            }
        }

        #[test]
        fn run_list_and_read_agree() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            // What `cargo check` prints for one error and one warning, and a failing exit code.
            let script = "printf '%s\\n' 'error[E0425]: cannot find value `x` in this scope' ' --> src/main.rs:4:13' '' 'warning: unused variable: `y`' ' --> src/main.rs:2:9' 'error: could not compile `demo` (bin \"demo\") due to 1 previous error' >&2; exit 101";
            let host = Arc::new(Real {
                root: dir.path().to_path_buf(),
                checks: vec![Check::new("cargo-check", script), Check::new("ok", "echo fine"), Check { timeout_secs: Some(1), ..Check::new("slow", "sleep 20") }],
                runner: Runner::new(),
            });
            let ap = Arc::new(Prompt::default());
            ap.answer.store(true, Ordering::SeqCst);
            let gw = Gateway::new(ap);
            gw.set_project(Some(dir.path().to_path_buf()));
            register(&gw, host);

            let r = gw.call(&me(), "run_check", json!({"id":"cargo-check"})).unwrap();
            assert_eq!((r["status"].as_str(), r["exit_code"].as_i64(), r["errors"].as_u64(), r["warnings"].as_u64()), (Some("failed"), Some(101), Some(1), Some(1)));
            assert_eq!(r["diagnostics"][0], json!({"severity":"error","message":"cannot find value `x` in this scope","file":"src/main.rs","line":4,"column":13}));
            assert_eq!(r["diagnostics"][1]["severity"], json!("warning"));
            assert!(r["output_tail"].as_str().unwrap().contains("could not compile"));
            assert!(r["duration_ms"].is_u64() && r["finished_ms"].as_u64() >= r["started_ms"].as_u64());

            let ok = gw.call(&me(), "run_check", json!({"id":"ok"})).unwrap();
            assert_eq!((ok["status"].as_str(), ok["exit_code"].as_i64(), ok["output_tail"].as_str()), (Some("passed"), Some(0), Some("fine")));
            let slow = gw.call(&me(), "run_check", json!({"id":"slow"})).unwrap();
            assert_eq!(slow["status"], json!("timed_out"));
            assert!(slow["error"].as_str().unwrap().contains("timeout"));

            let l = gw.call(&me(), "list_checks", json!({})).unwrap();
            assert_eq!(l["checks"][0]["last"]["status"], json!("failed"));
            assert_eq!((l["checks"][0]["last"]["errors"].as_u64(), l["checks"][1]["last"]["status"].as_str()), (Some(1), Some("passed")));
            assert_eq!(l["checks"][2]["timeout_secs"], json!(1));

            let d = gw.call(&me(), "read_diagnostics", json!({})).unwrap();
            assert_eq!(d["results"].as_array().unwrap().iter().map(|x| x["status"].as_str().unwrap()).collect::<Vec<_>>(), ["failed", "passed", "timed_out"]);
            assert_eq!((d["all_passed"].as_bool(), d["results"][0]["diagnostics"].as_array().unwrap().len()), (Some(false), 2));
            let one = gw.call(&me(), "read_diagnostics", json!({"id":"ok"})).unwrap();
            assert_eq!(one["all_passed"], json!(true));
        }
    }

    #[test]
    fn long_output_is_cut_at_a_line() {
        let text: String = (0..2000).map(|i| format!("line {i}\n")).collect();
        let r = sanitize(&result("x", "passed", json!([]), &text), &Policy::default(), 10, true);
        let t = r["output_tail"].as_str().unwrap();
        assert!(t.len() <= MAX_TAIL_BYTES && t.starts_with("line ") && t.ends_with("line 1999\n"));
        assert_eq!(r["output_truncated"], json!(true));
    }
}
