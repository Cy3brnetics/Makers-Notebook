//! Plugins that develop over time (docs/cad-design.md §8, on top of ADR 0026).
//!
//! - [`propose`]: Blade writes a new plugin from the hard-coded scaffold plus
//!   its own `main.js` and `tests.js`. It lands like any new plugin:
//!   quarantined until the user approves it. Nothing here approves.
//! - [`run_tests`]: the per-plugin harness. `tests.js` runs in the same
//!   QuickJS sandbox with an in-memory host; network and AI are never
//!   granted to tests.
//! - [`Evolve`]: versioned history with rollback, improvement proposals
//!   (a diff plus the test results, applied only by the user, refused when
//!   tests fail or capabilities widen without the user ticking them), local
//!   usage signals, and the "find one small thing" suggestion finders.

use crate::discover;
use crate::manifest::{self, safe_rel, NET_PREFIX};
use crate::runtime::{AiRequest, Caps, FsEntry, Host, HttpRequest, HttpResponse, Runtime, UiAction, TOOL_TIMEOUT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

pub const TESTS_FILE: &str = "tests.js";
const MAX_CHANGED_FILES: usize = 50;
const MAX_FILE_TEXT: usize = 512 * 1024;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ------------------------------------------------------------------ tests

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TestResult {
    pub name: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TestReport {
    /// The harness ran (false: no tests.js, or it could not start).
    pub ran: bool,
    pub passed: usize,
    pub failed: usize,
    pub results: Vec<TestResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Content hash of the plugin the tests ran against.
    #[serde(default)]
    pub hash: String,
}

impl TestReport {
    /// Every test passed and there was at least one.
    pub fn green(&self) -> bool {
        self.ran && self.error.is_none() && self.failed == 0 && self.passed > 0
    }
}

const HARNESS_HEAD: &str = r#"
var __mn_tests = [];
function test(name, fn) { __mn_tests.push([String(name), fn]); }
function assert(c, msg) { if (!c) throw new Error(msg || "assertion failed"); }
function assertEqual(a, b, msg) {
  var x = JSON.stringify(a), y = JSON.stringify(b);
  if (x !== y) throw new Error((msg ? msg + ": " : "") + "expected " + y + ", got " + x);
}
"#;

const HARNESS_TAIL: &str = r#"
function __mn_run_tests() {
  var out = [];
  for (var i = 0; i < __mn_tests.length; i++) {
    var t = __mn_tests[i];
    try { t[1](); out.push({ name: t[0], ok: true }); }
    catch (e) { out.push({ name: t[0], ok: false, error: String((e && e.message) || e) }); }
  }
  return out;
}
"#;

/// The host tests run against: fixture files under `tests/fixtures/`,
/// writes and storage in memory, no network, no AI, no inventory.
#[derive(Default)]
struct TestHost {
    files: BTreeMap<String, String>,
    written: Mutex<BTreeMap<String, String>>,
    store: Mutex<BTreeMap<String, Value>>,
}

impl Host for TestHost {
    fn fs_read(&self, path: &str) -> Result<String, String> {
        if let Some(t) = self.written.lock().unwrap().get(path) {
            return Ok(t.clone());
        }
        self.files.get(path).cloned().ok_or_else(|| format!("{path}: not found (tests see tests/fixtures/ only)"))
    }
    fn fs_list(&self, dir: &str) -> Result<Vec<FsEntry>, String> {
        let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        Ok(self
            .files
            .iter()
            .filter(|(p, _)| p.starts_with(&prefix) && !p[prefix.len()..].contains('/'))
            .map(|(p, t)| FsEntry { name: p[prefix.len()..].to_string(), path: p.clone(), dir: false, size: t.len() as u64 })
            .collect())
    }
    fn fs_write(&self, path: &str, text: &str) -> Result<(), String> {
        self.written.lock().unwrap().insert(path.to_string(), text.to_string());
        Ok(())
    }
    fn http_fetch(&self, _: HttpRequest) -> Result<HttpResponse, String> {
        Err("network is off in plugin tests".into())
    }
    fn ai_complete(&self, _: AiRequest) -> Result<String, String> {
        Err("AI is off in plugin tests".into())
    }
    fn inventory_search(&self, _: &str) -> Result<Value, String> {
        Ok(json!([]))
    }
    fn inventory_part(&self, sku: &str) -> Result<Value, String> {
        Err(format!("{sku}: no inventory in tests"))
    }
    fn serial_tail(&self, _: usize) -> Vec<String> {
        Vec::new()
    }
    fn ui(&self, _: UiAction) {}
    fn storage_get(&self, key: &str) -> Option<Value> {
        self.store.lock().unwrap().get(key).cloned()
    }
    fn storage_set(&self, key: &str, value: Value) -> Result<(), String> {
        self.store.lock().unwrap().insert(key.to_string(), value);
        Ok(())
    }
    fn project_root_name(&self) -> String {
        "test-project".into()
    }
    fn project_config(&self) -> Value {
        json!({})
    }
    fn log(&self, _: &str) {}
}

/// Run a plugin's `tests.js` against its `main.js` in the sandbox.
pub fn run_tests(dir: &Path) -> TestReport {
    let hash = discover::hash(dir).unwrap_or_default();
    let Ok(tests) = std::fs::read_to_string(dir.join(TESTS_FILE)) else {
        return TestReport { ran: false, error: Some(format!("no {TESTS_FILE}: Blade plugins ship their own tests")), hash, ..Default::default() };
    };
    let main = std::fs::read_to_string(dir.join("main.js")).unwrap_or_default();
    let caps: Vec<String> = manifest::load(dir).map(|m| m.capabilities).unwrap_or_default().into_iter().filter(|c| !c.starts_with(NET_PREFIX) && c != "cap:ai").collect();
    let mut host = TestHost::default();
    let fixtures = dir.join("tests").join("fixtures");
    for rel in discover::files(&fixtures).unwrap_or_default() {
        if let Ok(t) = std::fs::read_to_string(fixtures.join(&rel)) {
            host.files.insert(rel, t);
        }
    }
    let src = format!("{HARNESS_HEAD}\n{main}\n;\n{tests}\n;\n{HARNESS_TAIL}");
    let rt = Runtime::start("test", Some(src), Caps::new(&caps), Arc::new(host));
    match rt.call("__mn_run_tests", &Value::Null, TOOL_TIMEOUT) {
        Ok(v) => {
            let results: Vec<TestResult> = serde_json::from_value(v).unwrap_or_default();
            let passed = results.iter().filter(|r| r.ok).count();
            TestReport { ran: true, passed, failed: results.len() - passed, results, error: None, hash }
        }
        Err(e) => TestReport { ran: true, error: Some(e), hash, ..Default::default() },
    }
}

// ------------------------------------------------------------------ propose

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BladeTool {
    pub name: String,
    pub description: String,
    #[serde(rename = "fn")]
    pub func: String,
    #[serde(default)]
    pub input_schema: Option<Value>,
}

/// What Blade fills in; the manifest itself is built by code from the scaffold.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BladeSpec {
    pub id: String,
    pub name: String,
    pub description: String,
    /// column | command | statusbar | tool (the scaffold kinds).
    pub kind: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub main_js: String,
    pub tests_js: String,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub tool: Option<BladeTool>,
}

/// Write a new plugin into `dest` (which must not exist). It is not
/// approved: discovery finds it quarantined, like any new plugin.
pub fn propose(dest: &Path, spec: &BladeSpec) -> Result<Vec<String>, String> {
    if spec.tests_js.trim().is_empty() {
        return Err("Blade plugins ship their own tests: tests_js is empty (use test(name, fn), assert, assertEqual)".into());
    }
    if spec.main_js.len() > MAX_FILE_TEXT || spec.tests_js.len() > MAX_FILE_TEXT {
        return Err("main.js and tests.js are limited to 512 KiB each".into());
    }
    crate::scaffold::scaffold(dest, &spec.id, &spec.name, &spec.kind)?;
    let finish = || -> Result<Vec<String>, String> {
        let mpath = dest.join(manifest::MANIFEST);
        let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&mpath).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if !spec.description.trim().is_empty() {
            m["description"] = json!(spec.description.trim());
        }
        let mut caps: Vec<String> = m["capabilities"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default();
        for c in &spec.capabilities {
            if !caps.contains(c) {
                caps.push(c.clone());
            }
        }
        m["capabilities"] = json!(caps);
        if spec.kind == "tool" {
            if let Some(t) = &spec.tool {
                m["contributes"]["tools"] = json!([{ "name": t.name, "description": t.description, "fn": t.func, "input_schema": t.input_schema.clone().unwrap_or_else(|| json!({ "type": "object", "properties": {} })) }]);
            }
        }
        std::fs::write(&mpath, serde_json::to_string_pretty(&m).map_err(|e| e.to_string())? + "\n").map_err(|e| e.to_string())?;
        std::fs::write(dest.join("main.js"), &spec.main_js).map_err(|e| e.to_string())?;
        std::fs::write(dest.join(TESTS_FILE), &spec.tests_js).map_err(|e| e.to_string())?;
        let readme = spec.readme.clone().unwrap_or_else(|| {
            format!("# {}\n\n{}\n\nWritten by Blade (AI). It starts quarantined: review the files, the capabilities and the test results in Plugins before approving.\n", spec.name.trim(), spec.description.trim())
        });
        std::fs::write(dest.join("README.md"), readme).map_err(|e| e.to_string())?;
        let errors = manifest::validate(dest);
        if !errors.is_empty() {
            return Err(errors.iter().map(|e| format!("{}: {}", e.path, e.message)).collect::<Vec<_>>().join("; "));
        }
        discover::files(dest)
    };
    finish().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dest);
    })
}

// ------------------------------------------------------------------ store

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Authorship {
    /// "ai" or "manual".
    pub origin: String,
    /// Agent id (or the person's name).
    pub actor: String,
    /// The agent's provenance spec, to sign the files as that agent when the user applies a change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<Value>,
}

impl Authorship {
    pub fn human(name: &str) -> Self {
        Self { origin: "manual".into(), actor: name.into(), spec: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VersionMeta {
    pub version: u32,
    pub hash: String,
    pub at_ms: u64,
    pub origin: String,
    pub actor: String,
    pub summary: String,
    #[serde(default)]
    pub proposal: Option<u32>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Pending,
    Applied,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    pub number: u32,
    pub id: String,
    pub summary: String,
    pub base_hash: String,
    /// Path → new text (None: delete).
    pub files: BTreeMap<String, Option<String>>,
    pub diff: String,
    pub tests: TestReport,
    pub widened_caps: Vec<String>,
    pub state: ProposalState,
    pub author: Authorship,
    pub at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommandUsage {
    pub calls: u64,
    pub errors: u64,
    pub up: u64,
    pub down: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    #[serde(default)]
    pub commands: BTreeMap<String, CommandUsage>,
    /// Suggest an improvement every N days (None: only when asked).
    #[serde(default)]
    pub schedule_days: Option<u32>,
    #[serde(default)]
    pub last_suggest_ms: Option<u64>,
    #[serde(default)]
    pub pending: Option<Suggestion>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    /// failing_test | error | disliked | no_tests | untested_function | todo | none
    pub kind: String,
    pub target: String,
    pub detail: String,
    /// The fixed instruction a model gets: the same whichever model runs it.
    pub prompt: String,
}

/// History, proposals and usage for plugins, under `<app data>/plugins/evolve`
/// (never inside a project, so a cloned repo cannot fake its own history).
pub struct Evolve {
    root: PathBuf,
    lock: Mutex<()>,
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
}

fn copy_tree(from: &Path, to: &Path) -> Result<Vec<String>, String> {
    let files = discover::files(from)?;
    for rel in &files {
        let dst = to.join(rel);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::copy(from.join(rel), &dst).map_err(|e| format!("{rel}: {e}"))?;
    }
    Ok(files)
}

fn change_path_ok(p: &str) -> bool {
    safe_rel(p) && !p.split('/').any(|c| c.starts_with('.') || c.is_empty())
}

fn caps_of(dir: &Path) -> Vec<String> {
    manifest::load(dir).map(|m| m.capabilities).unwrap_or_default()
}

impl Evolve {
    pub fn new(data_dir: &Path) -> Self {
        Self { root: data_dir.join("plugins").join("evolve"), lock: Mutex::new(()) }
    }

    fn hist_dir(&self, id: &str) -> PathBuf {
        self.root.join("history").join(id)
    }
    fn prop_dir(&self, id: &str) -> PathBuf {
        self.root.join("proposals").join(id)
    }
    fn usage_file(&self, id: &str) -> PathBuf {
        self.root.join("usage").join(format!("{id}.json"))
    }

    // ---- history

    pub fn history(&self, id: &str) -> Vec<VersionMeta> {
        let Ok(rd) = std::fs::read_dir(self.hist_dir(id)) else { return Vec::new() };
        let mut out: Vec<VersionMeta> = rd.flatten().filter_map(|e| std::fs::read_to_string(e.path().join("meta.json")).ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect();
        out.sort_by_key(|v| v.version);
        out
    }

    /// Snapshot the plugin folder as a new version.
    pub fn record_version(&self, id: &str, dir: &Path, author: &Authorship, summary: &str, proposal: Option<u32>) -> Result<VersionMeta, String> {
        let _g = self.lock.lock().unwrap();
        let version = self.history(id).last().map(|v| v.version + 1).unwrap_or(1);
        let vdir = self.hist_dir(id).join(format!("v{version:04}"));
        let files = copy_tree(dir, &vdir.join("files"))?;
        let meta = VersionMeta { version, hash: discover::hash(dir)?, at_ms: now_ms(), origin: author.origin.clone(), actor: author.actor.clone(), summary: summary.chars().take(300).collect(), proposal, files };
        write_json(&vdir.join("meta.json"), &meta)?;
        Ok(meta)
    }

    /// The first recorded version was written by an AI (plugin_propose).
    pub fn authored_by_blade(&self, id: &str) -> bool {
        self.history(id).first().is_some_and(|v| v.origin == "ai")
    }

    /// Put a recorded version's files back (exactly: files added since are removed) and record that as a new version.
    pub fn rollback(&self, id: &str, version: u32, dir: &Path, who: &str) -> Result<VersionMeta, String> {
        let v = self.history(id).into_iter().find(|v| v.version == version).ok_or_else(|| format!("{id} has no version {version}"))?;
        let snap = self.hist_dir(id).join(format!("v{version:04}")).join("files");
        if !dir.join(manifest::MANIFEST).is_file() {
            return Err("the plugin folder is missing".into());
        }
        for rel in discover::files(dir)? {
            std::fs::remove_file(dir.join(&rel)).map_err(|e| format!("{rel}: {e}"))?;
        }
        copy_tree(&snap, dir)?;
        self.record_version(id, dir, &Authorship::human(who), &format!("rolled back to version {}", v.version), None)
    }

    // ---- proposals

    pub fn proposals(&self, id: &str) -> Vec<Proposal> {
        let Ok(rd) = std::fs::read_dir(self.prop_dir(id)) else { return Vec::new() };
        let mut out: Vec<Proposal> = rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| std::fs::read_to_string(e.path()).ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect();
        out.sort_by_key(|p| p.number);
        out
    }

    fn save_proposal(&self, p: &Proposal) -> Result<(), String> {
        write_json(&self.prop_dir(&p.id).join(format!("{:04}.json", p.number)), p)
    }

    /// A reviewable change to a plugin Blade wrote: applied to a scratch copy,
    /// validated, tested and diffed. The plugin itself is untouched.
    pub fn propose_change(&self, id: &str, dir: &Path, files: BTreeMap<String, Option<String>>, summary: &str, author: &Authorship) -> Result<Proposal, String> {
        if !self.authored_by_blade(id) {
            return Err(format!("{id} was not written by Blade; plugin_improve changes only plugins made with plugin_propose (edit others in dev mode)"));
        }
        if files.is_empty() || files.len() > MAX_CHANGED_FILES {
            return Err(format!("give 1 to {MAX_CHANGED_FILES} files"));
        }
        for (p, t) in &files {
            if !change_path_ok(p) {
                return Err(format!("{p}: changes stay inside the plugin folder (relative paths, no hidden files)"));
            }
            if t.as_ref().is_some_and(|t| t.len() > MAX_FILE_TEXT) {
                return Err(format!("{p}: larger than 512 KiB"));
            }
        }
        let base_hash = discover::hash(dir)?;
        // The folder name must match the id for validation.
        let scratch_root = self.root.join("tmp").join(format!("{}-{}", now_ms(), std::process::id()));
        let scratch = scratch_root.join(id);
        let result = (|| {
            copy_tree(dir, &scratch)?;
            let mut diff = String::new();
            for (p, t) in &files {
                let old = std::fs::read_to_string(dir.join(p)).unwrap_or_default();
                let new = t.clone().unwrap_or_default();
                let target = scratch.join(p);
                match t {
                    Some(text) => {
                        if let Some(d) = target.parent() {
                            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                        }
                        std::fs::write(&target, text).map_err(|e| e.to_string())?;
                    }
                    None => {
                        let _ = std::fs::remove_file(&target);
                    }
                }
                let d = similar::TextDiff::from_lines(&old, &new);
                diff += &d.unified_diff().context_radius(2).header(&format!("a/{p}"), &format!("b/{p}")).to_string();
            }
            let errors = manifest::validate(&scratch);
            if !errors.is_empty() {
                return Err(format!("the changed plugin is invalid: {}", errors.iter().map(|e| format!("{}: {}", e.path, e.message)).collect::<Vec<_>>().join("; ")));
            }
            let old_caps = caps_of(dir);
            let widened_caps: Vec<String> = caps_of(&scratch).into_iter().filter(|c| !old_caps.contains(c)).collect();
            let tests = run_tests(&scratch);
            let number = self.proposals(id).last().map(|p| p.number + 1).unwrap_or(1);
            let p = Proposal { number, id: id.into(), summary: summary.chars().take(300).collect(), base_hash, files: files.clone(), diff, tests, widened_caps, state: ProposalState::Pending, author: author.clone(), at_ms: now_ms() };
            self.save_proposal(&p)?;
            Ok(p)
        })();
        let _ = std::fs::remove_dir_all(&scratch_root);
        result
    }

    /// Apply a pending proposal (a user action: no agent tool calls this).
    pub fn apply_proposal(&self, id: &str, number: u32, dir: &Path, allow_new_caps: bool) -> Result<Proposal, String> {
        let mut p = self.proposals(id).into_iter().find(|p| p.number == number).ok_or_else(|| format!("{id} has no proposal {number}"))?;
        if p.state != ProposalState::Pending {
            return Err(format!("proposal {number} was already {}", if p.state == ProposalState::Applied { "applied" } else { "rejected" }));
        }
        if !p.tests.green() {
            return Err("its tests did not pass; ask Blade to fix them first".into());
        }
        if !p.widened_caps.is_empty() && !allow_new_caps {
            return Err(format!("it asks for new capabilities ({}); tick them to allow it", p.widened_caps.join(", ")));
        }
        if discover::hash(dir)? != p.base_hash {
            return Err("the plugin changed since this proposal was made; ask Blade for a fresh one".into());
        }
        for (rel, t) in &p.files {
            let target = dir.join(rel);
            match t {
                Some(text) => {
                    if let Some(d) = target.parent() {
                        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&target, text).map_err(|e| format!("{rel}: {e}"))?;
                }
                None => {
                    let _ = std::fs::remove_file(&target);
                }
            }
        }
        self.record_version(id, dir, &p.author, &p.summary, Some(number))?;
        p.state = ProposalState::Applied;
        self.save_proposal(&p)?;
        Ok(p)
    }

    pub fn reject_proposal(&self, id: &str, number: u32) -> Result<Proposal, String> {
        let mut p = self.proposals(id).into_iter().find(|p| p.number == number).ok_or_else(|| format!("{id} has no proposal {number}"))?;
        if p.state == ProposalState::Pending {
            p.state = ProposalState::Rejected;
            self.save_proposal(&p)?;
        }
        Ok(p)
    }

    // ---- usage (local only)

    pub fn usage(&self, id: &str) -> Usage {
        read_json(&self.usage_file(id))
    }

    fn update_usage(&self, id: &str, f: impl FnOnce(&mut Usage)) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let mut u = self.usage(id);
        f(&mut u);
        write_json(&self.usage_file(id), &u)
    }

    /// Count a command or tool call (and its error, if any).
    pub fn bump(&self, id: &str, command: &str, error: Option<&str>) {
        let _ = self.update_usage(id, |u| {
            let c = u.commands.entry(command.to_string()).or_default();
            c.calls += 1;
            if let Some(e) = error {
                c.errors += 1;
                c.last_error = Some(e.chars().take(400).collect());
            }
        });
    }

    pub fn feedback(&self, id: &str, command: &str, up: bool) {
        let _ = self.update_usage(id, |u| {
            let c = u.commands.entry(command.to_string()).or_default();
            if up {
                c.up += 1;
            } else {
                c.down += 1;
            }
        });
    }

    pub fn set_schedule(&self, id: &str, days: Option<u32>) -> Result<(), String> {
        self.update_usage(id, |u| u.schedule_days = days.filter(|d| *d > 0))
    }

    pub fn mark_suggested(&self, id: &str, now: u64) -> Result<(), String> {
        self.update_usage(id, |u| u.last_suggest_ms = Some(now))
    }

    pub fn set_pending(&self, id: &str, s: Option<Suggestion>) -> Result<(), String> {
        self.update_usage(id, |u| u.pending = s)
    }

    /// Plugins whose scheduled suggestion is due.
    pub fn due(&self, now: u64) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(self.root.join("usage")) else { return Vec::new() };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            let u: Usage = read_json(&p);
            if let Some(days) = u.schedule_days {
                if u.last_suggest_ms.is_none_or(|last| now.saturating_sub(last) >= days as u64 * 86_400_000) {
                    out.push(id);
                }
            }
        }
        out.sort();
        out
    }

    // ---- "find one small thing"

    /// The single most useful small improvement, by fixed priority:
    /// failing test, command errors, disliked command, no tests, untested
    /// function, TODO. The prompt is fixed text, so every model gets the same job.
    pub fn suggest(&self, id: &str, dir: &Path) -> Suggestion {
        let tests = run_tests(dir);
        let usage = self.usage(id);
        let main = std::fs::read_to_string(dir.join("main.js")).unwrap_or_default();
        let test_src = std::fs::read_to_string(dir.join(TESTS_FILE)).unwrap_or_default();
        let pick = |kind: &str, target: &str, detail: String| Suggestion { kind: kind.into(), target: target.into(), prompt: prompt_for(id, kind, &detail), detail };
        if tests.ran {
            if let Some(e) = &tests.error {
                return pick("failing_test", "tests.js", format!("the tests do not run: {e}"));
            }
            if let Some(f) = tests.results.iter().find(|r| !r.ok) {
                return pick("failing_test", &f.name, format!("test \"{}\" fails: {}", f.name, f.error.clone().unwrap_or_default()));
            }
        }
        if let Some((name, c)) = usage.commands.iter().filter(|(_, c)| c.errors > 0).max_by_key(|(_, c)| c.errors) {
            return pick("error", name, format!("{name} failed {} of {} calls; last error: {}", c.errors, c.calls, c.last_error.clone().unwrap_or_default()));
        }
        if let Some((name, c)) = usage.commands.iter().filter(|(_, c)| c.down > c.up).max_by_key(|(_, c)| c.down) {
            return pick("disliked", name, format!("the user marked {name} as not helpful {} time(s); make its output clearer or more useful", c.down));
        }
        if !tests.ran {
            return pick("no_tests", "tests.js", "the plugin has no tests.js; add tests for its functions".into());
        }
        let re = regex::Regex::new(r"(?m)^\s*function\s+([A-Za-z_$][\w$]*)\s*\(").expect("valid regex");
        for c in re.captures_iter(&main) {
            let f = &c[1];
            if !f.starts_with('_') && !test_src.contains(f) {
                return pick("untested_function", f, format!("function {f}() has no test"));
            }
        }
        for (i, line) in main.lines().enumerate() {
            if line.contains("TODO") || line.contains("FIXME") {
                return pick("todo", &format!("main.js:{}", i + 1), format!("main.js line {}: {}", i + 1, line.trim()));
            }
        }
        Suggestion { kind: "none".into(), target: String::new(), detail: "nothing small to improve right now".into(), prompt: String::new() }
    }
}

fn prompt_for(id: &str, kind: &str, detail: &str) -> String {
    format!(
        "Plugin {id}: make ONE small improvement.\nIssue ({kind}): {detail}\nRules: change as little as possible; keep the capabilities in plugin.json the same; add or update a test in tests.js that covers the change (tests use test(name, fn), assert(cond, msg) and assertEqual(actual, expected)).\nRead the files with plugin_get_files {{\"id\": \"{id}\"}}, then submit with plugin_improve {{\"id\": \"{id}\", \"summary\": \"one line\", \"files\": {{\"main.js\": \"<the whole new file>\", \"tests.js\": \"<the whole new file>\"}}}}.\nThe user reviews the diff and the test results; nothing changes until they apply it."
    )
}
