//! Run AI-written code (checks, tests, scripts) in a disposable, locked-down
//! Wolfi container instead of on the host.
//!
//! What a run gets:
//! - a **copy** of the project at `/work` (tracked and untracked-but-not-
//!   ignored files; no `.git`, no `.env`/keys unless asked, no dependency or
//!   build folders, no symbolic links leaving the project). The real project
//!   is never mounted writable; after the run the changes to the copy are
//!   reported as a diff for review, and the copy is deleted.
//! - `--network none` unless the run opts in (then the default bridge, never
//!   the host network), `--read-only` root filesystem, a `/tmp` tmpfs,
//!   `--user 65532:65532`, `--cap-drop ALL`, `no-new-privileges`, pids,
//!   memory and CPU limits, `--init`, no daemon-side logs, and a timeout
//!   after which the container is killed by name.
//! - per-project cache volumes (npm, pnpm, uv, pip, cargo, go) with readable
//!   names, so a second run is fast and offline.
//!
//! Every container carries the labels [`LABEL_SANDBOX`], [`LABEL_RUN`],
//! [`LABEL_PROJECT`] and [`LABEL_DEADLINE`]; [`cleanup_orphans`] removes
//! containers past their deadline (left by a crash).

pub mod output;
pub mod workdir;

use crate::runtime::{detect_runtime, Runtime, RuntimeKind, RuntimeStatus};
use crate::templates::{render, Pins, SandboxImageParams, TemplateParams};
use crate::util::{safe_rel_path, sha256_hex};
use output::{CappedOutput, Output};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use workdir::{CopyOptions, CopySummary, DiffOptions, FileChange};

pub const LABEL_SANDBOX: &str = "dev.makersnotebook.sandbox";
pub const LABEL_RUN: &str = "dev.makersnotebook.sandbox.run";
pub const LABEL_PROJECT: &str = "dev.makersnotebook.project";
/// Unix time after which a sandbox container is an orphan.
pub const LABEL_DEADLINE: &str = "dev.makersnotebook.sandbox.deadline";
pub const LABEL_CACHE: &str = "dev.makersnotebook.sandbox.cache";
/// On sandbox images: the stack.
pub const LABEL_IMAGE: &str = "dev.makersnotebook.sandbox.image";
pub const SANDBOX_USER: &str = "65532:65532";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxStack {
    /// busybox, bash, git: shell scripts.
    #[default]
    Base,
    Python,
    Node,
    Rust,
    Go,
}

impl SandboxStack {
    pub fn all() -> &'static [SandboxStack] {
        &[SandboxStack::Base, SandboxStack::Python, SandboxStack::Node, SandboxStack::Rust, SandboxStack::Go]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            SandboxStack::Base => "base",
            SandboxStack::Python => "python",
            SandboxStack::Node => "node",
            SandboxStack::Rust => "rust",
            SandboxStack::Go => "go",
        }
    }

    pub fn parse(s: &str) -> Option<SandboxStack> {
        SandboxStack::all().iter().copied().find(|x| x.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub memory_mb: u32,
    /// Thousandths of a CPU (2000 = 2 CPUs).
    pub cpus_milli: u32,
    /// Processes and threads.
    pub pids: u32,
    pub timeout_secs: u32,
    /// Size of the /tmp tmpfs (also HOME).
    pub tmp_mb: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { memory_mb: 2048, cpus_milli: 2000, pids: 512, timeout_secs: 300, tmp_mb: 512 }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), String> {
        let bad = |what: &str, lo: u32, hi: u32| format!("{what} must be between {lo} and {hi}");
        if !(128..=65536).contains(&self.memory_mb) {
            return Err(bad("memory_mb", 128, 65536));
        }
        if !(100..=64000).contains(&self.cpus_milli) {
            return Err(bad("cpus_milli", 100, 64000));
        }
        if !(16..=32768).contains(&self.pids) {
            return Err(bad("pids", 16, 32768));
        }
        if !(1..=7200).contains(&self.timeout_secs) {
            return Err(bad("timeout_secs", 1, 7200));
        }
        if !(16..=16384).contains(&self.tmp_mb) {
            return Err(bad("tmp_mb", 16, 16384));
        }
        Ok(())
    }
}

/// A per-project cache volume mounted at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheMount {
    pub kind: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxProfile {
    pub stack: SandboxStack,
    /// Local image tag, `mn-sandbox-<stack>:<hash of its Dockerfile>`.
    pub image: String,
    pub limits: Limits,
    pub caches: Vec<CacheMount>,
    pub env: BTreeMap<String, String>,
    /// Node: mount the project's own node_modules read-only at /work/node_modules.
    pub mount_node_modules: bool,
}

const PATH_DEFAULT: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

impl SandboxProfile {
    pub fn for_stack(stack: SandboxStack) -> SandboxProfile {
        let cache = |k: &str| CacheMount { kind: k.into(), target: format!("/cache/{k}") };
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        let (limits, caches, env, nm) = match stack {
            SandboxStack::Base => (Limits::default(), vec![], BTreeMap::new(), false),
            SandboxStack::Python => (
                Limits::default(),
                vec![cache("pip"), cache("uv"), cache("venv")],
                env(&[
                    ("PATH", &format!("/cache/venv/bin:{PATH_DEFAULT}")),
                    ("PIP_CACHE_DIR", "/cache/pip"),
                    ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
                    ("PYTHONDONTWRITEBYTECODE", "1"),
                    ("UV_CACHE_DIR", "/cache/uv"),
                    ("UV_LINK_MODE", "copy"),
                    ("UV_PROJECT_ENVIRONMENT", "/cache/venv"),
                    ("UV_PYTHON_DOWNLOADS", "never"),
                    ("VIRTUAL_ENV", "/cache/venv"),
                ]),
                false,
            ),
            SandboxStack::Node => (
                Limits::default(),
                vec![cache("npm"), cache("pnpm")],
                env(&[("npm_config_audit", "false"), ("npm_config_cache", "/cache/npm"), ("npm_config_fund", "false"), ("npm_config_store_dir", "/cache/pnpm"), ("npm_config_update_notifier", "false")]),
                true,
            ),
            SandboxStack::Rust => (
                Limits { memory_mb: 4096, cpus_milli: 4000, pids: 1024, timeout_secs: 900, tmp_mb: 1024 },
                vec![cache("cargo"), cache("target")],
                env(&[("CARGO_HOME", "/cache/cargo"), ("CARGO_TARGET_DIR", "/cache/target"), ("CARGO_TERM_COLOR", "never"), ("PATH", &format!("/cache/cargo/bin:{PATH_DEFAULT}"))]),
                false,
            ),
            SandboxStack::Go => (
                Limits { memory_mb: 3072, cpus_milli: 4000, pids: 1024, timeout_secs: 600, tmp_mb: 1024 },
                vec![cache("go"), cache("go-build")],
                env(&[("CGO_ENABLED", "0"), ("GOCACHE", "/cache/go-build"), ("GOFLAGS", "-modcacherw"), ("GOPATH", "/cache/go"), ("GOTOOLCHAIN", "local"), ("PATH", &format!("/cache/go/bin:{PATH_DEFAULT}"))]),
                false,
            ),
        };
        SandboxProfile { stack, image: image_tag(stack), limits, caches, env, mount_node_modules: nm }
    }

    /// The profile for the stack [`crate::detect::detect`] finds in the project.
    pub fn auto(project_root: &Path) -> SandboxProfile {
        SandboxProfile::for_stack(crate::detect::detect(project_root).sandbox_stack())
    }

    /// Commands to run once (with `allow_network`) so later runs work offline.
    pub fn prepare_commands(&self) -> Vec<Vec<String>> {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self.stack {
            SandboxStack::Base => vec![],
            SandboxStack::Python => vec![v(&["uv", "venv", "--allow-existing", "/cache/venv"]), v(&["sh", "-c", "if [ -f uv.lock ]; then uv sync --locked; elif [ -f requirements.txt ]; then uv pip install -r requirements.txt; elif [ -f pyproject.toml ]; then uv pip install -e .; fi"])],
            SandboxStack::Node => vec![v(&["sh", "-c", "if [ -f pnpm-lock.yaml ]; then pnpm fetch; else npm ci --ignore-scripts || npm install --ignore-scripts; fi"])],
            SandboxStack::Rust => vec![v(&["cargo", "fetch"])],
            SandboxStack::Go => vec![v(&["go", "mod", "download"])],
        }
    }
}

/// The sandbox image's Dockerfile for these params.
pub fn image_dockerfile(params: &SandboxImageParams) -> Result<String, SandboxError> {
    render(&TemplateParams::Sandbox(params.clone()), &Pins::new()).map(|r| r.dockerfile().to_string()).map_err(|e| SandboxError::Template(e.to_string()))
}

/// `mn-sandbox-<stack>:<first 12 hex of the Dockerfile's sha256>`.
pub fn image_tag_for(params: &SandboxImageParams) -> String {
    let text = image_dockerfile(params).unwrap_or_default();
    format!("mn-sandbox-{}:{}", params.stack.as_str(), &sha256_hex(text.as_bytes())[..12])
}

pub fn image_tag(stack: SandboxStack) -> String {
    image_tag_for(&SandboxImageParams { stack, ..SandboxImageParams::default() })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxRequest {
    /// The argv run in the container. No shell is added; pass
    /// `["sh", "-c", "…"]` to get one (inside the container).
    pub command: Vec<String>,
    pub profile: SandboxProfile,
    /// Use the default bridge network for this run (off by default).
    pub allow_network: bool,
    pub env: BTreeMap<String, String>,
    /// Run in `/work/<workdir>` (relative to the project).
    pub workdir: Option<String>,
    /// Copy `.env` files and keys into the sandbox too.
    pub include_env_files: bool,
    /// Also mount the real project read-only at `/project`. Off by default:
    /// that view includes the files the copy leaves out (`.env`, keys).
    pub mount_project_readonly: bool,
    /// Keep the copy after the run (its path is in the result).
    pub keep_workdir: bool,
    /// Bytes of stdout and of stderr kept.
    pub output_cap: usize,
}

impl SandboxRequest {
    pub fn new(command: Vec<String>, profile: SandboxProfile) -> SandboxRequest {
        SandboxRequest { command, profile, allow_network: false, env: BTreeMap::new(), workdir: None, include_env_files: false, mount_project_readonly: false, keep_workdir: false, output_cap: 256 * 1024 }
    }

    pub fn validate(&self) -> Result<(), SandboxError> {
        let bad = |m: String| Err(SandboxError::Invalid(m));
        if self.command.is_empty() || self.command.len() > 256 {
            return bad("command must have 1 to 256 arguments".into());
        }
        if self.command.iter().any(|a| a.contains('\0')) || self.command.iter().map(|a| a.len()).sum::<usize>() > 256 * 1024 {
            return bad("command arguments must not contain NUL bytes and must total under 256 KiB".into());
        }
        for (k, v) in self.env.iter().chain(self.profile.env.iter()) {
            if !ENV_KEY.is_match(k) || v.contains('\0') || v.len() > 8192 {
                return bad(format!("bad environment variable {k}"));
            }
        }
        for k in self.env.keys() {
            if RESERVED_ENV.contains(&k.as_str()) {
                return bad(format!("{k} is set by the sandbox"));
            }
        }
        if let Some(w) = &self.workdir {
            if !safe_rel_path(w, false) {
                return bad("workdir must be a relative folder inside the project".into());
            }
        }
        if !IMAGE_REF.is_match(&self.profile.image) {
            return bad(format!("bad image reference {}", self.profile.image));
        }
        self.profile.limits.validate().map_err(SandboxError::Invalid)?;
        for c in &self.profile.caches {
            if !CACHE_KIND.is_match(&c.kind) || !c.target.starts_with("/cache/") || !safe_rel_path(&c.target[1..], false) {
                return bad(format!("bad cache {}:{}", c.kind, c.target));
            }
        }
        if !(1024..=16 * 1024 * 1024).contains(&self.output_cap) {
            return bad("output_cap must be between 1 KiB and 16 MiB".into());
        }
        Ok(())
    }
}

static ENV_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,127}$").expect("regex"));
static IMAGE_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9._/-]{0,200}(:[A-Za-z0-9._-]{1,128})?(@sha256:[0-9a-f]{64})?$").expect("regex"));
static CACHE_KIND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,19}$").expect("regex"));
const RESERVED_ENV: &[&str] = &["HOME", "TMPDIR", "MN_SANDBOX"];

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("{0}")]
    NoRuntime(String),
    #[error("sandbox image {image} is not built yet; prepare it first (building needs network once)")]
    ImageMissing { image: String },
    #[error("project too large for a sandbox copy: {0}")]
    TooLarge(String),
    #[error("{0}")]
    Io(String),
    #[error("container runtime: {0}")]
    Runtime(String),
    #[error("template: {0}")]
    Template(String),
}

// ------------------------------------------------------------------ plan

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Mount {
    Bind { source: PathBuf, target: String, read_only: bool },
    Volume { name: String, target: String },
}

/// Everything about a run that ends up on the command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunPlan {
    pub name: String,
    pub image: String,
    pub command: Vec<String>,
    pub network: bool,
    pub limits: Limits,
    pub env: BTreeMap<String, String>,
    pub workdir: String,
    pub mounts: Vec<Mount>,
    pub labels: BTreeMap<String, String>,
}

/// How the runtime wants a few flags spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flavor {
    pub kind: RuntimeKind,
    /// SELinux enforcing: relabel the private run folder (`:Z`).
    pub selinux: bool,
}

impl Runtime {
    pub fn flavor(&self) -> Flavor {
        Flavor { kind: self.kind, selinux: self.selinux }
    }
}

fn project_hash(project_root: &Path) -> String {
    let p = project_root.canonicalize().unwrap_or_else(|_| project_root.to_path_buf());
    sha256_hex(p.to_string_lossy().as_bytes())[..16].to_string()
}

/// `mn-cache-<folder name>-<8 hex of the path>-<kind>`.
pub fn cache_volume_name(project_root: &Path, kind: &str) -> String {
    let name = project_root.canonicalize().unwrap_or_else(|_| project_root.to_path_buf()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut slug = String::new();
    for c in name.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.trim_matches('-').chars().take(24).collect();
    slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        slug = "project".into();
    }
    format!("mn-cache-{slug}-{}-{kind}", &project_hash(project_root)[..8])
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn offline_env(stack: SandboxStack) -> &'static [(&'static str, &'static str)] {
    match stack {
        SandboxStack::Base => &[],
        SandboxStack::Python => &[("PIP_NO_INDEX", "1"), ("UV_OFFLINE", "1")],
        SandboxStack::Node => &[("npm_config_offline", "true")],
        SandboxStack::Rust => &[("CARGO_NET_OFFLINE", "true")],
        SandboxStack::Go => &[("GOPROXY", "off"), ("GOSUMDB", "off")],
    }
}

fn safe_mount_source(p: &Path) -> Result<(), SandboxError> {
    let s = p.to_string_lossy();
    if s.contains([',', '"', '\n', '\r', '\0']) || (s.contains(':') && cfg!(unix)) {
        return Err(SandboxError::Invalid(format!("{} cannot be mounted (commas, quotes, colons or newlines in the path)", p.display())));
    }
    Ok(())
}

/// Work out a run's mounts, environment and labels. `run_dir/work` must be
/// the copy of the project.
pub fn plan(project_root: &Path, run_dir: &Path, req: &SandboxRequest, run_id: &str) -> Result<RunPlan, SandboxError> {
    req.validate()?;
    let work = run_dir.join("work");
    safe_mount_source(&work)?;
    let mut mounts = vec![Mount::Bind { source: work, target: "/work".into(), read_only: false }];
    for c in &req.profile.caches {
        mounts.push(Mount::Volume { name: cache_volume_name(project_root, &c.kind), target: c.target.clone() });
    }
    let nm = project_root.join("node_modules");
    if req.profile.mount_node_modules && std::fs::symlink_metadata(&nm).is_ok_and(|m| m.is_dir()) && safe_mount_source(&nm).is_ok() {
        mounts.push(Mount::Bind { source: nm, target: "/work/node_modules".into(), read_only: true });
    }
    if req.mount_project_readonly {
        safe_mount_source(project_root)?;
        mounts.push(Mount::Bind { source: project_root.to_path_buf(), target: "/project".into(), read_only: true });
    }
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    env.extend(req.profile.env.clone());
    if !req.allow_network {
        env.extend(offline_env(req.profile.stack).iter().map(|(k, v)| (k.to_string(), v.to_string())));
    }
    env.extend(req.env.clone());
    for (k, v) in [("HOME", "/tmp"), ("TMPDIR", "/tmp"), ("CI", "1"), ("TERM", "dumb"), ("MN_SANDBOX", "1")] {
        env.insert(k.into(), v.into());
    }
    let labels = BTreeMap::from([
        (LABEL_SANDBOX.to_string(), "1".to_string()),
        (LABEL_RUN.to_string(), run_id.to_string()),
        (LABEL_PROJECT.to_string(), project_hash(project_root)),
        (LABEL_DEADLINE.to_string(), (now_secs() + u64::from(req.profile.limits.timeout_secs) + 120).to_string()),
    ]);
    let workdir = match &req.workdir {
        Some(w) => format!("/work/{w}"),
        None => "/work".into(),
    };
    Ok(RunPlan { name: format!("mn-sbx-{run_id}"), image: req.profile.image.clone(), command: req.command.clone(), network: req.allow_network, limits: req.profile.limits, env, workdir, mounts, labels })
}

fn mount_args(m: &Mount, flavor: &Flavor, run_dir_bind: bool) -> [String; 2] {
    match m {
        Mount::Bind { source, target, read_only } if flavor.selinux && run_dir_bind => ["--volume".into(), format!("{}:{target}:{},Z", source.display(), if *read_only { "ro" } else { "rw" })],
        Mount::Bind { source, target, read_only } => ["--mount".into(), format!("type=bind,source={},target={target}{}", source.display(), if *read_only { ",readonly" } else { "" })],
        Mount::Volume { name, target } => ["--mount".into(), format!("type=volume,source={name},target={target}")],
    }
}

/// The runtime's argv (after the program name) for a plan. Fixed flags, no
/// shell; the command follows the image verbatim.
pub fn run_argv(plan: &RunPlan, flavor: &Flavor) -> Vec<String> {
    let l = &plan.limits;
    let mut a: Vec<String> = vec!["run".into(), "--rm".into(), "--init".into(), "--name".into(), plan.name.clone()];
    for (k, v) in &plan.labels {
        a.push("--label".into());
        a.push(format!("{k}={v}"));
    }
    a.extend([
        "--network".into(),
        if plan.network { "bridge".into() } else { "none".into() },
        "--read-only".into(),
        "--tmpfs".into(),
        format!("/tmp:rw,nosuid,nodev,size={}m,mode=1777", l.tmp_mb),
        "--user".into(),
        SANDBOX_USER.into(),
        "--cap-drop".into(),
        "ALL".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--pids-limit".into(),
        l.pids.to_string(),
        "--memory".into(),
        format!("{}m", l.memory_mb),
        "--memory-swap".into(),
        format!("{}m", l.memory_mb),
        "--cpus".into(),
        format!("{}.{:03}", l.cpus_milli / 1000, l.cpus_milli % 1000),
        "--log-driver".into(),
        "none".into(),
        "--workdir".into(),
        plan.workdir.clone(),
    ]);
    for (k, v) in &plan.env {
        a.push("--env".into());
        a.push(format!("{k}={v}"));
    }
    for m in &plan.mounts {
        let run_dir_bind = matches!(m, Mount::Bind { target, .. } if target == "/work");
        a.extend(mount_args(m, flavor, run_dir_bind));
    }
    a.push(plan.image.clone());
    a.extend(plan.command.iter().cloned());
    a
}

// ------------------------------------------------------------------- run

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Exit code 0.
    Passed,
    /// Any other exit code.
    Failed,
    /// Killed at the timeout.
    TimedOut,
    /// The container could not start (runtime error, exit 125).
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxResult {
    pub run_id: String,
    pub status: RunStatus,
    pub exit: Option<i32>,
    pub stdout: Output,
    pub stderr: Output,
    pub duration_ms: u64,
    /// What the command changed in the copy, for review. Never applied here.
    pub files_changed: Vec<FileChange>,
    pub changes_truncated: bool,
    /// New files in dependency/build folders or ignored by .gitignore.
    pub ignored_new_files: usize,
    pub image: String,
    pub network: bool,
    /// The exact runtime command line, for the activity log.
    pub argv: Vec<String>,
    pub copied: CopySummary,
    /// The copy, when `keep_workdir` was set.
    pub workdir: Option<PathBuf>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// Where run folders are made: a private folder of this user (checked:
    /// a real directory, owned by us, 0700). Each run's folder inside it is
    /// removed after the run.
    pub scratch_dir: PathBuf,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions { scratch_dir: std::env::temp_dir().join(format!("mn-sandbox-{}", user_tag())) }
    }
}

/// Run `command` in the sandbox for `profile`, finding the runtime and using
/// the default scratch folder. See [`run_with`].
pub fn run(project_root: &Path, command: Vec<String>, profile: SandboxProfile) -> Result<SandboxResult, SandboxError> {
    let rt = match detect_runtime() {
        RuntimeStatus::Ready(r) => r,
        other => return Err(SandboxError::NoRuntime(other.explanation().unwrap_or_default())),
    };
    run_with(project_root, &SandboxRequest::new(command, profile), &rt, &RunOptions::default())
}

/// Create (or check) a folder only we can use: a real directory, not a
/// symbolic link, owned by this process's user, mode 0700. Shared temp
/// folders make a pre-planted path a way to read the project copy.
#[cfg(unix)]
pub fn private_dir(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = std::fs::symlink_metadata(p)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !m.file_type().is_dir() || m.uid() != me {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} is not a private folder of this user (a link, a file, or someone else's)", p.display())));
    }
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
pub fn private_dir(p: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(p)
}

fn user_tag() -> String {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }.to_string()
    }
    #[cfg(not(unix))]
    {
        std::env::var("USERNAME").unwrap_or_else(|_| "user".into()).chars().filter(|c| c.is_ascii_alphanumeric()).collect()
    }
}

fn ensure_volume(rt: &Runtime, name: &str, kind: &str, project: &str) -> Result<(), SandboxError> {
    let out = rt.cmd(&["volume", "create", "--label", &format!("{LABEL_CACHE}={kind}"), "--label", &format!("{LABEL_PROJECT}={project}"), name], Duration::from_secs(60)).map_err(SandboxError::Runtime)?;
    if out.ok() {
        Ok(())
    } else {
        Err(SandboxError::Runtime(format!("volume create {name}: {}", out.first_error())))
    }
}

/// Run a fixed busybox command over the copy as the sandbox user, in a
/// container with no network and nothing else mounted.
fn workdir_helper(rt: &Runtime, run_id: &str, suffix: &str, work: &Path, image: &str, cmd: &[&str]) -> Result<(), String> {
    let name = format!("mn-sbx-{run_id}-{suffix}");
    let deadline = (now_secs() + 180).to_string();
    let mount = if rt.selinux { ["--volume".to_string(), format!("{}:/work:rw,Z", work.display())] } else { ["--mount".to_string(), format!("type=bind,source={},target=/work", work.display())] };
    let labels = [format!("{LABEL_SANDBOX}=1"), format!("{LABEL_RUN}={run_id}"), format!("{LABEL_DEADLINE}={deadline}")];
    let mut args: Vec<&str> = vec!["run", "--rm", "--name", &name, "--label", &labels[0], "--label", &labels[1], "--label", &labels[2]];
    args.extend(["--network", "none", "--read-only", "--user", SANDBOX_USER, "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--pids-limit", "64", "--memory", "256m", "--log-driver", "none"]);
    args.extend([mount[0].as_str(), mount[1].as_str(), image]);
    args.extend(cmd);
    let out = rt.cmd(&args, Duration::from_secs(120))?;
    if out.timed_out {
        let _ = rt.cmd(&["rm", "-f", &name], Duration::from_secs(30));
        return Err(format!("{suffix} helper timed out"));
    }
    if out.ok() {
        Ok(())
    } else {
        Err(format!("{suffix} helper: {}", out.first_error()))
    }
}

/// Open up the files the container user made in the copy so the host can
/// read and delete them (the container user is not the host user). Only
/// entries owned by 65532 are touched, never through a symbolic link.
fn normalize_permissions(rt: &Runtime, run_id: &str, work: &Path, image: &str) -> Result<(), String> {
    if !workdir::has_foreign_files(work) {
        return Ok(());
    }
    workdir_helper(rt, run_id, "fix", work, image, &["find", "/work", "-mindepth", "1", "-user", "65532", "!", "-type", "l", "-exec", "chmod", "a+rwX", "{}", "+"])
}

/// Remove a run folder; if the container left something the host may not
/// delete, delete it from a helper container first.
fn remove_run_dir(rt: &Runtime, run_id: &str, run_dir: &Path, image: &str) -> Result<(), String> {
    if std::fs::remove_dir_all(run_dir).is_ok() {
        return Ok(());
    }
    let work = run_dir.join("work");
    if work.is_dir() {
        workdir_helper(rt, run_id, "clean", &work, image, &["find", "/work", "-mindepth", "1", "-user", "65532", "-delete"])?;
    }
    std::fs::remove_dir_all(run_dir).map_err(|e| format!("could not remove {}: {e}", run_dir.display()))
}

/// Run a request against a copy of `project_root`. The real project is only
/// read (to copy it, and for the before-text of changed files).
pub fn run_with(project_root: &Path, req: &SandboxRequest, rt: &Runtime, opts: &RunOptions) -> Result<SandboxResult, SandboxError> {
    req.validate()?;
    let project_root = project_root.canonicalize().map_err(|e| SandboxError::Io(format!("{}: {e}", project_root.display())))?;
    if !rt.image_exists(&req.profile.image) {
        return Err(SandboxError::ImageMissing { image: req.profile.image.clone() });
    }
    let run_id: String = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    private_dir(&opts.scratch_dir).map_err(|e| SandboxError::Io(format!("{}: {e}", opts.scratch_dir.display())))?;
    let run_dir = opts.scratch_dir.join(&run_id);
    private_dir(&run_dir).map_err(|e| SandboxError::Io(e.to_string()))?;
    let result = run_in(&project_root, req, rt, &run_id, &run_dir);
    let keep = req.keep_workdir && result.is_ok();
    if !keep {
        if let Err(e) = remove_run_dir(rt, &run_id, &run_dir, &req.profile.image) {
            if let Ok(mut r) = result {
                r.notes.push(e);
                return Ok(r);
            }
        }
    }
    result
}

fn run_in(project_root: &Path, req: &SandboxRequest, rt: &Runtime, run_id: &str, run_dir: &Path) -> Result<SandboxResult, SandboxError> {
    let work = run_dir.join("work");
    let copy_opts = CopyOptions { include_env_files: req.include_env_files, ..CopyOptions::default() };
    let (manifest, copied) = workdir::copy_project(project_root, &work, &copy_opts)?;
    if let Some(w) = &req.workdir {
        if !work.join(w).is_dir() {
            return Err(SandboxError::Invalid(format!("workdir {w} is not a folder in the project copy")));
        }
    }
    let project = project_hash(project_root);
    for c in &req.profile.caches {
        ensure_volume(rt, &cache_volume_name(project_root, &c.kind), &c.kind, &project)?;
    }
    let plan = plan(project_root, run_dir, req, run_id)?;
    let argv = run_argv(&plan, &rt.flavor());
    let mut notes = Vec::new();
    if req.allow_network {
        notes.push("network was on for this run".into());
    }

    let started = Instant::now();
    let mut child = Command::new(&rt.program).args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| SandboxError::Runtime(format!("{}: {e}", rt.program.display())))?;
    let t_out = spawn_reader(child.stdout.take().expect("piped"), req.output_cap);
    let t_err = spawn_reader(child.stderr.take().expect("piped"), req.output_cap);
    let timeout = Duration::from_secs(u64::from(req.profile.limits.timeout_secs));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => break None,
        }
        if started.elapsed() > timeout {
            timed_out = true;
            let _ = rt.cmd(&["kill", "--signal", "KILL", &plan.name], Duration::from_secs(20));
            let grace = Instant::now();
            let s = loop {
                if let Ok(Some(s)) = child.try_wait() {
                    break Some(s);
                }
                if grace.elapsed() > Duration::from_secs(20) {
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            break s;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    // --rm removes it; make sure, in case the client was killed first.
    let _ = rt.cmd(&["rm", "-f", &plan.name], Duration::from_secs(30));
    let exit = status.and_then(|s| s.code());

    if let Err(e) = normalize_permissions(rt, run_id, &work, &req.profile.image) {
        notes.push(e);
    }
    let diff = workdir::diff_workdir(project_root, &work, &manifest, &DiffOptions::default())?;
    notes.extend(diff.notes.iter().cloned());
    let status = if timed_out {
        notes.push(format!("killed after {} s", req.profile.limits.timeout_secs));
        RunStatus::TimedOut
    } else {
        match exit {
            Some(0) => RunStatus::Passed,
            Some(125) => RunStatus::Error,
            Some(126) => {
                notes.push("the command could not be executed (not executable)".into());
                RunStatus::Failed
            }
            Some(127) => {
                notes.push(format!("{} was not found in the sandbox image", req.command[0]));
                RunStatus::Failed
            }
            _ => RunStatus::Failed,
        }
    };
    Ok(SandboxResult {
        run_id: run_id.to_string(),
        status,
        exit,
        stdout,
        stderr,
        duration_ms,
        files_changed: diff.changes,
        changes_truncated: diff.truncated,
        ignored_new_files: diff.ignored_new,
        image: req.profile.image.clone(),
        network: req.allow_network,
        argv: std::iter::once(rt.kind.name().to_string()).chain(argv).collect(),
        copied,
        workdir: if req.keep_workdir { Some(work) } else { None },
        notes,
    })
}

// --------------------------------------------------------------- images

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageInfo {
    pub tag: String,
    pub size_bytes: u64,
    /// Built by this call (false: it was already there).
    pub built: bool,
}

/// Build the sandbox image for a stack if it is missing (needs network:
/// base image and Wolfi packages). Never rebuilds an existing tag.
pub fn ensure_image(rt: &Runtime, stack: SandboxStack) -> Result<ImageInfo, SandboxError> {
    ensure_image_for(rt, &SandboxImageParams { stack, ..SandboxImageParams::default() })
}

pub fn ensure_image_for(rt: &Runtime, params: &SandboxImageParams) -> Result<ImageInfo, SandboxError> {
    let tag = image_tag_for(params);
    if rt.image_exists(&tag) {
        return Ok(ImageInfo { size_bytes: rt.image_size(&tag).unwrap_or(0), tag, built: false });
    }
    let text = image_dockerfile(params)?;
    let dir = std::env::temp_dir().join(format!("mn-sandbox-build-{}", uuid::Uuid::new_v4().simple()));
    private_dir(&dir).map_err(|e| SandboxError::Io(e.to_string()))?;
    let res = std::fs::write(dir.join("Dockerfile"), &text).map_err(|e| SandboxError::Io(e.to_string())).and_then(|_| {
        let labels = BTreeMap::from([("dev.makersnotebook.sandbox.template".to_string(), sha256_hex(text.as_bytes()))]);
        rt.build(&dir, "Dockerfile", &tag, &labels).map_err(|e| SandboxError::Runtime(format!("building {tag} failed:\n{e}")))
    });
    let _ = std::fs::remove_dir_all(&dir);
    res?;
    Ok(ImageInfo { size_bytes: rt.image_size(&tag).unwrap_or(0), tag, built: true })
}

/// Remove sandbox containers past their deadline (or without one): leftovers
/// from a crash. Returns their names. Live runs are inside their deadline.
pub fn cleanup_orphans(rt: &Runtime) -> Result<Vec<String>, SandboxError> {
    let fmt = format!("{{{{.Names}}}}\t{{{{.Label \"{LABEL_DEADLINE}\"}}}}");
    let out = rt.cmd(&["ps", "-a", "--filter", &format!("label={LABEL_SANDBOX}=1"), "--format", &fmt], Duration::from_secs(60)).map_err(SandboxError::Runtime)?;
    if !out.ok() {
        return Err(SandboxError::Runtime(out.first_error()));
    }
    let now = now_secs();
    let mut removed = Vec::new();
    for line in out.stdout.lines() {
        let (name, deadline) = line.split_once('\t').unwrap_or((line, ""));
        let name = name.trim();
        if name.is_empty() || !name.starts_with("mn-sbx-") {
            continue;
        }
        let expired = deadline.trim().parse::<u64>().map(|d| d < now).unwrap_or(true);
        if expired && rt.cmd(&["rm", "-f", name], Duration::from_secs(60)).is_ok_and(|o| o.ok()) {
            removed.push(name.to_string());
        }
    }
    Ok(removed)
}

/// Remove a project's cache volumes (by label, then by explicit name).
pub fn remove_cache_volumes(rt: &Runtime, project_root: &Path) -> Result<Vec<String>, SandboxError> {
    let out = rt.cmd(&["volume", "ls", "-q", "--filter", &format!("label={LABEL_PROJECT}={}", project_hash(project_root))], Duration::from_secs(60)).map_err(SandboxError::Runtime)?;
    let mut removed = Vec::new();
    for name in out.stdout.lines().map(str::trim).filter(|n| n.starts_with("mn-cache-")) {
        if rt.cmd(&["volume", "rm", name], Duration::from_secs(60)).is_ok_and(|o| o.ok()) {
            removed.push(name.to_string());
        }
    }
    Ok(removed)
}

/// Remove every sandbox image (by label, then by explicit tag).
pub fn remove_sandbox_images(rt: &Runtime) -> Result<Vec<String>, SandboxError> {
    let out = rt.cmd(&["image", "ls", "--filter", &format!("label={LABEL_IMAGE}"), "--format", "{{.Repository}}:{{.Tag}}"], Duration::from_secs(60)).map_err(SandboxError::Runtime)?;
    let mut removed = Vec::new();
    for tag in out.stdout.lines().map(str::trim).filter(|t| t.starts_with("mn-sandbox-")) {
        if rt.cmd(&["image", "rm", tag], Duration::from_secs(120)).is_ok_and(|o| o.ok()) {
            removed.push(tag.to_string());
        }
    }
    Ok(removed)
}

/// Read a pipe to the end into a capped buffer (draining past the cap, so the
/// writer never blocks).
fn spawn_reader<R: Read + Send + 'static>(mut pipe: R, cap: usize) -> std::thread::JoinHandle<Output> {
    std::thread::spawn(move || {
        let mut c = CappedOutput::new(cap);
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => c.push(&buf[..n]),
            }
        }
        c.finish()
    })
}
