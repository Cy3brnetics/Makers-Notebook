//! Containers (`mn-containers`, `docs/containers.md` "Wiring"): the runtime,
//! Wolfi templates (preview, lint, pin, add to a project), stack detection
//! and the hardened sandbox, for the user (commands) and for models (the
//! `sandbox_run` tool).
//!
//! - Every runtime call runs off the main thread and shells out with a fixed
//!   argv (`mn-containers`). Nothing is pulled or built unless the user asks
//!   (Prepare, Build, Pin).
//! - **`sandbox_run` (AI tool, group `code`, state-changing).** Approval is
//!   once per session and profile for offline runs (the gateway's AskOnce,
//!   keyed by the profile) and on **every** call with `allow_network` (asked
//!   from the handler). The output is cleaned like `run_check` (secrets
//!   masked). What the command changed in the copy is **staged in the AI
//!   sandbox** for review (the existing merge flow) and never written to the
//!   project; applying a staged file is signed as the agent that ran it.
//! - Templates are added to a project through a plan (diff) and the normal
//!   write path; the files are re-rendered here, never taken from the webview.

use crate::ai::sandbox::{Sandbox, StagedOrigin};
use crate::{AppState, CmdResult};
use mn_containers::sandbox::workdir::ChangeKind;
use mn_containers::sandbox::{RunOptions, SandboxProfile, SandboxRequest, SandboxResult, SandboxStack};
use mn_containers::templates::{Pins, TemplateParams};
use mn_containers::{RuntimeStatus, TemplateId};
use mn_mcp::{ApprovalRequest, Gateway, Safety, ToolError, ToolSpec};
use mn_privacy::Policy;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub const TOOL: &str = "sandbox_run";
const MAX_TIMEOUT: u32 = 1800;
/// Output the model sees per stream (head and tail kept).
const MODEL_OUTPUT: usize = 12 * 1024;
const RUNTIME_CACHE: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct ContainersState {
    runtime: Mutex<Option<(Instant, RuntimeStatus)>>,
}

impl ContainersState {
    /// docker/podman detection, cached briefly (the UI polls it).
    pub fn runtime(&self, fresh: bool) -> RuntimeStatus {
        if !fresh {
            if let Some((at, st)) = self.runtime.lock().unwrap().as_ref() {
                if at.elapsed() < RUNTIME_CACHE {
                    return st.clone();
                }
            }
        }
        let st = mn_containers::detect_runtime();
        *self.runtime.lock().unwrap() = Some((Instant::now(), st.clone()));
        st
    }

    fn ready(&self) -> Result<mn_containers::Runtime, String> {
        match self.runtime(false) {
            RuntimeStatus::Ready(r) => Ok(r),
            other => Err(other.explanation().unwrap_or_else(|| "no container runtime".into())),
        }
    }
}

// ------------------------------------------------------------------ tool args

/// The `sandbox_run` call, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolArgs {
    pub command: Vec<String>,
    /// `auto` or a stack.
    pub profile: String,
    pub allow_network: bool,
    pub timeout_secs: Option<u32>,
    pub workdir: Option<String>,
    pub env: BTreeMap<String, String>,
}

pub fn tool_schema() -> Value {
    json!({
        "type": "object",
        "required": ["command"],
        "additionalProperties": false,
        "properties": {
            "command": { "type": "array", "minItems": 1, "maxItems": 256, "items": { "type": "string", "maxLength": 32768 }, "description": "argv, run verbatim in the container (no shell on the host; use [\"sh\",\"-c\",\"...\"] for one inside it)" },
            "profile": { "type": "string", "enum": ["auto", "base", "python", "node", "rust", "go"], "description": "Toolchain image; auto picks the project's stack (default)" },
            "allow_network": { "type": "boolean", "description": "Default false. true asks the user on every call" },
            "timeout_secs": { "type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT, "description": "Kill the command after this many seconds (default: the profile's)" },
            "workdir": { "type": "string", "maxLength": 512, "description": "Project subfolder to run in" },
            "env": { "type": "object", "additionalProperties": { "type": "string", "maxLength": 8192 }, "description": "Extra environment variables (never secrets)" }
        }
    })
}

pub fn parse_args(a: &Value) -> Result<ToolArgs, String> {
    let command: Vec<String> = a.get("command").and_then(Value::as_array).ok_or("command is required: a list of strings (argv)")?.iter().map(|x| x.as_str().map(str::to_string).ok_or("command must be a list of strings")).collect::<Result<_, _>>()?;
    if command.is_empty() || command.len() > 256 {
        return Err("command must have 1 to 256 arguments".into());
    }
    let profile = a.get("profile").and_then(Value::as_str).unwrap_or("auto").to_string();
    if profile != "auto" && SandboxStack::parse(&profile).is_none() {
        return Err(format!("profile must be auto, base, python, node, rust or go (not {profile})"));
    }
    let timeout_secs = match a.get("timeout_secs") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|n| (1..=u64::from(MAX_TIMEOUT)).contains(n)).ok_or(format!("timeout_secs must be 1 to {MAX_TIMEOUT}"))? as u32),
    };
    let workdir = a.get("workdir").and_then(Value::as_str).map(|w| w.trim().trim_matches('/').to_string()).filter(|w| !w.is_empty());
    let env: BTreeMap<String, String> = match a.get("env") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(m)) => m.iter().map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())).ok_or(format!("env.{k} must be a string"))).collect::<Result<_, _>>()?,
        Some(_) => return Err("env must be an object of strings".into()),
    };
    Ok(ToolArgs { command, profile, allow_network: a.get("allow_network").and_then(Value::as_bool).unwrap_or(false), timeout_secs, workdir, env })
}

/// The profile for a call (`auto`: the project's stack), with the timeout applied.
pub fn profile_for(root: &Path, t: &ToolArgs) -> SandboxProfile {
    let mut p = match SandboxStack::parse(&t.profile) {
        Some(s) => SandboxProfile::for_stack(s),
        None => SandboxProfile::auto(root),
    };
    if let Some(s) = t.timeout_secs {
        p.limits.timeout_secs = s.min(MAX_TIMEOUT);
    }
    p
}

fn shell_words(argv: &[String]) -> String {
    argv.iter().map(|a| if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@+,".contains(c)) { a.clone() } else { format!("'{}'", a.replace('\'', "'\\''")) }).collect::<Vec<_>>().join(" ")
}

/// `$ <argv> (sandbox: <profile>, network off, <n> s)`.
pub fn describe(t: &ToolArgs, profile: &SandboxProfile) -> String {
    let argv = shell_words(&t.command);
    let argv = if argv.chars().count() > 400 { format!("{}…", argv.chars().take(400).collect::<String>()) } else { argv };
    let name = if t.profile == "auto" { format!("auto → {}", profile.stack.as_str()) } else { t.profile.clone() };
    format!("$ {argv} (sandbox: {name}, network {}, {} s){}", if t.allow_network { "ON" } else { "off" }, profile.limits.timeout_secs, t.workdir.as_ref().map(|w| format!(" in {w}/")).unwrap_or_default())
}

pub fn request_for(root: &Path, t: &ToolArgs) -> SandboxRequest {
    let mut req = SandboxRequest::new(t.command.clone(), profile_for(root, t));
    req.allow_network = t.allow_network;
    req.workdir = t.workdir.clone();
    req.env = t.env.clone();
    req
}

// ------------------------------------------------------------------ results

fn head_tail(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_string(), false);
    }
    let head_len = max / 4;
    let mut a = head_len;
    while !text.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = text.len() - (max - head_len);
    while !text.is_char_boundary(b) {
        b += 1;
    }
    (format!("{}\n… {} bytes cut …\n{}", &text[..a], b - a, &text[b..]), true)
}

/// One changed file as reported back.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangeView {
    pub path: String,
    pub kind: String,
    /// Staged in the AI sandbox for the user's review.
    pub staged: bool,
    pub note: Option<String>,
}

/// Stage what a run changed in the AI sandbox (text files the privacy
/// policy allows); the project itself is never written here.
pub fn stage_changes(sb: &Sandbox, root: &Path, policy: &Policy, r: &SandboxResult, origin: &StagedOrigin) -> Vec<ChangeView> {
    let mut out = Vec::new();
    for c in &r.files_changed {
        let kind = match c.kind {
            ChangeKind::Added => "added",
            ChangeKind::Modified => "modified",
            ChangeKind::Deleted => "deleted",
        };
        let mut v = ChangeView { path: c.path.clone(), kind: kind.into(), staged: false, note: None };
        if !policy.verdict(root, &c.path).allowed {
            v.note = Some("protected by the privacy policy: not staged and not shown".into());
        } else if c.kind == ChangeKind::Deleted {
            v.note = Some("a deletion is not applied from a sandbox run; delete it in the app if it should go".into());
        } else if c.binary {
            v.note = Some("binary: not staged (run again with the copy kept to take it)".into());
        } else if let Some(text) = &c.after_text {
            match sb.stage_from(&c.path, text, Some(origin.clone())) {
                Ok(_) => v.staged = true,
                Err(e) => v.note = Some(format!("not staged: {e}")),
            }
        } else {
            v.note = Some("too large to stage as text".into());
        }
        out.push(v);
    }
    out
}

/// What the model gets back: status, exit code, duration, the cleaned
/// output and the changes (staged for review, never applied).
pub fn model_view(r: &SandboxResult, changes: &[ChangeView]) -> Value {
    let mut red = mn_privacy::Redactor::new(0.0);
    let (stdout, cut_o) = head_tail(&red.scan(&r.stdout.text).masked, MODEL_OUTPUT);
    let (stderr, cut_e) = head_tail(&red.scan(&r.stderr.text).masked, MODEL_OUTPUT);
    let staged = changes.iter().filter(|c| c.staged).count();
    json!({
        "status": r.status,
        "exit_code": r.exit,
        "duration_ms": r.duration_ms,
        "network": r.network,
        "image": r.image,
        "stdout": stdout,
        "stderr": stderr,
        "output_truncated": cut_o || cut_e || r.stdout.truncated || r.stderr.truncated,
        "files_changed": changes,
        "changes_truncated": r.changes_truncated,
        "note": if staged > 0 { format!("{staged} changed file(s) are staged for the user's review (AI sandbox); nothing was written to the project") } else { "nothing was written to the project".to_string() },
        "notes": r.notes,
    })
}

// ------------------------------------------------------------------ the tool

/// What the tool needs from the app (fakes in tests).
pub struct ToolDeps<'a> {
    pub root: PathBuf,
    pub policy: Policy,
    /// Ask the user (approval prompt); `false` = declined.
    pub ask: &'a dyn Fn(&ApprovalRequest) -> bool,
    pub run: &'a dyn Fn(&SandboxRequest) -> Result<SandboxResult, String>,
    pub sandbox: Sandbox,
    pub origin: StagedOrigin,
}

pub fn run_tool(args: &Value, d: &ToolDeps<'_>) -> Result<Value, ToolError> {
    let t = parse_args(args).map_err(|e| ToolError::InvalidArgs(vec![e]))?;
    let req = request_for(&d.root, &t);
    req.validate().map_err(|e| ToolError::InvalidArgs(vec![e.to_string()]))?;
    if t.allow_network {
        // Network runs ask every time (offline runs were approved once per profile by the gateway).
        let ask = ApprovalRequest {
            tool: TOOL.into(),
            device: Some(req.profile.stack.as_str().into()),
            safety: Safety::StateChanging,
            origin: "sandbox".into(),
            args: args.clone(),
            summary: describe(&t, &req.profile),
            reason: Some("This sandbox run has network access: approval is asked for every such run.".into()),
        };
        if !(d.ask)(&ask) {
            return Err(ToolError::NotApproved("the user did not allow network access for this sandbox run".into()));
        }
    }
    let r = (d.run)(&req).map_err(ToolError::Failed)?;
    let mut origin = d.origin.clone();
    origin.label = Some(format!("sandbox_run: $ {}", shell_words(&t.command).chars().take(120).collect::<String>()));
    let changes = stage_changes(&d.sandbox, &d.root, &d.policy, &r, &origin);
    Ok(model_view(&r, &changes))
}

pub fn register_tools(app: &AppHandle, gw: &Gateway) {
    let a = app.clone();
    let spec = ToolSpec::new(
        TOOL,
        "Run a command (tests, a script, a build check) in a disposable, locked-down Wolfi container against a copy of the project: no network unless allow_network, read-only root, nonroot, limits and a timeout. Returns status, exit code, duration, the output and the files the command changed in the copy; those are staged for the user's review and never written to the project. Prefer run_check for the project's configured checks.",
        tool_schema(),
        Safety::StateChanging,
        move |args| {
            let st = a.state::<AppState>();
            let (root, policy) = crate::ai::policy_for(&st).map_err(ToolError::Failed)?;
            let mcp = a.state::<crate::mcp::McpState>();
            let ask = |r: &ApprovalRequest| mcp.ask(r);
            let cs = a.state::<ContainersState>();
            let run = |req: &SandboxRequest| run_sandbox(&cs, &root, req);
            let actor = crate::provenance::current_actor();
            let origin = StagedOrigin { agent: actor.as_ref().map(|x| x.spec.clone()), run: actor.and_then(|x| x.run), ..Default::default() };
            let deps = ToolDeps { root: root.clone(), policy, ask: &ask, run: &run, sandbox: Sandbox::open(&st.data_dir, &root), origin };
            run_tool(&args, &deps)
        },
    )
    .group("code")
    // Approval once per session and profile (offline runs).
    .device_arg("profile")
    .describe(move |args| {
        let t = parse_args(args).ok()?;
        let root = std::env::temp_dir();
        Some(describe(&t, &profile_for(&root, &t)))
    });
    gw.register(spec);
}

/// Run a sandbox request (the image must be prepared); used by flows' scripts too.
pub fn run_sandboxed(cs: &ContainersState, root: &Path, req: &SandboxRequest) -> Result<SandboxResult, String> {
    run_sandbox(cs, root, req)
}

fn run_sandbox(cs: &ContainersState, root: &Path, req: &SandboxRequest) -> Result<SandboxResult, String> {
    let rt = cs.ready()?;
    if !rt.image_exists(&req.profile.image) {
        return Err(format!(
            "the {} sandbox image is not built yet; ask the user to prepare it in Library > Containers > Sandbox (building needs network once)",
            req.profile.stack.as_str()
        ));
    }
    mn_containers::sandbox::run_with(root, req, &rt, &RunOptions::default()).map_err(|e| e.to_string())
}

/// Remove sandbox containers a crash left behind (app start).
pub fn cleanup_at_start(app: &AppHandle) {
    let a = app.clone();
    std::thread::Builder::new()
        .name("sandbox-cleanup".into())
        .spawn(move || {
            let cs = a.state::<ContainersState>();
            if let Ok(rt) = cs.ready() {
                match mn_containers::sandbox::cleanup_orphans(&rt) {
                    Ok(v) if !v.is_empty() => eprintln!("containers: removed {} orphaned sandbox container(s)", v.len()),
                    Ok(_) => {}
                    Err(e) => eprintln!("containers: sandbox cleanup failed: {e}"),
                }
            }
        })
        .ok();
}

// ------------------------------------------------------------------ add to project

/// One file of a template, against what is in the project.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddFile {
    pub path: String,
    /// new | changed | unchanged
    pub status: String,
    pub old: Option<String>,
    pub new: String,
}

/// The rendered files of `params` placed in `dir` (project-relative).
pub fn add_plan(root: &Path, params: &TemplateParams, pins: &Pins, dir: &str) -> Result<Vec<AddFile>, String> {
    let dir = dir.trim().trim_matches('/');
    let rendered = mn_containers::render(params, pins).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for f in rendered.files {
        let rel = if dir.is_empty() { f.path.clone() } else { format!("{dir}/{}", f.path) };
        let full = mn_project::resolve(root, &rel)?;
        let old = std::fs::read_to_string(&full).ok();
        let status = match &old {
            None => "new",
            Some(o) if *o == f.text => "unchanged",
            Some(_) => "changed",
        };
        out.push(AddFile { path: rel, status: status.into(), old, new: f.text });
    }
    Ok(out)
}

// ------------------------------------------------------------------ commands

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn root_of(app: &AppHandle) -> CmdResult<PathBuf> {
    app.state::<AppState>().root()
}

/// docker/podman: ready, not installed, or not running (with what to do).
#[tauri::command]
pub async fn containers_runtime_status(fresh: Option<bool>, app: AppHandle) -> CmdResult<RuntimeStatus> {
    blocking(move || Ok(app.state::<ContainersState>().runtime(fresh.unwrap_or(false)))).await
}

/// The open project's stacks.
#[tauri::command]
pub async fn containers_detect(app: AppHandle) -> CmdResult<mn_containers::Detection> {
    blocking(move || Ok(mn_containers::detect(&root_of(&app)?))).await
}

/// The template catalog with default params.
#[tauri::command]
pub fn containers_templates() -> Vec<mn_containers::templates::TemplateInfo> {
    mn_containers::catalog()
}

/// A pure preview of a template's files.
#[tauri::command]
pub fn containers_render(params: TemplateParams, pins: Option<Pins>) -> CmdResult<mn_containers::templates::Rendered> {
    mn_containers::render(&params, &pins.unwrap_or_default()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn containers_render_declarative(params: TemplateParams) -> CmdResult<mn_containers::templates::Rendered> {
    mn_containers::templates::render_declarative(&params).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn containers_lint(text: String) -> mn_containers::LintReport {
    mn_containers::lint(&text)
}

#[tauri::command]
pub fn containers_lint_rules() -> Vec<mn_containers::lint::Rule> {
    mn_containers::lint::rules().to_vec()
}

/// Lint every Dockerfile in the open project.
#[tauri::command]
pub async fn containers_lint_project(app: AppHandle) -> CmdResult<mn_containers::lint::ProjectLint> {
    blocking(move || Ok(mn_containers::lint_project(&root_of(&app)?))).await
}

/// Resolve digests for a project Dockerfile (network). Returns the new text
/// for review; nothing is written.
#[tauri::command]
pub async fn containers_pin(path: String, mode: Option<mn_containers::pin::PinMode>, app: AppHandle) -> CmdResult<mn_containers::pin::PinOutcome> {
    blocking(move || {
        let root = root_of(&app)?;
        let text = std::fs::read_to_string(mn_project::resolve(&root, &path)?).map_err(|e| format!("{path}: {e}"))?;
        let rt = app.state::<ContainersState>().ready()?;
        Ok(mn_containers::pin::pin_text(&rt, &text, mode.unwrap_or_default()))
    })
    .await
}

/// Pin a template preview's text (network); returns the new text.
#[tauri::command]
pub async fn containers_pin_text(text: String, mode: Option<mn_containers::pin::PinMode>, app: AppHandle) -> CmdResult<mn_containers::pin::PinOutcome> {
    blocking(move || {
        let rt = app.state::<ContainersState>().ready()?;
        Ok(mn_containers::pin::pin_text(&rt, &text, mode.unwrap_or_default()))
    })
    .await
}

/// Build an image from a project folder (long, needs network). Returns the log.
#[tauri::command]
pub async fn containers_build(dir: String, tag: String, dockerfile: Option<String>, app: AppHandle) -> CmdResult<String> {
    blocking(move || {
        let root = root_of(&app)?;
        let ctx = mn_project::resolve(&root, if dir.trim().is_empty() { "." } else { dir.trim() })?;
        let tag = tag.trim().to_ascii_lowercase();
        if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c)) {
            return Err("tag must look like name or name:version".into());
        }
        let rt = app.state::<ContainersState>().ready()?;
        let mut labels = BTreeMap::new();
        labels.insert("dev.makersnotebook.project".to_string(), root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        rt.build(&ctx, dockerfile.as_deref().unwrap_or("Dockerfile"), &tag, &labels)
    })
    .await
}

/// What adding a template to `dir` would change (new / changed / unchanged per file).
#[tauri::command]
pub async fn containers_add_plan(params: TemplateParams, pins: Option<Pins>, dir: String, app: AppHandle) -> CmdResult<Vec<AddFile>> {
    blocking(move || add_plan(&root_of(&app)?, &params, &pins.unwrap_or_default(), &dir)).await
}

/// Write the chosen files of a template (re-rendered here) through the
/// normal save path (history, index, events), signed as the user.
#[tauri::command]
pub async fn containers_add_apply(params: TemplateParams, pins: Option<Pins>, dir: String, paths: Vec<String>, app: AppHandle) -> CmdResult<Vec<String>> {
    blocking(move || {
        let root = root_of(&app)?;
        let plan = add_plan(&root, &params, &pins.unwrap_or_default(), &dir)?;
        let st = app.state::<AppState>();
        let mut written = Vec::new();
        for f in plan.into_iter().filter(|f| paths.contains(&f.path) && f.status != "unchanged") {
            let full = mn_project::resolve(&root, &f.path)?;
            if let Some(d) = full.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            crate::write_file_impl(&st, &f.path, &f.new, "utf-8", "lf")?;
            crate::provenance::sign_human_edit(&app, "containers", &f.path, f.old.as_deref().map(str::as_bytes), Some(f.new.as_bytes()));
            written.push(f.path);
        }
        Ok(written)
    })
    .await
}

#[derive(Serialize)]
pub struct ProfilesView {
    pub auto: SandboxProfile,
    pub profiles: Vec<SandboxProfile>,
    pub prepare: BTreeMap<String, Vec<Vec<String>>>,
    /// Which sandbox images are built.
    pub images: BTreeMap<String, bool>,
}

/// The project's auto profile, every profile, their prepare commands and which images exist.
#[tauri::command]
pub async fn sandbox_profiles(app: AppHandle) -> CmdResult<ProfilesView> {
    blocking(move || {
        let root = root_of(&app)?;
        let profiles: Vec<SandboxProfile> = SandboxStack::all().iter().map(|s| SandboxProfile::for_stack(*s)).collect();
        let rt = app.state::<ContainersState>().ready().ok();
        let images = profiles.iter().map(|p| (p.stack.as_str().to_string(), rt.as_ref().is_some_and(|r| r.image_exists(&p.image)))).collect();
        let prepare = profiles.iter().map(|p| (p.stack.as_str().to_string(), p.prepare_commands())).collect();
        Ok(ProfilesView { auto: SandboxProfile::auto(&root), profiles, prepare, images })
    })
    .await
}

/// Build a sandbox image (network; the UI asks first).
#[tauri::command]
pub async fn sandbox_prepare(stack: String, app: AppHandle) -> CmdResult<mn_containers::sandbox::ImageInfo> {
    blocking(move || {
        let s = SandboxStack::parse(&stack).ok_or("unknown stack")?;
        let rt = app.state::<ContainersState>().ready()?;
        mn_containers::sandbox::ensure_image(&rt, s).map_err(|e| e.to_string())
    })
    .await
}

/// A sandbox run the user started. Text changes are staged for review.
#[tauri::command]
pub async fn sandbox_run(command: Vec<String>, profile: Option<String>, allow_network: Option<bool>, timeout_secs: Option<u32>, workdir: Option<String>, app: AppHandle) -> CmdResult<Value> {
    blocking(move || {
        let st = app.state::<AppState>();
        let (root, policy) = crate::ai::policy_for(&st)?;
        let args = json!({ "command": command, "profile": profile.unwrap_or_else(|| "auto".into()), "allow_network": allow_network.unwrap_or(false), "timeout_secs": timeout_secs, "workdir": workdir });
        let t = parse_args(&args)?;
        let req = request_for(&root, &t);
        req.validate().map_err(|e| e.to_string())?;
        let r = run_sandbox(&app.state::<ContainersState>(), &root, &req)?;
        let origin = StagedOrigin { label: Some(format!("sandbox (you): $ {}", shell_words(&t.command).chars().take(120).collect::<String>())), ..Default::default() };
        let changes = stage_changes(&Sandbox::open(&st.data_dir, &root), &root, &policy, &r, &origin);
        let mut v = model_view(&r, &changes);
        v["argv"] = json!(r.argv);
        v["copied"] = json!(r.copied);
        Ok(v)
    })
    .await
}

/// Remove sandbox containers past their deadline (also done at app start).
#[tauri::command]
pub async fn sandbox_cleanup(app: AppHandle) -> CmdResult<Vec<String>> {
    blocking(move || {
        let rt = app.state::<ContainersState>().ready()?;
        mn_containers::sandbox::cleanup_orphans(&rt).map_err(|e| e.to_string())
    })
    .await
}

/// Drop the open project's cache volumes (pip, npm, cargo, …).
#[tauri::command]
pub async fn sandbox_reset_caches(app: AppHandle) -> CmdResult<Vec<String>> {
    blocking(move || {
        let root = root_of(&app)?;
        let rt = app.state::<ContainersState>().ready()?;
        mn_containers::sandbox::remove_cache_volumes(&rt, &root).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn sandbox_remove_images(app: AppHandle) -> CmdResult<Vec<String>> {
    blocking(move || {
        let rt = app.state::<ContainersState>().ready()?;
        mn_containers::sandbox::remove_sandbox_images(&rt).map_err(|e| e.to_string())
    })
    .await
}

/// Defaults for one template (the params form).
#[tauri::command]
pub fn containers_template_defaults(id: String) -> CmdResult<TemplateParams> {
    TemplateId::parse(&id).map(TemplateParams::defaults).ok_or_else(|| format!("unknown template {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_containers::sandbox::output::Output;
    use mn_containers::sandbox::workdir::{CopySummary, FileChange, FileMeta};
    use mn_containers::sandbox::RunStatus;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn meta(n: u64) -> Option<FileMeta> {
        Some(FileMeta { size: n, sha256: "x".into(), executable: false, symlink: None })
    }

    fn result(stdout: &str, changes: Vec<FileChange>) -> SandboxResult {
        SandboxResult {
            run_id: "r1".into(),
            status: RunStatus::Failed,
            exit: Some(1),
            stdout: Output { text: stdout.into(), truncated: false, total_bytes: stdout.len() as u64 },
            stderr: Output::default(),
            duration_ms: 1500,
            files_changed: changes,
            changes_truncated: false,
            ignored_new_files: 0,
            image: "mn-sandbox-python:abc".into(),
            network: false,
            argv: vec!["docker".into(), "run".into()],
            copied: CopySummary::default(),
            workdir: None,
            notes: vec![],
        }
    }

    fn change(path: &str, kind: ChangeKind, after: Option<&str>) -> FileChange {
        FileChange { path: path.into(), kind, before: meta(1), after: if kind == ChangeKind::Deleted { None } else { meta(2) }, before_text: Some("old\n".into()), after_text: after.map(str::to_string), binary: false }
    }

    #[test]
    fn arguments_are_checked_and_described() {
        let ok = parse_args(&json!({ "command": ["python3", "-m", "pytest", "-q"], "profile": "python", "timeout_secs": 120, "workdir": "/tests/", "env": { "CI": "1" } })).unwrap();
        assert_eq!((ok.profile.as_str(), ok.timeout_secs, ok.workdir.as_deref(), ok.allow_network), ("python", Some(120), Some("tests"), false));
        for bad in [json!({}), json!({ "command": [] }), json!({ "command": ["x"], "profile": "java" }), json!({ "command": ["x"], "timeout_secs": 4000 }), json!({ "command": [1] }), json!({ "command": ["x"], "env": { "A": 1 } })] {
            assert!(parse_args(&bad).is_err(), "{bad}");
        }
        let root = tempfile::tempdir().unwrap();
        let d = describe(&ok, &profile_for(root.path(), &ok));
        assert_eq!(d, "$ python3 -m pytest -q (sandbox: python, network off, 120 s) in tests/");
        let net = parse_args(&json!({ "command": ["sh", "-c", "npm ci && npm test"], "allow_network": true })).unwrap();
        let d = describe(&net, &profile_for(root.path(), &net));
        assert!(d.starts_with("$ sh -c 'npm ci && npm test' (sandbox: auto → base, network ON, "), "{d}");
        // The schema the gateway checks first.
        let s = tool_schema();
        assert_eq!(s["properties"]["command"]["maxItems"], 256);
        assert_eq!(s["properties"]["timeout_secs"]["maximum"], 1800);
        // The request keeps the sandbox's defaults: no network, no project mount.
        let req = request_for(root.path(), &ok);
        assert!(!req.allow_network && !req.mount_project_readonly && !req.include_env_files);
        assert_eq!(req.profile.limits.timeout_secs, 120);
        req.validate().unwrap();
    }

    #[test]
    fn output_is_cleaned_and_changes_are_staged_never_written() {
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let root = proj.path();
        std::fs::write(root.join("app.py"), "old\n").unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let policy = Policy::from_ai_config(Some(&json!({"context_boundary": {"blacklist": ["private/"]}}))).unwrap();
        let sb = Sandbox::open(data.path(), root);
        let token = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        let r = result(&format!("FAILED test_x\nusing {token}\n"), vec![
            change("app.py", ChangeKind::Modified, Some("new\n")),
            change("gone.py", ChangeKind::Deleted, None),
            change("private/notes.txt", ChangeKind::Modified, Some("secret plans\n")),
            FileChange { binary: true, after_text: None, ..change("img.png", ChangeKind::Added, None) },
        ]);
        let origin = StagedOrigin { agent: Some(mn_provenance::AgentSpec::local_model("qwen")), run: Some("chat:t1".into()), label: Some("sandbox_run: $ pytest".into()), thread: None };
        let changes = stage_changes(&sb, root, &policy, &r, &origin);
        let v = model_view(&r, &changes);
        assert!(!v["stdout"].as_str().unwrap().contains(token), "secrets masked like run_check: {}", v["stdout"]);
        assert!(v["stdout"].as_str().unwrap().contains("FAILED test_x"));
        let by = |p: &str| changes.iter().find(|c| c.path == p).unwrap().clone();
        assert!(by("app.py").staged);
        assert!(!by("gone.py").staged && by("gone.py").note.unwrap().contains("deletion"));
        assert!(!by("private/notes.txt").staged && by("private/notes.txt").note.unwrap().contains("privacy"));
        assert!(!by("img.png").staged);
        // The project is untouched; the proposal waits in the AI sandbox with its origin.
        assert_eq!(std::fs::read_to_string(root.join("app.py")).unwrap(), "old\n");
        assert_eq!(sb.read("app.py").unwrap(), "new\n");
        let o = sb.origin("app.py").unwrap();
        assert_eq!(o.agent.unwrap().agent_id(), "local/qwen");
        assert_eq!(sb.list()[0].from.as_deref(), Some("sandbox_run: $ pytest"));
        assert!(v["note"].as_str().unwrap().contains("1 changed file(s) are staged"));
        // Secret text from a protected path is never in the result either.
        assert!(!v.to_string().contains("secret plans"));
    }

    #[test]
    fn approval_is_once_per_profile_offline_and_every_call_with_network() {
        struct Counting(Arc<AtomicUsize>);
        impl mn_mcp::Approver for Counting {
            fn request(&self, _: &ApprovalRequest) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                true
            }
        }
        let data = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let root = proj.path().to_path_buf();
        let prompts = Arc::new(AtomicUsize::new(0));
        let network_asks = Arc::new(AtomicUsize::new(0));
        let runs = Arc::new(AtomicUsize::new(0));
        let gw = Gateway::new(Arc::new(Counting(prompts.clone())));
        gw.set_project(Some(root.clone()));
        let (n2, r2, data2, root2) = (network_asks.clone(), runs.clone(), data.path().to_path_buf(), root.clone());
        gw.register(
            ToolSpec::new(TOOL, "t", tool_schema(), Safety::StateChanging, move |args| {
                let ask = |_: &ApprovalRequest| {
                    n2.fetch_add(1, Ordering::SeqCst);
                    true
                };
                let run = |_: &SandboxRequest| {
                    r2.fetch_add(1, Ordering::SeqCst);
                    Ok(result("ok\n", vec![]))
                };
                let deps = ToolDeps { root: root2.clone(), policy: Policy::default(), ask: &ask, run: &run, sandbox: Sandbox::open(&data2, &root2), origin: StagedOrigin::default() };
                run_tool(&args, &deps)
            })
            .group("code")
            .device_arg("profile"),
        );
        let s = mn_mcp::Session::attended("chat");
        let call = |a: Value| gw.call(&s, TOOL, a);
        call(json!({ "command": ["pytest"], "profile": "python" })).unwrap();
        call(json!({ "command": ["pytest", "-x"], "profile": "python" })).unwrap();
        assert_eq!(prompts.load(Ordering::SeqCst), 1, "once per session and profile");
        call(json!({ "command": ["npm", "test"], "profile": "node" })).unwrap();
        assert_eq!(prompts.load(Ordering::SeqCst), 2, "a new profile asks again");
        call(json!({ "command": ["pip", "install", "x"], "profile": "python", "allow_network": true })).unwrap();
        call(json!({ "command": ["pip", "install", "y"], "profile": "python", "allow_network": true })).unwrap();
        assert_eq!(network_asks.load(Ordering::SeqCst), 2, "network runs ask every time");
        assert_eq!(runs.load(Ordering::SeqCst), 5);
        assert!(call(json!({ "command": [] })).is_err(), "the schema refuses an empty argv");
    }

    #[test]
    fn templates_are_added_through_a_plan() {
        let proj = tempfile::tempdir().unwrap();
        let params = TemplateParams::defaults(TemplateId::Python);
        let plan = add_plan(proj.path(), &params, &Pins::new(), "deploy").unwrap();
        assert!(plan.iter().any(|f| f.path == "deploy/Dockerfile" && f.status == "new"));
        assert!(plan.iter().any(|f| f.path == "deploy/.dockerignore"));
        std::fs::create_dir_all(proj.path().join("deploy")).unwrap();
        let df = plan.iter().find(|f| f.path == "deploy/Dockerfile").unwrap();
        std::fs::write(proj.path().join("deploy/Dockerfile"), &df.new).unwrap();
        let again = add_plan(proj.path(), &params, &Pins::new(), "deploy").unwrap();
        assert_eq!(again.iter().find(|f| f.path == "deploy/Dockerfile").unwrap().status, "unchanged");
        assert!(add_plan(proj.path(), &params, &Pins::new(), "../outside").is_err());
        // Every template lints clean once pinned (no errors).
        for t in mn_containers::catalog() {
            let r = mn_containers::render(&t.defaults, &Pins::new()).unwrap();
            if let Some(text) = r.file("Dockerfile") {
                assert_eq!(mn_containers::lint(text).count(mn_containers::Severity::Error), 0, "{:?}", t.id);
            }
        }
    }
}
